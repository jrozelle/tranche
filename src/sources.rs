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
    /// Catégories Google (« Fiction », « Juvenile Fiction », « Comics & Graphic Novels »…), pour deviner le type.
    pub categories: Vec<String>,
    /// Livre numérique (Google Play) : ni son prix, ni lui-même dans une recherche de livres papier.
    pub ebook: bool,
}

/// Google Books sans clé : quota réduit mais suffisant pour un foyer. Une clé se passe par TRANCHE_GOOGLE_KEY.
pub async fn google_books(http: &reqwest::Client, isbn13: &str) -> Result<Option<Partial>> {
    let v = google_query(http, &[("q", format!("isbn:{isbn13}"))]).await?;
    Ok(v["items"].get(0).map(google_partial))
}

/// Recherche Google Books (livres en français) : chaque résultat avec son ISBN-13.
pub async fn google_search(http: &reqwest::Client, q: &str) -> Result<Vec<(String, Partial)>> {
    let v = google_query(http, &[("q", q.to_string()), ("langRestrict", "fr".into()), ("maxResults", "40".into()), ("printType", "books".into())]).await?;
    Ok(v["items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|it| {
                    let isbn = it["volumeInfo"]["industryIdentifiers"]
                        .as_array()?
                        .iter()
                        .find(|i| i["type"] == "ISBN_13")?["identifier"]
                        .as_str()?
                        .to_string();
                    Some((isbn, google_partial(it)))
                })
                .collect()
        })
        .unwrap_or_default())
}

async fn google_query(http: &reqwest::Client, params: &[(&str, String)]) -> Result<Value> {
    let mut req = http.get("https://www.googleapis.com/books/v1/volumes").timeout(SOURCE_TIMEOUT).query(params);
    // Une variable vide (compose : `${TRANCHE_GOOGLE_KEY:-}`) n'est pas une clé : Google la refuse.
    if let Some(key) = std::env::var("TRANCHE_GOOGLE_KEY").ok().filter(|k| !k.trim().is_empty()) {
        req = req.query(&[("key", key)]);
    }
    Ok(req.send().await?.error_for_status()?.json().await?)
}

fn google_partial(item: &Value) -> Partial {
    let info = &item["volumeInfo"];
    let s = |k: &str| info[k].as_str().map(str::to_string);
    let cover = info["imageLinks"]["thumbnail"]
        .as_str()
        .map(|u| u.replace("http://", "https://").replace("&edge=curl", "").replace("zoom=1", "zoom=0"));
    let ebook = item["saleInfo"]["isEbook"].as_bool() == Some(true);
    // Le prix vendu par Google est celui de l'ebook : jamais un prix éditeur de livre papier.
    let price = item["saleInfo"]["listPrice"]
        .as_object()
        .filter(|_| !ebook)
        .filter(|p| p.get("currencyCode").and_then(Value::as_str) == Some("EUR"))
        .and_then(|p| p.get("amount")?.as_f64())
        .map(|a| (a * 100.0).round() as i64);
    Partial {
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
        categories: info["categories"].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default(),
        ebook,
    }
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
