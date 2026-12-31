//! Résolution d'un ISBN en fiche d'édition : cache local, puis BnF, Google Books et Open Library en parallèle,
//! fusion champ par champ avec une priorité par source. Les champs corrigés à la main ne sont jamais écrasés.

use crate::{bnf, db, sources};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value};
use std::path::PathBuf;

#[derive(Clone)]
pub struct Resolver {
    pub http: reqwest::Client,
    pub covers_dir: PathBuf,
}

pub async fn with_db<T: Send + 'static>(
    db: &db::Db,
    f: impl FnOnce(&mut Connection) -> Result<T> + Send + 'static,
) -> Result<T> {
    let db = db.clone();
    tokio::task::spawn_blocking(move || {
        // Une panique pendant un accès précédent a annulé sa transaction : la connexion reste bonne. Refuser le verrou
        // rendrait toute l'appli inutilisable jusqu'au redémarrage.
        let mut conn = db.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        f(&mut conn)
    })
    .await?
}

/// Valeurs fusionnées, chacune avec sa source.
#[derive(Default, Debug)]
pub struct Merged {
    pub fields: Vec<(&'static str, Value, &'static str)>,
    pub contributors: Vec<(String, String)>,
    pub series: Option<bnf::SeriesRef>,
    pub cover_url: Option<String>,
}

impl Merged {
    fn put(&mut self, field: &'static str, v: Option<Value>, src: &'static str) {
        if let Some(v) = v.filter(|v| !v.is_null() && v.as_str() != Some(""))
            && !self.fields.iter().any(|(f, _, _)| *f == field) {
                self.fields.push((field, v, src));
            }
    }
}

pub fn merge(notice: Option<&bnf::Notice>, google: Option<&sources::Partial>, ol: Option<&sources::Partial>) -> Merged {
    let mut m = Merged::default();
    if let Some(n) = notice {
        // Un « titre » qui n'est qu'un genre : une autre source (ou rien) le remplace.
        m.put("title", Some(n.title.clone()).filter(|t| !bnf::is_genre(t)).map(Into::into), "bnf");
        m.put("subtitle", n.subtitle.clone().filter(|t| !bnf::is_genre(t)).map(Into::into), "bnf");
        m.put("publisher", n.publisher.clone().map(Into::into), "bnf");
        m.put("published", n.year.clone().map(Into::into), "bnf");
        m.put("pages", n.pages.map(Into::into), "bnf");
        m.put("language", n.language.clone().map(Into::into), "bnf");
        m.put("price_cents", n.price_cents.map(Into::into), "bnf");
        m.put("book_type", Some(guess_type(n).into()), "devine");
        m.contributors = n.contributors.clone();
        m.series = n.series.clone();
    }
    for (p, src) in [(google, "google"), (ol, "openlibrary")] {
        let Some(p) = p else { continue };
        m.put("title", p.title.clone().filter(|t| !bnf::is_genre(t)).map(Into::into), src);
        m.put("subtitle", p.subtitle.clone().filter(|t| !bnf::is_genre(t)).map(Into::into), src);
        m.put("publisher", p.publisher.clone().map(Into::into), src);
        m.put("published", p.published.clone().map(Into::into), src);
        m.put("pages", p.pages.map(Into::into), src);
        m.put("language", p.language.clone().map(Into::into), src);
        m.put("description", p.description.clone().map(Into::into), src);
        m.put("price_cents", p.price_cents.map(Into::into), src);
        if m.contributors.is_empty() {
            m.contributors = p.authors.iter().map(|a| (a.clone(), "auteur".to_string())).collect();
        }
    }
    // Pas de notice BnF : le type se devine d'après Google (catégories, éditeur, pages), plutôt que « autre ».
    if notice.is_none()
        && let Some(t) = google.and_then(type_from_google) {
            m.put("book_type", Some(t.into()), "devine");
        }
    // Une intégrale que la BnF décrit comme un tome (titre « Gideon Falls », n° 2) quand une autre source la nomme
    // « Intégrale Volume 2 » : ce n'est pas le tome 2. Rangée « Intégrale 2 », hors numérotation, sous le titre parlant.
    if let (Some(n), Some(s)) = (notice, m.series.as_mut())
        && !says_integrale(&n.title)
            && let Some(t) = [google, ol].into_iter().flatten().filter_map(|p| p.title.as_deref()).find(|t| says_integrale(t)) {
                s.number = s.number.take().map(|v| format!("Intégrale {v}"));
                if let Some(f) = m.fields.iter_mut().find(|(f, _, _)| *f == "title") {
                    *f = ("title", t.into(), "google");
                }
            }
    // Couverture : celle de la BnF correspond à l'édition française exacte ; Open Library puis Google en repli.
    m.cover_url = notice
        .and_then(|n| n.ark.as_deref())
        .map(bnf::cover_url)
        .or_else(|| ol.and_then(|p| p.cover_url.clone()))
        .or_else(|| google.and_then(|p| p.cover_url.clone()));
    m
}

/// Le titre dit « intégrale » (accents et casse ignorés).
pub fn says_integrale(t: &str) -> bool {
    db::name_key(t).split(' ').any(|w| w == "integrale")
}

/// Type d'après une fiche Google seule : album jeunesse (catégorie « Juvenile » ou éditeur jeunesse, mince),
/// BD (« Comics & Graphic Novels »), roman (« Fiction »).
pub fn type_from_google(g: &sources::Partial) -> Option<&'static str> {
    let cats = g.categories.join(" ").to_lowercase();
    let publisher = g.publisher.as_deref().unwrap_or("").to_lowercase();
    let thin = g.pages.is_none_or(|p| p <= 80);
    if thin && (cats.contains("juvenile") || youth_publisher(&publisher)) {
        Some("jeunesse")
    } else if cats.contains("comics") || cats.contains("graphic novel") {
        Some("bd")
    } else if cats.contains("fiction") && !cats.contains("nonfiction") {
        Some("roman")
    } else {
        None
    }
}

fn youth_publisher(p: &str) -> bool {
    const YOUTH: &[&str] = &[
        "jeunesse", "école des loisirs", "ecole des loisirs", "pastel", "kaléidoscope", "kaleidoscope", "père castor", "pere castor",
        "auzou", "usborne", "rue du monde", "lito", "mango", "hélium", "helium", "sarbacane", "thierry magnier", "les grandes personnes",
        "memo", "minedition", "milan", "bayard", "fleurus",
    ];
    YOUTH.iter().any(|y| p.contains(y))
}

pub fn guess_type(n: &bnf::Notice) -> &'static str {
    let publisher = n.publisher.as_deref().unwrap_or("").to_lowercase();
    const MANGA: &[&str] = &["kana", "ki-oon", "pika", "kurokawa", "glénat manga", "akata", "kazé", "doki-doki", "naban"];
    const COMICS: &[&str] = &["urban", "panini", "delcourt comics", "hicomics", "komics initiative"];
    if MANGA.iter().any(|m| publisher.contains(m)) {
        "manga"
    } else if COMICS.iter().any(|m| publisher.contains(m)) {
        "comics"
    } else if n.illustrated && n.pages.is_none_or(|p| p <= 80) && (youth_publisher(&publisher) || n.audience.as_deref().is_some_and(|a| a.contains(['a', 'b', 'c']))) {
        // Album pour enfants : éditeur jeunesse, ou public jeunesse selon la BnF (« a » jeunesse, « b » 0-5 ans,
        // « c » 5-10 ans ; les BD y sont « m », adultes). Pas les romans illustrés
        // d'une collection jeunesse (plus de 80 pages), ni une BD d'un éditeur de BD.
        "jeunesse"
    } else if n.illustrated && n.pages.is_none_or(|p| p <= 120) {
        "bd"
    } else if n.illustrated {
        "livre_illustre"
    } else {
        "roman"
    }
}

/// Crée ou met à jour l'édition d'un ISBN, en respectant les champs verrouillés. Renvoie son id.
pub fn upsert_edition(conn: &Connection, isbn13: &str, m: &Merged, fetched: bool) -> Result<String> {
    let now = db::now_ms();
    let existing: Option<(String, String, String)> = conn
        .query_row("SELECT id, sources, locked FROM edition WHERE isbn13 = ?1", [isbn13], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let (id, mut srcs, locked) = match existing {
        Some((id, s, l)) => (
            id,
            serde_json::from_str::<Map<String, Value>>(&s).unwrap_or_default(),
            serde_json::from_str::<Vec<String>>(&l).unwrap_or_default(),
        ),
        None => {
            let id = db::new_id();
            let title = m.fields.iter().find(|(f, _, _)| *f == "title").and_then(|(_, v, _)| v.as_str()).unwrap_or(isbn13);
            conn.execute(
                "INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
                rusqlite::params![id, isbn13, title, now],
            )?;
            (id, Map::new(), Vec::new())
        }
    };
    let is_new_type = !srcs.contains_key("book_type");
    for (field, value, src) in &m.fields {
        if locked.iter().any(|l| l == field) || (*field == "book_type" && !is_new_type) {
            continue;
        }
        // Une source de priorité plus faible ne remplace pas une valeur déjà fournie par la BnF.
        if srcs.get(*field).and_then(Value::as_str) == Some("bnf") && *src != "bnf" {
            continue;
        }
        let sql = format!("UPDATE edition SET {field} = ?2 WHERE id = ?1");
        match value {
            Value::Number(n) => conn.execute(&sql, rusqlite::params![id, n.as_i64()])?,
            Value::String(s) => conn.execute(&sql, rusqlite::params![id, s])?,
            _ => continue,
        };
        srcs.insert(field.to_string(), Value::String(src.to_string()));
    }
    if let Some(u) = &m.cover_url {
        conn.execute("UPDATE edition SET cover_url = ?2 WHERE id = ?1 AND cover_url IS NULL", rusqlite::params![id, u])?;
    }
    conn.execute(
        "UPDATE edition SET sources = ?2, updated_at = ?3, fetched_at = CASE WHEN ?4 THEN ?3 ELSE fetched_at END WHERE id = ?1",
        rusqlite::params![id, Value::Object(srcs).to_string(), now, fetched],
    )?;
    let has_contributors: bool =
        conn.query_row("SELECT EXISTS (SELECT 1 FROM edition_contributor WHERE edition_id = ?1)", [&id], |r| r.get(0))?;
    if !has_contributors {
        for (pos, (name, role)) in m.contributors.iter().enumerate() {
            db::add_edition_contributor(conn, &id, name, role, pos as i64)?;
        }
    }
    if let Some(s) = &m.series {
        attach_series(conn, &id, s)?;
    }
    Ok(id)
}

/// Rattache une édition au tome de sa série (créés si besoin) et retient l'identifiant BnF de la série.
/// Édition sans série (notice sans numéro de tome, comme certaines éditions originales) : si son titre est
/// celui d'un seul tome numéroté connu, toutes séries confondues, elle y est rangée. Renvoie le tome choisi.
pub fn attach_by_title(conn: &Connection, edition_id: &str) -> Result<Option<String>> {
    let linked: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM series_entry_edition WHERE edition_id = ?1)",
        [edition_id],
        |r| r.get(0),
    )?;
    if linked {
        // Rangée, ou retirée d'un tome à la main (lien effacé) : on ne revient pas sur ce choix.
        return Ok(None);
    }
    let title: String = conn.query_row("SELECT title FROM edition WHERE id = ?1", [edition_id], |r| r.get(0))?;
    let key = db::name_key(&title);
    if key.len() < 6 {
        return Ok(None); // « Tome 1 », « Zoé » : trop court pour être sûr
    }
    let mut q = conn.prepare(
        "SELECT e.id, e.title FROM series_entry e
          WHERE e.out_of_numbering = 0 AND e.deleted_at IS NULL AND e.title IS NOT NULL",
    )?;
    let hits: Vec<String> = q
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
        .filter_map(|r| r.ok())
        .filter(|(_, t)| db::name_key(t) == key)
        .map(|(id, _)| id)
        .collect();
    if let [entry] = hits.as_slice() {
        db::link_entry_edition(conn, entry, edition_id)?;
        return Ok(Some(entry.clone()));
    }
    if hits.is_empty() {
        return attach_whole_series(conn, edition_id, &key);
    }
    Ok(None)
}

/// Un livre qui porte le nom d'une série (« X » ou « X - Intégrale »), sans être le titre d'un de ses tomes, est
/// l'édition en un volume de toute la série quand il en a l'épaisseur : au moins 1,8 fois le plus épais des tomes et
/// 60 % de leurs pages cumulées (un grand format tasse le texte). Sans pages connues, il faut le mot « intégrale ».
/// Il est rangé sur tous les tomes numérotés. Renvoie le premier.
fn attach_whole_series(conn: &Connection, edition_id: &str, key: &str) -> Result<Option<String>> {
    let (title, pages): (String, Option<i64>) =
        conn.query_row("SELECT title, pages FROM edition WHERE id = ?1", [edition_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let said = says_integrale(&title);
    let bare: String = key.split(' ').filter(|w| *w != "integrale").collect::<Vec<_>>().join(" ");
    let series: Vec<String> = conn
        .prepare("SELECT id FROM series WHERE deleted_at IS NULL AND name_key = ?1")?
        .query_map([&bare], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let [sid] = series.as_slice() else { return Ok(None) };
    // Tomes numérotés et l'épaisseur de leur plus grosse édition connue (None si aucune n'a de pages).
    let tomes: Vec<(String, Option<i64>)> = conn
        .prepare(
            "SELECT e.id, (SELECT max(o.pages) FROM series_entry_edition l JOIN edition o ON o.id = l.edition_id
                            WHERE l.entry_id = e.id AND l.deleted_at IS NULL AND o.deleted_at IS NULL AND o.id <> ?2)
               FROM series_entry e WHERE e.series_id = ?1 AND e.deleted_at IS NULL AND e.out_of_numbering = 0",
        )?
        .query_map([sid, edition_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    if tomes.len() < 2 {
        return Ok(None);
    }
    let thick = match (pages, tomes.iter().map(|(_, p)| *p).collect::<Option<Vec<i64>>>()) {
        (Some(p), Some(each)) => {
            let max = each.iter().copied().max().unwrap_or(0);
            let sum: i64 = each.iter().sum();
            p * 10 >= max * 18 && p * 10 >= sum * 6
        }
        _ => false,
    };
    if !thick && !said {
        return Ok(None);
    }
    for (entry, _) in &tomes {
        db::link_entry_edition(conn, entry, edition_id)?;
    }
    Ok(tomes.first().map(|(e, _)| e.clone()))
}

/// Livres possédés rangés dans aucune série : chacun tente sa chance par son titre. À relancer quand une série
/// reçoit ses tomes, car un livre cherché avant l'arrivée des titres (Wikidata) n'avait rien trouvé.
pub fn attach_lone(conn: &Connection) -> Result<Vec<String>> {
    let lone: Vec<(String, String)> = conn
        .prepare(
            "SELECT DISTINCT ed.id, ed.title FROM edition ed JOIN copy k ON k.edition_id = ed.id AND k.deleted_at IS NULL
              WHERE ed.deleted_at IS NULL AND NOT EXISTS (SELECT 1 FROM series_entry_edition l WHERE l.edition_id = ed.id)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut done = Vec::new();
    for (eid, title) in lone {
        if attach_by_title(conn, &eid)?.is_some() {
            align_type(conn, &eid)?;
            done.push(title);
        }
    }
    Ok(done)
}

/// Type seulement deviné (« ill. » dans la notice d'un poche à cartes, édition illustrée d'un roman) : le livre prend
/// le type de la majorité des livres possédés de sa série, s'ils sont au moins deux à s'accorder. Un type donné par
/// une source ou corrigé à la main ne bouge pas. « Autre » (type inconnu) ne sert jamais de modèle.
pub fn align_type(conn: &Connection, edition_id: &str) -> Result<bool> {
    let (current, sources, locked): (String, String, String) =
        conn.query_row("SELECT book_type, sources, locked FROM edition WHERE id = ?1", [edition_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    // Deviné, ou jamais renseigné (« autre » par défaut, fiche venue d'ailleurs que la BnF) : la série décide.
    let src = serde_json::from_str::<Map<String, Value>>(&sources).unwrap_or_default().get("book_type").and_then(Value::as_str).map(str::to_string);
    let guessed = src.as_deref() == Some("devine") || (src.is_none() && current == "autre");
    if !guessed || serde_json::from_str::<Vec<String>>(&locked).unwrap_or_default().iter().any(|f| f == "book_type") {
        return Ok(false);
    }
    let top: Option<(String, i64, i64)> = conn
        .query_row(
            "WITH sib AS (
               SELECT DISTINCT o.id, o.book_type FROM series_entry_edition l
                 JOIN series_entry e ON e.id = l.entry_id AND e.deleted_at IS NULL
                 JOIN series_entry e2 ON e2.series_id = e.series_id AND e2.deleted_at IS NULL
                 JOIN series_entry_edition l2 ON l2.entry_id = e2.id AND l2.deleted_at IS NULL
                 JOIN edition o ON o.id = l2.edition_id AND o.deleted_at IS NULL AND o.id <> ?1 AND o.book_type <> 'autre'
                 JOIN copy k ON k.edition_id = o.id AND k.deleted_at IS NULL
                WHERE l.edition_id = ?1 AND l.deleted_at IS NULL)
             SELECT book_type, count(*), (SELECT count(*) FROM sib) FROM sib GROUP BY book_type ORDER BY count(*) DESC LIMIT 1",
            [edition_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    // Les types sûrs de la série (corrigés à la main ou donnés par une source) font loi quand l'un domine : un seul
    // tome corrigé à la main suffit si rien de sûr ne le contredit.
    let trusted: Vec<(String, i64)> = conn
        .prepare(
            "SELECT o.book_type, count(DISTINCT o.id) FROM series_entry_edition l
               JOIN series_entry e ON e.id = l.entry_id AND e.deleted_at IS NULL
               JOIN series_entry e2 ON e2.series_id = e.series_id AND e2.deleted_at IS NULL
               JOIN series_entry_edition l2 ON l2.entry_id = e2.id AND l2.deleted_at IS NULL
               JOIN edition o ON o.id = l2.edition_id AND o.deleted_at IS NULL AND o.id <> ?1 AND o.book_type <> 'autre'
              WHERE l.edition_id = ?1 AND l.deleted_at IS NULL
                AND (COALESCE(json_extract(o.sources, '$.book_type'), 'devine') <> 'devine' OR EXISTS (SELECT 1 FROM json_each(o.locked) WHERE value = 'book_type'))
              GROUP BY o.book_type ORDER BY 2 DESC",
        )?
        .query_map([edition_id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let dominant = match trusted.as_slice() {
        [(t, _)] => Some(t.clone()),
        [(t, a), (_, b), ..] if a > b => Some(t.clone()),
        _ => None,
    };
    if let Some(ty) = dominant {
        if ty == current {
            return Ok(false);
        }
        conn.execute("UPDATE edition SET book_type = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![edition_id, ty, db::now_ms()])?;
        return Ok(true);
    }
    let Some((ty, n, all)) = top else { return Ok(false) };
    if ty == current || n < 2 || n * 2 <= all {
        return Ok(false);
    }
    conn.execute("UPDATE edition SET book_type = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![edition_id, ty, db::now_ms()])?;
    Ok(true)
}

/// Ce que disent d'un livre sa collection, son format, son éditeur et son résumé (fiches des libraires) :
/// des signaux plus sûrs que la mention « ill. » de la BnF, qui marque aussi les romans à cartes et les manga.
pub struct Signals<'a> {
    pub title: &'a str,
    pub collection: Option<&'a str>,
    pub publisher: Option<&'a str>,
    pub pages: Option<i64>,
    pub dimensions: Option<&'a str>,
    pub description: Option<&'a str>,
}

/// Hauteur en centimètres : le plus grand des deux premiers nombres des dimensions (« 18 x 11,5 x 1,5 cm » → 18 ;
/// l'épaisseur arrive parfois en tête : « 2,8 x 21,7 x 2,2 cm » → 21,7).
fn height_cm(d: &str) -> Option<f64> {
    d.split(['x', '×'])
        .take(2)
        .filter_map(|part| part.trim().trim_end_matches("cm").trim().replace(',', ".").parse::<f64>().ok())
        .filter(|h| *h > 5.0 && *h < 80.0)
        .reduce(f64::max)
}

/// Type d'après ces signaux, du plus sûr au moins sûr ; None quand rien ne tranche.
pub fn type_from_signals(s: &Signals) -> Option<&'static str> {
    let key = |t: Option<&str>| format!(" {} ", db::name_key(t.unwrap_or("")));
    let (col, publ, title, desc) = (key(s.collection), key(s.publisher), key(Some(s.title)), key(s.description));
    let has = |text: &str, words: &[&str]| words.iter().any(|w| text.contains(&format!(" {w} ")));
    let height = s.dimensions.and_then(height_cm);
    const MANGA: &[&str] = &["manga", "mangas", "shonen", "shounen", "seinen", "shojo", "shoujo", "josei", "kodomo", "manhwa"];
    const MANGA_PUB: &[&str] = &["kana", "ki oon", "pika", "kurokawa", "glenat manga", "akata", "kaze", "doki doki", "naban", "kioon"];
    const COMICS: &[&str] = &["comics", "marvel", "dc", "contrebande", "urban", "panini"];
    const BD: &[&str] = &["bd", "bande dessinee", "bandes dessinees", "roman graphique", "romans graphiques"];
    const BD_HOUSE: &[&str] = &[
        "dargaud", "dupuis", "lombard", "casterman", "delcourt", "glenat", "soleil", "ankama", "futuropolis", "bamboo", "vents d ouest",
        "humanoides", "rue de sevres", "grand angle", "kennes", "fluide glacial", "le lombard", "dargaud benelux", "les arenes bd", "steinkis",
    ];
    const NOVEL: &[&str] = &["roman", "romans", "policier", "policiers", "thriller", "thrillers", "polar", "polars", "suspense", "science fiction", "fantasy"];
    const GUIDE: &[&str] = &["guide", "guides", "developpement personnel", "psychologie", "vie pratique", "bien etre", "pratique", "sante", "cuisine", "jeux", "enigmes", "quiz"];
    const PHOTO: &[&str] = &["photographie", "photographies", "photo"];
    if has(&col, MANGA) || has(&publ, MANGA_PUB) || has(&desc, &["manga", "manhwa"]) {
        return Some("manga");
    }
    if has(&col, COMICS) || has(&publ, &["marvel", "dc comics", "urban comics", "panini comics", "hicomics", "komics initiative"]) {
        return Some("comics");
    }
    if has(&col, BD) || has(&desc, &["bande dessinee", "roman graphique"]) {
        return Some("bd");
    }
    // Grand format d'un éditeur de BD : un album (même épais).
    if has(&publ, BD_HOUSE) && height.is_some_and(|h| h >= 21.0) && s.pages.is_none_or(|p| p <= 330) {
        return Some("bd");
    }
    if has(&col, PHOTO) {
        return Some("photo");
    }
    if has(&col, GUIDE) || has(&publ, &["jouvence", "leduc", "jeux"]) || has(&title, &["enigmes", "quiz", "recettes"]) {
        return Some("guide");
    }
    if has(&col, NOVEL) {
        return Some("roman");
    }
    // Très grand format hors BD : un beau livre (automobile, art, voyage).
    if has(&publ, &["aperture", "steidl", "delpire", "xavier barral", "kehrer", "mack"]) {
        return Some("photo");
    }
    // Très grand format et épais (un album de BD de 30 cm n'a que 50 à 60 pages).
    if has(&publ, &["taschen", "rizzoli", "phaidon", "assouline", "thames", "chene"])
        || (height.is_some_and(|h| h >= 28.0) && s.pages.is_some_and(|p| p >= 120) && !has(&publ, BD_HOUSE))
    {
        return Some("beau_livre");
    }
    // Essai, document, humour en poche : pas un livre illustré, mais pas un roman non plus.
    if has(&col, &["essai", "essais", "docs", "document", "documents", "recits", "humour"]) {
        return Some("autre");
    }
    None
}

/// Livres au type seulement deviné (ou inconnu) : la collection, le format, l'éditeur ou le résumé le disent
/// souvent mieux (voir `type_from_signals`). Un roman deviné ne devient pas pour autant un beau livre ; un type
/// donné par une source ou corrigé à la main ne bouge jamais. Renvoie les titres retypés.
pub fn guess_unknown_types(conn: &Connection) -> Result<Vec<String>> {
    type Row = (String, String, Option<String>, Option<String>, Option<i64>, String, String, Option<String>, Option<String>, Option<String>);
    let eds: Vec<Row> = conn
        .prepare(
            "SELECT e.id, e.title, e.collection, e.publisher, e.pages, e.locked, e.book_type, e.dimensions, e.description,
                    json_extract(e.sources, '$.book_type')
               FROM edition e
              WHERE e.deleted_at IS NULL
                AND (json_extract(e.sources, '$.book_type') = 'devine'
                     OR (e.book_type = 'autre' AND json_extract(e.sources, '$.book_type') IS NULL))
                AND EXISTS (SELECT 1 FROM copy k WHERE k.edition_id = e.id AND k.deleted_at IS NULL)",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?)))?
        .collect::<rusqlite::Result<_>>()?;
    const POCHE: &[&str] = &["pocket", "presse pocket", "presses pocket", "livre de poche", "le livre de poche", "lgf", "j ai lu", "folio", "points", "10 18", "babel"];
    let mut done = Vec::new();
    for (id, title, collection, publisher, pages, locked, current, dimensions, description, _src) in eds {
        if serde_json::from_str::<Vec<String>>(&locked).unwrap_or_default().iter().any(|f| f == "book_type") {
            continue;
        }
        let sig = Signals {
            title: &title,
            collection: collection.as_deref(),
            publisher: publisher.as_deref(),
            pages,
            dimensions: dimensions.as_deref(),
            description: description.as_deref(),
        };
        let publ = format!(" {} ", db::name_key(publisher.as_deref().unwrap_or("")));
        let poche = POCHE.iter().any(|w| publ.contains(&format!(" {w} ")));
        let ty = if current == "autre" && youth_publisher(publisher.as_deref().unwrap_or("").to_lowercase().as_str()) && pages.is_none_or(|p| p <= 80) {
            Some("jeunesse")
        } else {
            type_from_signals(&sig).or_else(|| (current == "autre" && poche && pages.is_some_and(|p| p >= 150)).then_some("roman"))
        };
        let Some(ty) = ty else { continue };
        // Un roman deviné ne change que pour un type franc (manga, BD, comics, guide, photo).
        if ty == current || (current == "roman" && matches!(ty, "beau_livre" | "roman")) {
            continue;
        }
        conn.execute("UPDATE edition SET book_type = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![id, ty, db::now_ms()])?;
        done.push(title);
    }
    Ok(done)
}

/// Type d'une série : celui de la majorité de ses livres possédés (« autre » mis à part). Il décide du tri des notices
/// à la mise à jour BnF (une série de BD ne garde que les notices illustrées) : un type resté faux écartait tous les
/// romans de Millénium. Renvoie les noms des séries retypées.
pub fn align_series_types(conn: &Connection) -> Result<Vec<String>> {
    let rows: Vec<(String, String, String, String)> = conn
        .prepare(
            "WITH t AS (
               SELECT en.series_id, e.book_type, count(DISTINCT e.id) AS n
                 FROM series_entry en
                 JOIN series_entry_edition l ON l.entry_id = en.id AND l.deleted_at IS NULL
                 JOIN edition e ON e.id = l.edition_id AND e.deleted_at IS NULL AND e.book_type <> 'autre'
                WHERE en.deleted_at IS NULL AND EXISTS (SELECT 1 FROM copy k WHERE k.edition_id = e.id AND k.deleted_at IS NULL)
                GROUP BY en.series_id, e.book_type),
             top AS (SELECT series_id, book_type, n, ROW_NUMBER() OVER (PARTITION BY series_id ORDER BY n DESC, book_type) AS r FROM t)
             SELECT s.id, s.name, s.book_type, top.book_type FROM series s JOIN top ON top.series_id = s.id AND top.r = 1
              WHERE s.deleted_at IS NULL AND s.book_type <> top.book_type",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut done = Vec::new();
    for (id, name, _old, ty) in rows {
        conn.execute("UPDATE series SET book_type = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![id, ty, db::now_ms()])?;
        done.push(name);
    }
    Ok(done)
}

/// Au démarrage et après chaque mise à jour de série : chaque livre rangé au type deviné s'aligne sur sa série. Renvoie les titres changés.
pub fn align_all_types(conn: &Connection) -> Result<Vec<String>> {
    let eds: Vec<(String, String)> = conn
        .prepare(
            "SELECT DISTINCT e.id, e.title FROM edition e JOIN series_entry_edition l ON l.edition_id = e.id AND l.deleted_at IS NULL
              WHERE e.deleted_at IS NULL",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut done = Vec::new();
    for (id, title) in eds {
        if align_type(conn, &id)? {
            done.push(title);
        }
    }
    Ok(done)
}

pub fn attach_series(conn: &Connection, edition_id: &str, s: &bnf::SeriesRef) -> Result<()> {
    let book_type: String = conn.query_row("SELECT book_type FROM edition WHERE id = ?1", [edition_id], |r| r.get(0))?;
    let series_type = if book_type == "roman" || book_type == "autre" { "bd" } else { book_type.as_str() };
    let series_id = db::ensure_series(conn, &s.title, series_type)?;
    if let Some(bid) = &s.bnf_id {
        let ids: String = conn.query_row("SELECT bnf_ids FROM series WHERE id = ?1", [&series_id], |r| r.get(0))?;
        let mut ids: Vec<String> = serde_json::from_str(&ids).unwrap_or_default();
        if !ids.contains(bid) {
            ids.push(bid.clone());
            conn.execute(
                "UPDATE series SET bnf_ids = ?2, updated_at = ?3 WHERE id = ?1",
                rusqlite::params![series_id, serde_json::to_string(&ids)?, db::now_ms()],
            )?;
        }
    }
    let already: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM series_entry_edition l JOIN series_entry e ON e.id = l.entry_id
                        WHERE l.edition_id = ?1 AND e.series_id = ?2 AND l.deleted_at IS NULL)",
        [edition_id, series_id.as_str()],
        |r| r.get(0),
    )?;
    if already {
        return Ok(());
    }
    let title: String = conn.query_row("SELECT title FROM edition WHERE id = ?1", [edition_id], |r| r.get(0))?;
    let pages: Option<i64> = conn.query_row("SELECT pages FROM edition WHERE id = ?1", [edition_id], |r| r.get(0))?;
    for entry in entries_for(conn, &series_id, s.number.as_deref(), &title, pages)? {
        db::link_entry_edition(conn, &entry, edition_id)?;
    }
    Ok(())
}

/// Tomes d'une série où ranger un livre que la BnF numérote `number` (voir `moved_by_title` pour quand le titre
/// l'emporte). Une plage « 1-3 » couvre les tomes 1 à 3 (coffret, intégrale), comme quand on la saisit à la main.
/// Sinon le numéro donne le tome, ou un tome hors numérotation (« HS », « Intégrale 2 »…).
fn entries_for(conn: &Connection, series_id: &str, number: Option<&str>, title: &str, pages: Option<i64>) -> Result<Vec<String>> {
    if let Some(v) = placed_by_title(conn, series_id, number, title, pages)? {
        return Ok(v);
    }
    if let Some((a, b)) = number.and_then(range) {
        return (a..=b).map(|n| db::ensure_entry(conn, series_id, Some(&n.to_string()), None, false)).collect();
    }
    let oon = number.is_none_or(|n| !db::is_regular_number(n));
    Ok(vec![db::ensure_entry(conn, series_id, number, Some(title), oon)?])
}

fn range(n: &str) -> Option<(u32, u32)> {
    let (a, b) = n.split_once('-')?;
    let (a, b) = (a.trim().parse::<u32>().ok()?, b.trim().parse::<u32>().ok()?);
    (a >= 1 && a < b && b - a < 50).then_some((a, b))
}

/// Le titre l'emporte sur le numéro quand la BnF suit un autre découpage que la série (six volumes pour trois
/// tomes, « 3-4 », ou une réédition numérotée à part), à condition que ce soit sans ambiguïté :
/// - un seul tome porte ce titre, qui n'est pas le nom de la série ni contenu dans le titre d'un autre tome
///   (« L'énigme (1re partie) » et « L'énigme » : un diptyque, on ne tranche pas) ;
/// - pour une plage, ce tome est hors de la plage (une plage nommée d'après son premier tome est un diptyque) ;
/// - pour un numéro, le tome de ce numéro porte un autre titre connu (titre absent : le numéro fait foi).
fn placed_by_title(conn: &Connection, series_id: &str, number: Option<&str>, title: &str, pages: Option<i64>) -> Result<Option<Vec<String>>> {
    let key = db::name_key(title);
    if key.len() < 6 {
        return Ok(None);
    }
    let series_key: String = conn.query_row("SELECT name_key FROM series WHERE id = ?1", [series_id], |r| r.get(0))?;
    if key == series_key {
        return Ok(None);
    }
    let tomes: Vec<(String, String, String)> = conn
        .prepare("SELECT id, number, title FROM series_entry WHERE series_id = ?1 AND out_of_numbering = 0 AND deleted_at IS NULL AND title IS NOT NULL")?
        .query_map([series_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let contains = |big: &str, small: &str| format!(" {big} ").contains(&format!(" {small} "));
    let same: Vec<&(String, String, String)> = tomes.iter().filter(|(_, _, t)| db::name_key(t) == key).collect();
    let [(target, target_n, _)] = same.as_slice() else { return Ok(None) };
    if tomes.iter().any(|(id, _, t)| id != target && contains(&db::name_key(t), &key)) {
        return Ok(None);
    }
    let Some(number) = number else { return Ok(None) };
    if let Some((a, b)) = range(number) {
        let inside = target_n.parse::<u32>().is_ok_and(|n| (a..=b).contains(&n));
        // Nommée d'après son premier tome : un diptyque… sauf si elle n'est pas plus épaisse que ce tome seul
        // (édition découpée autrement, « 1-2 » = deux parties d'un même tome). Référence : son édition la plus
        // mince (une réédition en diptyque déjà rangée là ne doit pas servir d'étalon).
        let thinnest: Option<i64> = conn.query_row(
            "SELECT min(o.pages) FROM series_entry_edition l JOIN edition o ON o.id = l.edition_id
              WHERE l.entry_id = ?1 AND l.deleted_at IS NULL AND o.deleted_at IS NULL AND o.pages > 0",
            [target],
            |r| r.get(0),
        )?;
        let thin = matches!((pages, thinnest), (Some(p), Some(t)) if p * 10 < t * 15);
        return Ok((!inside || thin).then(|| vec![target.clone()]));
    }
    let current = tomes.iter().find(|(_, n, _)| n == number);
    Ok(match current {
        Some((id, _, t)) if id != target => {
            let k = db::name_key(t);
            (!contains(&k, &key) && !contains(&key, &k)).then(|| vec![target.clone()])
        }
        _ => None,
    })
}

/// Livre rangé sur plusieurs tomes (plage « 1-2 » développée) qui porte le titre de l'un d'eux sans être plus épais
/// que l'édition la plus mince de ce tome : c'est ce tome, dans une édition découpée autrement. Les autres liens sont retirés.
pub fn collapse_thin_ranges(conn: &Connection) -> Result<Vec<String>> {
    let multi: Vec<(String, String, String, Option<i64>)> = conn
        .prepare(
            "SELECT ed.id, en.series_id, ed.title, ed.pages FROM edition ed
               JOIN series_entry_edition l ON l.edition_id = ed.id AND l.deleted_at IS NULL
               JOIN series_entry en ON en.id = l.entry_id AND en.deleted_at IS NULL AND en.out_of_numbering = 0
              WHERE ed.deleted_at IS NULL AND ed.pages > 0
              GROUP BY ed.id, en.series_id HAVING count(*) > 1",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut done = Vec::new();
    for (ed, sid, title, pages) in multi {
        let key = db::name_key(&title);
        let linked: Vec<(String, String)> = conn
            .prepare(
                "SELECT en.id, COALESCE(en.title, '') FROM series_entry_edition l JOIN series_entry en ON en.id = l.entry_id
                  WHERE l.edition_id = ?1 AND l.deleted_at IS NULL AND en.series_id = ?2 AND en.deleted_at IS NULL AND en.out_of_numbering = 0",
            )?
            .query_map([&ed, &sid], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        let same: Vec<&String> = linked.iter().filter(|(_, t)| db::name_key(t) == key).map(|(id, _)| id).collect();
        let [target] = same.as_slice() else { continue };
        let thinnest: Option<i64> = conn.query_row(
            "SELECT min(o.pages) FROM series_entry_edition l JOIN edition o ON o.id = l.edition_id
              WHERE l.entry_id = ?1 AND l.deleted_at IS NULL AND o.deleted_at IS NULL AND o.pages > 0 AND o.id <> ?2",
            [target.as_str(), ed.as_str()],
            |r| r.get(0),
        )?;
        if !matches!((pages, thinnest), (Some(p), Some(t)) if p * 10 < t * 15) {
            continue;
        }
        let now = db::now_ms();
        for (entry, _) in linked.iter().filter(|(id, _)| id != *target) {
            conn.execute(
                "UPDATE series_entry_edition SET deleted_at = ?3, updated_at = ?3 WHERE entry_id = ?1 AND edition_id = ?2 AND deleted_at IS NULL",
                rusqlite::params![entry, ed, now],
            )?;
        }
        done.push(title);
    }
    Ok(done)
}

/// Collections d'éditeur rangées comme séries avant que la règle les reconnaisse (« Hugo poche », « HarperCollins
/// Poche ») : leurs livres redeviennent des livres seuls, la fausse série disparaît. Renvoie les noms retirés.
pub fn drop_publisher_collections(conn: &Connection) -> Result<Vec<String>> {
    let all: Vec<(String, String)> = conn
        .prepare("SELECT id, name FROM series WHERE deleted_at IS NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut done = Vec::new();
    for (sid, name) in all {
        if !crate::bnf::publisher_collection(&name, "1") {
            continue;
        }
        let now = db::now_ms();
        conn.execute(
            "UPDATE series_entry_edition SET deleted_at = ?2, updated_at = ?2
              WHERE deleted_at IS NULL AND entry_id IN (SELECT id FROM series_entry WHERE series_id = ?1)",
            rusqlite::params![sid, now],
        )?;
        conn.execute("UPDATE series_entry SET deleted_at = ?2, updated_at = ?2 WHERE series_id = ?1 AND deleted_at IS NULL", rusqlite::params![sid, now])?;
        conn.execute("UPDATE series SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1", rusqlite::params![sid, now])?;
        done.push(name);
    }
    Ok(done)
}

/// Titres enregistrés avant la règle des genres : une fiche intitulée « roman » (la BnF met le genre en sous-titre
/// d'un livre qui porte le nom de sa série) reprend le nom de sa série ; un sous-titre « roman » disparaît.
/// Un titre corrigé à la main ne bouge pas. Renvoie les titres corrigés.
pub fn fix_genre_titles(conn: &Connection) -> Result<Vec<String>> {
    let eds: Vec<(String, String, Option<String>, String)> = conn
        .prepare("SELECT id, title, subtitle, locked FROM edition WHERE deleted_at IS NULL")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut done = Vec::new();
    for (id, title, subtitle, locked) in eds {
        let locked: Vec<String> = serde_json::from_str(&locked).unwrap_or_default();
        let now = db::now_ms();
        if subtitle.as_deref().is_some_and(bnf::is_genre) && !locked.iter().any(|f| f == "subtitle") {
            conn.execute("UPDATE edition SET subtitle = NULL, updated_at = ?2 WHERE id = ?1", rusqlite::params![id, now])?;
        }
        if !bnf::is_genre(&title) || locked.iter().any(|f| f == "title") {
            continue;
        }
        let series: Option<(String, String)> = conn
            .query_row(
                "SELECT s.name, en.id FROM series_entry_edition l JOIN series_entry en ON en.id = l.entry_id AND en.deleted_at IS NULL
                   JOIN series s ON s.id = en.series_id AND s.deleted_at IS NULL
                  WHERE l.edition_id = ?1 AND l.deleted_at IS NULL LIMIT 1",
                [&id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let Some((name, entry)) = series else { continue };
        conn.execute("UPDATE edition SET title = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![id, name, now])?;
        let entry_title: Option<String> = conn.query_row("SELECT title FROM series_entry WHERE id = ?1", [&entry], |r| r.get(0))?;
        if entry_title.as_deref().is_none_or(bnf::is_genre) {
            conn.execute("UPDATE series_entry SET title = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![entry, name, now])?;
        }
        done.push(name);
    }
    Ok(done)
}

/// Série qui commence au T.2 : la BnF ne numérote souvent pas le premier volume, publié avant qu'on sache qu'il
/// y aurait une suite. Le seul livre sans numéro de la série (ni intégrale ni hors-série), paru au plus tard avec le
/// T.2, devient le T.1. Renvoie les titres numérotés.
pub fn number_first_volume(conn: &Connection) -> Result<Vec<String>> {
    let candidates: Vec<(String, String, String)> = conn
        .prepare(
            "SELECT s.id, e.id, COALESCE(e.title, '') FROM series s
               JOIN series_entry e ON e.series_id = s.id AND e.deleted_at IS NULL AND e.out_of_numbering = 1 AND e.number IS NULL
              WHERE s.deleted_at IS NULL
                AND NOT EXISTS (SELECT 1 FROM series_entry r WHERE r.series_id = s.id AND r.deleted_at IS NULL AND r.out_of_numbering = 0 AND r.number = '1')
                AND EXISTS (SELECT 1 FROM series_entry r WHERE r.series_id = s.id AND r.deleted_at IS NULL AND r.out_of_numbering = 0 AND r.number = '2')
                AND (SELECT count(*) FROM series_entry o WHERE o.series_id = s.id AND o.deleted_at IS NULL AND o.out_of_numbering = 1 AND o.number IS NULL) = 1",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut done = Vec::new();
    for (sid, entry, title) in candidates {
        let year = |entry_sql: &str, arg: &str| -> Result<Option<String>> {
            Ok(conn.query_row(
                &format!(
                    "SELECT min(substr(ed.published, 1, 4)) FROM series_entry_edition l JOIN edition ed ON ed.id = l.edition_id
                      WHERE l.deleted_at IS NULL AND ed.deleted_at IS NULL AND ed.published IS NOT NULL AND l.entry_id = ({entry_sql})"
                ),
                [arg],
                |r| r.get(0),
            )?)
        };
        let titles: Vec<String> = conn
            .prepare("SELECT ed.title FROM series_entry_edition l JOIN edition ed ON ed.id = l.edition_id WHERE l.entry_id = ?1 AND l.deleted_at IS NULL")?
            .query_map([&entry], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        if titles.is_empty() || titles.iter().chain([&title]).any(|t| says_integrale(t) || db::name_key(t).split(' ').any(|w| w == "hs" || w == "serie")) {
            continue;
        }
        let first = year("?1", &entry)?;
        let second = year("SELECT id FROM series_entry WHERE series_id = ?1 AND out_of_numbering = 0 AND number = '2' AND deleted_at IS NULL", &sid)?;
        if !matches!((&first, &second), (Some(a), Some(b)) if a <= b) {
            continue;
        }
        conn.execute(
            "UPDATE series_entry SET number = '1', sort_key = 1, out_of_numbering = 0, updated_at = ?2 WHERE id = ?1",
            rusqlite::params![entry, db::now_ms()],
        )?;
        done.push(if title.is_empty() { titles[0].clone() } else { title });
    }
    // Série sans aucun tome numéroté dont le seul livre sans numéro porte son nom : c'est le premier tome
    // (le roman qui a donné son nom à la série). Les autres tomes, s'ils existent, arriveront numérotés après lui.
    let eponymous: Vec<(String, String, String)> = conn
        .prepare(
            "SELECT e.id, s.name, COALESCE(e.title, '') FROM series s
               JOIN series_entry e ON e.series_id = s.id AND e.deleted_at IS NULL AND e.out_of_numbering = 1 AND e.number IS NULL
              WHERE s.deleted_at IS NULL
                AND NOT EXISTS (SELECT 1 FROM series_entry r WHERE r.series_id = s.id AND r.deleted_at IS NULL AND r.out_of_numbering = 0)
                AND (SELECT count(*) FROM series_entry o WHERE o.series_id = s.id AND o.deleted_at IS NULL AND o.out_of_numbering = 1) = 1",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (entry, name, title) in eponymous {
        let titles: Vec<String> = conn
            .prepare("SELECT ed.title FROM series_entry_edition l JOIN edition ed ON ed.id = l.edition_id WHERE l.entry_id = ?1 AND l.deleted_at IS NULL")?
            .query_map([&entry], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let key = db::name_key(&name);
        if titles.is_empty() || !titles.iter().chain([&title]).all(|t| db::name_key(t) == key) {
            continue;
        }
        conn.execute(
            "UPDATE series_entry SET number = '1', sort_key = 1, out_of_numbering = 0, updated_at = ?2 WHERE id = ?1",
            rusqlite::params![entry, db::now_ms()],
        )?;
        done.push(name);
    }
    Ok(done)
}

/// Réparation des rangements faits avant ces règles : un livre rangé seul sur un tome, ou sur un tome hors
/// numérotation « 1-3 », est replacé selon `entries_for`. Un tome hors numérotation vidé est supprimé.
/// Renvoie les titres déplacés.
pub fn relink_by_title(conn: &Connection) -> Result<Vec<String>> {
    let rows: Vec<(String, String, String, String, String, bool, String)> = conn
        .prepare(
            "SELECT l.id, ed.id, en.id, en.series_id, en.number, en.out_of_numbering, ed.title
               FROM series_entry_edition l
               JOIN series_entry en ON en.id = l.entry_id AND en.deleted_at IS NULL AND en.number IS NOT NULL
               JOIN edition ed ON ed.id = l.edition_id AND ed.deleted_at IS NULL
              WHERE l.deleted_at IS NULL
                AND (SELECT count(*) FROM series_entry_edition l2 JOIN series_entry e2 ON e2.id = l2.entry_id
                      WHERE l2.edition_id = ed.id AND l2.deleted_at IS NULL AND e2.series_id = en.series_id AND e2.deleted_at IS NULL) = 1",
        )?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get::<_, i64>(5)? == 1, r.get(6)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut moved = Vec::new();
    for (link, ed, entry, sid, number, oon, title) in rows {
        let is_range = oon && range(&number).is_some();
        if oon && !is_range {
            continue; // HS, « Intégrale 2 » : rien à revoir
        }
        let pages: Option<i64> = conn.query_row("SELECT pages FROM edition WHERE id = ?1", [&ed], |r| r.get(0))?;
        let target = match placed_by_title(conn, &sid, Some(&number), &title, pages)? {
            Some(v) => v,
            None if is_range => entries_for(conn, &sid, Some(&number), &title, pages)?,
            None => continue,
        };
        if target == [entry.clone()] {
            continue;
        }
        let now = db::now_ms();
        conn.execute("UPDATE series_entry_edition SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1", rusqlite::params![link, now])?;
        for e in &target {
            db::link_entry_edition(conn, e, &ed)?;
            conn.execute(
                "UPDATE series_entry_edition SET deleted_at = NULL, updated_at = ?3 WHERE entry_id = ?1 AND edition_id = ?2 AND deleted_at IS NOT NULL",
                rusqlite::params![e, ed, now],
            )?;
        }
        conn.execute(
            "UPDATE series_entry SET deleted_at = ?2, updated_at = ?2
              WHERE id = ?1 AND out_of_numbering = 1 AND deleted_at IS NULL
                AND NOT EXISTS (SELECT 1 FROM series_entry_edition l WHERE l.entry_id = series_entry.id AND l.deleted_at IS NULL)",
            rusqlite::params![entry, now],
        )?;
        moved.push(title);
    }
    Ok(moved)
}

impl Resolver {
    /// Résout un ISBN-13. Renvoie l'id de l'édition, ou None si aucune source ne le connaît.
    pub async fn resolve(&self, database: &db::Db, isbn13: &str) -> Result<Option<String>> {
        let isbn = isbn13.to_string();
        let cached = with_db(database, move |c| {
            Ok(c.query_row(
                "SELECT id, fetched_at IS NOT NULL FROM edition WHERE isbn13 = ?1",
                [&isbn],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?)),
            )
            .optional()?)
        })
        .await?;
        if let Some((id, true)) = cached {
            return Ok(Some(id));
        }

        let bnf = bnf::Client::new(self.http.clone());
        let (n, g, o) = tokio::join!(
            bnf.by_isbn(isbn13),
            sources::google_books(&self.http, isbn13),
            sources::open_library(&self.http, isbn13)
        );
        let n = n.inspect_err(|e| tracing::warn!("BnF {isbn13} : {e:#}")).ok().flatten();
        let g = g.inspect_err(|e| tracing::warn!("Google Books {isbn13} : {e:#}")).ok().flatten();
        let o = o.inspect_err(|e| tracing::warn!("Open Library {isbn13} : {e:#}")).ok().flatten();
        if n.is_none() && g.is_none() && o.is_none() {
            return Ok(cached.map(|(id, _)| id));
        }
        let merged = merge(n.as_ref(), g.as_ref(), o.as_ref());
        let isbn = isbn13.to_string();
        let id = with_db(database, move |c| {
            let tx = c.transaction()?;
            let id = upsert_edition(&tx, &isbn, &merged, true)?;
            attach_by_title(&tx, &id)?;
            align_type(&tx, &id)?;
            tx.commit()?;
            Ok(id)
        })
        .await?;
        self.fetch_cover(database, &id).await;
        Ok(Some(id))
    }

    /// Copie locale de la couverture, pour qu'elle reste visible hors ligne et sans dépendre des sources.
    pub async fn fetch_cover(&self, database: &db::Db, edition_id: &str) -> CoverResult {
        self.fetch_cover_paced(database, edition_id, std::time::Duration::ZERO).await
    }

    /// Essaie Open Library (par ISBN, sans limite de débit gênante) puis l'URL connue (la BnF le plus souvent),
    /// en attendant `pace` avant tout appel à la BnF.
    pub async fn fetch_cover_paced(&self, database: &db::Db, edition_id: &str, pace: std::time::Duration) -> CoverResult {
        let eid = edition_id.to_string();
        let Ok(Some((url, isbn13, key))) = with_db(database, move |c| {
            Ok(c.query_row(
                "SELECT cover_url, isbn13, COALESCE(isbn13, id) FROM edition
                 WHERE id = ?1 AND cover_path IS NULL AND (cover_url IS NOT NULL OR isbn13 IS NOT NULL)",
                [&eid],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?)),
            )
            .optional()?)
        })
        .await
        else {
            return CoverResult::Missing;
        };
        let mut candidates: Vec<String> = Vec::new();
        if let Some(i) = &isbn13 {
            // Images des libraires indépendants (Place des Libraires, données Tite-Live) : la meilleure couverture
            // des BD françaises ; un ISBN inconnu y rend une petite vignette PNG, écartée par shrink().
            candidates.push(format!("https://images.epagine.fr/{}/{i}_1_75.jpg", &i[i.len() - 3..]));
            candidates.push(format!("https://covers.openlibrary.org/b/isbn/{i}-L.jpg?default=false"));
        }
        if let Some(u) = url.filter(|u| !candidates.contains(u)) {
            candidates.push(u);
        }
        let mut unreachable = false;
        for url in candidates {
            if url.contains("bnf.fr") && !pace.is_zero() {
                tokio::time::sleep(pace).await;
            } else if !pace.is_zero() {
                // Les autres sources tolèrent bien plus, mais on reste poli.
                tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            }
            let key = key.clone();
            let result: Result<String> = async {
                let bytes = self.http.get(&url).send().await?.error_for_status()?.bytes().await?;
                anyhow::ensure!(bytes.len() > 1000, "couverture vide");
                // Réduite à 480 px de haut : assez pour un écran Retina, assez léger pour tout garder hors ligne.
                let small = tokio::task::spawn_blocking(move || shrink(&bytes)).await??;
                tokio::fs::create_dir_all(&self.covers_dir).await?;
                let name = format!("{key}.jpg");
                tokio::fs::write(self.covers_dir.join(&name), &small).await?;
                Ok(name)
            }
            .await;
            match result {
                Ok(name) => {
                    let eid = edition_id.to_string();
                    let _ = with_db(database, move |c| {
                        c.execute(
                            "UPDATE edition SET cover_path = ?2, updated_at = ?3 WHERE id = ?1",
                            rusqlite::params![eid, name, db::now_ms()],
                        )?;
                        Ok(())
                    })
                    .await;
                    return CoverResult::Saved;
                }
                // Panne réseau ou refus de connexion : rien à retenir, on réessaiera.
                Err(e) if e.downcast_ref::<reqwest::Error>().is_some_and(|r| r.is_connect() || r.is_timeout() || r.is_request()) => {
                    tracing::warn!("couverture {url} : {e:#}");
                    unreachable = true;
                }
                Err(e) => tracing::debug!("couverture {url} : {e:#}"),
            }
        }
        if unreachable {
            return CoverResult::Unreachable;
        }
        let eid = edition_id.to_string();
        let _ = with_db(database, move |c| {
            c.execute("UPDATE edition SET cover_checked_at = ?2 WHERE id = ?1", rusqlite::params![eid, db::now_ms()])?;
            Ok(())
        })
        .await;
        CoverResult::Missing
    }

    /// Cherche les couvertures manquantes, une à la fois, avec `pace` entre deux appels à la BnF.
    /// La BnF coupe toute l'adresse IP (la prod comprise) au-delà d'un très petit débit : à la première
    /// panne réseau, on s'arrête (Err) et l'appelant attend avant de reprendre. Les livres possédés passent d'abord.
    /// Les éditions déjà essayées depuis moins de `retry_days` jours sont sautées. Renvoie (essayées, trouvées).
    pub async fn fill_covers(&self, database: &db::Db, retry_days: i64, pace: std::time::Duration, limit: usize) -> Result<(usize, usize)> {
        let since = db::now_ms() - retry_days * 86_400_000;
        let todo: Vec<(String, String, Option<String>)> = with_db(database, move |c| {
            let mut q = c.prepare(
                "SELECT id, isbn13, cover_url FROM edition
                 WHERE deleted_at IS NULL AND isbn13 IS NOT NULL AND cover_path IS NULL
                   AND (cover_checked_at IS NULL OR cover_checked_at < ?1)
                 ORDER BY EXISTS (SELECT 1 FROM copy WHERE copy.edition_id = edition.id AND copy.deleted_at IS NULL) DESC,
                          -- Puis les autres éditions des tomes possédés : les exemplaires importés sans ISBN leur empruntent leur couverture.
                          EXISTS (SELECT 1 FROM series_entry_edition l
                                    JOIN series_entry_edition l2 ON l2.entry_id = l.entry_id AND l2.deleted_at IS NULL
                                    JOIN copy c2 ON c2.edition_id = l2.edition_id AND c2.deleted_at IS NULL
                                   WHERE l.edition_id = edition.id AND l.deleted_at IS NULL
                                     -- … sauf si ce tome a déjà une couverture par une autre de ses éditions.
                                     AND NOT EXISTS (SELECT 1 FROM series_entry_edition l3 JOIN edition e3 ON e3.id = l3.edition_id
                                                      WHERE l3.entry_id = l.entry_id AND l3.deleted_at IS NULL AND e3.cover_path IS NOT NULL)) DESC,
                          cover_url IS NULL, created_at
                 LIMIT ?2",
            )?;
            let rows = q.query_map(rusqlite::params![since, limit as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            Ok(rows.collect::<rusqlite::Result<_>>()?)
        })
        .await?;
        let (mut tried, mut found) = (0, 0);
        for (id, isbn, url) in todo {
            tried += 1;
            // Fichier déjà là (copié d'une autre instance) : rien à demander à personne.
            let name = format!("{isbn}.jpg");
            if self.covers_dir.join(&name).exists() {
                let eid = id.clone();
                with_db(database, move |c| {
                    c.execute("UPDATE edition SET cover_path = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![eid, name, db::now_ms()])?;
                    Ok(())
                })
                .await?;
                found += 1;
                continue;
            }
            // Open Library d'abord : gratuit pour la BnF, qui coupe l'IP au moindre excès.
            match self.fetch_cover_paced(database, &id, pace).await {
                CoverResult::Saved => {
                    found += 1;
                    continue;
                }
                CoverResult::Unreachable if url.is_some() => anyhow::bail!("source de couverture injoignable, on arrête là"),
                _ if url.is_some() => continue,
                _ => {}
            }
            // Pas d'URL connue : on demande l'ARK à la BnF, puis on retente avec sa couverture.
            tokio::time::sleep(pace).await;
            let ark = bnf::Client::new(self.http.clone()).by_isbn(&isbn).await.context("BnF injoignable")?.and_then(|n| n.ark);
            let Some(u) = ark.as_deref().map(bnf::cover_url) else { continue };
            let eid = id.clone();
            with_db(database, move |c| {
                c.execute("UPDATE edition SET cover_url = ?2 WHERE id = ?1", rusqlite::params![eid, u])?;
                Ok(())
            })
            .await?;
            match self.fetch_cover_paced(database, &id, pace).await {
                CoverResult::Saved => found += 1,
                CoverResult::Unreachable => anyhow::bail!("source de couverture injoignable, on arrête là"),
                CoverResult::Missing => {}
            }
        }
        Ok((tried, found))
    }

    /// Tâche de fond du serveur : une couverture toutes les `pace`, une heure de pause si la BnF refuse,
    /// six heures quand il n'y a plus rien à chercher.
    /// Couvertures possibles d'un livre, à choisir à la main : un poche réimprimé garde son ISBN et change de
    /// couverture, aucune source ne sait laquelle on a. (source, adresse) ; les images absentes sont écartées par
    /// l'appli, qui les charge elle-même.
    pub async fn cover_candidates(&self, database: &db::Db, edition_id: &str) -> Result<Vec<(String, String)>> {
        let eid = edition_id.to_string();
        let (isbn, url): (Option<String>, Option<String>) =
            with_db(database, move |c| Ok(c.query_row("SELECT isbn13, cover_url FROM edition WHERE id = ?1", [&eid], |r| Ok((r.get(0)?, r.get(1)?)))?)).await?;
        let mut out: Vec<(String, String)> = Vec::new();
        if let Some(i) = &isbn {
            out.push(("Place des Libraires".into(), format!("https://images.epagine.fr/{}/{i}_1_75.jpg", &i[i.len() - 3..])));
            out.push(("Open Library".into(), format!("https://covers.openlibrary.org/b/isbn/{i}-L.jpg?default=false")));
            if let Ok(Some(g)) = sources::google_books(&self.http, i).await
                && let Some(u) = g.cover_url {
                    out.push(("Google Livres".into(), u));
                }
        }
        if let Some(u) = url {
            let source = if u.contains("bnf.fr") { "BnF" } else if u.contains("google") { "Google Livres" } else { "Open Library" };
            if !out.iter().any(|(_, x)| *x == u) {
                out.push((source.into(), u));
            }
        }
        Ok(out)
    }

    /// Couverture choisie à la main (une source ou une photo) : enregistrée sous un nom neuf (les appareils ne
    /// gardent pas l'ancienne en cache) et verrouillée : aucune source ne la remplacera.
    pub async fn save_cover(&self, database: &db::Db, edition_id: &str, bytes: Vec<u8>) -> Result<String> {
        let eid = edition_id.to_string();
        let key: String = with_db(database, move |c| {
            c.query_row("SELECT COALESCE(isbn13, id) FROM edition WHERE id = ?1", [&eid], |r| r.get(0)).optional()?.ok_or_else(|| crate::auth::refused("livre inconnu"))
        })
        .await?;
        let small = tokio::task::spawn_blocking(move || shrink(&bytes)).await??;
        tokio::fs::create_dir_all(&self.covers_dir).await?;
        let name = format!("{key}-{}.jpg", db::now_ms());
        tokio::fs::write(self.covers_dir.join(&name), &small).await?;
        let (eid, n) = (edition_id.to_string(), name.clone());
        with_db(database, move |c| {
            let locked: String = c.query_row("SELECT locked FROM edition WHERE id = ?1", [&eid], |r| r.get(0))?;
            let mut locked: Vec<String> = serde_json::from_str(&locked).unwrap_or_default();
            if !locked.iter().any(|f| f == "cover") {
                locked.push("cover".into());
            }
            c.execute(
                "UPDATE edition SET cover_path = ?2, locked = ?3, updated_at = ?4 WHERE id = ?1",
                rusqlite::params![eid, n, serde_json::to_string(&locked)?, db::now_ms()],
            )?;
            Ok(())
        })
        .await?;
        Ok(name)
    }

    /// Livres possédés sans aucun prix : une recherche à la BnF (prix en euros ou en francs) puis chez Google
    /// (prix en euros) ; à défaut, livre épuisé, le prix neuf de son édition actuelle chez Les Libraires (marqué
    /// « edition_actuelle » : c'est ce que coûterait le remplacer). Chaque recherche une seule fois par livre,
    /// `pace` entre deux. Renvoie le nombre de prix trouvés.
    pub async fn fill_missing_prices(&self, database: &db::Db, pace: std::time::Duration) -> Result<usize> {
        // (édition, ISBN, titre, premier auteur, prix déjà cherché, éditeur)
        type Todo = (String, String, String, Option<String>, bool, Option<String>);
        let todo: Vec<Todo> = with_db(database, |c| {
            Ok(c.prepare(
                "SELECT DISTINCT e.id, e.isbn13, e.title,
                        (SELECT p.name FROM edition_contributor ec JOIN contributor p ON p.id = ec.contributor_id
                          WHERE ec.edition_id = e.id AND ec.deleted_at IS NULL AND ec.role <> 'traduction' ORDER BY ec.position LIMIT 1),
                        json_extract(e.sources, '$.price_checked') IS NOT NULL, e.publisher
                   FROM edition e JOIN copy k ON k.edition_id = e.id AND k.deleted_at IS NULL
                  WHERE e.deleted_at IS NULL AND e.isbn13 LIKE '97%' AND e.price_cents IS NULL AND COALESCE(e.current_price_cents, 0) = 0
                    AND (json_extract(e.sources, '$.price_checked') IS NULL OR json_extract(e.sources, '$.estimate_checked') IS NULL)
                  LIMIT 20",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
            .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
        let mut found = 0;
        for (id, isbn, title, author, checked, publisher) in todo {
            tokio::time::sleep(pace).await;
            let mut price: Option<(i64, &str, Option<String>)> = None;
            if !checked {
                match bnf::Client::new(self.http.clone()).by_isbn(&isbn).await {
                    Ok(n) => price = n.and_then(|n| n.price_cents).map(|p| (p, "bnf", None)),
                    Err(e) => {
                        tracing::warn!("prix manquant {isbn}, BnF : {e:#} ; reprise au prochain démarrage");
                        return Ok(found);
                    }
                }
                if price.is_none() {
                    price = sources::google_books(&self.http, &isbn).await.ok().flatten().and_then(|g| g.price_cents).map(|p| (p, "google", None));
                }
            }
            if price.is_none() {
                match crate::libraires::current_edition_price(&self.http, &title, author.as_deref(), publisher.as_deref(), std::time::Duration::from_secs(2)).await {
                    Ok(Some((p, from))) => price = Some((p, "edition_actuelle", Some(from))),
                    Ok(None) => {}
                    Err(e) => tracing::warn!("prix de l'édition actuelle de « {title} » : {e:#}"),
                }
            }
            found += price.is_some() as usize;
            with_db(database, move |c| {
                let (srcs, locked): (String, String) = c.query_row("SELECT sources, locked FROM edition WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                let mut srcs = serde_json::from_str::<Map<String, Value>>(&srcs).unwrap_or_default();
                srcs.insert("price_checked".into(), Value::from(db::now_ms()));
                srcs.insert("estimate_checked".into(), Value::from(db::now_ms()));
                let locked = serde_json::from_str::<Vec<String>>(&locked).unwrap_or_default().iter().any(|f| f == "price_cents");
                if let (Some((p, src, from)), false) = (price, locked) {
                    srcs.insert("price_cents".into(), Value::from(src));
                    if let Some(f) = from.filter(|f| !f.is_empty()) {
                        srcs.insert("price_from".into(), Value::from(f));
                    }
                    c.execute("UPDATE edition SET price_cents = ?2, updated_at = ?3 WHERE id = ?1 AND price_cents IS NULL", rusqlite::params![id, p, db::now_ms()])?;
                }
                c.execute("UPDATE edition SET sources = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![id, serde_json::to_string(&srcs)?, db::now_ms()])?;
                Ok(())
            })
            .await?;
        }
        Ok(found)
    }

    /// Fiches de livres possédés jamais complétées par Google (résolues avant la clé, ou par Open Library seul) :
    /// une requête chacune, une seule fois ; seuls les champs vides se remplissent, jamais un champ verrouillé.
    /// Les auteurs aussi, si la fiche n'en a aucun. Renvoie le nombre de fiches complétées.
    pub async fn complete_from_google(&self, database: &db::Db, pace: std::time::Duration) -> Result<usize> {
        let todo: Vec<(String, String)> = with_db(database, |c| {
            Ok(c.prepare(
                "SELECT DISTINCT e.id, e.isbn13 FROM edition e JOIN copy k ON k.edition_id = e.id AND k.deleted_at IS NULL
                  WHERE e.deleted_at IS NULL AND e.isbn13 LIKE '97%'
                    AND json_extract(e.sources, '$.google_checked') IS NULL
                    AND (e.publisher IS NULL OR e.description IS NULL OR e.pages IS NULL OR e.pages = 0
                         OR NOT EXISTS (SELECT 1 FROM edition_contributor ec WHERE ec.edition_id = e.id AND ec.deleted_at IS NULL))
                  LIMIT 200",
            )?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
        })
        .await?;
        let mut done = 0;
        for (id, isbn) in todo {
            tokio::time::sleep(pace).await;
            let g = match sources::google_books(&self.http, &isbn).await {
                Ok(g) => g,
                Err(e) => {
                    tracing::warn!("fiches à compléter, Google : {e:#} ; reprise au prochain démarrage");
                    return Ok(done);
                }
            };
            let changed = with_db(database, move |c| {
                let (srcs, locked): (String, String) = c.query_row("SELECT sources, locked FROM edition WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?)))?;
                let mut srcs = serde_json::from_str::<Map<String, Value>>(&srcs).unwrap_or_default();
                let locked = serde_json::from_str::<Vec<String>>(&locked).unwrap_or_default();
                srcs.insert("google_checked".into(), Value::from(db::now_ms()));
                let mut n = 0;
                if let Some(g) = &g {
                    let fields: [(&str, Option<Value>); 5] = [
                        ("publisher", g.publisher.clone().map(Value::from)),
                        ("description", g.description.clone().map(Value::from)),
                        ("pages", g.pages.filter(|p| *p > 0).map(Value::from)),
                        ("published", g.published.clone().map(Value::from)),
                        ("price_cents", g.price_cents.map(Value::from)),
                    ];
                    for (f, v) in fields {
                        let Some(v) = v else { continue };
                        if locked.iter().any(|l| l == f) {
                            continue;
                        }
                        let empty = format!("({f} IS NULL OR {f} = '' OR {f} = 0)");
                        let sql = format!("UPDATE edition SET {f} = ?2, updated_at = ?3 WHERE id = ?1 AND {empty}");
                        let bind = match v {
                            Value::String(t) => rusqlite::types::Value::Text(t),
                            Value::Number(n) => rusqlite::types::Value::Integer(n.as_i64().unwrap_or_default()),
                            _ => continue,
                        };
                        if c.execute(&sql, rusqlite::params![id, bind, db::now_ms()])? > 0 {
                            srcs.insert(f.into(), Value::from("google"));
                            n += 1;
                        }
                    }
                    let no_author: bool = c.query_row(
                        "SELECT NOT EXISTS (SELECT 1 FROM edition_contributor WHERE edition_id = ?1 AND deleted_at IS NULL)",
                        [&id],
                        |r| r.get(0),
                    )?;
                    if no_author && !g.authors.is_empty() {
                        for (i, a) in g.authors.iter().enumerate() {
                            let cid = db::ensure_contributor(c, a)?;
                            c.execute(
                                "INSERT INTO edition_contributor (id, edition_id, contributor_id, role, position, created_at, updated_at) VALUES (?1, ?2, ?3, 'auteur', ?4, ?5, ?5)",
                                rusqlite::params![db::new_id(), id, cid, i as i64, db::now_ms()],
                            )?;
                        }
                        n += 1;
                    }
                }
                c.execute("UPDATE edition SET sources = ?2 WHERE id = ?1", rusqlite::params![id, serde_json::to_string(&srcs)?])?;
                Ok(n)
            })
            .await?;
            done += (changed > 0) as usize;
        }
        Ok(done)
    }

    pub async fn cover_trickle(self, database: db::Db, pace: std::time::Duration) {
        loop {
            let pause = match self.fill_covers(&database, 30, pace, 200).await {
                // Rien à faire : un coup d’œil à la base seulement, pour voir vite les fiches ajoutées entre-temps.
                Ok((0, _)) => 600,
                Ok((tried, found)) => {
                    tracing::info!("couvertures : {found} trouvées sur {tried} essayées");
                    60
                }
                Err(e) => {
                    tracing::warn!("couvertures : {e:#} ; reprise dans une heure");
                    3600
                }
            };
            tokio::time::sleep(std::time::Duration::from_secs(pause)).await;
        }
    }
}

pub enum CoverResult {
    Saved,
    Missing,
    Unreachable,
}

/// Largeur des miniatures servies sous /vignettes/ : de quoi remplir une carte (128 px CSS) sur un écran 2x.
pub const THUMB_WIDTH: u32 = 280;

/// Miniature d'une couverture, fabriquée à la première demande puis gardée dans covers/vignettes/.
/// Refaite si la couverture a été remplacée depuis. `None` : pas de couverture de ce nom.
pub fn thumbnail(covers_dir: &std::path::Path, name: &str) -> Result<Option<Vec<u8>>> {
    // Un simple nom de fichier : jamais de chemin qui sortirait du dossier.
    if name.is_empty() || name.starts_with('.') || name.contains(['/', '\\']) {
        return Ok(None);
    }
    let src = covers_dir.join(name);
    let Ok(src_meta) = std::fs::metadata(&src) else { return Ok(None) };
    let dir = covers_dir.join("vignettes");
    let dst = dir.join(name);
    if let (Ok(m), Ok(src_time)) = (std::fs::metadata(&dst), src_meta.modified())
        && m.modified().map(|t| t >= src_time).unwrap_or(false) {
            return Ok(Some(std::fs::read(&dst)?));
        }
    let img = image::open(&src)?;
    let img = if img.width() > THUMB_WIDTH { img.resize(THUMB_WIDTH, 10_000, image::imageops::FilterType::Triangle) } else { img };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 78).encode_image(&img.to_rgb8())?;
    std::fs::create_dir_all(&dir)?;
    let tmp = dir.join(format!(".{name}.tmp"));
    std::fs::write(&tmp, &out)?;
    std::fs::rename(&tmp, &dst)?;
    Ok(Some(out))
}

/// Réduit une image à 480 px de haut au plus et la réencode en JPEG.
/// Adresse d'image qu'on accepte d'aller chercher pour une couverture choisie : les sources connues seulement.
pub fn cover_host_allowed(url: &str) -> bool {
    let Ok(u) = reqwest::Url::parse(url) else { return false };
    u.scheme() == "https"
        && matches!(u.host_str(), Some("images.epagine.fr" | "covers.openlibrary.org" | "catalogue.bnf.fr" | "books.google.com" | "books.googleusercontent.com"))
}

/// Un fichier qui n'est pas une image, ou trop petite, est un refus (400) qui dit quoi faire, pas une erreur du serveur.
fn shrink(bytes: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory(bytes).map_err(|e| {
        tracing::info!("image illisible : {e}");
        crate::auth::refused("ce fichier n’est pas une image lisible (JPEG, PNG ou WebP)")
    })?;
    // Vignettes « image non disponible » des sources : trop petites pour être une vraie couverture.
    if img.width() < 200 || img.height() < 250 {
        return Err(crate::auth::refused(&format!("image trop petite pour une couverture ({} × {} pixels ; 200 × 250 au moins)", img.width(), img.height())));
    }
    let img = if img.height() > 480 { img.resize(10_000, 480, image::imageops::FilterType::Lanczos3) } else { img };
    let mut out = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 82).encode_image(&img.to_rgb8())?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    /// Album pour enfants : éditeur jeunesse ou public 0-5 ans, illustré et mince. Un roman jeunesse épais reste
    /// un roman, une BD d'éditeur de BD reste une BD.
    #[test]
    fn youth_album_guessed() {
        let n = |publisher: &str, pages: i64, audience: &str| bnf::Notice {
            publisher: Some(publisher.into()),
            pages: Some(pages),
            illustrated: true,
            audience: Some(audience.into()).filter(|a: &String| !a.is_empty()),
            ..Default::default()
        };
        assert_eq!(guess_type(&n("L'École des loisirs", 32, "")), "jeunesse");
        assert_eq!(guess_type(&n("Les Éditions Quelconques", 24, "b")), "jeunesse");
        assert_eq!(guess_type(&n("Gallimard-Jeunesse", 400, "c")), "livre_illustre");
        assert_eq!(guess_type(&n("Dargaud", 48, "m")), "bd");
    }

    #[test]
    fn type_from_google_categories() {
        let g = |cats: &[&str], publ: &str, pages: Option<i64>| sources::Partial {
            categories: cats.iter().map(|c| c.to_string()).collect(),
            publisher: Some(publ.into()),
            pages,
            ..Default::default()
        };
        assert_eq!(type_from_google(&g(&["Juvenile Fiction"], "Bayard", Some(18))), Some("jeunesse"));
        assert_eq!(type_from_google(&g(&[], "Bayard Jeunesse", Some(24))), Some("jeunesse"));
        assert_eq!(type_from_google(&g(&["Fiction"], "Pocket", Some(500))), Some("roman"));
        assert_eq!(type_from_google(&g(&["Comics & Graphic Novels"], "Dargaud", Some(48))), Some("bd"));
        assert_eq!(type_from_google(&g(&["Juvenile Nonfiction"], "Gallimard", Some(300))), None);
    }

    /// La BnF dit « Gideon Falls », tome 2 ; Google dit « Gideon Falls Intégrale Volume 2 » : c'est une intégrale.
    #[test]
    fn integrale_seen_by_google() {
        let n = bnf::Notice {
            title: "Gideon Falls".into(),
            series: Some(bnf::SeriesRef { title: "Gideon Falls".into(), number: Some("2".into()), bnf_id: None }),
            ..Default::default()
        };
        let g = sources::Partial { title: Some("Gideon Falls Intégrale Volume 2".into()), ..Default::default() };
        let m = merge(Some(&n), Some(&g), None);
        assert_eq!(m.series.unwrap().number.as_deref(), Some("Intégrale 2"));
        assert_eq!(m.fields.iter().find(|(f, _, _)| *f == "title").unwrap().1, "Gideon Falls Intégrale Volume 2");
        // Un vrai tome 2 : rien ne change.
        let g2 = sources::Partial { title: Some("Péché originel".into()), ..Default::default() };
        assert_eq!(merge(Some(&n), Some(&g2), None).series.unwrap().number.as_deref(), Some("2"));
    }

    /// Un poche classé « livre illustré » par devinette prend le type « roman » de ses voisins de série.
    #[test]
    fn guessed_type_follows_series() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        db::declare_user(&c, "alice", "Alice").unwrap();
        let s = db::ensure_series(&c, "Le cycle de Dune", "roman").unwrap();
        let mut ids = Vec::new();
        for (n, ty, src) in [("1", "roman", "bnf"), ("2", "roman", "devine"), ("3", "livre_illustre", "devine"), ("4", "bd", "manuel")] {
            let e = db::ensure_entry(&c, &s, Some(n), None, false).unwrap();
            let ed = db::new_id();
            c.execute(
                "INSERT INTO edition (id, title, book_type, sources, created_at, updated_at) VALUES (?1, 'Dune', ?2, ?3, 0, 0)",
                rusqlite::params![ed, ty, format!("{{\"book_type\":\"{src}\"}}")],
            )
            .unwrap();
            db::link_entry_edition(&c, &e, &ed).unwrap();
            c.execute("INSERT INTO copy (id, edition_id, owner, status, created_at, updated_at) VALUES (?1, ?2, 'alice', 'possede', 0, 0)", [db::new_id(), ed.clone()]).unwrap();
            ids.push(ed);
        }
        assert!(align_type(&c, &ids[2]).unwrap());
        let ty: String = c.query_row("SELECT book_type FROM edition WHERE id = ?1", [&ids[2]], |r| r.get(0)).unwrap();
        assert_eq!(ty, "roman");
        assert!(!align_type(&c, &ids[3]).unwrap(), "corrigé à la main : ne bouge pas");
        assert!(!align_type(&c, &ids[0]).unwrap(), "type donné par la BnF : ne bouge pas");
        // Deux voisins « autre » ne font pas une majorité.
        let s2 = db::ensure_series(&c, "Seigneur des anneaux", "roman").unwrap();
        let mut eds = Vec::new();
        for (n, ty) in [("1", "livre_illustre"), ("2", "autre"), ("3", "autre")] {
            let e = db::ensure_entry(&c, &s2, Some(n), None, false).unwrap();
            let ed = db::new_id();
            c.execute("INSERT INTO edition (id, title, book_type, sources, created_at, updated_at) VALUES (?1, 'x', ?2, '{\"book_type\":\"devine\"}', 0, 0)", rusqlite::params![ed, ty]).unwrap();
            db::link_entry_edition(&c, &e, &ed).unwrap();
            c.execute("INSERT INTO copy (id, edition_id, owner, status, created_at, updated_at) VALUES (?1, ?2, 'alice', 'possede', 0, 0)", [db::new_id(), ed.clone()]).unwrap();
            eds.push(ed);
        }
        assert!(!align_type(&c, &eds[0]).unwrap());
        // Type jamais renseigné (fiche hors BnF) : suit la série aussi.
        let s3 = db::ensure_series(&c, "Une série BD", "bd").unwrap();
        let mut last = String::new();
        for (n, ty, src) in [("1", "bd", "{\"book_type\":\"bnf\"}"), ("2", "bd", "{\"book_type\":\"bnf\"}"), ("3", "autre", "{}")] {
            let e = db::ensure_entry(&c, &s3, Some(n), None, false).unwrap();
            let ed = db::new_id();
            c.execute("INSERT INTO edition (id, title, book_type, sources, created_at, updated_at) VALUES (?1, 'y', ?2, ?3, 0, 0)", rusqlite::params![ed, ty, src]).unwrap();
            db::link_entry_edition(&c, &e, &ed).unwrap();
            c.execute("INSERT INTO copy (id, edition_id, owner, status, created_at, updated_at) VALUES (?1, ?2, 'alice', 'possede', 0, 0)", [db::new_id(), ed.clone()]).unwrap();
            last = ed;
        }
        assert!(align_type(&c, &last).unwrap(), "autre sans source : prend bd");
    }

    use super::*;

    #[test]
    fn edition_sans_serie_rangee_par_son_titre() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        let ed = |isbn: &str, title: &str| {
            let id = db::new_id();
            c.execute("INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES (?1, ?2, ?3, 0, 0)", rusqlite::params![id, isbn, title]).unwrap();
            id
        };
        let s = db::ensure_series(&c, "Série A", "bd").unwrap();
        let t25 = db::ensure_entry(&c, &s, Some("25"), Some("Le Grand Fossé"), false).unwrap();
        db::ensure_entry(&c, &s, Some("3"), Some("Les jumeaux"), false).unwrap();
        let other = db::ensure_series(&c, "Série B", "bd").unwrap();
        db::ensure_entry(&c, &other, Some("1"), Some("Les Jumeaux"), false).unwrap();

        let original = ed("9782864970002", "Le grand fossé");
        assert_eq!(attach_by_title(&c, &original).unwrap(), Some(t25.clone()));
        assert_eq!(attach_by_title(&c, &original).unwrap(), None, "déjà rangée");
        let ambigu = ed("9780000000002", "Les jumeaux");
        assert_eq!(attach_by_title(&c, &ambigu).unwrap(), None, "deux séries ont ce titre");
        let court = ed("9780000000019", "Zoé");
        assert_eq!(attach_by_title(&c, &court).unwrap(), None);
    }

    /// Le livre au nom de la série, aussi épais que tous ses tomes réunis, est l'intégrale : rangé sur chacun.
    #[test]
    fn whole_series_in_one_volume() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        let ed = |isbn: &str, title: &str, pages: Option<i64>| {
            let id = db::new_id();
            c.execute(
                "INSERT INTO edition (id, isbn13, title, pages, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 0, 0)",
                rusqlite::params![id, isbn, title, pages],
            )
            .unwrap();
            id
        };
        let s = db::ensure_series(&c, "Contes perdus", "roman").unwrap();
        let mut entries = Vec::new();
        for (n, t, p) in [("1", "Premier âge", 251), ("2", "Deuxième âge", 158), ("3", "Troisième âge", 218)] {
            let e = db::ensure_entry(&c, &s, Some(n), Some(t), false).unwrap();
            db::link_entry_edition(&c, &e, &ed(&format!("97800000000{n}"), t, Some(p))).unwrap();
            entries.push(e);
        }
        let mince = ed("9780000000101", "Contes perdus", Some(300));
        assert_eq!(attach_by_title(&c, &mince).unwrap(), None, "pas plus épais qu'un tome : c'est peut-être le T.1");
        let gros = ed("9780000000118", "Les Contes perdus", Some(552));
        assert_eq!(attach_by_title(&c, &gros).unwrap(), Some(entries[0].clone()));
        let n: i64 = c.query_row("SELECT count(*) FROM series_entry_edition WHERE edition_id = ?1", [&gros], |r| r.get(0)).unwrap();
        assert_eq!(n, 3);
        let dit = ed("9780000000125", "Contes perdus - Intégrale", None);
        assert!(attach_by_title(&c, &dit).unwrap().is_some(), "le mot intégrale suffit sans pages");
    }

    /// Édition découpée en six volumes numérotés 1 à 6 (ou « 1-2 ») pour une série de trois tomes : le titre range.
    /// Un coffret « 1-3 » couvre les trois tomes.
    #[test]
    fn title_beats_number_and_range_covers() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        let s = db::ensure_series(&c, "La saga", "roman").unwrap();
        let t1 = db::ensure_entry(&c, &s, Some("1"), Some("La première partie"), false).unwrap();
        let t2 = db::ensure_entry(&c, &s, Some("2"), Some("Les deux autres"), false).unwrap();
        let t3 = db::ensure_entry(&c, &s, Some("3"), Some("Le dernier livre"), false).unwrap();
        let ed = |isbn: &str, title: &str| {
            let id = db::new_id();
            c.execute("INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES (?1, ?2, ?3, 0, 0)", rusqlite::params![id, isbn, title]).unwrap();
            id
        };
        let links = |id: &str| -> Vec<String> {
            c.prepare("SELECT entry_id FROM series_entry_edition WHERE edition_id = ?1 AND deleted_at IS NULL ORDER BY entry_id").unwrap()
                .query_map([id], |r| r.get(0)).unwrap().map(Result::unwrap).collect()
        };
        let sref = |n: &str| bnf::SeriesRef { title: "La saga".into(), number: Some(n.into()), bnf_id: None };
        let a = ed("9780000000200", "La première partie");
        attach_series(&c, &a, &sref("2")).unwrap();
        assert_eq!(links(&a), vec![t1.clone()], "numéro 2 mais titre du T.1");
        let b = ed("9780000000217", "La première partie");
        attach_series(&c, &b, &sref("2-3")).unwrap();
        assert_eq!(links(&b), vec![t1.clone()], "plage d'un autre découpage : le titre range");
        let coffret = ed("9780000000224", "La saga");
        attach_series(&c, &coffret, &sref("1-3")).unwrap();
        let mut all = vec![t1.clone(), t2.clone(), t3.clone()];
        all.sort();
        assert_eq!(links(&coffret), all);
        // Réparation d'un rangement d'avant : sur le T.2 alors qu'il porte le titre du T.1, et sur un tome « 1-3 ».
        let vieux = ed("9780000000231", "La première partie");
        db::link_entry_edition(&c, &t2, &vieux).unwrap();
        let plage = db::ensure_entry(&c, &s, Some("1-3"), Some("La saga"), true).unwrap();
        let vieux_coffret = ed("9780000000248", "La saga");
        db::link_entry_edition(&c, &plage, &vieux_coffret).unwrap();
        let bon = ed("9780000000255", "Les deux autres");
        db::link_entry_edition(&c, &t2, &bon).unwrap();
        assert_eq!(relink_by_title(&c).unwrap().len(), 2);
        assert_eq!(links(&vieux), vec![t1.clone()]);
        assert_eq!(links(&vieux_coffret), all);
        assert_eq!(links(&bon), vec![t2.clone()]);
        let gone: Option<i64> = c.query_row("SELECT deleted_at FROM series_entry WHERE id = ?1", [&plage], |r| r.get(0)).unwrap();
        assert!(gone.is_some(), "tome « 1-3 » vidé : supprimé");
        assert!(relink_by_title(&c).unwrap().is_empty(), "stable");
        // Ambigus : on ne touche à rien.
        let d = db::ensure_series(&c, "Autre saga", "bd").unwrap();
        let d1 = db::ensure_entry(&c, &d, Some("1"), Some("L'énigme du lac (1re partie)"), false).unwrap();
        db::ensure_entry(&c, &d, Some("2"), Some("L'énigme du lac"), false).unwrap();
        let diptyque = ed("9780000000262", "L'énigme du lac");
        db::link_entry_edition(&c, &d1, &diptyque).unwrap();
        let e1 = db::ensure_entry(&c, &d, Some("4"), None, false).unwrap();
        db::ensure_entry(&c, &d, Some("5"), Some("Aventures de bureau"), false).unwrap();
        let sous_titre = ed("9780000000279", "Aventures de bureau");
        db::link_entry_edition(&c, &e1, &sous_titre).unwrap();
        let diptyque_plage = ed("9780000000286", "La première partie");
        attach_series(&c, &diptyque_plage, &sref("1-2")).unwrap();
        assert_eq!(links(&diptyque_plage).len(), 2, "plage nommée d'après son premier tome : un diptyque");
        assert!(relink_by_title(&c).unwrap().is_empty());
        assert_eq!(links(&diptyque), vec![d1.clone()]);
        // « 1-2 » pas plus épaisse que le T.1 seul : c'est le T.1 ; un vrai diptyque épais reste sur deux tomes.
        let epais = ed("9780000000293", "La première partie");
        c.execute("UPDATE edition SET pages = 680 WHERE id = ?1", [&epais]).unwrap();
        db::link_entry_edition(&c, &t1, &epais).unwrap();
        let mince = ed("9780000000309", "La première partie");
        c.execute("UPDATE edition SET pages = 370 WHERE id = ?1", [&mince]).unwrap();
        attach_series(&c, &mince, &sref("1-2")).unwrap();
        assert_eq!(links(&mince), vec![t1.clone()], "plage mince à l'arrivée");
        let mince2 = ed("9780000000316", "La première partie");
        c.execute("UPDATE edition SET pages = 370 WHERE id = ?1", [&mince2]).unwrap();
        db::link_entry_edition(&c, &t1, &mince2).unwrap();
        db::link_entry_edition(&c, &t2, &mince2).unwrap();
        let gros_diptyque = ed("9780000000323", "La première partie");
        c.execute("UPDATE edition SET pages = 1300 WHERE id = ?1", [&gros_diptyque]).unwrap();
        db::link_entry_edition(&c, &t1, &gros_diptyque).unwrap();
        db::link_entry_edition(&c, &t2, &gros_diptyque).unwrap();
        assert_eq!(collapse_thin_ranges(&c).unwrap().len(), 1);
        assert_eq!(links(&mince2), vec![t1.clone()]);
        assert_eq!(links(&gros_diptyque).len(), 2);
        assert_eq!(links(&sous_titre), vec![e1.clone()]);
    }

    /// Série qui commence au T.2 : le livre sans numéro paru avant est le T.1 ; pas un hors-série paru après.
    #[test]
    fn unnumbered_first_volume() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        let ed = |isbn: &str, title: &str, year: &str| {
            let id = db::new_id();
            c.execute("INSERT INTO edition (id, isbn13, title, published, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, 0, 0)", rusqlite::params![id, isbn, title, year]).unwrap();
            id
        };
        let s = db::ensure_series(&c, "Les questions", "roman").unwrap();
        let first = db::ensure_entry(&c, &s, None, Some("Le livre des questions"), true).unwrap();
        db::link_entry_edition(&c, &first, &ed("9780000000300", "Le livre des questions", "2017")).unwrap();
        let t2 = db::ensure_entry(&c, &s, Some("2"), Some("Le retour des questions"), false).unwrap();
        db::link_entry_edition(&c, &t2, &ed("9780000000317", "Le retour des questions", "2019")).unwrap();
        assert_eq!(number_first_volume(&c).unwrap().len(), 1);
        let (n, oon): (String, i64) = c.query_row("SELECT number, out_of_numbering FROM series_entry WHERE id = ?1", [&first], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((n.as_str(), oon), ("1", 0));
        assert!(number_first_volume(&c).unwrap().is_empty());

        let s2 = db::ensure_series(&c, "Autre série", "bd").unwrap();
        let later = db::ensure_entry(&c, &s2, None, Some("Le carnet"), true).unwrap();
        db::link_entry_edition(&c, &later, &ed("9780000000324", "Le carnet", "2021")).unwrap();
        let u2 = db::ensure_entry(&c, &s2, Some("2"), Some("Deux"), false).unwrap();
        db::link_entry_edition(&c, &u2, &ed("9780000000331", "Deux", "2019")).unwrap();
        assert!(number_first_volume(&c).unwrap().is_empty(), "paru après le T.2 : un hors-série");

        // Série d'un seul livre qui porte son nom : T.1 ; un autre titre : on ne sait pas.
        let s3 = db::ensure_series(&c, "Le Grand Roman", "roman").unwrap();
        let e3 = db::ensure_entry(&c, &s3, None, Some("Le grand roman"), true).unwrap();
        db::link_entry_edition(&c, &e3, &ed("9780000000348", "Le grand roman", "2010")).unwrap();
        let s4 = db::ensure_series(&c, "Les enquêtes", "roman").unwrap();
        let e4 = db::ensure_entry(&c, &s4, None, Some("La soif de vivre"), true).unwrap();
        db::link_entry_edition(&c, &e4, &ed("9780000000355", "La soif de vivre", "2017")).unwrap();
        assert_eq!(number_first_volume(&c).unwrap(), vec!["Le Grand Roman".to_string()]);
    }

    #[test]
    fn type_signals() {
        let t = |col: Option<&str>, publ: &str, pages: i64, dim: &str, desc: &str| {
            type_from_signals(&Signals { title: "x", collection: col, publisher: Some(publ), pages: Some(pages), dimensions: Some(dim), description: Some(desc) })
        };
        assert_eq!(t(Some("Shônen"), "Glénat", 185, "18 x 11,5 x 1,5 cm", ""), Some("manga"));
        assert_eq!(t(None, "Glénat", 185, "18 x 11,5 cm", "« Bleach » est un manga d'action"), Some("manga"));
        assert_eq!(t(Some("Contrebande"), "Delcourt", 137, "26 x 17,1 x 1,8 cm", ""), Some("comics"));
        assert_eq!(t(Some("PAN.MARVEL LUXE"), "Marvel France", 296, "29 x 19 cm", ""), Some("comics"));
        assert_eq!(t(Some("BD ado-adultes"), "Casterman", 180, "26,9 x 19,1 cm", ""), Some("bd"));
        assert_eq!(t(Some("Label 619"), "Ankama", 267, "32 x 24,2 x 2,8 cm", ""), Some("bd"));
        assert_eq!(t(None, "Dargaud Benelux", 124, "30 x 23 x 2 cm", ""), Some("bd"));
        assert_eq!(t(Some("Textuel - Photographie"), "Textuel", 143, "29,9 x 27,9 cm", ""), Some("photo"));
        assert_eq!(t(Some("Santé - Développement"), "Marabout", 219, "22,9 x 18,5 cm", ""), Some("guide"));
        assert_eq!(t(Some("Pocket. Roman"), "Pocket", 601, "18 x 11 x 2,7 cm", ""), Some("roman"));
        assert_eq!(t(None, "ETAI", 224, "31 x 25,3 x 3,6 cm", ""), Some("beau_livre"));
        assert_eq!(t(Some("BLAKE ET MORTIM"), "Editions Blake et Mortimer", 56, "31 x 23,5 x 1,1 cm", ""), None, "album grand format");
        assert_eq!(t(None, "le Lombard", 64, "2,8 x 21,7 x 2,2 cm", ""), Some("bd"), "épaisseur en tête");
        assert_eq!(t(Some("GUIDE PLEIN AIR"), "Michelin", 200, "21,4 x 14 cm", ""), Some("guide"));
        assert_eq!(t(Some("Docs/récits/essais"), "Pocket", 157, "18,1 x 12,1 cm", ""), Some("autre"));
        assert_eq!(t(Some("Tolkien"), "Christian Bourgois éditeur", 356, "22,7 x 15,2 x 4 cm", ""), None);
    }

    #[test]
    fn unknown_type_from_collection() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        let mk = |t: &str, col: Option<&str>, publ: Option<&str>, pages: Option<i64>| {
            let id = db::new_id();
            c.execute("INSERT INTO edition (id, title, collection, publisher, pages, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, 0, 0)", rusqlite::params![id, t, col, publ, pages]).unwrap();
            c.execute("INSERT INTO copy (id, edition_id, owner, status, created_at, updated_at) VALUES (?1, ?2, 'alice', 'possede', 0, 0)", [db::new_id(), id.clone()]).unwrap();
            id
        };
        mk("Un polar", Some("Thrillers"), None, Some(428));
        mk("Un poche", Some("POCKET"), Some("Presse Pocket"), Some(475));
        mk("Une maison", None, Some("Rizzoli Publications"), None);
        mk("Un petit livre", Some("Poches Jouvence"), Some("Jouvence"), Some(141));
        mk("Une énigme", Some("Jeux"), None, Some(90));
        let amis = mk("Se faire des amis", Some("Psychologie et Développement personnel"), Some("LGF"), Some(250));
        c.execute("UPDATE edition SET book_type = 'roman', sources = '{\"book_type\":\"devine\"}' WHERE id = ?1", [&amis]).unwrap();
        let mut got = guess_unknown_types(&c).unwrap();
        got.sort();
        assert_eq!(got, vec!["Se faire des amis", "Un petit livre", "Un poche", "Un polar", "Une maison", "Une énigme"]);
        let ty: String = c.query_row("SELECT book_type FROM edition WHERE id = ?1", [&amis], |r| r.get(0)).unwrap();
        assert_eq!(ty, "guide");
        assert!(guess_unknown_types(&c).unwrap().is_empty(), "stable");
    }

    #[test]
    fn genre_title_repaired() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        let s = db::ensure_series(&c, "Le Silo", "roman").unwrap();
        let e = db::ensure_entry(&c, &s, None, Some("roman"), true).unwrap();
        let id = db::new_id();
        c.execute("INSERT INTO edition (id, title, subtitle, created_at, updated_at) VALUES (?1, 'roman', 'roman', 0, 0)", [&id]).unwrap();
        db::link_entry_edition(&c, &e, &id).unwrap();
        assert_eq!(fix_genre_titles(&c).unwrap().len(), 1);
        let (t, st): (String, Option<String>) = c.query_row("SELECT title, subtitle FROM edition WHERE id = ?1", [&id], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((t.as_str(), st), ("Le Silo", None));
        assert_eq!(number_first_volume(&c).unwrap().len(), 1, "puis T.1, livre éponyme");
    }

    #[test]
    fn miniature_fabriquee_puis_reprise() {
        let dir = std::env::temp_dir().join(format!("tranche-vignettes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        image::RgbImage::from_pixel(360, 480, image::Rgb([200, 40, 40])).save(dir.join("9782800117911.jpg")).unwrap();
        let first = thumbnail(&dir, "9782800117911.jpg").unwrap().unwrap();
        let img = image::load_from_memory(&first).unwrap();
        assert_eq!((img.width(), img.height()), (THUMB_WIDTH, 373));
        assert!(dir.join("vignettes/9782800117911.jpg").exists());
        assert_eq!(thumbnail(&dir, "9782800117911.jpg").unwrap().unwrap(), first);
        assert!(thumbnail(&dir, "absente.jpg").unwrap().is_none());
        assert!(thumbnail(&dir, "../etc/passwd").unwrap().is_none());
        assert!(thumbnail(&dir, "..").unwrap().is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
