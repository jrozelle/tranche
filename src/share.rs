//! Liens de partage publics, en lecture seule : la liste d'envies d'une personne, la fiche d'un livre, une série.
//! Le lien porte un jeton tiré au hasard (impossible à deviner) ; la page ne montre que ce qu'elle partage, sans
//! propriétaires, prix payés ni autres livres. Ces adresses (`/partage/…`) sont les seules ouvertes sans connexion.

use crate::db;
use anyhow::Result;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use rand_core::{OsRng, RngCore};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashSet;

pub const KINDS: &[&str] = &["envies", "livre", "serie"];

/// Le lien actif de cet objet, créé au besoin (un seul par objet : le repartager donne le même).
pub fn create(c: &Connection, kind: &str, target: &str, user: &str) -> Result<String> {
    anyhow::ensure!(KINDS.contains(&kind), "partage inconnu");
    let exists: bool = match kind {
        "envies" => c.query_row("SELECT EXISTS (SELECT 1 FROM user WHERE name = ?1 AND deleted_at IS NULL)", [target], |r| r.get(0))?,
        "livre" => c.query_row("SELECT EXISTS (SELECT 1 FROM edition WHERE id = ?1 AND deleted_at IS NULL)", [target], |r| r.get(0))?,
        _ => c.query_row("SELECT EXISTS (SELECT 1 FROM series WHERE id = ?1 AND deleted_at IS NULL)", [target], |r| r.get(0))?,
    };
    anyhow::ensure!(exists, "rien à partager");
    if let Some(t) = c
        .query_row("SELECT token FROM share WHERE kind = ?1 AND target = ?2 AND revoked_at IS NULL", [kind, target], |r| r.get(0))
        .optional()?
    {
        return Ok(t);
    }
    let mut raw = [0u8; 24];
    OsRng.fill_bytes(&mut raw);
    let token = B64.encode(raw);
    c.execute(
        "INSERT INTO share (token, kind, target, created_by, created_at) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![token, kind, target, user, db::now_ms()],
    )?;
    Ok(token)
}

pub fn revoke(c: &Connection, token: &str) -> Result<()> {
    c.execute("UPDATE share SET revoked_at = ?2 WHERE token = ?1 AND revoked_at IS NULL", rusqlite::params![token, db::now_ms()])?;
    Ok(())
}

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn euros(c: i64) -> String {
    format!("{},{:02} €", c / 100, c % 100)
}

struct Book {
    title: String,
    series: Option<String>,
    authors: Vec<String>,
    publisher: Option<String>,
    year: Option<String>,
    pages: Option<i64>,
    isbn: Option<String>,
    price: Option<i64>,
    description: Option<String>,
    cover: Option<String>,
}

fn book(c: &Connection, edition_id: &str) -> Result<Option<Book>> {
    let row = c
        .query_row(
            "SELECT title, subtitle, publisher, substr(published, 1, 4), pages, isbn13,
                    CASE WHEN current_price_cents > 0 THEN current_price_cents ELSE price_cents END, description, cover_path
               FROM edition WHERE id = ?1 AND deleted_at IS NULL",
            [edition_id],
            |r| {
                Ok((
                    r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?,
                ))
            },
        )
        .optional()?;
    let Some((title, subtitle, publisher, year, pages, isbn, price, description, cover)) = row else { return Ok(None) };
    let series: Option<String> = c
        .query_row(
            "SELECT s.name || CASE WHEN en.out_of_numbering = 0 AND en.number IS NOT NULL THEN ' · T.' || en.number ELSE '' END
               FROM series_entry_edition l JOIN series_entry en ON en.id = l.entry_id AND en.deleted_at IS NULL
               JOIN series s ON s.id = en.series_id AND s.deleted_at IS NULL
              WHERE l.edition_id = ?1 AND l.deleted_at IS NULL ORDER BY en.out_of_numbering, en.sort_key LIMIT 1",
            [edition_id],
            |r| r.get(0),
        )
        .optional()?;
    let authors: Vec<String> = c
        .prepare(
            "SELECT p.name FROM edition_contributor ec JOIN contributor p ON p.id = ec.contributor_id
              WHERE ec.edition_id = ?1 AND ec.deleted_at IS NULL AND ec.role <> 'traduction'
              GROUP BY p.name ORDER BY min(ec.position) LIMIT 6",
        )?
        .query_map([edition_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let full = match subtitle.filter(|s| !s.trim().is_empty() && !db::name_key(s).contains(&db::name_key(&title))) {
        Some(s) => format!("{title} — {s}"),
        None => title,
    };
    Ok(Some(Book { title: full, series, authors, publisher, year, pages, isbn, price, description, cover }))
}

/// Page publique et les couvertures qu'elle a le droit de servir. None : lien inconnu ou retiré.
pub fn page(c: &Connection, token: &str) -> Result<Option<(String, HashSet<String>)>> {
    let row: Option<(String, String)> = c
        .query_row("SELECT kind, target FROM share WHERE token = ?1 AND revoked_at IS NULL", [token], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((kind, target)) = row else { return Ok(None) };
    let mut covers = HashSet::new();
    let img = |cover: &Option<String>, covers: &mut HashSet<String>, cls: &str| -> String {
        match cover {
            Some(p) => {
                covers.insert(p.clone());
                format!(r#"<img class="{cls}" alt="" src="/partage/{token}/c/{}">"#, esc(p))
            }
            None => format!(r#"<div class="{cls} ph"></div>"#),
        }
    };
    let line = |b: &Book, covers: &mut HashSet<String>| -> String {
        let meta = [b.series.clone(), b.publisher.clone(), b.isbn.as_ref().map(|i| format!("EAN\u{a0}{i}")), b.price.map(euros)]
            .into_iter()
            .flatten()
            .map(|x| esc(&x))
            .collect::<Vec<_>>()
            .join(" · ");
        format!(
            r#"<li>{}<div><b>{}</b><span>{}</span><span>{meta}</span></div></li>"#,
            img(&b.cover, covers, "c"),
            esc(&b.title),
            esc(&b.authors.join(", "))
        )
    };
    let (title, body) = match kind.as_str() {
        "envies" => {
            let who: String = c.query_row("SELECT display FROM user WHERE name = ?1", [&target], |r| r.get(0))?;
            // Comme dans l'appli : une envie comblée (le livre, ou ce tome arrivé depuis) ne s'affiche plus.
            let eds: Vec<String> = c
                .prepare(
                    "SELECT w.edition_id FROM wish w WHERE w.user = ?1 AND w.deleted_at IS NULL
                       AND NOT EXISTS (SELECT 1 FROM copy k WHERE k.edition_id = w.edition_id AND k.deleted_at IS NULL)
                       AND NOT EXISTS (SELECT 1 FROM series_entry_edition l JOIN series_entry en ON en.id = l.entry_id AND en.out_of_numbering = 0
                                         JOIN series_entry_edition l2 ON l2.entry_id = en.id AND l2.deleted_at IS NULL
                                         JOIN copy k ON k.edition_id = l2.edition_id AND k.deleted_at IS NULL AND k.created_at >= w.created_at
                                        WHERE l.edition_id = w.edition_id AND l.deleted_at IS NULL)
                     ORDER BY w.created_at",
                )?
                .query_map([&target], |r| r.get(0))?
                .collect::<rusqlite::Result<_>>()?;
            let items: Vec<String> = eds.iter().filter_map(|e| book(c, e).ok().flatten()).map(|b| line(&b, &mut covers)).collect();
            let list = if items.is_empty() { "<p class=\"m\">Rien pour l'instant : tout a été offert !</p>".to_string() } else { format!("<ul class=\"l\">{}</ul>", items.join("")) };
            let de = if who.chars().next().is_some_and(|c| "AEIOUYÉÈÊÂÎÔÛaeiouyéèêâîôûHh".contains(c)) { "d’" } else { "de " };
            (format!("Envies {de}{who}"), format!("<h1>Envies {de}{}</h1><p class=\"m\">{} livre{}</p>{list}", esc(&who), eds.len(), if eds.len() > 1 { "s" } else { "" }))
        }
        "livre" => {
            let Some(b) = book(c, &target)? else { return Ok(None) };
            let facts = [b.series.clone(), b.publisher.clone(), b.year.clone(), b.pages.filter(|p| *p > 4).map(|p| format!("{p} pages")), b.isbn.as_ref().map(|i| format!("EAN {i}")), b.price.map(euros)]
                .into_iter()
                .flatten()
                .map(|x| esc(&x))
                .collect::<Vec<_>>()
                .join(" · ");
            let desc = b.description.as_deref().map(|d| format!("<p class=\"d\">{}</p>", esc(&d.chars().take(1200).collect::<String>()))).unwrap_or_default();
            (
                b.title.clone(),
                format!(
                    r#"<div class="hero">{}<div><h1>{}</h1><p>{}</p><p class="m">{facts}</p></div></div>{desc}"#,
                    img(&b.cover, &mut covers, "big"),
                    esc(&b.title),
                    esc(&b.authors.join(", "))
                ),
            )
        }
        _ => {
            let name: String = c.query_row("SELECT name FROM series WHERE id = ?1 AND deleted_at IS NULL", [&target], |r| r.get(0))?;
            let tomes: Vec<(String, Option<String>, Option<String>, bool, Option<String>)> = c
                .prepare(
                    "SELECT en.number, en.title, en.published,
                            EXISTS (SELECT 1 FROM series_entry_edition l JOIN copy k ON k.edition_id = l.edition_id AND k.deleted_at IS NULL
                                     WHERE l.entry_id = en.id AND l.deleted_at IS NULL),
                            (SELECT e.cover_path FROM series_entry_edition l JOIN edition e ON e.id = l.edition_id
                              WHERE l.entry_id = en.id AND l.deleted_at IS NULL AND e.cover_path IS NOT NULL
                              ORDER BY EXISTS (SELECT 1 FROM copy k WHERE k.edition_id = e.id AND k.deleted_at IS NULL) DESC LIMIT 1)
                       FROM series_entry en WHERE en.series_id = ?1 AND en.deleted_at IS NULL AND en.out_of_numbering = 0 AND en.number IS NOT NULL
                      ORDER BY en.sort_key",
                )?
                .query_map([&target], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let year: i64 = c.query_row("SELECT CAST(strftime('%Y', 'now') AS INTEGER)", [], |r| r.get(0))?;
            let today: String = c.query_row("SELECT date('now')", [], |r| r.get(0))?;
            let owned = tomes.iter().filter(|t| t.3).count();
            let rows: Vec<String> = tomes
                .iter()
                .map(|(n, t, p, have, cover)| {
                    let soon = p.as_deref().is_some_and(|p| if p.len() >= 10 { p[..10] > *today } else { p.get(..4).and_then(|y| y.parse::<i64>().ok()).is_some_and(|y| y > year) });
                    let (cls, word) = if *have { ("ok", "Nous l'avons") } else if soon { ("soon", "À paraître") } else { ("miss", "Manque") };
                    format!(
                        r#"<li class="{cls}">{}<div><b>T.{} {}</b><span class="tag">{word}</span></div></li>"#,
                        img(cover, &mut covers, "c"),
                        esc(n),
                        esc(t.as_deref().unwrap_or(""))
                    )
                })
                .collect();
            (name.clone(), format!("<h1>{}</h1><p class=\"m\">{owned} tome{} sur {} chez nous</p><ul class=\"l\">{}</ul>", esc(&name), if owned > 1 { "s" } else { "" }, tomes.len(), rows.join("")))
        }
    };
    let html = format!(
        r#"<!DOCTYPE html><html lang="fr"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex, nofollow"><meta name="referrer" content="no-referrer"><title>{t}</title><style>{CSS}</style></head>
<body><main>{body}<p class="f">Partagé depuis Tranche, le catalogue de livres d'un foyer.</p></main></body></html>"#,
        t = esc(&title)
    );
    Ok(Some((html, covers)))
}

const CSS: &str = "
:root{color-scheme:light dark;--bg:#f6f4ef;--fg:#1d1d1f;--mut:#6b6b70;--line:#e2ded5;--ok:#2f8f58;--miss:#c06414;--card:#fff}
@media (prefers-color-scheme:dark){:root{--bg:#16171b;--fg:#ececef;--mut:#a0a3ab;--line:#33363e;--card:#1e2025}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.45 -apple-system,BlinkMacSystemFont,'Segoe UI',system-ui,sans-serif}
main{max-width:760px;margin:0 auto;padding:1.5rem 1rem 3rem}h1{font-size:1.5rem;margin:.2rem 0 .4rem}
.m{color:var(--mut);margin:.2rem 0 1rem}.l{list-style:none;padding:0;margin:0;display:grid;gap:.6rem}
.l li{display:flex;gap:.8rem;align-items:center;background:var(--card);border:1px solid var(--line);border-radius:10px;padding:.6rem}
.l li div{display:flex;flex-direction:column;min-width:0}.l li span{color:var(--mut);font-size:.88rem}
.c{width:48px;height:72px;object-fit:cover;border-radius:4px;flex:none;background:var(--line)}
.big{width:180px;max-width:40vw;border-radius:6px;flex:none;background:var(--line);aspect-ratio:2/3;object-fit:cover}
.hero{display:flex;gap:1.2rem;align-items:flex-start}.d{margin-top:1.2rem;white-space:pre-line}
.tag{font-weight:600}.ok .tag{color:var(--ok)}.miss .tag{color:var(--miss)}.f{margin-top:2.5rem;color:var(--mut);font-size:.8rem}
";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn share_pages() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        db::declare_user(&c, "alice", "Alice").unwrap();
        let ed = db::new_id();
        c.execute("INSERT INTO edition (id, isbn13, title, cover_path, created_at, updated_at) VALUES (?1, '9782800117911', 'Un <titre>', 'a.jpg', 0, 0)", [&ed]).unwrap();
        c.execute("INSERT INTO wish (id, user, edition_id, created_at, updated_at) VALUES ('w', 'alice', ?1, 1, 1)", [&ed]).unwrap();
        let t = create(&c, "envies", "alice", "alice").unwrap();
        assert_eq!(create(&c, "envies", "alice", "alice").unwrap(), t, "même lien");
        assert!(t.len() >= 32);
        let (html, covers) = page(&c, &t).unwrap().unwrap();
        assert!(html.contains("Envies d’Alice") && html.contains("Un &lt;titre&gt;"));
        assert!(covers.contains("a.jpg"));
        // Livre arrivé : l'envie disparaît de la page.
        c.execute("INSERT INTO copy (id, edition_id, owner, status, created_at, updated_at) VALUES ('k', ?1, 'alice', 'possede', 5, 5)", [&ed]).unwrap();
        assert!(!page(&c, &t).unwrap().unwrap().0.contains("titre"));
        assert!(create(&c, "livre", "inconnu", "alice").is_err());
        let l = create(&c, "livre", &ed, "alice").unwrap();
        assert!(page(&c, &l).unwrap().unwrap().0.contains("EAN 9782800117911"));
        revoke(&c, &l).unwrap();
        assert!(page(&c, &l).unwrap().is_none());
        assert!(page(&c, "nimporte").unwrap().is_none());
    }
}
