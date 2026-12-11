//! Fiches détaillées des libraires indépendants (leslibraires.fr) : résumé de l'éditeur, format, dimensions,
//! nombre de pages, date et collection. La BnF ne donne ni résumé ni contenu des intégrales ; ici, le texte de
//! l'éditeur dit en général ce que regroupe le volume (« les épisodes US #1 à 16 »…).

use crate::{db, resolve::with_db};
use anyhow::Result;
use std::time::Duration;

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
        let block = &rest[..rest.find(P).unwrap_or(rest.len()).min(2000)];
        if block.contains("NewCondition") {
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
    Some(Details {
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
    if !res.status().is_success() {
        anyhow::bail!("leslibraires : {}", res.status());
    }
    let page = res.text().await?;
    Ok(parse(&page, isbn13))
}

/// Complète les fiches (résumé, format, dimensions…) des éditions à ISBN, les livres possédés d'abord.
/// Ne remplace jamais une valeur déjà renseignée. Renvoie (essayées, complétées).
pub async fn fill_details(database: &db::Db, http: &reqwest::Client, pace: Duration, limit: usize) -> Result<(usize, usize)> {
    let todo: Vec<(String, String)> = with_db(database, move |c| {
        let mut q = c.prepare(
            "SELECT id, isbn13 FROM edition
              WHERE deleted_at IS NULL AND isbn13 IS NOT NULL AND details_checked_at IS NULL
              ORDER BY EXISTS (SELECT 1 FROM copy WHERE copy.edition_id = edition.id AND copy.deleted_at IS NULL) DESC, created_at
              LIMIT ?1",
        )?;
        let rows = q.query_map([limit as i64], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    })
    .await?;
    let (mut tried, mut found) = (0, 0);
    for (id, isbn) in todo {
        tokio::time::sleep(pace).await;
        tried += 1;
        // Le site refuse les rafales (503) : une minute de patience, puis on réessaie une fois.
        let d = match fetch(http, &isbn).await {
            Ok(d) => d,
            Err(_) => {
                tokio::time::sleep(Duration::from_secs(60)).await;
                fetch(http, &isbn).await?
            }
        };
        found += d.is_some() as usize;
        let d = d.unwrap_or_default();
        with_db(database, move |c| {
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
                rusqlite::params![id, d.description, d.format, d.dimensions, d.pages, d.published, d.collection, db::now_ms(), d.price_cents],
            )?;
            Ok(())
        })
        .await?;
    }
    Ok((tried, found))
}

/// Tâche de fond : une fiche toutes les `pace`, une pause d'une heure en cas d'erreur, six heures quand tout est fait.
pub async fn details_trickle(database: db::Db, http: reqwest::Client, pace: Duration) {
    loop {
        let pause = match fill_details(&database, &http, pace, 100).await {
            Ok((0, _)) => 6 * 3600,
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
}
