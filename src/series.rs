//! Récupération des tomes d'une série à la BnF.
//!
//! La BnF n'offre pas d'index « tomes de cette série » : on cherche le nom de la série dans l'index des titres
//! (qui couvre les zones 225 et 461), puis on garde les notices dont la série 461 porte le même nom.
//! Chaque notice devient une édition (avec son ISBN) liée au tome : rééditions comprises, ce qui permet de
//! reconnaître hors ligne un tome possédé dans une autre édition, et de signaler un tome manquant.

use crate::{bnf, db, resolve, sources, wikidata};
use anyhow::Result;
use rusqlite::OptionalExtension;

pub struct Report {
    pub series: String,
    pub notices: usize,
    pub kept: usize,
    pub entries: usize,
    /// Tomes ajoutés d'après Wikidata (absents des notices BnF).
    pub wikidata: usize,
}

/// Mots significatifs des éditeurs : « Hachette / Albert René » → [hachette, albert, rene].
fn publisher_words(publishers: &[String]) -> Vec<String> {
    const NOISE: &[&str] = &["editions", "edition", "label", "comics", "books", "deluxe", "marvel", "collection"];
    let mut out: Vec<String> = Vec::new();
    for p in publishers {
        for w in db::name_key(p).split(' ') {
            if w.len() >= 4 && !NOISE.contains(&w) && !out.iter().any(|o| o == w) {
                out.push(w.to_string());
            }
        }
    }
    out
}

/// Tâche de fond : une série possédée jamais mise à jour (importée, ou née d'une fiche Google sans tomes) passe par
/// la BnF toutes les `pace`, la plus ancienne d'abord. Ses tomes apprennent leurs titres, et les livres seuls qui les
/// portent s'y rangent. Au premier refus (la BnF bloque toute l'adresse au-delà de quelques dizaines d'appels), pause
/// d'une heure.
pub async fn refresh_trickle(database: db::Db, http: reqwest::Client, pace: std::time::Duration) {
    // Au démarrage : les trous des séries suivies, par Google Books (pas la BnF), une série toutes les 5 s.
    let followed: Vec<String> = resolve::with_db(&database, |c| {
        Ok(c.prepare("SELECT id FROM series WHERE deleted_at IS NULL AND followed = 1")?.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    })
    .await
    .unwrap_or_default();
    for id in followed {
        if let Err(e) = fill_gaps(&database, &http, &id).await {
            tracing::warn!("tomes à identifier, série {id} : {e:#}");
        }
        tokio::time::sleep(std::time::Duration::from_secs(5)).await;
    }
    // Puis les tomes connus par leur seul titre : leur édition, et avec elle leur couverture.
    match editions_for_bare_tomes(&database, &http, None, 100).await {
        Ok(0) => {}
        Ok(n) => tracing::info!("{n} tome(s) sans édition pourvus d'après Google Books"),
        Err(e) => tracing::warn!("tomes sans édition : {e:#}"),
    }
    loop {
        let next: Option<(String, String)> = resolve::with_db(&database, |c| {
            Ok(c.query_row(
                "SELECT s.id, s.name FROM series s
                  WHERE s.deleted_at IS NULL
                    AND (s.refreshed_at IS NULL OR (s.followed = 1 AND s.refreshed_at < ?1))
                    AND EXISTS (SELECT 1 FROM series_entry e
                                  JOIN series_entry_edition l ON l.entry_id = e.id AND l.deleted_at IS NULL
                                  JOIN copy k ON k.edition_id = l.edition_id AND k.deleted_at IS NULL
                                 WHERE e.series_id = s.id AND e.deleted_at IS NULL)
                  ORDER BY s.refreshed_at IS NOT NULL, s.refreshed_at, s.created_at LIMIT 1",
                // Séries suivies : de nouveau tous les 30 jours, pour voir paraître leurs nouveaux tomes.
                [db::now_ms() - 30 * 24 * 3600 * 1000],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
        })
        .await
        .unwrap_or(None);
        let pause = match next {
            None => pace * 10,
            Some((id, name)) => match refresh(&database, &http, &id).await {
                Ok(r) => {
                    tracing::info!("série « {name} » mise à jour en tâche de fond : {} tomes connus", r.entries);
                    let _ = fill_gaps(&database, &http, &id).await;
                    for p in resolve::with_db(&database, |c| crate::api::reconcile_titles(c)).await.unwrap_or_default() {
                        tracing::info!("{p}");
                    }
                    pace
                }
                Err(e) => {
                    tracing::warn!("série « {name} » : {e:#} ; reprise dans une heure");
                    std::time::Duration::from_secs(3600)
                }
            },
        };
        tokio::time::sleep(pause).await;
    }
}

/// Numéro de tome d'un titre qui commence par le nom de la série : « Chief Bullshit Officer 2.0 » → 2,
/// « Thorgal, tome 37 » → 37. Rien pour une autre série qui commence pareil (« XIII Mystery 2 »).
fn tome_number(title_key: &str, series_key: &str) -> Option<u32> {
    let rest = title_key.strip_prefix(series_key)?;
    let mut words = rest.split_whitespace().skip_while(|w| matches!(*w, "tome" | "t" | "vol" | "volume" | "n" | "no" | "numero" | "livre" | "episode"));
    let w = words.next()?;
    // « T22 », « N22 » collés.
    w.strip_prefix('t').or_else(|| w.strip_prefix('n')).unwrap_or(w).parse().ok()
}

/// Tomes « à identifier » : numéros que la BnF a sautés (elle connaît le 1 et le 3, pas le 2). Une recherche Google
/// Books par série ; un résultat n'est retenu que s'il commence par le nom de la série suivi de ce numéro, n'est pas
/// une intégrale, et vient du même éditeur que les livres connus de la série. Renvoie le nombre de tomes ajoutés.
pub async fn fill_gaps(database: &db::Db, http: &reqwest::Client, series_id: &str) -> Result<usize> {
    let sid = series_id.to_string();
    let (name, numbers, publishers): (String, Vec<u32>, Vec<String>) = resolve::with_db(database, move |c| {
        let name: String = c.query_row("SELECT name FROM series WHERE id = ?1", [&sid], |r| r.get(0))?;
        let numbers = c
            .prepare("SELECT number FROM series_entry WHERE series_id = ?1 AND deleted_at IS NULL AND out_of_numbering = 0")?
            .query_map([&sid], |r| r.get::<_, Option<String>>(0))?
            .filter_map(|n| n.ok().flatten()?.parse().ok())
            .collect();
        let publishers = c
            .prepare(
                "SELECT DISTINCT ed.publisher FROM series_entry e JOIN series_entry_edition l ON l.entry_id = e.id AND l.deleted_at IS NULL
                   JOIN edition ed ON ed.id = l.edition_id WHERE e.series_id = ?1 AND ed.publisher IS NOT NULL",
            )?
            .query_map([&sid], |r| r.get::<_, String>(0))?
            .filter_map(|p| p.ok().map(|p| db::name_key(&p)))
            .collect();
        Ok((name, numbers, publishers))
    })
    .await?;
    let max = numbers.iter().copied().max().unwrap_or(0);
    let gaps: Vec<u32> = (1..max).filter(|n| !numbers.contains(n)).collect();
    if gaps.is_empty() {
        return Ok(0);
    }
    let key = db::name_key(&name);
    let same_publisher = |p: &Option<String>| {
        publishers.is_empty() || p.as_deref().is_none_or(|p| publishers.iter().any(|k| { let p = db::name_key(p); k.contains(&p) || p.contains(k.as_str()) }))
    };
    let mut found = Vec::new();
    // Une recherche par tome manquant (« Walking Dead » 22) : une recherche par série ne remonte que 40 livres.
    for gap in gaps.into_iter().take(5) {
        let hits = sources::google_search(http, &format!("intitle:\"{name}\" {gap}")).await?;
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let hit = hits.iter().find(|(isbn, p)| {
            let t = db::name_key(&format!("{} {}", p.title.as_deref().unwrap_or(""), p.subtitle.as_deref().unwrap_or("")));
            // Éditions françaises seulement (978-2, 979-10) : « The Walking Dead Vol. 22 » est l'édition américaine.
            (isbn.starts_with("9782") || isbn.starts_with("97910")) && !resolve::says_integrale(&t) && tome_number(&t, &key) == Some(gap) && same_publisher(&p.publisher)
        });
        if let Some((isbn, p)) = hit {
            found.push((gap, isbn.clone(), p.clone()));
        }
    }
    let n = found.len();
    if n == 0 {
        return Ok(0);
    }
    let sid = series_id.to_string();
    resolve::with_db(database, move |c| {
        let tx = c.transaction()?;
        for (gap, isbn, p) in &found {
            let merged = resolve::merge(None, Some(p), None);
            let eid = resolve::upsert_edition(&tx, isbn, &merged, false)?;
            let entry = db::ensure_entry(&tx, &sid, Some(&gap.to_string()), p.title.as_deref(), false)?;
            db::link_entry_edition(&tx, &entry, &eid)?;
            tracing::info!("série {sid} : tome {gap} trouvé chez Google Books ({isbn})");
        }
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(n)
}

/// Tomes connus sans aucune édition (titres venus de Wikidata ou saisis à la main) : une recherche Google Books par
/// tome, sur son titre et l'auteur principal de la série. Retenue : la première édition française papier, de l'un
/// des auteurs de la série, dont le titre (ou le sous-titre) est celui du tome, pas une intégrale ; celle du même
/// éditeur que les livres connus d'abord, et la plus récente (la plus probablement encore en vente), hors club,
/// gros caractères et collector. Sa couverture viendra ensuite par la reprise des couvertures.
/// `series_id` à None : toutes les séries. Renvoie le nombre de tomes pourvus.
pub async fn editions_for_bare_tomes(database: &db::Db, http: &reqwest::Client, series_id: Option<&str>, limit: usize) -> Result<usize> {
    struct Bare { entry: String, series: String, series_name: String, title: String, authors: Vec<String>, publishers: Vec<String> }
    let sid = series_id.map(str::to_string);
    let todo: Vec<Bare> = resolve::with_db(database, move |c| {
        let rows: Vec<(String, String, String, String)> = c
            .prepare(
                "SELECT e.id, s.id, s.name, e.title FROM series_entry e JOIN series s ON s.id = e.series_id AND s.deleted_at IS NULL
                  WHERE e.deleted_at IS NULL AND e.title IS NOT NULL AND (?1 IS NULL OR s.id = ?1)
                    AND NOT EXISTS (SELECT 1 FROM series_entry_edition l WHERE l.entry_id = e.id AND l.deleted_at IS NULL)
                  ORDER BY s.followed DESC, s.name, e.sort_key LIMIT ?2",
            )?
            .query_map(rusqlite::params![sid, limit as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let mut out = Vec::new();
        for (entry, series, series_name, title) in rows {
            // Auteurs de la série, le plus fréquent d'abord.
            let authors: Vec<String> = c
                .prepare(
                    "SELECT co.name FROM series_entry e JOIN series_entry_edition l ON l.entry_id = e.id AND l.deleted_at IS NULL
                       JOIN edition_contributor ec ON ec.edition_id = l.edition_id AND ec.deleted_at IS NULL AND ec.role IN ('auteur', 'scenario')
                       JOIN contributor co ON co.id = ec.contributor_id
                      WHERE e.series_id = ?1 AND e.deleted_at IS NULL GROUP BY co.id ORDER BY count(*) DESC, co.name",
                )?
                .query_map([&series], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            if authors.is_empty() {
                continue;
            }
            let publishers: Vec<String> = c
                .prepare(
                    "SELECT DISTINCT ed.publisher FROM series_entry e JOIN series_entry_edition l ON l.entry_id = e.id AND l.deleted_at IS NULL
                       JOIN edition ed ON ed.id = l.edition_id WHERE e.series_id = ?1 AND ed.publisher IS NOT NULL",
                )?
                .query_map([&series], |r| r.get::<_, String>(0))?
                .filter_map(|p| p.ok().map(|p| db::name_key(&p)))
                .collect();
            out.push(Bare { entry, series, series_name, title, authors, publishers });
        }
        Ok(out)
    })
    .await?;
    let mut found = Vec::new();
    for b in &todo {
        let hits = sources::google_search(http, &format!("intitle:\"{}\" inauthor:\"{}\"", b.title, b.authors[0])).await?;
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        if let Some((isbn, p)) = pick_tome_edition(&hits, &b.title, &b.series_name, &b.authors, &b.publishers) {
            found.push((b.entry.clone(), b.series.clone(), b.series_name.clone(), b.title.clone(), isbn.clone(), p.clone()));
        }
    }
    let n = found.len();
    if n == 0 {
        return Ok(0);
    }
    resolve::with_db(database, move |c| {
        let tx = c.transaction()?;
        for (entry, sid, sname, title, isbn, p) in &found {
            // Déjà rangée ailleurs (un autre tome, une autre série) : on ne la déplace pas.
            let elsewhere: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM edition ed JOIN series_entry_edition l ON l.edition_id = ed.id AND l.deleted_at IS NULL WHERE ed.isbn13 = ?1)",
                [isbn],
                |r| r.get(0),
            )?;
            if elsewhere {
                continue;
            }
            let eid = resolve::upsert_edition(&tx, isbn, &resolve::merge(None, Some(p), None), false)?;
            db::link_entry_edition(&tx, entry, &eid)?;
            // Le même choix qu'un passage précédent dont le lien a été retiré : on le rétablit.
            tx.execute(
                "UPDATE series_entry_edition SET deleted_at = NULL, updated_at = ?3 WHERE entry_id = ?1 AND edition_id = ?2 AND deleted_at IS NOT NULL",
                rusqlite::params![entry, eid, db::now_ms()],
            )?;
            tracing::info!("série {sid} ({sname}) : « {title} » trouvé chez Google Books ({isbn})");
        }
        tx.commit()?;
        Ok(())
    })
    .await?;
    Ok(n)
}

/// L'édition d'un tome parmi des résultats Google Books : voir `editions_for_bare_tomes`.
fn pick_tome_edition<'a>(
    hits: &'a [(String, sources::Partial)],
    title: &str,
    series_name: &str,
    authors: &[String],
    publishers: &[String],
) -> Option<&'a (String, sources::Partial)> {
    let k = db::name_key(title);
    let skey = db::name_key(series_name);
    // Un auteur se reconnaît à son nom de famille (« R.A. Salvatore » / « R. A. Salvatore »).
    let surnames: Vec<String> = authors.iter().filter_map(|a| db::name_key(a).split_whitespace().last().map(str::to_string)).collect();
    let ok = |(isbn, p): &&(String, sources::Partial)| {
        let t = db::name_key(p.title.as_deref().unwrap_or(""));
        let sub = db::name_key(p.subtitle.as_deref().unwrap_or(""));
        let named = t == k || sub == k || (t.starts_with(&skey) && t.ends_with(&format!(" {k}")));
        let special = format!("{t} {sub} {}", db::name_key(p.publisher.as_deref().unwrap_or("")));
        (isbn.starts_with("9782") || isbn.starts_with("97910"))
            && !p.ebook
            // Ni club (ses ISBN 2-298 et 2-7441), ni gros caractères, ni collector : pas ce qu'on achète en librairie.
            && !isbn.starts_with("9782298")
            && !isbn.starts_with("9782744")
            && !["collector", "illustre", "coffret", "gros caracteres", "grands caracteres", "edition limitee", "france loisirs", "feryane", "a vue d oeil", "libra diffusio", "voir de pres"]
                .iter()
                .any(|w| special.contains(w))
            && named
            && !resolve::says_integrale(&format!("{t} {sub}"))
            && p.authors.iter().any(|a| { let a = db::name_key(a); surnames.iter().any(|s| a.split_whitespace().any(|w| w == s)) })
    };
    let same_publisher = |p: &sources::Partial| {
        p.publisher.as_deref().is_some_and(|x| { let x = db::name_key(x); publishers.iter().any(|k| k.contains(&x) || x.contains(k.as_str())) })
    };
    // La plus récente : la plus probablement encore en vente. Une date absente passe après toutes les autres.
    let latest = |it: &mut dyn Iterator<Item = &'a (String, sources::Partial)>| it.max_by(|a, b| a.1.published.cmp(&b.1.published).then(b.0.cmp(&a.0)));
    latest(&mut hits.iter().filter(ok).filter(|(_, p)| same_publisher(p))).or_else(|| latest(&mut hits.iter().filter(ok)))
}

/// Intégrales que la BnF numérote comme des tomes (« Gideon Falls » n° 2, à côté de « Péché originel » n° 2) :
/// même numéro qu'un tome qui a son titre propre, pas d'autre titre que la série, et nettement plus épaisse.
/// Renumérotées « Intégrale N » (hors numérotation) plutôt que de passer pour une autre édition du tome.
fn mark_integrales(mut kept: Vec<bnf::Notice>, series_key: &str) -> Vec<bnf::Notice> {
    let titled: Vec<(String, i64)> = kept
        .iter()
        .filter(|n| db::name_key(&n.title) != series_key)
        .filter_map(|n| Some((n.series.as_ref()?.number.clone()?, n.pages?)))
        .collect();
    for n in &mut kept {
        if db::name_key(&n.title) != series_key && !resolve::says_integrale(&n.title) {
            continue;
        }
        let (Some(pages), Some(s)) = (n.pages, n.series.as_mut()) else { continue };
        let Some(num) = s.number.clone() else { continue };
        let thinner = titled.iter().filter(|(k, _)| *k == num).map(|(_, p)| *p).min();
        if resolve::says_integrale(&n.title) || thinner.is_some_and(|t| pages * 10 >= t * 18) {
            s.number = Some(format!("Intégrale {num}"));
        }
    }
    kept
}

pub async fn refresh(database: &db::Db, http: &reqwest::Client, series_id: &str) -> Result<Report> {
    let started = db::now_ms();
    // Déjà passée par la BnF : les tomes qu'on y découvre maintenant sont de nouveaux tomes (voir plus bas).
    let known_before: bool = {
        let sid = series_id.to_string();
        resolve::with_db(database, move |c| Ok(c.query_row("SELECT refreshed_at IS NOT NULL FROM series WHERE id = ?1", [&sid], |r| r.get(0))?)).await?
    };
    let sid = series_id.to_string();
    let (name, book_type, bnf_ids): (String, String, String) = resolve::with_db(database, move |c| {
        Ok(c.query_row("SELECT name, book_type, bnf_ids FROM series WHERE id = ?1", [&sid], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?)
    })
    .await?;
    let bnf_ids: Vec<String> = serde_json::from_str(&bnf_ids).unwrap_or_default();
    let key = db::name_key(&name);
    let sid = series_id.to_string();
    let publishers: Vec<String> = resolve::with_db(database, move |c| {
        let mut q = c.prepare(
            "SELECT DISTINCT ed.publisher FROM edition ed
             JOIN series_entry_edition l ON l.edition_id = ed.id JOIN series_entry e ON e.id = l.entry_id
             JOIN copy cp ON cp.edition_id = ed.id
             WHERE e.series_id = ?1 AND ed.publisher IS NOT NULL AND cp.deleted_at IS NULL",
        )?;
        Ok(q.query_map([&sid], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?)
    })
    .await?;
    let words = publisher_words(&publishers);
    let notices = bnf::Client::new(http.clone()).by_title(&name, &words, 600).await?;
    let total = notices.len();
    let illustrated_only = matches!(book_type.as_str(), "bd" | "comics" | "manga");
    let kept: Vec<bnf::Notice> = notices
        .into_iter()
        .filter(|n| {
            let Some(s) = &n.series else { return false };
            let same = db::name_key(&s.title) == key || s.bnf_id.as_ref().is_some_and(|b| bnf_ids.contains(b));
            same && s.number.is_some()
                && n.language.as_deref().is_none_or(|l| l == "fre")
                && (!illustrated_only || n.illustrated)
        })
        .collect();
    let kept = mark_integrales(kept, &key);
    let kept_count = kept.len();

    let sid = series_id.to_string();
    let entries = resolve::with_db(database, move |c| {
        let tx = c.transaction()?;
        for n in &kept {
            let s = n.series.as_ref().expect("filtré plus haut");
            let mut s = s.clone();
            s.title = name.clone(); // rattacher à la série existante, quel que soit l'intitulé exact de la notice
            if let Some(isbn) = n.isbns.first() {
                let mut merged = resolve::merge(Some(n), None, None);
                merged.series = None; // rattachée juste en dessous, sous le nom de la série existante
                let eid = resolve::upsert_edition(&tx, isbn, &merged, false)?;
                resolve::attach_series(&tx, &eid, &s)?;
            } else {
                let oon = s.number.as_deref().is_none_or(|n| !db::is_regular_number(n));
                db::ensure_entry(&tx, &sid, s.number.as_deref(), Some(&n.title), oon)?;
            }
            // Date de parution du tome : la plus ancienne édition connue. Une date précise (tome annoncé saisi à la
            // main) n'est pas remplacée par la seule année de la même parution.
            if let (Some(num), Some(year)) = (&s.number, &n.year) {
                tx.execute(
                    "UPDATE series_entry SET published = ?3, updated_at = ?4
                     WHERE series_id = ?1 AND number = ?2 AND out_of_numbering = 0 AND (published IS NULL OR substr(published, 1, 4) > ?3)",
                    rusqlite::params![sid, num, year, db::now_ms()],
                )?;
            }
        }
        let count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM series_entry WHERE series_id = ?1 AND out_of_numbering = 0 AND deleted_at IS NULL",
            [&sid],
            |r| r.get(0),
        )?;
        tx.execute(
            "UPDATE series SET refreshed_at = ?2, known_count = ?3, updated_at = ?2 WHERE id = ?1",
            rusqlite::params![sid, db::now_ms(), count],
        )?;
        tx.commit()?;
        Ok(count as usize)
    })
    .await?;
    let wikidata = complete_from_wikidata(database, http, series_id).await.unwrap_or_else(|e| {
        tracing::warn!("Wikidata, série {series_id} : {e:#}");
        0
    });
    if known_before {
        let sid = series_id.to_string();
        let n = resolve::with_db(database, move |c| {
            let now = db::now_ms();
            Ok(c.execute(
                "UPDATE series_entry SET discovered_at = ?3, updated_at = ?3
                  WHERE series_id = ?1 AND created_at >= ?2 AND deleted_at IS NULL AND discovered_at IS NULL",
                rusqlite::params![sid, started, now],
            )?)
        })
        .await?;
        if n > 0 {
            tracing::info!("série {series_id} : {n} nouveau(x) tome(s)");
        }
    }
    // Les titres des tomes viennent d'arriver : un livre seul qui porte l'un d'eux s'y range.
    for t in resolve::with_db(database, |c| resolve::attach_lone(c)).await.unwrap_or_default() {
        tracing::info!("« {t} » rangé par son titre");
    }
    if let Err(e) = resolve::with_db(database, |c| resolve::number_first_volume(c).map(|_| ())).await {
        tracing::warn!("premier tome sans numéro : {e:#}");
    }
    // Les livres arrivés de la BnF au type deviné (« ill. » d'un coffret de poches) prennent celui de leur série.
    if let Err(e) = resolve::with_db(database, |c| resolve::align_all_types(c)).await {
        tracing::warn!("types alignés après mise à jour : {e:#}");
    }
    let series = resolve::with_db(database, {
        let sid = series_id.to_string();
        move |c| Ok(c.query_row("SELECT name FROM series WHERE id = ?1", [&sid], |r| r.get::<_, String>(0))?)
    })
    .await?;
    Ok(Report { series, notices: total, kept: kept_count, entries: entries + wikidata, wikidata })
}

/// Tomes numérotés que Wikidata connaît et la BnF non : créés avec leur titre et leur année, sans édition.
/// Un livre scanné plus tard sans numéro de tome s'y range par son titre (voir `resolve::attach_by_title`).
pub async fn complete_from_wikidata(database: &db::Db, http: &reqwest::Client, series_id: &str) -> Result<usize> {
    let sid = series_id.to_string();
    let (name, known): (String, Vec<(String, String)>) = resolve::with_db(database, move |c| {
        let name: String = c.query_row("SELECT name FROM series WHERE id = ?1", [&sid], |r| r.get(0))?;
        let mut q = c.prepare(
            "SELECT e.number, e.title FROM series_entry e
              WHERE e.series_id = ?1 AND e.out_of_numbering = 0 AND e.deleted_at IS NULL AND e.title IS NOT NULL
             UNION
             SELECT e.number, ed.title FROM series_entry e
               JOIN series_entry_edition l ON l.entry_id = e.id AND l.deleted_at IS NULL
               JOIN edition ed ON ed.id = l.edition_id
              WHERE e.series_id = ?1 AND e.out_of_numbering = 0 AND e.deleted_at IS NULL",
        )?;
        let known = q.query_map([&sid], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
        Ok((name, known))
    })
    .await?;
    // Par le nom de la série, sinon par les titres de ses tomes (une série de romans que Wikidata nomme autrement).
    let albums = match wikidata::best_match(wikidata::albums(http, &name).await?, &known) {
        Some(a) => a,
        None => {
            match wikidata::best_match(wikidata::albums_of_members(http, &known).await?, &known) {
                Some(a) => a,
                None => return Ok(0),
            }
        }
    };
    let sid = series_id.to_string();
    resolve::with_db(database, move |c| {
        let tx = c.transaction()?;
        let mut added = 0;
        for a in &albums {
            let exists: bool = tx.query_row(
                "SELECT EXISTS (SELECT 1 FROM series_entry WHERE series_id = ?1 AND number = ?2 AND out_of_numbering = 0 AND deleted_at IS NULL)",
                [&sid, &a.number],
                |r| r.get(0),
            )?;
            if exists {
                continue;
            }
            db::ensure_entry(&tx, &sid, Some(&a.number), Some(&a.title), false)?;
            if let Some(y) = &a.year {
                tx.execute(
                    "UPDATE series_entry SET published = ?3 WHERE series_id = ?1 AND number = ?2 AND out_of_numbering = 0 AND deleted_at IS NULL",
                    rusqlite::params![sid, a.number, y],
                )?;
            }
            added += 1;
        }
        if added > 0 {
            tx.execute(
                "UPDATE series SET known_count = (SELECT COUNT(*) FROM series_entry WHERE series_id = ?1 AND out_of_numbering = 0 AND deleted_at IS NULL), updated_at = ?2 WHERE id = ?1",
                rusqlite::params![sid, db::now_ms()],
            )?;
        }
        tx.commit()?;
        Ok(added)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edition_d_un_tome_par_son_titre() {
        let dated = |isbn: &str, title: &str, sub: Option<&str>, author: &str, publisher: Option<&str>, ebook: bool, published: Option<&str>| {
            (isbn.to_string(), sources::Partial {
                title: Some(title.into()), subtitle: sub.map(Into::into), authors: vec![author.into()],
                publisher: publisher.map(Into::into), ebook, published: published.map(Into::into), ..Default::default()
            })
        };
        let hit = |isbn: &str, title: &str, sub: Option<&str>, author: &str, publisher: Option<&str>, ebook: bool| dated(isbn, title, sub, author, publisher, ebook, None);
        let hits = vec![
            hit("9782221127520", "Saga - Tome 5 Les Hérétiques", None, "Alice Martin", Some("Laffont"), true),
            hit("9781111111111", "Les Hérétiques", None, "Alice Martin", Some("Pocket"), false),
            hit("9782221252338", "Les hérétiques", None, "Alice Martin", None, false),
            hit("9782266028134", "La Saga Tome 5", Some("Les Hérétiques"), "Alice Martin", Some("Pocket"), false),
            hit("9782000000001", "Les hérétiques", None, "Bob Durand", Some("Pocket"), false),
            dated("9782266000002", "Les hérétiques", None, "Alice Martin", Some("Pocket"), false, Some("2019-03-01")),
            dated("9782266000003", "Les hérétiques", Some("Édition collector"), "Alice Martin", Some("Pocket"), false, Some("2024")),
            dated("9782298000004", "Les hérétiques", None, "Alice Martin", None, false, Some("2023")),
            dated("9782221000005", "Les hérétiques", None, "Alice Martin", None, false, Some("2010")),
        ];
        let pick = |pubs: &[&str]| {
            let pubs: Vec<String> = pubs.iter().map(|p| db::name_key(p)).collect();
            pick_tome_edition(&hits, "Les hérétiques", "La saga", &["A. Martin".into()], &pubs).map(|(i, _)| i.as_str())
        };
        // Même éditeur que les livres connus d'abord ; ni ebook, ni édition étrangère, ni autre auteur ;
        // La plus récente, hors collector et club.
        assert_eq!(pick(&["Pocket"]), Some("9782266000002"));
        assert_eq!(pick(&[]), Some("9782266000002"));
        assert_eq!(pick(&["Laffont"]), Some("9782266000002"));
    }

    fn notice(title: &str, number: &str, pages: i64) -> bnf::Notice {
        bnf::Notice {
            title: title.into(),
            pages: Some(pages),
            series: Some(bnf::SeriesRef { title: "Gideon Falls".into(), number: Some(number.into()), bnf_id: None }),
            ..Default::default()
        }
    }

    #[test]
    fn tome_numbers() {
        let k = |s: &str| db::name_key(s);
        assert_eq!(tome_number(&k("Chief Bullshit Officer 2.0"), &k("Chief bullshit officer")), Some(2));
        assert_eq!(tome_number(&k("Thorgal, tome 37 : L'Ermite"), &k("Thorgal")), Some(37));
        assert_eq!(tome_number(&k("XIII Mystery 2"), &k("XIII")), None);
        assert_eq!(tome_number(&k("Walking Dead T22 - Une autre vie"), &k("Walking Dead")), Some(22));
        assert_eq!(tome_number(&k("Astérix chez les Belges"), &k("Astérix")), None);
    }

    #[test]
    fn integrale_numbered_as_tome() {
        let kept = mark_integrales(
            vec![notice("Péché originel", "2", 160), notice("Gideon Falls", "2", 329), notice("Gideon Falls", "1", 150)],
            "gideon falls",
        );
        let nums: Vec<_> = kept.iter().map(|n| n.series.as_ref().unwrap().number.clone().unwrap()).collect();
        // Le n° 1 sans titre propre mais sans tome concurrent reste le tome 1.
        assert_eq!(nums, vec!["2", "Intégrale 2", "1"]);
    }
}

