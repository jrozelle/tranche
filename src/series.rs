//! Récupération des tomes d'une série à la BnF.
//!
//! La BnF n'offre pas d'index « tomes de cette série » : on cherche le nom de la série dans l'index des titres
//! (qui couvre les zones 225 et 461), puis on garde les notices dont la série 461 porte le même nom.
//! Chaque notice devient une édition (avec son ISBN) liée au tome : rééditions comprises, ce qui permet de
//! reconnaître hors ligne un tome possédé dans une autre édition, et de signaler un tome manquant.

use crate::{bnf, db, resolve, wikidata};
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
            // Date de parution du tome : la plus ancienne édition connue.
            if let (Some(num), Some(year)) = (&s.number, &n.year) {
                tx.execute(
                    "UPDATE series_entry SET published = ?3, updated_at = ?4
                     WHERE series_id = ?1 AND number = ?2 AND out_of_numbering = 0 AND (published IS NULL OR published > ?3)",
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
                  WHERE series_id = ?1 AND created_at >= ?2 AND out_of_numbering = 0 AND deleted_at IS NULL AND discovered_at IS NULL",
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
    let Some(albums) = wikidata::best_match(wikidata::albums(http, &name).await?, &known) else { return Ok(0) };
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
