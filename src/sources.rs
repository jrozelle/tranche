//! Sources secondaires : Google Books et Open Library, pour la couverture et ce qui manque à la BnF.

use anyhow::Result;
use serde_json::Value;

/// Une source lente ne doit pas retarder la fiche : on se passe d'elle.
const SOURCE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(6);

#[derive(Debug, Default, Clone)]
pub struct Partial {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub authors: Vec<String>,
    pub publisher: Option<String>,
    pub published: Option<String>,
    pub pages: Option<i64>,
    pub language: Option<String>,
    pub description: Option<String>,
    pub cover_url: Option<String>,
    pub price_cents: Option<i64>,
}

/// Google Books sans clé : quota réduit mais suffisant pour un foyer. Une clé se passe par TRANCHE_GOOGLE_KEY.
pub async fn google_books(http: &reqwest::Client, isbn13: &str) -> Result<Option<Partial>> {
    let mut req = http
        .get("https://www.googleapis.com/books/v1/volumes")
        .timeout(SOURCE_TIMEOUT)
        .query(&[("q", format!("isbn:{isbn13}"))]);
    // Une variable vide (compose : `${TRANCHE_GOOGLE_KEY:-}`) n'est pas une clé : Google la refuse.
    if let Some(key) = std::env::var("TRANCHE_GOOGLE_KEY").ok().filter(|k| !k.trim().is_empty()) {
        req = req.query(&[("key", key)]);
    }
    let v: Value = req.send().await?.error_for_status()?.json().await?;
    let Some(item) = v["items"].get(0) else { return Ok(None) };
    let info = &item["volumeInfo"];
    let s = |k: &str| info[k].as_str().map(str::to_string);
    let cover = info["imageLinks"]["thumbnail"]
        .as_str()
        .map(|u| u.replace("http://", "https://").replace("&edge=curl", "").replace("zoom=1", "zoom=0"));
    let price = item["saleInfo"]["listPrice"]
        .as_object()
        .filter(|p| p.get("currencyCode").and_then(Value::as_str) == Some("EUR"))
        .and_then(|p| p.get("amount")?.as_f64())
        .map(|a| (a * 100.0).round() as i64);
    Ok(Some(Partial {
        title: s("title"),
        subtitle: s("subtitle"),
        authors: info["authors"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
        publisher: s("publisher"),
        published: s("publishedDate"),
        pages: info["pageCount"].as_i64(),
        language: s("language"),
        description: s("description"),
        cover_url: cover,
        price_cents: price,
    }))
}

/// Open Library : notice et couverture. La couverture n'est retenue que si elle existe vraiment.
pub async fn open_library(http: &reqwest::Client, isbn13: &str) -> Result<Option<Partial>> {
    let resp = http.get(format!("https://openlibrary.org/isbn/{isbn13}.json")).timeout(SOURCE_TIMEOUT).send().await?;
    if !resp.status().is_success() {
        return Ok(None);
    }
    let v: Value = resp.json().await?;
    let cover_url = v["covers"]
        .get(0)
        .and_then(Value::as_i64)
        .filter(|id| *id > 0)
        .map(|id| format!("https://covers.openlibrary.org/b/id/{id}-L.jpg"));
    Ok(Some(Partial {
        title: v["title"].as_str().map(str::to_string),
        subtitle: v["subtitle"].as_str().map(str::to_string),
        publisher: v["publishers"].get(0).and_then(Value::as_str).map(str::to_string),
        published: v["publish_date"].as_str().map(str::to_string),
        pages: v["number_of_pages"].as_i64(),
        cover_url,
        ..Default::default()
    }))
}
