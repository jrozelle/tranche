//! Liens de partage publics, en lecture seule : la liste d'envies d'une personne, la fiche d'un livre, une série.
//! Le lien porte un jeton tiré au hasard (impossible à deviner) ; la page ne montre que ce qu'elle partage, sans
//! propriétaires, prix payés ni autres livres. Ces adresses (`/partage/…`) sont les seules ouvertes sans connexion.
//!
//! Cadeaux : qui donne son prénom voit les réservations et réserve. La personne qui reçoit ne doit pas les voir :
//! quand elle est connectée à Tranche dans ce navigateur (`viewer`), ses envies ne montrent ni réservation ni bouton,
//! et « Je l'offre » ou « Annuler » sur ses envies sont refusés, avec son lien comme avec le lien de la famille.

use crate::db;
use anyhow::Result;
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use rand_core::{OsRng, RngCore};
use rusqlite::{Connection, OptionalExtension};
use std::collections::HashSet;

pub const KINDS: &[&str] = &["envies", "livre", "serie"];

/// Lien des envies de toute la famille (une seule page, chaque personne en section) : cible « * ».
pub const FAMILY: &str = "*";

/// Le lien actif de cet objet, créé au besoin (un seul par objet : le repartager donne le même).
pub fn create(c: &Connection, kind: &str, target: &str, user: &str) -> Result<String> {
    // Erreurs de la demande (400, en français), pas du serveur.
    if !KINDS.contains(&kind) {
        return Err(crate::auth::refused("partage inconnu"));
    }
    let exists: bool = match kind {
        "envies" if target == FAMILY => true,
        "envies" => c.query_row("SELECT EXISTS (SELECT 1 FROM user WHERE name = ?1 AND deleted_at IS NULL)", [target], |r| r.get(0))?,
        "livre" => c.query_row("SELECT EXISTS (SELECT 1 FROM edition WHERE id = ?1 AND deleted_at IS NULL)", [target], |r| r.get(0))?,
        _ => c.query_row("SELECT EXISTS (SELECT 1 FROM series WHERE id = ?1 AND deleted_at IS NULL)", [target], |r| r.get(0))?,
    };
    if !exists {
        return Err(crate::auth::refused("rien à partager : ce livre, cette série ou cette personne n’existe plus"));
    }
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
    // Série et tome ; une intégrale (plusieurs tomes numérotés) dit lesquels : « Gideon Falls · Intégrale T.4 à 6 »,
    // pas « T.4 » (un donneur achèterait le tome seul).
    let series: Option<String> = c
        .query_row(
            "SELECT s.name, sum(en.out_of_numbering = 0 AND en.number IS NOT NULL),
                    (SELECT e2.number FROM series_entry_edition l2 JOIN series_entry e2 ON e2.id = l2.entry_id AND e2.deleted_at IS NULL
                      WHERE l2.edition_id = ?1 AND l2.deleted_at IS NULL AND e2.series_id = s.id AND e2.out_of_numbering = 0 AND e2.number IS NOT NULL
                      ORDER BY e2.sort_key LIMIT 1),
                    (SELECT e2.number FROM series_entry_edition l2 JOIN series_entry e2 ON e2.id = l2.entry_id AND e2.deleted_at IS NULL
                      WHERE l2.edition_id = ?1 AND l2.deleted_at IS NULL AND e2.series_id = s.id AND e2.out_of_numbering = 0 AND e2.number IS NOT NULL
                      ORDER BY e2.sort_key DESC LIMIT 1)
               FROM series_entry_edition l JOIN series_entry en ON en.id = l.entry_id AND en.deleted_at IS NULL
               JOIN series s ON s.id = en.series_id AND s.deleted_at IS NULL
              WHERE l.edition_id = ?1 AND l.deleted_at IS NULL
              GROUP BY s.id ORDER BY min(en.out_of_numbering), min(en.sort_key) LIMIT 1",
            [edition_id],
            |r| {
                let (name, n, first, last): (String, i64, Option<String>, Option<String>) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                Ok(match (n, first, last) {
                    (n, Some(a), Some(b)) if n > 1 => format!("{name} · Intégrale T.{a} à {b}"),
                    (1, Some(a), _) => format!("{name} · T.{a}"),
                    _ => name,
                })
            },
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

/// Qui offre, sur cette page : un prénom libre et une clé tirée au hasard (cookie de son navigateur).
#[derive(Clone, Debug)]
pub struct Giver {
    pub name: String,
    pub key: String,
}

/// Envies encore ouvertes d'une personne : (édition, note), dans l'ordre où elles ont été notées. Comme dans
/// l'appli, une envie comblée (le livre, ou ce tome arrivé depuis) ne s'affiche plus.
fn open_wishes(c: &Connection, user: &str) -> Result<Vec<(String, Option<String>)>> {
    let open: Vec<(String, Option<String>, i64)> = c
        .prepare(
            "SELECT w.edition_id, w.note, w.created_at FROM wish w WHERE w.user = ?1 AND w.deleted_at IS NULL
               AND NOT EXISTS (SELECT 1 FROM copy k WHERE k.edition_id = w.edition_id AND k.deleted_at IS NULL)
               AND NOT EXISTS (SELECT 1 FROM series_entry_edition l JOIN series_entry en ON en.id = l.entry_id AND en.out_of_numbering = 0
                                 JOIN series_entry_edition l2 ON l2.entry_id = en.id AND l2.deleted_at IS NULL
                                 JOIN copy k ON k.edition_id = l2.edition_id AND k.deleted_at IS NULL AND k.created_at >= w.created_at
                                WHERE l.edition_id = w.edition_id AND l.deleted_at IS NULL)
             ORDER BY w.created_at",
        )?
        .query_map([user], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    let mut out = Vec::with_capacity(open.len());
    for (edition, note, since) in open {
        if !same_work_arrived(c, &edition, since)? {
            out.push((edition, note));
        }
    }
    Ok(out)
}

/// Le même livre, hors série, est-il arrivé dans une autre édition depuis `since` ? Même titre et sous-titre, un
/// auteur en commun ; deux tomes numérotés n'en relèvent pas (leur numéro décide). Même règle que `sameWork` (appli).
fn same_work_arrived(c: &Connection, edition: &str, since: i64) -> Result<bool> {
    let work = |title: &str, subtitle: Option<&str>| {
        let key = db::name_key(&format!("{title} {}", subtitle.unwrap_or("")));
        key.split(' ').filter(|w| !matches!(*w, "le" | "la" | "les" | "l")).collect::<Vec<_>>().join(" ")
    };
    let (title, subtitle): (String, Option<String>) =
        c.query_row("SELECT title, subtitle FROM edition WHERE id = ?1", [edition], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let wanted = work(&title, subtitle.as_deref());
    let mut arrived = c.prepare(
        "WITH numbered AS (SELECT l.edition_id FROM series_entry_edition l JOIN series_entry en ON en.id = l.entry_id
                            WHERE l.deleted_at IS NULL AND en.deleted_at IS NULL AND en.out_of_numbering = 0)
         SELECT DISTINCT e.title, e.subtitle FROM edition_contributor mine
           JOIN edition_contributor theirs ON theirs.contributor_id = mine.contributor_id AND theirs.deleted_at IS NULL
           JOIN edition e ON e.id = theirs.edition_id AND e.deleted_at IS NULL
           JOIN copy k ON k.edition_id = e.id AND k.deleted_at IS NULL AND k.created_at >= ?2
          WHERE mine.edition_id = ?1 AND mine.deleted_at IS NULL
            AND NOT (?1 IN (SELECT edition_id FROM numbered) AND e.id IN (SELECT edition_id FROM numbered))",
    )?;
    let titles = arrived
        .query_map(rusqlite::params![edition, since], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok(!wanted.is_empty() && titles.iter().any(|(t, s)| work(t, s.as_deref()) == wanted))
}

/// Les personnes d'un lien d'envies : la cible, ou tout le foyer (lien de famille) qui a au moins une envie ouverte.
fn recipients(c: &Connection, target: &str) -> Result<Vec<(String, String)>> {
    let all: Vec<(String, String)> = if target == FAMILY {
        c.prepare("SELECT name, display FROM user WHERE deleted_at IS NULL AND name <> 'commun' ORDER BY created_at, name")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?
    } else {
        c.prepare("SELECT name, display FROM user WHERE name = ?1")?.query_map([target], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<_>>()?
    };
    Ok(all)
}

/// « d’Alice », « de Bob ».
fn de(name: &str) -> String {
    if name.chars().next().is_some_and(|c| "AEIOUYÉÈÊÂÎÔÛaeiouyéèêâîôûHh".contains(c)) { format!("d’{name}") } else { format!("de {name}") }
}

/// Code-barre EAN-13 en SVG (pour le montrer en caisse ou le scanner en rayon).
pub fn ean13_svg(code: &str) -> Option<String> {
    let d: Vec<usize> = code.chars().map(|c| c.to_digit(10).map(|x| x as usize)).collect::<Option<_>>()?;
    if d.len() != 13 {
        return None;
    }
    const L: [&str; 10] = ["0001101", "0011001", "0010011", "0111101", "0100011", "0110001", "0101111", "0111011", "0110111", "0001011"];
    const PARITY: [&str; 10] = ["LLLLLL", "LLGLGG", "LLGGLG", "LLGGGL", "LGLLGG", "LGGLLG", "LGGGLL", "LGLGLG", "LGLGGL", "LGGLGL"];
    let r = |x: usize| L[x].chars().map(|b| if b == '0' { '1' } else { '0' }).collect::<String>();
    let g = |x: usize| r(x).chars().rev().collect::<String>();
    let mut bits = String::from("101");
    for (i, p) in PARITY[d[0]].chars().enumerate() {
        bits += &if p == 'L' { L[d[i + 1]].to_string() } else { g(d[i + 1]) };
    }
    bits += "01010";
    for x in &d[7..13] {
        bits += &r(*x);
    }
    bits += "101";
    let bars: String = bits
        .chars()
        .enumerate()
        .filter(|(_, b)| *b == '1')
        .map(|(i, _)| {
            let guard = i < 3 || (45..50).contains(&i) || i >= 92;
            format!(r#"<rect x="{}" y="0" width="1" height="{}"/>"#, i + 9, if guard { 56 } else { 50 })
        })
        .collect();
    Some(format!(
        r##"<svg class="ean" viewBox="0 0 113 66" role="img" aria-label="Code-barre {code}"><rect width="113" height="66" fill="#fff"/><g fill="#000">{bars}</g><text x="56.5" y="64" text-anchor="middle" font-size="9" font-family="monospace" fill="#000">{code}</text></svg>"##
    ))
}

/// Ce que fait un formulaire de la page partagée.
pub enum Act {
    /// Prénom donné : le cookie du donneur à poser.
    Giver(Giver),
    /// Oublier le donneur (« ce n'est pas moi »).
    Forget,
    /// Message à afficher (réservation, annulation, vérification d'un livre).
    Message(String),
}

/// Message à la personne qui reçoit, si elle tente de réserver ou d'annuler sur ses propres envies.
pub const OWN_WISH: &str = "Ce sont vos envies : la surprise reste entière, vous ne pouvez ni les réserver ni voir qui les offre.";

/// Formulaires de la page des envies : prénom du donneur, « Je l'offre », annuler, « l'a-t-il déjà ? ».
/// `viewer` : la personne connectée à Tranche dans ce navigateur, s'il y en a une.
pub fn act(
    c: &Connection,
    token: &str,
    form: &std::collections::HashMap<String, String>,
    giver: Option<&Giver>,
    viewer: Option<&str>,
) -> Result<Option<Act>> {
    let row: Option<(String, String)> = c
        .query_row("SELECT kind, target FROM share WHERE token = ?1 AND revoked_at IS NULL", [token], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    let Some((kind, target)) = row else { return Ok(None) };
    if kind != "envies" {
        return Ok(None);
    }
    let field = |k: &str| form.get(k).map(|v| v.trim().to_string()).unwrap_or_default();
    let people = recipients(c, &target)?;
    match field("a").as_str() {
        "giver" => {
            let name: String = field("name").chars().filter(|c| !c.is_control()).take(40).collect();
            anyhow::ensure!(!name.is_empty(), "votre prénom ?");
            let mut raw = [0u8; 16];
            OsRng.fill_bytes(&mut raw);
            Ok(Some(Act::Giver(Giver { name, key: B64.encode(raw) })))
        }
        "forget" => Ok(Some(Act::Forget)),
        "offer" | "cancel" => {
            let (who, ed) = (field("who"), field("ed"));
            // Avant tout le reste : même « Déjà réservé par … » dirait qui offre.
            if viewer == Some(who.as_str()) {
                return Ok(Some(Act::Message(OWN_WISH.into())));
            }
            let Some(g) = giver else { return Ok(Some(Act::Message("Indiquez d’abord votre prénom.".into()))) };
            // Seulement une envie ouverte de cette page.
            anyhow::ensure!(people.iter().any(|(n, _)| *n == who), "envie inconnue");
            anyhow::ensure!(open_wishes(c, &who)?.iter().any(|(e, _)| *e == ed), "cette envie n’est plus sur la liste");
            if field("a") == "offer" {
                let taken: Option<(String, String)> = c
                    .query_row("SELECT giver, giver_key FROM gift WHERE recipient = ?1 AND edition_id = ?2 AND cancelled_at IS NULL", [&who, &ed], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                if let Some((other, key)) = taken {
                    return Ok(Some(Act::Message(if key == g.key { "Vous l’offrez déjà.".into() } else { format!("Déjà réservé par {other}.") })));
                }
                c.execute(
                    "INSERT INTO gift (id, recipient, edition_id, giver, giver_key, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    rusqlite::params![db::new_id(), who, ed, g.name, g.key, db::now_ms()],
                )?;
                Ok(Some(Act::Message("C’est noté : vous l’offrez. Les autres le verront réservé ; la personne qui le reçoit, non.".into())))
            } else {
                c.execute(
                    "UPDATE gift SET cancelled_at = ?4 WHERE recipient = ?1 AND edition_id = ?2 AND giver_key = ?3 AND cancelled_at IS NULL",
                    rusqlite::params![who, ed, g.key, db::now_ms()],
                )?;
                Ok(Some(Act::Message("Réservation annulée.".into())))
            }
        }
        "check" => {
            let Some(code) = crate::isbn::book_code(&field("code")) else {
                return Ok(Some(Act::Message("Ce n’est pas un code-barre de livre (13 chiffres, 978 ou 979, ou un ISBN à 10 caractères).".into())));
            };
            let names: Vec<String> = people.iter().map(|(_, d)| d.clone()).collect();
            let them = if target == FAMILY { "la famille".to_string() } else { names.first().cloned().unwrap_or_default() };
            let ed: Option<(String, String)> =
                c.query_row("SELECT id, title FROM edition WHERE isbn13 = ?1 AND deleted_at IS NULL", [&code], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let Some((ed, title)) = ed else {
                return Ok(Some(Act::Message(format!("Pas dans la bibliothèque {} : vous pouvez l’offrir.", de(&them)))));
            };
            let owned: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM copy WHERE edition_id = ?1 AND deleted_at IS NULL)", [&ed], |r| r.get(0))?;
            let same_tome: bool = c.query_row(
                "SELECT EXISTS (SELECT 1 FROM series_entry_edition l JOIN series_entry en ON en.id = l.entry_id AND en.out_of_numbering = 0
                                  JOIN series_entry_edition l2 ON l2.entry_id = en.id AND l2.deleted_at IS NULL
                                  JOIN copy k ON k.edition_id = l2.edition_id AND k.deleted_at IS NULL
                                 WHERE l.edition_id = ?1 AND l.deleted_at IS NULL)",
                [&ed],
                |r| r.get(0),
            )?;
            let wished = people.iter().find(|(n, _)| open_wishes(c, n).map(|w| w.iter().any(|(e, _)| *e == ed)).unwrap_or(false));
            Ok(Some(Act::Message(if owned {
                format!("« {title} » : déjà dans la bibliothèque {}.", de(&them))
            } else if same_tome {
                format!("« {title} » : ce tome est déjà dans la bibliothèque {} (dans une autre édition).", de(&them))
            } else if let Some((_, d)) = wished {
                format!("« {title} » : c’est dans les envies {} ! Réservez-le plus bas.", de(d))
            } else {
                format!("« {title} » : pas dans la bibliothèque {} : vous pouvez l’offrir.", de(&them))
            })))
        }
        _ => Ok(None),
    }
}

/// Page publique et les couvertures qu'elle a le droit de servir. None : lien inconnu ou retiré.
pub fn page(c: &Connection, token: &str) -> Result<Option<(String, HashSet<String>)>> {
    page_for(c, token, None, None, None)
}

/// La page vue par un donneur (réservations visibles, boutons « Je l'offre ») avec un message éventuel. `viewer` : la
/// personne connectée à Tranche dans ce navigateur ; ses propres envies ne montrent rien des réservations.
pub fn page_for(
    c: &Connection,
    token: &str,
    giver: Option<&Giver>,
    viewer: Option<&str>,
    message: Option<&str>,
) -> Result<Option<(String, HashSet<String>)>> {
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
            let people = recipients(c, &target)?;
            let family = target == FAMILY;
            let gifts: Vec<(String, String, String, String)> = c
                .prepare("SELECT recipient, edition_id, giver, giver_key FROM gift WHERE cancelled_at IS NULL")?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
                .collect::<rusqlite::Result<_>>()?;
            let mut sections = Vec::new();
            let mut total = 0;
            for (who, display) in &people {
                let wishes = open_wishes(c, who)?;
                let items: Vec<String> = wishes
                    .iter()
                    .filter_map(|(e, note)| book(c, e).ok().flatten().map(|b| (e, note, b)))
                    .map(|(e, note, b)| {
                        let mut html = line(&b, &mut covers);
                        let note = note.as_deref().filter(|n| !n.trim().is_empty()).map(|n| format!(r#"<span class="note">« {} »</span>"#, esc(n))).unwrap_or_default();
                        // Réservations : seulement pour qui a donné son prénom, et jamais pour la personne qui reçoit.
                        let gift = gifts.iter().find(|(r, ed, _, _)| r == who && ed == e);
                        let offer = match (giver, gift) {
                            _ if viewer == Some(who.as_str()) => String::new(),
                            (None, _) => String::new(),
                            (Some(g), Some((_, _, name, key))) if *key == g.key => format!(
                                r#"<form method="post" class="gift mine"><input type="hidden" name="who" value="{w}"><input type="hidden" name="ed" value="{e}"><span>🎁 Vous l’offrez</span><button name="a" value="cancel" class="lnk">Annuler</button></form>"#,
                                w = esc(who), e = esc(e)
                            ),
                            (Some(_), Some((_, _, name, _))) => format!(r#"<p class="gift taken">🎁 Réservé par {}</p>"#, esc(name)),
                            (Some(_), None) => format!(
                                r#"<form method="post" class="gift"><input type="hidden" name="who" value="{w}"><input type="hidden" name="ed" value="{e}"><button name="a" value="offer" class="btn">Je l’offre</button></form>"#,
                                w = esc(who), e = esc(e)
                            ),
                        };
                        let buy = b.isbn.as_deref().map(|i| {
                            format!(
                                r#"<span class="buy"><a href="https://www.placedeslibraires.fr/listeliv.php?base=allbooks&amp;mots_recherche={i}" rel="noopener noreferrer" target="_blank">Chez un libraire</a>{}</span>"#,
                                ean13_svg(i).map(|svg| format!("<details><summary>Code-barre</summary>{svg}</details>")).unwrap_or_default()
                            )
                        });
                        html = html.replacen("</div></li>", &format!("{note}{}{offer}</div></li>", buy.unwrap_or_default()), 1);
                        html
                    })
                    .collect();
                if items.is_empty() && family {
                    continue;
                }
                total += items.len();
                let list = if items.is_empty() { "<p class=\"m\">Pas d’envie notée pour l’instant.</p>".to_string() } else { format!("<ul class=\"l\">{}</ul>", items.join("")) };
                sections.push(if family { format!("<h2>Envies {}</h2>{list}", esc(&de(display))) } else { list });
            }
            // Sa propre liste : rien à réserver, et la surprise reste entière.
            let own = !family && viewer.is_some_and(|v| people.iter().any(|(n, _)| n == v));
            let who_line = match giver {
                _ if own => r#"<p class="giver own">C’est votre liste : vous ne voyez pas ce que d’autres vous offrent.</p>"#.to_string(),
                Some(g) => format!(
                    r#"<form method="post" class="giver">Vous êtes <b>{}</b>&nbsp;· <button name="a" value="forget" class="lnk">Ce n’est pas moi</button></form>"#,
                    esc(&g.name)
                ),
                None => r#"<form method="post" class="giver ask"><p class="q">Vous voulez offrir un livre ?</p><label>Votre prénom <input name="name" maxlength="40" autocomplete="given-name" required></label><button name="a" value="giver" class="btn">Continuer</button><span class="m">Vous verrez ce que d’autres ont déjà réservé et pourrez réserver à votre tour. La personne qui reçoit ne le voit pas depuis son compte.</span></form>"#.to_string(),
            };
            let check = r#"<form method="post" class="check"><p class="q">En librairie, vous hésitez ?</p><label>Code-barre du livre <input name="code" inputmode="numeric" autocomplete="off" placeholder="978…" required></label><button name="a" value="check" class="btn">L’ont-ils déjà ?</button></form>"#;
            let flash = message.map(|m| format!(r#"<p class="flash" role="status">{}</p>"#, esc(m))).unwrap_or_default();
            let title = if family { "Envies de la famille".to_string() } else { format!("Envies {}", de(&people.first().map(|p| p.1.clone()).unwrap_or_default())) };
            let count = if family && sections.is_empty() { "<p class=\"m\">Pas d’envie notée pour l’instant.</p>".to_string() } else { format!("<p class=\"m\">{total} livre{}</p>", if total > 1 { "s" } else { "" }) };
            (title.clone(), format!("<h1>{}</h1>{count}{flash}{who_line}{}{check}", esc(&title), sections.join("")))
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
            // (numéro, titre, parution, possédé, couverture)
            type Tome = (String, Option<String>, Option<String>, bool, Option<String>);
            let tomes: Vec<Tome> = c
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
                    let soon = p.as_deref().is_some_and(|p| if p.len() >= 10 { p.get(..10).is_some_and(|d| d > today.as_str()) } else { p.get(..4).and_then(|y| y.parse::<i64>().ok()).is_some_and(|y| y > year) });
                    let (cls, word) = if *have { ("ok", "Nous l’avons") } else if soon { ("soon", "À paraître") } else { ("miss", "Manque") };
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
<body><main>{body}<p class="f">Partagé depuis Tranche, le catalogue de livres d’un foyer.</p></main></body></html>"#,
        t = esc(&title)
    );
    Ok(Some((html, covers)))
}

/// En-tête Content-Security-Policy des pages partagées : aucun script, ce style en ligne seulement (par son empreinte).
pub fn csp() -> &'static str {
    static CSP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CSP.get_or_init(|| crate::headers::page_csp(CSS))
}

const CSS: &str = "
:root{color-scheme:light dark;--bg:#f6f4ef;--fg:#1d1d1f;--mut:#6b6b70;--line:#e2ded5;--ok:#24774a;--miss:#a3520f;--card:#fff}
@media (prefers-color-scheme:dark){:root{--bg:#16171b;--fg:#ececef;--mut:#a0a3ab;--line:#33363e;--card:#1e2025;--ok:#3fb470;--miss:#ec8a3e}}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.45 -apple-system,BlinkMacSystemFont,'Segoe UI',system-ui,sans-serif}
main{max-width:760px;margin:0 auto;padding:1.5rem 1rem 3rem}h1{font-size:1.5rem;margin:.2rem 0 .4rem}
.m{color:var(--mut);margin:.2rem 0 1rem}.l{list-style:none;padding:0;margin:0;display:grid;gap:.6rem}
.l li{display:flex;gap:.8rem;align-items:flex-start;background:var(--card);border:1px solid var(--line);border-radius:10px;padding:.6rem}
.l li div{display:flex;flex-direction:column;min-width:0}.l li span{color:var(--mut);font-size:.88rem}
.c{width:48px;height:72px;object-fit:cover;border-radius:4px;flex:none;background:var(--line)}
.big{width:180px;max-width:40vw;border-radius:6px;flex:none;background:var(--line);aspect-ratio:2/3;object-fit:cover}
.hero{display:flex;gap:1.2rem;align-items:flex-start}.d{margin-top:1.2rem;white-space:pre-line}
.tag{font-weight:600}.ok .tag{color:var(--ok)}.miss .tag{color:var(--miss)}.f{margin-top:2.5rem;color:var(--mut);font-size:.8rem}
h2{font-size:1.1rem;margin:1.6rem 0 .6rem}.note{font-style:italic}
.btn{font:inherit;font-weight:600;padding:.45rem .9rem;border-radius:8px;border:1px solid var(--line);background:var(--fg);color:var(--bg);cursor:pointer;min-height:44px}
.lnk{font:inherit;font-weight:600;background:none;border:0;color:var(--miss);text-decoration:none;cursor:pointer;padding:0 .2rem;min-height:44px}
.gift{display:flex;gap:.5rem;align-items:center;margin:.4rem 0 0}.gift.taken,.gift.mine span{color:var(--ok);font-weight:600}
.giver,.check{display:flex;flex-wrap:wrap;gap:.5rem;align-items:end;background:var(--card);border:1px solid var(--line);border-radius:10px;padding:.8rem;margin:0 0 1rem}
.check{margin-top:1.6rem}.giver label,.check label{display:flex;flex-direction:column;gap:.3rem;flex:1 1 220px;font-weight:600}
.giver input,.check input{font:inherit;padding:.5rem .6rem;border-radius:8px;border:1px solid var(--line);background:var(--bg);color:var(--fg)}
.giver .m{flex-basis:100%;margin:0;font-size:.88rem}.flash{background:var(--card);border-left:4px solid var(--ok);padding:.7rem .9rem;border-radius:6px}
.buy{display:flex;flex-wrap:wrap;gap:.8rem;align-items:baseline;font-size:.88rem;margin-top:.3rem}.buy a{color:var(--miss)}
.buy a,.buy summary{display:inline-flex;align-items:center;min-height:44px;padding:0 .2rem}
.buy summary{cursor:pointer;color:var(--miss)}.buy a,.buy summary{font-weight:600;text-decoration:none}
.q{flex-basis:100%;margin:0;font-weight:600}.giver input::placeholder,.check input::placeholder{font-weight:400}.ean{display:block;width:min(260px,70vw);height:auto;margin-top:.4rem;border-radius:4px}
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

    /// Livre hors série acheté dans une autre édition : l'envie est comblée ; pas par un autre titre du même auteur,
    /// ni par un exemplaire plus ancien que l'envie.
    #[test]
    fn wish_filled_by_other_edition() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        db::declare_user(&c, "alice", "Alice").unwrap();
        c.execute_batch(
            "INSERT INTO edition (id, title, subtitle, created_at, updated_at) VALUES
               ('a', 'Guerre une', 'l''intégrale', 0, 0), ('b', 'Guerre Une - Intégrale', NULL, 0, 0), ('d', 'Guerre deux', 'l''intégrale', 0, 0);
             INSERT INTO contributor (id, name, created_at, updated_at) VALUES ('p', 'Anne Auteur', 0, 0);
             INSERT INTO edition_contributor (id, edition_id, contributor_id, role, created_at, updated_at) VALUES
               ('1', 'a', 'p', 'auteur', 0, 0), ('2', 'b', 'p', 'auteur', 0, 0), ('3', 'd', 'p', 'auteur', 0, 0);
             INSERT INTO wish (id, user, edition_id, created_at, updated_at) VALUES ('w', 'alice', 'a', 10, 10);
             INSERT INTO copy (id, edition_id, owner, status, created_at, updated_at) VALUES
               ('k1', 'd', 'alice', 'possede', 20, 20), ('k2', 'b', 'alice', 'possede', 5, 5);",
        )
        .unwrap();
        assert_eq!(open_wishes(&c, "alice").unwrap().len(), 1);
        c.execute("UPDATE copy SET created_at = 20 WHERE id = 'k2'", []).unwrap();
        assert!(open_wishes(&c, "alice").unwrap().is_empty());
    }

    /// Une date de parution écrite en toutes lettres (« … dé|but ») est coupée au 10e octet : pas de panique.
    #[test]
    fn serie_parution_accentuee() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        db::declare_user(&c, "alice", "Alice").unwrap();
        c.execute("INSERT INTO series (id, name, name_key, created_at, updated_at) VALUES ('s', 'Saga', 'saga', 0, 0)", []).unwrap();
        c.execute("INSERT INTO series_entry (id, series_id, number, sort_key, title, published, created_at, updated_at) VALUES ('t', 's', '1', 1, 'Un', 'paru en début 2001', 0, 0)", []).unwrap();
        let t = create(&c, "serie", "s", "alice").unwrap();
        assert!(page(&c, &t).unwrap().unwrap().0.contains("T.1 Un"));
    }

    #[test]
    fn gifts_on_family_page() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        db::declare_user(&c, "alice", "Alice").unwrap();
        db::declare_user(&c, "bob", "Bob").unwrap();
        let ed = db::new_id();
        c.execute("INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES (?1, '9782800117911', 'Un livre', 0, 0)", [&ed]).unwrap();
        c.execute("INSERT INTO wish (id, user, edition_id, note, created_at, updated_at) VALUES ('w', 'alice', ?1, 'en poche', 1, 1)", [&ed]).unwrap();
        let t = create(&c, "envies", FAMILY, "alice").unwrap();
        let form = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<std::collections::HashMap<_, _>>();
        // Sans prénom : pas de réservation visible ni possible.
        let (html, _) = page(&c, &t).unwrap().unwrap();
        assert!(html.contains("Envies de la famille") && html.contains("Envies d’Alice") && !html.contains("Envies de Bob"));
        assert!(html.contains("« en poche »") && html.contains("Code-barre") && !html.contains("Je l’offre"));
        let Some(Act::Giver(marie)) = act(&c, &t, &form(&[("a", "giver"), ("name", "Marie")]), None, None).unwrap() else { panic!() };
        assert!(page_for(&c, &t, Some(&marie), None, None).unwrap().unwrap().0.contains("Je l’offre"));
        act(&c, &t, &form(&[("a", "offer"), ("who", "alice"), ("ed", &ed)]), Some(&marie), None).unwrap();
        let paul = Giver { name: "Paul".into(), key: "k".into() };
        assert!(page_for(&c, &t, Some(&paul), None, None).unwrap().unwrap().0.contains("Réservé par Marie"));
        let Some(Act::Message(m)) = act(&c, &t, &form(&[("a", "offer"), ("who", "alice"), ("ed", &ed)]), Some(&paul), None).unwrap() else { panic!() };
        assert!(m.contains("Déjà réservé"));
        // Paul ne peut pas annuler la réservation de Marie ; Marie, si.
        act(&c, &t, &form(&[("a", "cancel"), ("who", "alice"), ("ed", &ed)]), Some(&paul), None).unwrap();
        assert!(page_for(&c, &t, Some(&paul), None, None).unwrap().unwrap().0.contains("Réservé par Marie"));
        act(&c, &t, &form(&[("a", "cancel"), ("who", "alice"), ("ed", &ed)]), Some(&marie), None).unwrap();
        assert!(!page_for(&c, &t, Some(&paul), None, None).unwrap().unwrap().0.contains("Réservé"));
        // Envie inconnue refusée ; vérification d'un code.
        assert!(act(&c, &t, &form(&[("a", "offer"), ("who", "bob"), ("ed", &ed)]), Some(&marie), None).is_err());
        let Some(Act::Message(m)) = act(&c, &t, &form(&[("a", "check"), ("code", "9782800117911")]), None, None).unwrap() else { panic!() };
        assert!(m.contains("envies d’Alice"), "{m}");
        let Some(Act::Message(m)) = act(&c, &t, &form(&[("a", "check"), ("code", "9782070612758")]), None, None).unwrap() else { panic!() };
        assert!(m.to_lowercase().contains("pas dans la bibliothèque"), "{m}");
        assert!(ean13_svg("9782800117911").unwrap().matches("<rect").count() > 30);
    }

    /// La personne qui reçoit, connectée, ne voit ni qui offre ni quoi, et ne peut ni réserver ni annuler ses envies :
    /// avec son propre lien comme avec celui de la famille, même après s'être déclarée donneuse.
    #[test]
    fn recipient_sees_no_gifts() {
        let c = db::open(std::path::Path::new(":memory:")).unwrap();
        db::declare_user(&c, "alice", "Alice").unwrap();
        db::declare_user(&c, "bob", "Bob").unwrap();
        let (ed, ed_bob) = (db::new_id(), db::new_id());
        c.execute("INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES (?1, '9782800117911', 'Le livre d’Alice', 0, 0)", [&ed]).unwrap();
        c.execute("INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES (?1, '9782070612758', 'Le livre de Bob', 0, 0)", [&ed_bob]).unwrap();
        c.execute("INSERT INTO wish (id, user, edition_id, created_at, updated_at) VALUES ('w1', 'alice', ?1, 1, 1)", [&ed]).unwrap();
        c.execute("INSERT INTO wish (id, user, edition_id, created_at, updated_at) VALUES ('w2', 'bob', ?1, 1, 1)", [&ed_bob]).unwrap();
        let form = |pairs: &[(&str, &str)]| pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<std::collections::HashMap<_, _>>();
        let gifts = |c: &Connection| -> Vec<(String, String, Option<i64>)> {
            c.prepare("SELECT recipient, giver, cancelled_at FROM gift ORDER BY created_at").unwrap()
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().collect::<rusqlite::Result<_>>().unwrap()
        };
        let family = create(&c, "envies", FAMILY, "alice").unwrap();
        let mine = create(&c, "envies", "alice", "alice").unwrap();
        let marie = Giver { name: "Marie".into(), key: "cle-de-marie-0123456789".into() };
        act(&c, &family, &form(&[("a", "offer"), ("who", "alice"), ("ed", &ed)]), Some(&marie), None).unwrap();
        act(&c, &family, &form(&[("a", "offer"), ("who", "bob"), ("ed", &ed_bob)]), Some(&marie), None).unwrap();
        assert_eq!(gifts(&c).len(), 2);
        // Alice s'est déclarée donneuse sous un faux prénom, dans le navigateur où elle est connectée.
        let x = Giver { name: "X".into(), key: "cle-de-alice-0123456789".into() };
        for t in [&family, &mine] {
            let (html, _) = page_for(&c, t, Some(&x), Some("alice"), None).unwrap().unwrap();
            let hers = &html[html.find("Le livre d’Alice").unwrap()..];
            let hers = &hers[..hers.find("</li>").unwrap()];
            assert!(!hers.contains("Réservé") && !hers.contains("Je l’offre") && !hers.contains("Vous l’offrez"), "{hers}");
            for a in ["offer", "cancel"] {
                let Some(Act::Message(m)) = act(&c, t, &form(&[("a", a), ("who", "alice"), ("ed", &ed)]), Some(&x), Some("alice")).unwrap() else { panic!() };
                assert_eq!(m, OWN_WISH, "{a} refusé");
                // Même la clé de Marie ne permet pas à Alice d'annuler.
                let Some(Act::Message(m)) = act(&c, t, &form(&[("a", a), ("who", "alice"), ("ed", &ed)]), Some(&marie), Some("alice")).unwrap() else { panic!() };
                assert_eq!(m, OWN_WISH);
            }
        }
        assert_eq!(gifts(&c), vec![("alice".into(), "Marie".into(), None), ("bob".into(), "Marie".into(), None)], "rien n'a bougé");
        // Sur le lien de la famille, Alice voit les réservations des envies de Bob, et peut lui offrir un livre.
        let (html, _) = page_for(&c, &family, Some(&x), Some("alice"), None).unwrap().unwrap();
        assert!(html.contains("Réservé par Marie") && !html.contains("Vous voulez offrir") && html.contains("Vous êtes <b>X</b>"));
        // Son propre lien : pas d'invitation à réserver.
        let (html, _) = page_for(&c, &mine, None, Some("alice"), None).unwrap().unwrap();
        assert!(html.contains("C’est votre liste") && !html.contains("Vous voulez offrir"));
        // Bob, connecté, voit la réservation des envies d'Alice ; un visiteur sans compte aussi, une fois son prénom donné.
        let paul = Giver { name: "Paul".into(), key: "cle-de-paul-0123456789".into() };
        assert!(page_for(&c, &mine, Some(&paul), Some("bob"), None).unwrap().unwrap().0.contains("Réservé par Marie"));
        assert!(page_for(&c, &mine, Some(&paul), None, None).unwrap().unwrap().0.contains("Réservé par Marie"));
    }
}
