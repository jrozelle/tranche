//! Fiches détaillées des libraires indépendants (leslibraires.fr) : résumé de l'éditeur, format, dimensions,
//! nombre de pages, date et collection. La BnF ne donne ni résumé ni contenu des intégrales ; ici, le texte de
//! l'éditeur dit en général ce que regroupe le volume (« les épisodes US #1 à 16 »…).

use crate::{db, resolve::with_db};
use anyhow::Result;
use std::{collections::HashMap, time::Duration};

#[derive(Debug, Default)]
pub struct Details {
    pub description: Option<String>,
    pub format: Option<String>,
    pub dimensions: Option<String>,
    pub pages: Option<i64>,
    pub published: Option<String>,
    pub collection: Option<String>,
    /// Prix actuel du neuf (première offre neuve de la fiche), en centimes.
    pub price_cents: Option<i64>,
    /// Titre, série, éditeur et auteurs (nom, rôle) : ne servent qu'à une fiche au titre provisoire.
    pub title: Option<String>,
    pub series: Option<(String, String)>,
    pub publisher: Option<String>,
    pub people: Vec<(String, String)>,
}

/// Le texte entre `start` (balise repérée par un attribut) et `end`, sans la balise ouvrante.
fn inner<'a>(page: &'a str, start: &str, end: &str) -> Option<&'a str> {
    let rest = &page[page.find(start)? + start.len()..];
    let rest = &rest[rest.find('>')? + 1..];
    Some(&rest[..rest.find(end)?])
}

/// Titre d'une fiche, avec sa série quand le site la donne : `<a>Série</a> 3 - Titre`.
/// Un titre qui ne fait que répéter la série cède la place au sous-titre (« T3 : Le vrai titre »).
fn title_of(page: &str) -> (Option<String>, Option<(String, String)>) {
    let Some(h1) = inner(page, "class=\"product-details__title\"", "</h1>") else { return (None, None) };
    let full = Some(text(h1)).filter(|t| !t.is_empty());
    let Some((link, rest)) = h1.split_once("</a>") else { return (full, None) };
    let series = text(link).trim_end_matches(['.', ',']).to_string();
    let rest = text(rest);
    let Some((number, title)) = rest.split_once(" - ") else { return (full, None) };
    let (number, title) = (number.trim(), title.trim());
    let Ok(n) = number.parse::<u32>() else { return (full, None) };
    let title = if db::name_key(title) != db::name_key(&series) {
        title.to_string()
    } else {
        inner(page, "class=\"product-details__subtitle\"", "</h2>")
            .map(text)
            .map(|t| match t.split_once(':') {
                Some((t1, name)) if t1.trim().trim_start_matches(['T', 't']).parse::<u32>().is_ok() => name.trim().to_string(),
                _ => t,
            })
            .filter(|t| !t.is_empty())
            .unwrap_or_else(|| format!("{series}, tome {n}"))
    };
    // Le numéro 0 désigne ici un coffret ou un hors-série, pas un tome.
    (Some(title), (n > 0 && !series.is_empty()).then(|| (series, n.to_string())))
}

/// « Jewell Lisa » → « Lisa Jewell » : sans page à lui, un auteur est écrit nom d'abord. Le prénom est le dernier
/// mot, avec les initiales qui le précèdent.
fn first_name_first(name: &str) -> String {
    let w: Vec<&str> = name.split_whitespace().collect();
    if w.len() < 2 {
        return name.trim().to_string();
    }
    let mut k = w.len() - 1;
    while k > 1 && w[k].trim_end_matches('.').chars().count() == 1 {
        k -= 1;
    }
    w[k..].iter().chain(&w[..k]).copied().collect::<Vec<_>>().join(" ")
}

/// Auteurs de la fiche : « De X », « Dessins de Y », « Couleurs de Z »… (la page donne ce bloc deux fois).
fn people_of(page: &str) -> Vec<(String, String)> {
    const C: &str = "class=\"product-details__author\"";
    let mut out: Vec<(String, String)> = Vec::new();
    let mut rest = page;
    while let Some(i) = rest.find(C) {
        rest = &rest[i + C.len()..];
        let Some(a) = rest.find('>') else { break };
        let Some(b) = rest.find("</h2>").into_iter().chain(rest.find("</p>")).min() else { break };
        if a >= b {
            continue;
        }
        let html = &rest[a + 1..b];
        let says = text(html.split("<a").next().unwrap_or("")).to_lowercase();
        let names: Vec<String> = if html.contains("<a") {
            html.split("<a").skip(1).filter_map(|x| x.split_once('>')).filter_map(|(_, x)| x.split("</a>").next()).map(text).collect()
        } else {
            text(html).split([',', '/', ';']).map(first_name_first).collect()
        };
        let role = if !html.contains("<a") { "auteur" }
            else if says.starts_with("dessin") { "dessin" }
            else if says.starts_with("couleur") { "couleurs" }
            else if says.starts_with("scénario") { "scenario" }
            else if says.starts_with("tradu") { "traduction" }
            else if says.starts_with("illustr") { "illustration" }
            else if says.starts_with("photo") { "photographie" }
            else { "auteur" };
        for n in names {
            if !n.is_empty() && !out.iter().any(|(x, r)| *x == n && r == role) {
                out.push((n, role.to_string()));
            }
        }
    }
    out
}

/// Fiche au titre provisoire (« ISBN … (à compléter) ») : le titre, la série, l'éditeur et les auteurs du libraire.
/// Un titre saisi à la main n'est plus provisoire : il n'est jamais remplacé.
fn name_draft(c: &mut rusqlite::Connection, id: &str, d: &Details) -> Result<bool> {
    let Some(title) = &d.title else { return Ok(false) };
    let tx = c.transaction()?;
    let n = tx.execute(
        "UPDATE edition SET title = ?2,
                publisher = CASE WHEN EXISTS (SELECT 1 FROM json_each(locked) WHERE value = 'publisher') THEN publisher ELSE COALESCE(publisher, ?3) END,
                sources = json_set(sources, '$.title', 'libraire'), updated_at = ?4
          WHERE id = ?1 AND title LIKE '% (à compléter)' AND NOT EXISTS (SELECT 1 FROM json_each(locked) WHERE value = 'title')",
        rusqlite::params![id, title, d.publisher, db::now_ms()],
    )?;
    if n == 0 {
        return Ok(false);
    }
    let known: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM edition_contributor WHERE edition_id = ?1 AND deleted_at IS NULL)", [id], |r| r.get(0))?;
    if !known {
        for (i, (name, role)) in d.people.iter().enumerate() {
            db::add_edition_contributor(&tx, id, name, role, i as i64)?;
        }
    }
    let linked: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM series_entry_edition WHERE edition_id = ?1)", [id], |r| r.get(0))?;
    match &d.series {
        Some((name, number)) if !linked => {
            crate::resolve::attach_series(&tx, id, &crate::bnf::SeriesRef { title: name.clone(), number: Some(number.clone()), bnf_id: None })?;
        }
        _ => {
            crate::resolve::attach_by_title(&tx, id)?;
        }
    }
    crate::resolve::align_type(&tx, id)?;
    tx.commit()?;
    tracing::info!("fiche complétée chez le libraire : « {title} »");
    Ok(true)
}

/// Décode les entités HTML courantes et retire les balises (les <br> deviennent des retours à la ligne).
fn text(html: &str) -> String {
    let mut s = html.replace("<br>", "\n").replace("<br/>", "\n").replace("<br />", "\n");
    // Retirer les balises.
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    s = out;
    for (e, r) in [("&amp;", "&"), ("&quot;", "\""), ("&#x27;", "'"), ("&#39;", "'"), ("&lt;", "<"), ("&gt;", ">"), ("&nbsp;", " "), ("&rsquo;", "’"), ("&hellip;", "…")] {
        s = s.replace(e, r);
    }
    // Entités numériques restantes (&#233; …).
    let mut res = String::with_capacity(s.len());
    let mut rest = s.as_str();
    while let Some(i) = rest.find("&#") {
        res.push_str(&rest[..i]);
        let after = &rest[i + 2..];
        match after.find(';') {
            Some(j) if j <= 7 => {
                let code = &after[..j];
                let n = code.strip_prefix('x').map_or_else(|| code.parse::<u32>().ok(), |h| u32::from_str_radix(h, 16).ok());
                match n.and_then(char::from_u32) {
                    Some(ch) => res.push(ch),
                    None => res.push_str(&rest[i..i + 3 + j]),
                }
                rest = &after[j + 1..];
            }
            _ => {
                res.push_str("&#");
                rest = after;
            }
        }
    }
    res.push_str(rest);
    // Défense en profondeur : un « &lt;img …&gt; » de la page deviendrait une vraie balise une fois décodé. Le texte
    // d'une fiche n'a pas besoin de chevrons, et l'appli échappe de toute façon ce qu'elle affiche.
    res.retain(|c| c != '<' && c != '>');
    res.lines().map(|l| l.split_whitespace().collect::<Vec<_>>().join(" ")).collect::<Vec<_>>().join("\n").trim().to_string()
}

/// Valeur d'une ligne du tableau « Caractéristiques » (`<th scope="row">Libellé</th><td>valeur</td>`).
fn row(page: &str, label: &str) -> Option<String> {
    let i = page.find(&format!(">{label}</th>"))?;
    let rest = &page[i..];
    let td = rest.find("<td")?;
    let rest = &rest[td..];
    let start = rest.find('>')? + 1;
    let end = rest.find("</td>")?;
    let v = text(&rest[start..end]);
    // « Grand Format Urban (1) » : le nombre de titres de la collection ne nous intéresse pas.
    let v = match (v.ends_with(')'), v.rfind('(')) {
        (true, Some(k)) if v[k + 1..v.len() - 1].chars().all(|c| c.is_ascii_digit()) => v[..k].trim_end().to_string(),
        _ => v,
    };
    (!v.is_empty()).then_some(v)
}

/// Première offre neuve : `itemprop="price" content="15.50"` suivi, dans le même bloc d'offre, de `NewCondition`.
fn new_price(page: &str) -> Option<i64> {
    const P: &str = "itemprop=\"price\" content=\"";
    let mut rest = page;
    while let Some(i) = rest.find(P) {
        rest = &rest[i + P.len()..];
        let v = &rest[..rest.find('"')?];
        // Dans les 2 000 octets qui suivent : on compare la position, couper là pourrait tomber au milieu d'un « é ».
        let offer = &rest[..rest.find(P).unwrap_or(rest.len())];
        if offer.find("NewCondition").is_some_and(|i| i < 2000) {
            let (e, c) = v.split_once('.').unwrap_or((v, "0"));
            let c = format!("{c:0<2}");
            return Some(e.parse::<i64>().ok()? * 100 + c.get(..2)?.parse::<i64>().ok()?).filter(|p| *p > 0);
        }
    }
    None
}

pub fn parse(page: &str, isbn13: &str) -> Option<Details> {
    // La recherche renvoie la fiche du livre quand l'EAN est connu ; sinon une page de résultats vide.
    if !page.contains(&format!(">{isbn13}</td>")) {
        return None;
    }
    let description = page.find("itemprop=\"description\">").and_then(|i| {
        let rest = &page[i + "itemprop=\"description\">".len()..];
        let end = rest.find("</p>")?;
        let t = text(&rest[..end]);
        (t.len() > 20).then_some(t)
    });
    let published = page.find("itemprop=\"datePublished\" datetime=\"").and_then(|i| {
        let rest = &page[i + "itemprop=\"datePublished\" datetime=\"".len()..];
        rest.get(..10).filter(|d| d.chars().filter(|c| *c == '-').count() == 2).map(str::to_string)
    });
    let (title, series) = title_of(page);
    Some(Details {
        title,
        series,
        publisher: row(page, "Éditeur"),
        people: people_of(page),
        description,
        format: row(page, "Format"),
        dimensions: row(page, "Dimensions"),
        pages: row(page, "Nombre de pages").and_then(|p| p.parse().ok()),
        published,
        collection: row(page, "Collection"),
        price_cents: new_price(page),
    })
}

pub async fn fetch(http: &reqwest::Client, isbn13: &str) -> Result<Option<Details>> {
    let res = http
        .get(format!("https://www.leslibraires.fr/recherche/?q={isbn13}"))
        .header("User-Agent", "Mozilla/5.0 (compatible; Tranche, catalogue familial)")
        .timeout(Duration::from_secs(20))
        .send()
        .await?;
    // Livre inconnu du site : réponse normale, pas une panne (sinon la tâche de fond butait sur lui à chaque reprise).
    if res.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None);
    }
    // L'erreur garde son code HTTP : `is_outage` distingue un site qui refuse d'une page en panne.
    let page = res.error_for_status()?.text().await?;
    Ok(parse(&page, isbn13))
}

/// Le site refuse ou ne répond pas (429, 503, accès refusé, réseau) : insister sur d'autres fiches n'avancerait à rien.
/// Toute autre erreur (500 sur une page, page illisible…) ne concerne que la fiche demandée.
fn is_outage(e: &anyhow::Error) -> bool {
    e.downcast_ref::<reqwest::Error>().is_some_and(|e| e.status().is_none_or(|s| matches!(s.as_u16(), 401 | 403 | 429 | 503)))
}

/// Livre épuisé : le prix neuf de l'édition actuelle du même livre (même titre, même auteur), pour une valeur
/// à neuf (ce que coûterait le remplacer). Les résultats de recherche dont l'adresse ne reprend pas tous les mots
/// du titre et le nom de l'auteur (ou de l'éditeur) sont écartés. Renvoie (prix, ISBN de cette édition).
pub async fn current_edition_price(http: &reqwest::Client, title: &str, author: Option<&str>, publisher: Option<&str>, pace: Duration) -> Result<Option<(i64, String)>> {
    let words: Vec<String> = db::name_key(title).split(' ').filter(|w| w.len() >= 3).map(str::to_string).collect();
    let last = author.and_then(|a| db::name_key(a).split(' ').rfind(|w| w.len() >= 3).map(str::to_string));
    // La maison telle que l'écrivent les adresses du site (« le-livre-de-poche », « pocket ») ; la Librairie
    // générale française est Le Livre de poche.
    let house = publisher.map(db::name_key).map(|p| {
        if p.contains("librairie generale") || p.split(' ').any(|w| w == "lgf") { "poche".to_string() }
        else { p.split(' ').find(|w| w.len() >= 4 && !matches!(*w, "editions" | "edition" | "presse" | "presses" | "publications")).unwrap_or("").to_string() }
    }).filter(|h| !h.is_empty());
    if words.is_empty() {
        return Ok(None);
    }
    let get = |url: String| async move {
        let res = http.get(url).header("User-Agent", "Mozilla/5.0 (compatible; Tranche, catalogue familial)").timeout(Duration::from_secs(20)).send().await?;
        anyhow::ensure!(res.status().is_success(), "leslibraires : {}", res.status());
        Ok::<String, anyhow::Error>(res.text().await?)
    };
    let in_slug = |slug: &str, w: &str| slug.contains(&format!(" {w} "));
    let fits = |path: &str| {
        let slug = format!(" {} ", path.replace('-', " "));
        // Pas les livres audio ni les éditions numériques : un livre papier se remplace par un livre papier.
        !in_slug(&slug, "audio") && !in_slug(&slug, "ebook")
            && words.iter().all(|w| in_slug(&slug, w))
            // Même auteur, ou à défaut même éditeur (un auteur mal attribué par une source).
            && (last.as_ref().is_none_or(|l| in_slug(&slug, l)) || house.as_ref().is_some_and(|h| in_slug(&slug, h)))
    };
    // Avec l'auteur d'abord ; s'il fait échouer la recherche (auteur mal attribué), avec l'éditeur.
    let base = db::name_key(title);
    let queries: Vec<String> = [last.clone(), house.clone()].into_iter().flatten().map(|x| format!("{base} {x}")).chain([base.clone()]).collect();
    let mut links: Vec<String> = Vec::new();
    for q in queries {
        let page = get(format!("https://www.leslibraires.fr/recherche/?q={}", q.replace(' ', "+"))).await?;
        for part in page.split("href=\"/livre/").skip(1) {
            let Some(path) = part.split('"').next() else { continue };
            if fits(path) && !links.iter().any(|l| l == path) {
                links.push(path.to_string());
            }
        }
        if !links.is_empty() {
            break;
        }
        tokio::time::sleep(pace).await;
    }
    // La même maison d'abord (le poche se remplace par le poche), puis l'ordre du site.
    links.sort_by_key(|p| !house.as_ref().is_some_and(|h| in_slug(&format!(" {} ", p.replace('-', " ")), h)));
    for path in links.into_iter().take(3) {
        tokio::time::sleep(pace).await;
        let product = get(format!("https://www.leslibraires.fr/livre/{path}")).await?;
        if let Some(price) = new_price(&product) {
            let isbn = product
                .split("itemprop=\"isbn\">")
                .nth(1)
                .map(|r| r.chars().take_while(|c| *c != '<').filter(|c| c.is_ascii_digit()).collect::<String>())
                .unwrap_or_default();
            return Ok(Some((price, isbn)));
        }
    }
    Ok(None)
}

/// Range une fiche de libraire : seuls les champs vides se remplissent, jamais un champ corrigé à la main (même vidé).
fn store(c: &mut rusqlite::Connection, id: &str, d: &Details) -> Result<()> {
    let locked: String = c.query_row("SELECT locked FROM edition WHERE id = ?1", [id], |r| r.get(0))?;
    let locked: Vec<String> = serde_json::from_str(&locked).unwrap_or_default();
    let free = |field: &str| !locked.iter().any(|l| l == field);
    let pages = d.pages.filter(|_| free("pages"));
    let published = d.published.as_ref().filter(|_| free("published"));
    c.execute(
        "UPDATE edition SET
            description = COALESCE(description, ?2),
            format = COALESCE(format, ?3),
            dimensions = COALESCE(dimensions, ?4),
            pages = COALESCE(pages, ?5),
            published = CASE WHEN published IS NULL OR length(published) < length(?6) AND substr(?6, 1, 4) = published THEN COALESCE(?6, published) ELSE published END,
            collection = COALESCE(collection, ?7),
            current_price_cents = COALESCE(?9, current_price_cents),
            current_price_at = CASE WHEN ?9 IS NULL THEN current_price_at ELSE ?8 END,
            details_checked_at = ?8,
            updated_at = ?8
         WHERE id = ?1",
        rusqlite::params![id, d.description, d.format, d.dimensions, pages, published, d.collection, db::now_ms(), d.price_cents],
    )?;
    name_draft(c, id, d)?;
    Ok(())
}

/// « Chercher les infos » : une fiche, tout de suite. Les catalogues d'abord si elle n'a pas de titre, puis le libraire.
/// Renvoie ce qui s'est rempli (« titre », « auteurs »…), vide si rien de neuf.
pub async fn complete_now(database: &db::Db, resolver: &crate::resolve::Resolver, id: &str) -> Result<Vec<String>> {
    type Seen = Vec<(String, bool)>;
    fn seen(c: &rusqlite::Connection, id: &str) -> Result<Seen> {
        Ok(c.query_row(
            "SELECT title NOT LIKE '% (à compléter)', publisher IS NOT NULL, published IS NOT NULL, COALESCE(pages, 0) > 0,
                    description IS NOT NULL, COALESCE(price_cents, current_price_cents) IS NOT NULL, cover_path IS NOT NULL,
                    EXISTS (SELECT 1 FROM edition_contributor x WHERE x.edition_id = edition.id AND x.deleted_at IS NULL)
               FROM edition WHERE id = ?1",
            [id],
            |r| ["titre", "éditeur", "parution", "pages", "résumé", "prix", "couverture", "auteurs"].iter().enumerate().map(|(i, n)| Ok((n.to_string(), r.get(i)?))).collect(),
        )?)
    }
    let key = id.to_string();
    let (isbn, before): (Option<String>, Seen) = with_db(database, move |c| {
        Ok((c.query_row("SELECT isbn13 FROM edition WHERE id = ?1 AND deleted_at IS NULL", [&key], |r| r.get(0))?, seen(c, &key)?))
    })
    .await?;
    let Some(isbn) = isbn else { return Ok(Vec::new()) };
    if !before[0].1 && crate::isbn::normalize(&isbn).is_some() {
        resolver.resolve(database, &isbn).await?;
    }
    // Le site refuse les rafales (503) : un second essai, puis on le dit.
    let mut page = fetch(&resolver.http, &isbn).await;
    if page.is_err() {
        tokio::time::sleep(Duration::from_secs(8)).await;
        page = fetch(&resolver.http, &isbn).await;
    }
    let key = id.to_string();
    let (found, failed) = match page {
        Ok(d) => (d, None),
        Err(e) => (None, Some(e)),
    };
    let after = with_db(database, move |c| {
        if let Some(d) = &found {
            store(c, &key, d)?;
        }
        seen(c, &key)
    })
    .await?;
    let new: Vec<String> = before.iter().zip(&after).filter(|(b, a)| !b.1 && a.1).map(|(_, a)| a.0.clone()).collect();
    match failed {
        Some(e) if new.is_empty() => Err(e),
        _ => Ok(new),
    }
}

/// Une fiche à compléter : édition, ISBN, déjà cherchée.
type Todo = (String, String, bool);

/// Traite les fiches une par une, chacune dans sa propre tâche : une erreur ou une panique sur l'une est notée dans
/// `failed` et la suivante passe. Err quand le site refuse ou ne répond pas, ou après trois fiches en erreur de suite
/// (panne générale probable). Renvoie (essayées, trouvées).
async fn each_apart<F>(todo: Vec<Todo>, failed: &mut HashMap<String, i64>, work: impl Fn(Todo) -> F) -> Result<(usize, usize)>
where
    F: Future<Output = Result<bool>> + Send + 'static,
{
    let (mut tried, mut found, mut in_a_row) = (0, 0, 0);
    for t in todo {
        tried += 1;
        let (id, isbn) = (t.0.clone(), t.1.clone());
        match tokio::spawn(work(t)).await.unwrap_or_else(|panic| Err(panic.into())) {
            Ok(ok) => {
                found += ok as usize;
                in_a_row = 0;
            }
            Err(e) if is_outage(&e) => return Err(e),
            Err(e) => {
                failed.insert(id, db::now_ms());
                in_a_row += 1;
                if in_a_row == 3 {
                    return Err(e.context("trois fiches en erreur de suite"));
                }
                tracing::warn!("fiche libraire {isbn} : {e:#} ; nouvel essai demain");
            }
        }
    }
    Ok((tried, found))
}

/// Complète les fiches (résumé, format, dimensions…) des éditions à ISBN, les livres possédés d'abord.
/// Ne remplace jamais une valeur déjà renseignée. Renvoie (essayées, complétées).
/// Une fiche possédée au titre provisoire revient chaque jour, par les catalogues (BnF, Google, Open Library) puis le
/// libraire : un livre qui vient de paraître y arrive souvent après son achat.
/// `failed` : fiches en erreur et l'heure de l'échec, laissées de côté un jour pour ne pas revenir toujours en tête.
pub async fn fill_details(database: &db::Db, resolver: &crate::resolve::Resolver, pace: Duration, limit: usize, failed: &mut HashMap<String, i64>) -> Result<(usize, usize)> {
    const DAY: i64 = 24 * 3600 * 1000;
    failed.retain(|_, at| *at > db::now_ms() - DAY);
    let mut todo: Vec<Todo> = with_db(database, move |c| {
        let mut q = c.prepare(
            "SELECT id, isbn13, details_checked_at IS NOT NULL FROM edition
              WHERE deleted_at IS NULL AND isbn13 IS NOT NULL
                AND (details_checked_at IS NULL
                     OR title LIKE 'ISBN % (à compléter)' AND details_checked_at < ?2
                        AND EXISTS (SELECT 1 FROM copy WHERE copy.edition_id = edition.id AND copy.deleted_at IS NULL))
              ORDER BY title LIKE '% (à compléter)' DESC,
                       EXISTS (SELECT 1 FROM copy WHERE copy.edition_id = edition.id AND copy.deleted_at IS NULL) DESC, created_at
              LIMIT ?1",
        )?;
        let rows = q.query_map([limit as i64, db::now_ms() - DAY], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })
    .await?;
    todo.retain(|(id, _, _)| !failed.contains_key(id));
    let (tried, found) = each_apart(todo, failed, |(id, isbn, again)| {
        let (database, resolver) = (database.clone(), resolver.clone());
        async move {
            tokio::time::sleep(pace).await;
            if again && let Err(e) = resolver.resolve(&database, &isbn).await {
                tracing::warn!("fiche provisoire {isbn} : {e:#}");
            }
            // Le site refuse les rafales (503) : une minute de patience, puis on réessaie une fois.
            let d = match fetch(&resolver.http, &isbn).await {
                Ok(d) => d,
                Err(_) => {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    fetch(&resolver.http, &isbn).await?
                }
            };
            let found = d.is_some();
            let d = d.unwrap_or_default();
            with_db(&database, move |c| store(c, &id, &d)).await?;
            Ok(found)
        }
    })
    .await?;
    // Collection, format et résumé arrivés : ils disent souvent le type mieux que la BnF (manga, comics, beau livre…).
    if found > 0 {
        let _ = with_db(database, |c| {
            for t in crate::resolve::guess_unknown_types(c)? {
                tracing::info!("« {t} » : type déduit de sa fiche");
            }
            crate::resolve::align_all_types(c)?;
            crate::resolve::align_series_types(c)?;
            Ok(())
        })
        .await;
    }
    Ok((tried, found))
}

/// Tâche de fond : une fiche toutes les `pace`, une pause d'une heure quand le site ne répond plus, dix minutes quand tout est fait
/// (un coup d'œil à la base seulement : un livre tout juste scanné n'attend pas).
pub async fn details_trickle(database: db::Db, resolver: crate::resolve::Resolver, pace: Duration) {
    let mut failed = HashMap::new();
    loop {
        let pause = match fill_details(&database, &resolver, pace, 100, &mut failed).await {
            Ok((0, _)) => 600,
            Ok((tried, found)) => {
                tracing::info!("fiches libraires : {found} trouvées sur {tried}");
                30
            }
            Err(e) => {
                tracing::warn!("fiches libraires : {e:#} ; reprise dans une heure");
                3600
            }
        };
        tokio::time::sleep(Duration::from_secs(pause)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fiche() {
        let page = r#"<p itemprop="description">Lauréat du prix Hugo, l&#x27;écrivain.<br><br>Un voyage long de 2500 ans...</p>
          <tr><th scope="row">Format</th><td>Relié</td></tr>
          <tr><th scope="row">EAN13</th><td itemprop="gtin13">9791026820550</td></tr>
          <tr><th scope="row">Date de publication</th><td itemprop="datePublished" datetime="2022-04-22">22 avril 2022</td></tr>
          <tr><th scope="row">Collection</th><td><a class="link" href="/x/">Grand Format Urban</a> (1)</td></tr>
          <tr><th scope="row">Nombre de pages</th><td itemprop="numberOfPages">376</td></tr>
          <tr><th scope="row">Dimensions</th><td>32,1 x 21,2 x 2,8 cm</td></tr>
          <div class="price-wrapper"><meta itemprop="price" content="8.00"/></div><link itemprop="itemCondition" href="https://schema.org/UsedCondition"/>
          <div class="price-wrapper"><meta itemprop="price" content="15.5"/></div><link itemprop="itemCondition" href="https://schema.org/NewCondition"/>"#;
        let d = parse(page, "9791026820550").unwrap();
        assert_eq!(d.description.as_deref(), Some("Lauréat du prix Hugo, l'écrivain.\n\nUn voyage long de 2500 ans..."));
        assert_eq!(d.format.as_deref(), Some("Relié"));
        assert_eq!(d.collection.as_deref(), Some("Grand Format Urban"));
        assert_eq!(d.pages, Some(376));
        assert_eq!(d.published.as_deref(), Some("2022-04-22"));
        assert_eq!(d.dimensions.as_deref(), Some("32,1 x 21,2 x 2,8 cm"));
        assert_eq!(d.price_cents, Some(1550));
        assert!(parse(page, "9782000000000").is_none());
    }

    #[test]
    fn titre_auteurs_serie() {
        // Roman, auteur sans page à lui : nom d'abord.
        let d = parse(r#"<h1 class="product-details__title" itemprop="name"> Le Phare (Collector) </h1>
          <h2 class="product-details__author" itemprop="author">Martin Alice</h2>
          <tr><th scope="row">EAN13</th><td itemprop="gtin13">9791026820550</td></tr>
          <tr><th scope="row">Éditeur</th><td itemprop="publisher"> <a href="/x/">Maison</a> </td></tr>"#, "9791026820550").unwrap();
        assert_eq!((d.title.as_deref(), d.publisher.as_deref(), &d.series), (Some("Le Phare (Collector)"), Some("Maison"), &None));
        assert_eq!(d.people, [("Alice Martin".to_string(), "auteur".to_string())]);
        // Tome d'une série : rôles donnés, bloc répété, titre porté par le sous-titre.
        let bloc = r##"<h1 class="product-details__title" > <a href="#">La Saga.</a> 2 - La Saga </h1>
          <h2 class="product-details__subtitle">T2 : Les Hérétiques</h2>
          <h2 class="product-details__author">De <a href="/p/1/" class="link">Alice Martin</a></h2>
          <p class="product-details__author">Dessins de <a href="/p/2/" class="link">Bob Durand</a></p>"##;
        let d = parse(&format!("{bloc}{bloc}<td>9791026820550</td>"), "9791026820550").unwrap();
        assert_eq!(d.title.as_deref(), Some("Les Hérétiques"));
        assert_eq!(d.series, Some(("La Saga".into(), "2".into())));
        assert_eq!(d.people, [("Alice Martin".to_string(), "auteur".to_string()), ("Bob Durand".to_string(), "dessin".to_string())]);
        assert_eq!(first_name_first("Martin A. B."), "A. B. Martin");
        assert_eq!(first_name_first("Le Goff Jean"), "Jean Le Goff");
    }

    /// Le titre provisoire est remplacé une fois ; un titre saisi à la main ne bouge plus.
    #[test]
    fn fiche_provisoire_nommee() {
        let mut c = db::open(std::path::Path::new(":memory:")).unwrap();
        c.execute("INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES ('e', '9791026820550', 'ISBN 9791026820550 (à compléter)', 1, 1)", []).unwrap();
        let d = Details { title: Some("Le Phare".into()), publisher: Some("Maison".into()), people: vec![("Alice Martin".into(), "auteur".into())], ..Default::default() };
        assert!(name_draft(&mut c, "e", &d).unwrap());
        let got: (String, String, String) = c.query_row("SELECT e.title, e.publisher, k.name FROM edition e JOIN edition_contributor x ON x.edition_id = e.id JOIN contributor k ON k.id = x.contributor_id", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!(got, ("Le Phare".into(), "Maison".into(), "Alice Martin".into()));
        c.execute("UPDATE edition SET title = 'À la main'", []).unwrap();
        assert!(!name_draft(&mut c, "e", &d).unwrap());
    }

    /// L'offre est cherchée dans les 2 000 premiers octets : la limite peut tomber au milieu d'un « é ».
    #[test]
    fn prix_page_accentuee() {
        const V: &str = "12.50";
        for decalage in 0..2 {
            let page = format!("<meta itemprop=\"price\" content=\"{V}\"/>{}{}", "a".repeat(1980 + decalage), "é".repeat(50));
            assert_eq!(new_price(&page), None);
        }
        let page = format!("<meta itemprop=\"price\" content=\"{V}\"/>{}NewCondition", "é".repeat(500));
        assert_eq!(new_price(&page), Some(1250));
    }

    /// Une panique ou une page en erreur ne retient que sa fiche ; un refus du site (503) arrête la série d'essais.
    #[tokio::test]
    async fn fiche_en_erreur_a_part() {
        fn http(status: u16) -> anyhow::Error {
            let r = axum::http::Response::builder().status(status).body(String::new()).unwrap();
            reqwest::Response::from(r).error_for_status().unwrap_err().into()
        }
        async fn run(plan: &[&'static str], failed: &mut HashMap<String, i64>) -> Result<(usize, usize)> {
            let todo = plan.iter().enumerate().map(|(i, p)| (format!("{i}"), p.to_string(), false)).collect();
            each_apart(todo, failed, |(_, what, _)| async move {
                match what.as_str() {
                    "panique" => panic!("page illisible (essai)"),
                    "500" => Err(http(500)),
                    "503" => Err(http(503)),
                    _ => Ok(true),
                }
            })
            .await
        }
        let mut failed = HashMap::new();
        assert_eq!(run(&["panique", "500", "ok", "500", "ok"], &mut failed).await.unwrap(), (5, 2));
        let mut ids: Vec<_> = failed.keys().cloned().collect();
        ids.sort();
        assert_eq!(ids, ["0", "1", "3"]);
        // Site qui refuse : la pause d'une heure, et la fiche garde sa place.
        failed.clear();
        assert!(run(&["ok", "503", "ok"], &mut failed).await.is_err());
        assert!(failed.is_empty());
        // Tout échoue : panne générale probable, on n'use pas toute la liste.
        assert!(run(&["500", "500", "500", "500"], &mut failed).await.is_err());
        assert_eq!(failed.len(), 3);
    }

    /// Une panique pendant un accès à la base ne condamne pas les suivants.
    #[tokio::test]
    async fn base_utilisable_apres_panique() {
        let base: db::Db = std::sync::Arc::new(std::sync::Mutex::new(db::open(std::path::Path::new(":memory:")).unwrap()));
        assert!(with_db(&base, |_| -> Result<()> { panic!("essai") }).await.is_err());
        assert_eq!(with_db(&base, |c| Ok(c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))?)).await.unwrap(), 1);
    }

    /// Un champ corrigé à la main (verrouillé), même vidé, ne reçoit rien du libraire ; les autres se remplissent.
    #[test]
    fn champs_verrouilles() {
        let mut c = db::open(std::path::Path::new(":memory:")).unwrap();
        let d = Details {
            pages: Some(200), published: Some("2020-05-06".into()), publisher: Some("Maison".into()),
            title: Some("Le Phare".into()), description: Some("Résumé".into()), ..Default::default()
        };
        let draft = "ISBN 9791026820550 (à compléter)";
        for (id, title, published, locked) in [
            ("verrou", "À la main", "2020", r#"["pages","published"]"#),
            ("libre", "À la main", "2020", "[]"),
            ("editeur", draft, "2020", r#"["publisher"]"#),
        ] {
            c.execute(
                "INSERT INTO edition (id, title, published, locked, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 1, 1)",
                [id, title, published, locked],
            ).unwrap();
            store(&mut c, id, &d).unwrap();
        }
        type Row = (String, Option<i64>, String, Option<String>, Option<String>);
        let get = |id: &str| -> Row {
            c.query_row("SELECT title, pages, published, publisher, description FROM edition WHERE id = ?1", [id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            }).unwrap()
        };
        assert_eq!(get("verrou"), ("À la main".into(), None, "2020".into(), None, Some("Résumé".into())));
        assert_eq!(get("libre"), ("À la main".into(), Some(200), "2020-05-06".into(), None, Some("Résumé".into())));
        // Titre provisoire remplacé, mais l'éditeur vidé à la main reste vide.
        assert_eq!(get("editeur"), ("Le Phare".into(), Some(200), "2020-05-06".into(), None, Some("Résumé".into())));
    }

    /// Une balise encodée dans la page (&lt;img onerror=…&gt;, &#60;…) ne devient jamais une balise stockée.
    #[test]
    fn entites_sans_balise() {
        let page = r#"<tr><th scope="row">Format</th><td>&lt;img src=x onerror=alert(1)&gt;Broché</td></tr>
          <tr><th scope="row">Dimensions</th><td>&#60;script&#62;x&#x3c;/script&#x3e; 29 x 22 cm</td></tr>
          <tr><th scope="row">EAN13</th><td itemprop="gtin13">9791026820550</td></tr>"#;
        let d = parse(page, "9791026820550").unwrap();
        let (f, dim) = (d.format.unwrap(), d.dimensions.unwrap());
        assert!(!f.contains('<') && !f.contains('>'), "{f}");
        assert!(!dim.contains('<') && !dim.contains('>'), "{dim}");
        assert!(f.ends_with("Broché"), "{f}");
    }
}

#[cfg(test)]
mod live {
    /// Interroge le vrai site (lancé à la main : `cargo test -- --ignored live_current_edition`).
    #[tokio::test]
    #[ignore]
    async fn live_current_edition() {
        let http = reqwest::Client::new();
        for (t, a, p) in [
            ("Comment se faire des amis", Some("Dale Carnegie"), Some("Librairie générale française")),
            ("Les Deux Tours", Some("John Ronald Reuel Tolkien"), Some("Pocket")),
            ("Les Aventures de Tom Bombadil", Some("John Ronald Reuel Tolkien"), Some("Christian Bourgois editeur")),
            ("Cape light", Some("Bruce K. MacDonald"), Some("Aperture")),
            ("Mad About the House", Some("Kate Watson-Smyth"), Some("Rizzoli Publications")),
        ] {
            let r = super::current_edition_price(&http, t, a, p, std::time::Duration::from_secs(2)).await;
            println!("{t} → {r:?}");
        }
    }
}
