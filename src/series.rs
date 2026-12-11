//! Récupération des tomes d'une série à la BnF.
//!
//! La BnF n'offre pas d'index « tomes de cette série » : on cherche le nom de la série dans l'index des titres
//! (qui couvre les zones 225 et 461), puis on garde les notices dont la série 461 porte le même nom.
//! Chaque notice devient une édition (avec son ISBN) liée au tome : rééditions comprises, ce qui permet de
//! reconnaître hors ligne un tome possédé dans une autre édition, et de signaler un tome manquant.

use crate::{bnf, db, resolve};
use anyhow::Result;

pub struct Report {
    pub series: String,
    pub notices: usize,
    pub kept: usize,
    pub entries: usize,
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

pub async fn refresh(database: &db::Db, http: &reqwest::Client, series_id: &str) -> Result<Report> {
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
    let series = resolve::with_db(database, {
        let sid = series_id.to_string();
        move |c| Ok(c.query_row("SELECT name FROM series WHERE id = ?1", [&sid], |r| r.get::<_, String>(0))?)
    })
    .await?;
    Ok(Report { series, notices: total, kept: kept_count, entries })
}
