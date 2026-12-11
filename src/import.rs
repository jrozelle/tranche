//! Import de l'inventaire existant (classeur « Inventaire BD.xlsx »).
//!
//! Feuille « Inventaire » : Série | Tome | Titre | Auteurs | Éditeur | Prix neuf estimé (€) | Statut | Note.
//! Feuille « Hors BD » : Titre | Auteur | Type.
//! Le classeur n'a pas d'ISBN : chaque ligne devient une édition sans ISBN, rattachée à son tome, et un exemplaire
//! marqué « édition non vérifiée ». Le premier scan du livre, ou la récupération des tomes à la BnF, fera le lien.
//! Les feuilles « Synthèse » et « Manquants » sont recalculées par l'application, elles ne sont pas importées.

use crate::db;
use anyhow::{bail, Context, Result};
use calamine::{open_workbook_auto, Data, Reader};
use rusqlite::Connection;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Default)]
pub struct Report {
    pub copies: usize,
    pub editions: usize,
    pub series: usize,
    pub skipped: Vec<String>,
}

fn cell(row: &[Data], i: usize) -> Option<String> {
    let v = match row.get(i)? {
        Data::Empty => return None,
        Data::Float(f) if f.fract() == 0.0 => format!("{}", *f as i64),
        Data::Int(n) => n.to_string(),
        other => other.to_string(),
    };
    let v = v.trim().to_string();
    (!v.is_empty()).then_some(v)
}

/// Série d'une ligne : None pour les one-shots ; (nom, numéro forcé, hors numérotation).
fn parse_series(raw: &str, tome: Option<&str>, authors: Option<&str>) -> Option<(String, Option<String>, bool)> {
    if db::name_key(raw) == "one shot" {
        return None;
    }
    // Une « série » au nom de l'auteur (« Mathieu Bablet ») regroupe des one-shots.
    if tome.is_none() && authors.is_some_and(|a| db::name_key(a) == db::name_key(raw)) {
        return None;
    }
    for (suffix, label) in [("(hors série)", "HS"), ("(hors-série)", "HS"), ("(intégrale)", "Intégrale")] {
        if let Some(base) = raw.strip_suffix(suffix) {
            return Some((base.trim().to_string(), Some(label.to_string()), true));
        }
    }
    Some((raw.trim().to_string(), tome.map(str::to_string), tome.is_none()))
}

fn split_authors(s: &str) -> Vec<String> {
    // « Goscinny / Uderzo (puis Ferri / Conrad, Fabcaro) » : on ignore les précisions entre parenthèses.
    let mut depth = 0;
    let base: String = s
        .chars()
        .filter(|c| {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    return false;
                }
                _ => {}
            }
            depth == 0
        })
        .collect();
    base.split(['/', ','])
        .map(str::trim)
        .filter(|a| !a.is_empty() && db::name_key(a) != "collectif")
        .map(str::to_string)
        .collect()
}

fn type_for_publisher(publisher: Option<&str>) -> &'static str {
    let p = publisher.unwrap_or("").to_lowercase();
    if ["urban", "panini"].iter().any(|k| p.contains(k)) {
        "comics"
    } else {
        "bd"
    }
}

fn other_type(t: &str) -> &'static str {
    match db::name_key(t).as_str() {
        "livre illustre" => "livre_illustre",
        "livre photo" => "photo",
        "guide" | "atlas" => "guide",
        "beau livre" => "beau_livre",
        "roman" => "roman",
        _ => "autre",
    }
}

#[allow(clippy::too_many_arguments)]
fn insert_edition(
    conn: &Connection,
    title: &str,
    publisher: Option<&str>,
    price_cents: Option<i64>,
    book_type: &str,
    authors: &[String],
) -> Result<String> {
    let id = db::new_id();
    let now = db::now_ms();
    let mut sources = serde_json::Map::new();
    for f in ["title", "publisher", "price_cents", "book_type"] {
        sources.insert(f.into(), "inventaire".into());
    }
    conn.execute(
        "INSERT INTO edition (id, title, publisher, price_cents, book_type, sources, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        rusqlite::params![id, title, publisher, price_cents, book_type, serde_json::Value::Object(sources).to_string(), now],
    )?;
    for (pos, a) in authors.iter().enumerate() {
        db::add_edition_contributor(conn, &id, a, "auteur", pos as i64)?;
    }
    Ok(id)
}

fn insert_copy(conn: &Connection, edition_id: &str, owner: &str, status: &str, notes: Option<&str>) -> Result<()> {
    let now = db::now_ms();
    conn.execute(
        "INSERT INTO copy (id, edition_id, owner, status, notes, edition_verified, created_by, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 0, 'import', ?6, ?6)",
        rusqlite::params![db::new_id(), edition_id, owner, status, notes, now],
    )?;
    Ok(())
}

pub fn import_xlsx(conn: &mut Connection, path: &Path, owner: &str, force: bool) -> Result<Report> {
    let existing: i64 = conn.query_row("SELECT COUNT(*) FROM copy WHERE deleted_at IS NULL", [], |r| r.get(0))?;
    if existing > 0 && !force {
        bail!("la base contient déjà {existing} exemplaires ; relancer avec --force pour importer quand même");
    }
    let mut wb = open_workbook_auto(path).with_context(|| format!("lecture de {}", path.display()))?;
    let mut report = Report::default();
    let series_before: i64 = conn.query_row("SELECT COUNT(*) FROM series", [], |r| r.get(0))?;
    let tx = conn.transaction()?;

    let inv = wb.worksheet_range("Inventaire").context("feuille « Inventaire » introuvable")?;
    // Un doublon réutilise l'édition de la ligne identique qui le précède.
    let mut seen: HashMap<(String, String, String), String> = HashMap::new();
    for (i, row) in inv.rows().enumerate().skip(1) {
        let line = i + 1;
        let Some(series_raw) = cell(row, 0) else { continue };
        let tome = cell(row, 1);
        let authors_raw = cell(row, 3);
        let publisher = cell(row, 4);
        let price = cell(row, 5).and_then(|p| p.replace(',', ".").parse::<f64>().ok()).map(|p| (p * 100.0).round() as i64);
        let status = match cell(row, 6).as_deref().map(db::name_key).as_deref() {
            Some("doublon") => "doublon",
            Some("a vendre") => "a_vendre",
            Some("possede") | Some("prete") | None => "possede",
            Some(other) => {
                report.skipped.push(format!("ligne {line} : statut inconnu « {other} », importé comme possédé"));
                "possede"
            }
        };
        let notes = cell(row, 7);
        let series = parse_series(&series_raw, tome.as_deref(), authors_raw.as_deref());
        let title = match (cell(row, 2), &series) {
            (Some(t), _) => t,
            (None, Some((name, Some(n), _))) => format!("{name}, tome {n}"),
            (None, Some((name, None, _))) => name.clone(),
            (None, None) => {
                report.skipped.push(format!("ligne {line} : ni titre ni série, ignorée"));
                continue;
            }
        };
        let authors = authors_raw.as_deref().map(split_authors).unwrap_or_default();
        let book_type = type_for_publisher(publisher.as_deref());

        let key = (
            series.as_ref().map(|s| db::name_key(&s.0)).unwrap_or_default(),
            series.as_ref().and_then(|s| s.1.clone()).unwrap_or_default(),
            db::name_key(&title),
        );
        let edition_id = match seen.get(&key) {
            Some(id) => id.clone(),
            None => {
                let id = insert_edition(&tx, &title, publisher.as_deref(), price, book_type, &authors)?;
                report.editions += 1;
                if let Some((name, number, oon)) = &series {
                    let sid = db::ensure_series(&tx, name, book_type)?;
                    let entry = db::ensure_entry(&tx, &sid, number.as_deref(), Some(&title), *oon)?;
                    db::link_entry_edition(&tx, &entry, &id)?;
                }
                seen.insert(key, id.clone());
                id
            }
        };
        insert_copy(&tx, &edition_id, owner, status, notes.as_deref())?;
        report.copies += 1;
    }

    if let Ok(other) = wb.worksheet_range("Hors BD") {
        for row in other.rows().skip(1) {
            let Some(title) = cell(row, 0) else { continue };
            let authors = cell(row, 1).as_deref().map(split_authors).unwrap_or_default();
            let book_type = cell(row, 2).as_deref().map(other_type).unwrap_or("autre");
            let id = insert_edition(&tx, &title, None, None, book_type, &authors)?;
            insert_copy(&tx, &id, owner, "possede", None)?;
            report.editions += 1;
            report.copies += 1;
        }
    }
    tx.commit()?;
    let series_after: i64 = conn.query_row("SELECT COUNT(*) FROM series", [], |r| r.get(0))?;
    report.series = (series_after - series_before) as usize;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn series_rules() {
        assert_eq!(parse_series("One-shot", None, Some("Lou Lubie")), None);
        assert_eq!(parse_series("Mathieu Bablet", None, Some("Mathieu Bablet")), None);
        assert_eq!(
            parse_series("Thorgal (intégrale)", None, None),
            Some(("Thorgal".into(), Some("Intégrale".into()), true))
        );
        assert_eq!(parse_series("XIII", Some("13"), None), Some(("XIII".into(), Some("13".into()), false)));
        assert_eq!(parse_series("Ascender", None, Some("Lemire / Nguyen")), Some(("Ascender".into(), None, true)));
    }

    #[test]
    fn authors() {
        assert_eq!(split_authors("Goscinny / Uderzo (puis Ferri / Conrad, Fabcaro)"), vec!["Goscinny", "Uderzo"]);
        assert_eq!(split_authors("Arleston / Labrosse, Latil"), vec!["Arleston", "Labrosse", "Latil"]);
        assert!(split_authors("Collectif").is_empty());
    }
}
