//! Tomes d'une série d'après Wikidata, en complément de la BnF.
//!
//! La BnF n'attribue pas toujours un numéro de tome : une édition originale peut n'avoir qu'une collection
//! sans numéro, ses rééditions une autre série (« la grande collection »). Wikidata décrit en revanche
//! beaucoup de séries album par album : « partie de la série » (P179) avec un « numéro » (P1545).
//! On ne s'en sert que pour connaître les tomes (numéro, titre, année), jamais pour les éditions.

use crate::db;
use anyhow::{Context, Result};
use serde_json::Value;

const ENDPOINT: &str = "https://query.wikidata.org/sparql";

#[derive(Debug, Clone, PartialEq)]
pub struct Album {
    pub number: String,
    pub title: String,
    pub year: Option<String>,
}

/// Albums numérotés des séries Wikidata dont le libellé français est `name`, regroupés par série.
pub async fn albums(http: &reqwest::Client, name: &str) -> Result<Vec<Vec<Album>>> {
    let lit = literal(name);
    run(http, &format!("VALUES ?l {{ {lit}@fr {lit}@en }}\n  ?s rdfs:label ?l .")).await
}

/// Albums numérotés des séries Wikidata qui contiennent l'un de nos tomes (même titre, même numéro) : une série que
/// Wikidata nomme autrement que nous (« Harry Hole » pour « Une enquête de l'inspecteur Harry Hole »), retrouvée
/// par ses tomes. Le numéro écarte d'emblée les séries immenses qui ont un épisode du même nom.
pub async fn albums_of_members(http: &reqwest::Client, known: &[(String, String)]) -> Result<Vec<Vec<Album>>> {
    let values: Vec<String> = member_pairs(known).iter().map(|(t, n)| format!("({}@fr {})", literal(t), literal(n))).collect();
    if values.is_empty() {
        return Ok(Vec::new());
    }
    // Sans l'optimiseur, la requête part de nos titres (3 s) au lieu de parcourir toutes les séries (délai dépassé).
    run(
        http,
        &format!(
            "hint:Query hint:optimizer \"None\" .\n  VALUES (?l ?k) {{ {} }}\n  ?m rdfs:label ?l .\n  ?m p:P179 ?x . ?x ps:P179 ?s ; pq:P1545 ?k .",
            values.join(" ")
        ),
    )
    .await
}

/// (titre, numéro) de nos tomes numérotés, titres tels quels et en casse de phrase (« Le Bonhomme de neige » →
/// « Le bonhomme de neige ») : les libellés Wikidata suivent l'une ou l'autre. Trente tomes au plus.
fn member_pairs(known: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (n, t) in known.iter().filter(|(n, t)| db::is_regular_number(n) && !t.trim().is_empty()).take(30) {
        let t = t.trim();
        let mut chars = t.chars();
        let sentence: String = chars.next().into_iter().flat_map(char::to_uppercase).chain(chars.flat_map(char::to_lowercase)).collect();
        for v in [t.to_string(), sentence] {
            if !out.iter().any(|(o, k)| *o == v && k == n) {
                out.push((v, n.clone()));
            }
        }
    }
    out
}

fn literal(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

async fn run(http: &reqwest::Client, series_clause: &str) -> Result<Vec<Vec<Album>>> {
    let query = format!(
        r#"SELECT DISTINCT ?s ?n ?t ?d WHERE {{
  {series_clause}
  ?st ps:P179 ?s . ?a p:P179 ?st . ?st pq:P1545 ?n .
  OPTIONAL {{ ?a rdfs:label ?t FILTER(lang(?t) = "fr") }}
  OPTIONAL {{ ?a wdt:P577 ?d }}
}} LIMIT 2000"#
    );
    let body: Value = http
        .get(ENDPOINT)
        .query(&[("query", query.as_str()), ("format", "json")])
        .header("Accept", "application/sparql-results+json")
        .send()
        .await?
        .error_for_status()?
        .json()
        .await
        .context("réponse Wikidata illisible")?;
    Ok(parse(&body))
}

fn parse(body: &Value) -> Vec<Vec<Album>> {
    let mut groups: Vec<(String, Vec<Album>)> = Vec::new();
    let rows = body["results"]["bindings"].as_array().cloned().unwrap_or_default();
    for r in rows {
        let get = |k: &str| r[k]["value"].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
        let (Some(s), Some(number), Some(title)) = (get("s"), get("n"), get("t")) else { continue };
        if !db::is_regular_number(&number) {
            continue;
        }
        let year = get("d").and_then(|d| d.get(..4).filter(|y| y.chars().all(|c| c.is_ascii_digit())).map(str::to_string));
        let i = match groups.iter().position(|(k, _)| *k == s) {
            Some(i) => i,
            None => {
                groups.push((s, Vec::new()));
                groups.len() - 1
            }
        };
        let list = &mut groups[i].1;
        // Plusieurs dates de parution pour un album : la plus ancienne.
        if let Some(a) = list.iter_mut().find(|a| a.number == number) {
            if year.is_some() && (a.year.is_none() || year < a.year) {
                a.year = year;
            }
        } else {
            list.push(Album { number, title, year });
        }
    }
    groups.into_iter().map(|(_, l)| l).collect()
}

/// La série Wikidata qui correspond à la nôtre : celle dont les titres recoupent le plus nos tomes connus
/// (même numéro, même titre). Au moins deux recoupements, pour écarter les homonymes.
pub fn best_match(groups: Vec<Vec<Album>>, known: &[(String, String)]) -> Option<Vec<Album>> {
    let score = |g: &Vec<Album>| {
        g.iter()
            .filter(|a| known.iter().any(|(n, t)| *n == a.number && db::name_key(t) == db::name_key(&a.title)))
            .count()
    };
    groups.into_iter().map(|g| (score(&g), g)).filter(|(s, _)| *s >= 2).max_by_key(|(s, _)| *s).map(|(_, g)| g)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row(s: &str, n: &str, t: &str, d: Option<&str>) -> Value {
        let mut r = json!({ "s": { "value": s }, "n": { "value": n }, "t": { "value": t } });
        if let Some(d) = d {
            r["d"] = json!({ "value": d });
        }
        r
    }

    #[test]
    fn albums_regroupes_et_recoupes() {
        let body = json!({ "results": { "bindings": [
            row("Q1", "1", "Premier album", Some("1961-10-29T00:00:00Z")),
            row("Q1", "2", "Deuxième album", Some("1962-01-01T00:00:00Z")),
            row("Q1", "2", "Deuxième album", Some("1960-05-01T00:00:00Z")),
            row("Q1", "3", "Le Troisième", None),
            row("Q1", "HS", "Hors-série", None),
            row("Q2", "1", "Autre chose", None),
            row("Q2", "2", "Deuxième album", None),
        ] } });
        let groups = parse(&body);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].len(), 3, "le hors-série n'a pas de numéro régulier");
        assert_eq!(groups[0][1].year.as_deref(), Some("1960"), "la plus ancienne date");
        let known = vec![("1".to_string(), "Premier album".to_string()), ("2".to_string(), "Deuxième  ALBUM".to_string())];
        let g = best_match(groups.clone(), &known).expect("Q1 recoupe deux tomes");
        assert_eq!(g[2].title, "Le Troisième");
        assert!(best_match(groups, &known[..1]).is_none(), "un seul recoupement ne suffit pas");
    }

    #[test]
    fn tomes_pour_la_recherche() {
        let known = vec![("7".to_string(), "Le Bonhomme de neige".to_string()), ("11".to_string(), "Police".to_string()), ("HS".to_string(), "Hors-série".to_string())];
        let v = member_pairs(&known);
        let p = |t: &str, n: &str| (t.to_string(), n.to_string());
        assert_eq!(v, vec![p("Le Bonhomme de neige", "7"), p("Le bonhomme de neige", "7"), p("Police", "11")]);
        assert_eq!(literal(r#"Dit "non""#), r#""Dit \"non\"""#);
    }
}
