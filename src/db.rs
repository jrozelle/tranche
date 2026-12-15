//! Accès SQLite : ouverture, migrations et petits utilitaires partagés.

use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;
use std::sync::{Arc, Mutex};

const MIGRATIONS: &[&str] = &[include_str!("../migrations/001_init.sql"), include_str!("../migrations/002_authelia.sql"),
    include_str!("../migrations/003_univers_couvertures.sql"),
    include_str!("../migrations/004_couvertures_open_library.sql"),
    include_str!("../migrations/005_couvertures_libraires.sql"),
    include_str!("../migrations/006_fiches_libraires.sql"),
    include_str!("../migrations/007_fusion_series_prix.sql"),
    include_str!("../migrations/008_journal_scans.sql"),
    include_str!("../migrations/009_lectures.sql"),
    include_str!("../migrations/010_tomes_decouverts.sql"),
    include_str!("../migrations/011_format_collection.sql"),
    include_str!("../migrations/012_pages_volumes.sql"),
    include_str!("../migrations/013_type_jeunesse.sql"),
    include_str!("../migrations/014_notifications.sql"),
    include_str!("../migrations/015_prets.sql"),
    include_str!("../migrations/016_envies.sql"),
    include_str!("../migrations/017_partages.sql"),
    include_str!("../migrations/018_prix_francs.sql"),
    include_str!("../migrations/019_role_lecteur.sql"),
    include_str!("../migrations/020_comptes.sql"),
    include_str!("../migrations/021_comptes_existants.sql"),
    include_str!("../migrations/022_cadeaux.sql"),
    include_str!("../migrations/023_panier.sql"),
    include_str!("../migrations/024_series_guillemets.sql"),
    include_str!("../migrations/025_lecture.sql"),
    include_str!("../migrations/026_lecture_provenance.sql"),
    include_str!("../migrations/027_sessions_bornees.sql"),
];

/// Connexion partagée. SQLite n'accepte qu'un écrivain : un verrou suffit à l'échelle d'un foyer.
pub type Db = Arc<Mutex<Connection>>;

pub fn open(path: &Path) -> Result<Connection> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).ok();
    }
    let mut conn = Connection::open(path).with_context(|| format!("ouverture de {}", path.display()))?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000; PRAGMA temp_store = MEMORY;")?;
    migrate(&mut conn)?;
    Ok(conn)
}

fn migrate(conn: &mut Connection) -> Result<()> {
    let current: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(current as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql).with_context(|| format!("migration {}", i + 1))?;
        if sql.contains("writable_schema") {
            // Schéma réécrit à la main : le compteur de schéma avance pour que SQLite relise la définition.
            let v: i64 = tx.query_row("PRAGMA schema_version", [], |r| r.get(0))?;
            tx.execute_batch(&format!("PRAGMA writable_schema = ON; PRAGMA schema_version = {}; PRAGMA writable_schema = OFF;", v + 1))?;
        }
        tx.execute_batch(&format!("PRAGMA user_version = {}", i + 1))?;
        tx.commit()?;
    }
    Ok(())
}

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

/// Clé de comparaison : minuscules, sans accents ni ponctuation, espaces simples.
pub fn name_key(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        let c = fold_accent(c);
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
        }
    }
    let t = out.trim_end().to_string();
    // « Le », « La », « Les » et « Les aventures de » en tête ne changent pas la série :
    // la BnF écrit « Les aventures de Blake et Mortimer. » ou « Une aventure d'Astérix ».
    let mut t = t.as_str();
    for prefix in ["les ", "le ", "la ", "l ", "une aventure d ", "une aventure de ", "aventures de ", "aventures d "] {
        if let Some(rest) = t.strip_prefix(prefix) {
            t = rest;
        }
    }
    t.to_string()
}

fn fold_accent(c: char) -> char {
    match c {
        'à' | 'á' | 'â' | 'ä' | 'ã' | 'å' => 'a',
        'À' | 'Á' | 'Â' | 'Ä' | 'Ã' | 'Å' => 'A',
        'ç' => 'c',
        'Ç' => 'C',
        'è' | 'é' | 'ê' | 'ë' => 'e',
        'È' | 'É' | 'Ê' | 'Ë' => 'E',
        'ì' | 'í' | 'î' | 'ï' => 'i',
        'Ì' | 'Í' | 'Î' | 'Ï' => 'I',
        'ñ' => 'n',
        'ò' | 'ó' | 'ô' | 'ö' | 'õ' => 'o',
        'Ò' | 'Ó' | 'Ô' | 'Ö' | 'Õ' => 'O',
        'ù' | 'ú' | 'û' | 'ü' => 'u',
        'Ù' | 'Ú' | 'Û' | 'Ü' => 'U',
        'ÿ' => 'y',
        'œ' => 'o',
        'æ' => 'a',
        other => other,
    }
}

/// Clé de tri d'un numéro de tome : « 12 » → 12, « 1/2 » → 0.5, « 3a » → 3, « HS » → None.
pub fn sort_key(number: &str) -> Option<f64> {
    let n = number.trim();
    if let Some((a, b)) = n.split_once('/') {
        let (a, b) = (a.trim().parse::<f64>().ok()?, b.trim().parse::<f64>().ok()?);
        return (b != 0.0).then(|| a / b);
    }
    let digits: String = n.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
    digits.parse().ok()
}

/// Numéro de tome « normal » : « 12 » ou « 1/2 ». « 1-3 » (intégrale), « 29 bis », « HS » sont hors numérotation.
pub fn is_regular_number(number: &str) -> bool {
    let n = number.trim();
    !n.is_empty() && n.split('/').count() <= 2 && n.split('/').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

/// Utilisateur connu d'Authelia : créé à sa première visite, nom affiché et rôle tenus à jour.
pub fn ensure_user(conn: &Connection, name: &str, display: &str, role: &str) -> Result<()> {
    let now = now_ms();
    conn.execute(
        "INSERT INTO user (id, name, display, role, created_at, updated_at, last_login_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?5)
         ON CONFLICT (name) DO UPDATE SET display = excluded.display, role = excluded.role, updated_at = excluded.updated_at,
           last_login_at = CASE WHEN user.last_login_at IS NULL OR user.last_login_at < excluded.updated_at - 86400000 THEN excluded.updated_at ELSE user.last_login_at END
         WHERE display <> excluded.display OR role <> excluded.role OR user.last_login_at IS NULL OR user.last_login_at < excluded.updated_at - 86400000",
        rusqlite::params![new_id(), name, display, role, now],
    )?;
    Ok(())
}

/// Déclare un compte qui n'a pas encore visité Tranche ; ne touche jamais un compte existant.
pub fn declare_user(conn: &Connection, name: &str, display: &str) -> Result<()> {
    conn.execute(
        "INSERT INTO user (id, name, display, role, created_at, updated_at) VALUES (?1, ?2, ?3, 'member', ?4, ?4)
         ON CONFLICT (name) DO NOTHING",
        rusqlite::params![new_id(), name, display, now_ms()],
    )?;
    Ok(())
}

/// Série par nom ; créée si besoin.
/// Nom affiché d'un membre : sans caractère de contrôle ni chevron (« < », « > » : pas de balise possible, même
/// si un affichage oubliait d'échapper), espaces resserrés, 40 caractères au plus. Vide : None.
pub fn clean_display(s: &str) -> Option<String> {
    let cleaned: String = s.chars().filter(|c| !c.is_control() && !matches!(c, '<' | '>')).collect();
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned: String = cleaned.chars().take(40).collect();
    let cleaned = cleaned.trim().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Nom de série tel qu'affiché : sans guillemets autour (« "Millénium" » dans certaines notices).
pub fn clean_series_name(name: &str) -> String {
    let t = name.trim();
    let quoted = (t.starts_with('"') && t.ends_with('"')) || (t.starts_with('«') && t.ends_with('»')) || (t.starts_with('“') && t.ends_with('”'));
    if quoted && t.chars().count() > 2 {
        t.trim_matches(|c| matches!(c, '"' | '«' | '»' | '“' | '”')).trim().to_string()
    } else {
        t.to_string()
    }
}

pub fn ensure_series(conn: &Connection, name: &str, book_type: &str) -> Result<String> {
    let cleaned = clean_series_name(name);
    let name = cleaned.as_str();
    let key = name_key(name);
    if let Some((mut id, merged, deleted)) = conn
        .query_row("SELECT id, merged_into, deleted_at IS NOT NULL FROM series WHERE name_key = ?1", [&key], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, bool>(2)?))
        })
        .optional()?
    {
        // Série fusionnée : on suit le renvoi (au plus quelques sauts).
        let mut next = merged;
        for _ in 0..8 {
            let Some(n) = next else { break };
            id = n;
            next = conn.query_row("SELECT merged_into FROM series WHERE id = ?1", [&id], |r| r.get(0)).optional()?.flatten();
        }
        // Série supprimée à la main mais qui revient avec un nouveau livre : elle réapparaît.
        if deleted {
            conn.execute(
                "UPDATE series SET deleted_at = NULL, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NOT NULL AND merged_into IS NULL",
                rusqlite::params![id, now_ms()],
            )?;
        }
        return Ok(id);
    }
    let id = new_id();
    let now = now_ms();
    conn.execute(
        "INSERT INTO series (id, name, name_key, book_type, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        rusqlite::params![id, name.trim(), key, book_type, now],
    )?;
    Ok(id)
}

/// Tome numéroté d'une série ; créé si besoin. Pour un hors-série, un nouveau tome est créé à chaque fois.
pub fn ensure_entry(
    conn: &Connection,
    series_id: &str,
    number: Option<&str>,
    title: Option<&str>,
    out_of_numbering: bool,
) -> Result<String> {
    if let (Some(n), false) = (number, out_of_numbering) {
        if let Some(id) = conn
            .query_row(
                "SELECT id FROM series_entry WHERE series_id = ?1 AND number = ?2 AND out_of_numbering = 0 AND deleted_at IS NULL",
                [series_id, n],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            if let Some(t) = title {
                conn.execute(
                    "UPDATE series_entry SET title = ?2, updated_at = ?3 WHERE id = ?1 AND title IS NULL",
                    rusqlite::params![id, t, now_ms()],
                )?;
            }
            return Ok(id);
        }
    }
    let id = new_id();
    let now = now_ms();
    conn.execute(
        "INSERT INTO series_entry (id, series_id, number, sort_key, title, out_of_numbering, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)",
        rusqlite::params![id, series_id, number, number.and_then(sort_key), title, out_of_numbering as i64, now],
    )?;
    Ok(id)
}

pub fn link_entry_edition(conn: &Connection, entry_id: &str, edition_id: &str) -> Result<()> {
    let now = now_ms();
    conn.execute(
        "INSERT INTO series_entry_edition (id, entry_id, edition_id, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?4) ON CONFLICT (entry_id, edition_id) DO NOTHING",
        rusqlite::params![new_id(), entry_id, edition_id, now],
    )?;
    Ok(())
}

pub fn ensure_contributor(conn: &Connection, name: &str) -> Result<String> {
    let name = name.trim();
    if let Some(id) = conn
        .query_row("SELECT id FROM contributor WHERE name = ?1", [name], |r| r.get::<_, String>(0))
        .optional()?
    {
        return Ok(id);
    }
    let id = new_id();
    let now = now_ms();
    conn.execute(
        "INSERT INTO contributor (id, name, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)",
        rusqlite::params![id, name, now],
    )?;
    Ok(id)
}

pub fn add_edition_contributor(conn: &Connection, edition_id: &str, name: &str, role: &str, position: i64) -> Result<()> {
    let cid = ensure_contributor(conn, name)?;
    let now = now_ms();
    conn.execute(
        "INSERT INTO edition_contributor (id, edition_id, contributor_id, role, position, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6) ON CONFLICT (edition_id, contributor_id, role) DO NOTHING",
        rusqlite::params![new_id(), edition_id, cid, role, position, now],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys() {
        assert_eq!(name_key("Les Conquérants de Troy"), "conquerants de troy");
        assert_eq!(name_key("  Astérix "), "asterix");
        assert_eq!(name_key("L'Échine du dragon"), "echine du dragon");
        assert_eq!(name_key("XIII"), "xiii");
        assert_eq!(name_key("Les aventures de Blake et Mortimer."), "blake et mortimer");
        assert_eq!(name_key("Une aventure d'Astérix"), "asterix");
    }

    #[test]
    fn jeunesse_type_accepted() {
        let c = open(std::path::Path::new(":memory:")).unwrap();
        c.execute("INSERT INTO edition (id, title, book_type, created_at, updated_at) VALUES ('x', 'Album', 'jeunesse', 0, 0)", []).unwrap();
        assert!(c.execute("INSERT INTO edition (id, title, book_type, created_at, updated_at) VALUES ('y', 'Album', 'nimporte', 0, 0)", []).is_err());
        let ok: String = c.query_row("PRAGMA integrity_check", [], |r| r.get(0)).unwrap();
        assert_eq!(ok, "ok");
    }

    #[test]
    fn sort_keys() {
        assert_eq!(sort_key("12"), Some(12.0));
        assert_eq!(sort_key("1/2"), Some(0.5));
        assert_eq!(sort_key("3a"), Some(3.0));
        assert_eq!(sort_key("HS"), None);
        assert!(is_regular_number("12") && is_regular_number("1/2"));
        assert!(!is_regular_number("1-3") && !is_regular_number("29 bis") && !is_regular_number("HS"));
    }

    #[test]
    fn display_names_cleaned() {
        assert_eq!(clean_display("  Léa  ").as_deref(), Some("Léa"));
        assert_eq!(clean_display("<img src=x onerror=alert(1)>").as_deref(), Some("img src=x onerror=alert(1)"));
        assert_eq!(clean_display("Ana\tïs\n").as_deref(), Some("Anaïs"));
        assert_eq!(clean_display("<>").as_deref(), None);
        assert_eq!(clean_display(&"x".repeat(80)).map(|d| d.chars().count()), Some(40));
    }

    #[test]
    fn users_from_authelia() {
        let conn = open(Path::new(":memory:")).unwrap();
        declare_user(&conn, "bob", "Bob").unwrap();
        ensure_user(&conn, "alice", "Alice Martin", "admin").unwrap();
        declare_user(&conn, "alice", "Alice").unwrap(); // ne rétrograde pas l'administrateur
        ensure_user(&conn, "bob", "Bob M.", "member").unwrap();
        let rows: Vec<(String, String, String)> = conn
            .prepare("SELECT name, display, role FROM user ORDER BY name").unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
            .collect::<rusqlite::Result<_>>().unwrap();
        assert_eq!(rows, vec![
            ("alice".into(), "Alice Martin".into(), "admin".into()),
            ("bob".into(), "Bob M.".into(), "member".into()),
        ]);
    }

    #[test]
    fn migrations_apply() {
        let conn = open(Path::new(":memory:")).unwrap();
        let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0)).unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
    }
}
