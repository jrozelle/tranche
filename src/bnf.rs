//! Catalogue général de la BnF, service SRU, notices UNIMARC.
//!
//! Champs utilisés (vérifiés sur des notices de BD) :
//! 010 $a ISBN, $d prix ; 101 $a langue ; 200 $a titre, $e complément ; 210/214 $c éditeur, $d date ;
//! 215 $a pagination ; 225 $a/$v collection et numéro ; 461 $t/$v/$0 série, tome, notice de série ;
//! 700/701/702 $a nom, $b prénom, $4 code de rôle.

use crate::isbn;
use anyhow::{Context, Result};

const SRU: &str = "https://catalogue.bnf.fr/api/SRU";

/// Couverture d'une notice, servie par le catalogue de la BnF (erreur 500 quand il n'y en a pas).
pub fn cover_url(ark: &str) -> String {
    format!("https://catalogue.bnf.fr/couverture?appName=NE&idArk={ark}&couverture=1")
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct Notice {
    pub record_id: Option<String>,
    /// Identifiant pérenne de la notice (ark:/12148/cb…) : il donne aussi la couverture.
    pub ark: Option<String>,
    pub isbns: Vec<String>,
    pub title: String,
    pub subtitle: Option<String>,
    pub publisher: Option<String>,
    pub year: Option<String>,
    pub pages: Option<i64>,
    /// Public visé (UNIMARC 100$a, positions 17 à 19) : « b » = 0-5 ans, « c » = 5-10 ans, « m » = adultes…
    pub audience: Option<String>,
    pub language: Option<String>,
    pub price_cents: Option<i64>,
    pub series: Option<SeriesRef>,
    pub contributors: Vec<(String, String)>, // (nom affiché, rôle)
    pub illustrated: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SeriesRef {
    pub title: String,
    pub number: Option<String>,
    pub bnf_id: Option<String>,
}

/// La BnF coupe toute l'adresse IP (la prod comprise) au-delà d'un très petit débit. Tous les appels du
/// processus passent donc par ce régulateur : au moins `TRANCHE_BNF_GAP` secondes (4 par défaut) entre deux.
async fn pace() {
    static LAST: std::sync::OnceLock<tokio::sync::Mutex<Option<std::time::Instant>>> = std::sync::OnceLock::new();
    let gap = std::time::Duration::from_secs(std::env::var("TRANCHE_BNF_GAP").ok().and_then(|g| g.parse().ok()).unwrap_or(4));
    let mut last = LAST.get_or_init(|| tokio::sync::Mutex::new(None)).lock().await;
    if let Some(t) = *last {
        let wait = gap.saturating_sub(t.elapsed());
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
    *last = Some(std::time::Instant::now());
}

pub struct Client {
    http: reqwest::Client,
}

impl Client {
    pub fn new(http: reqwest::Client) -> Self {
        Self { http }
    }

    async fn search(&self, query: &str, start: usize, max: usize) -> Result<(usize, Vec<Notice>)> {
        pace().await;
        let body = self
            .http
            .get(SRU)
            .query(&[
                ("version", "1.2"),
                ("operation", "searchRetrieve"),
                ("query", query),
                ("startRecord", &start.to_string()),
                ("maximumRecords", &max.to_string()),
            ])
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?;
        parse_response(&body)
    }

    /// Notice d'un ISBN-13 ; préfère celle dont le 010 $a correspond exactement.
    pub async fn by_isbn(&self, isbn13: &str) -> Result<Option<Notice>> {
        let (_, notices) = self.search(&format!("bib.fuzzyIsbn all \"{isbn13}\""), 1, 10).await?;
        let exact = notices.iter().position(|n| n.isbns.iter().any(|i| i == isbn13));
        Ok(match exact {
            Some(i) => notices.into_iter().nth(i),
            None => notices.into_iter().next(),
        })
    }

    /// Notices en français dont le titre (index qui couvre 225 et 461) contient ces mots, jusqu'à `limit`.
    /// `publisher_words` restreint aux éditeurs connus de la série : sans cela, « XIII » ou « Astérix »
    /// renvoient des milliers de notices (traductions, homonymes).
    pub async fn by_title(&self, words: &str, publisher_words: &[String], limit: usize) -> Result<Vec<Notice>> {
        let mut q = format!("bib.title all \"{}\" and bib.language any \"fre\"", words.replace('"', " "));
        if !publisher_words.is_empty() {
            q += &format!(" and bib.publisher any \"{}\"", publisher_words.join(" ").replace('"', " "));
        }
        let mut out = Vec::new();
        let mut start = 1;
        loop {
            let (total, page) = self.search(&q, start, 50).await?;
            let n = page.len();
            out.extend(page);
            start += n;
            if n == 0 || start > total || out.len() >= limit {
                break;
            }
        }
        Ok(out)
    }
}

pub fn parse_response(xml: &str) -> Result<(usize, Vec<Notice>)> {
    let doc = roxmltree::Document::parse(xml).context("réponse SRU illisible")?;
    let total = doc
        .descendants()
        .find(|n| n.tag_name().name() == "numberOfRecords")
        .and_then(|n| n.text())
        .and_then(|t| t.trim().parse().ok())
        .unwrap_or(0);
    let notices = doc
        .descendants()
        .filter(|n| n.tag_name().name() == "record" && n.children().any(|c| c.tag_name().name() == "datafield"))
        .map(parse_record)
        .collect();
    Ok((total, notices))
}

type Field<'a> = Vec<(char, &'a str)>;

fn parse_record(rec: roxmltree::Node) -> Notice {
    let mut fields: Vec<(&str, Field)> = Vec::new();
    let mut record_id = None;
    for f in rec.children().filter(|c| c.is_element()) {
        match f.tag_name().name() {
            "controlfield" if f.attribute("tag") == Some("001") => {
                record_id = f.text().map(|t| t.trim().trim_start_matches("FRBNF").to_string());
            }
            "datafield" => {
                let subs = f
                    .children()
                    .filter(|s| s.tag_name().name() == "subfield")
                    .filter_map(|s| Some((s.attribute("code")?.chars().next()?, s.text().unwrap_or("").trim())))
                    .collect();
                fields.push((f.attribute("tag").unwrap_or(""), subs));
            }
            _ => {}
        }
    }
    let first = |tag: &str| fields.iter().find(|(t, _)| *t == tag).map(|(_, s)| s);
    let sub = |f: Option<&Field>, code: char| -> Option<String> {
        f?.iter().find(|(c, _)| *c == code).map(|(_, v)| v.to_string()).filter(|v| !v.is_empty())
    };

    let ark = rec.attribute("id").filter(|a| a.starts_with("ark:/")).map(str::to_string);
    let mut n = Notice { record_id, ark, ..Default::default() };
    for (_, f) in fields.iter().filter(|(t, _)| *t == "010") {
        if let Some(i) = sub(Some(f), 'a').and_then(|a| isbn::normalize(&a)) {
            n.isbns.push(i);
        }
        if n.price_cents.is_none() {
            n.price_cents = sub(Some(f), 'd').and_then(|d| parse_price(&d));
        }
    }
    let f200 = first("200");
    n.title = sub(f200, 'a').map(clean_title).unwrap_or_default();
    n.subtitle = sub(f200, 'e').map(clean_title);
    // « Blacksad. 3, Âme rouge » : $a Blacksad, $h 3, $i Âme rouge. Le titre du tome est en $i.
    if let Some(part) = sub(f200, 'i').map(clean_title) {
        n.title = part;
    }
    let f_pub = first("214").or(first("210"));
    n.publisher = sub(f_pub, 'c');
    n.year = sub(f_pub, 'd').and_then(|d| first_year(&d));
    let f215 = first("215");
    n.pages = sub(f215, 'a').and_then(|a| parse_pages(&a));
    // « couv. ill. » seule ne fait pas un album : c'est le cas des romans tirés d'une BD.
    n.illustrated = sub(f215, 'c')
        .map(|c| c.replace("couv. ill. en coul.", "").replace("couv. ill.", "").contains("ill"))
        .unwrap_or(false);
    n.language = sub(first("101"), 'a');
    n.audience = sub(first("100"), 'a').and_then(|a| a.get(17..20).map(|x| x.trim().to_string())).filter(|x| !x.is_empty());

    // 461 est la vraie série ; 225 est parfois une collection d'éditeur, en repli seulement.
    if let Some(f) = first("461") {
        if let Some(t) = sub(Some(f), 't') {
            n.series = Some(SeriesRef { title: clean_title(t), number: sub(Some(f), 'v'), bnf_id: sub(Some(f), '0') });
        }
    }
    if n.series.is_none() {
        if let (Some(t), Some(v)) = (sub(first("225"), 'a'), sub(first("225"), 'v')) {
            // Une collection (225) ne fait une série que si elle numérote vraiment ses livres (« 12 », pas « [3] »
            // ni « coffret ») : sinon un simple livre d'une collection d'éditeur devenait une série suivie.
            if !publisher_collection(&t, &v) && crate::db::is_regular_number(v.trim()) {
                n.series = Some(SeriesRef { title: clean_title(t), number: Some(v), bnf_id: None });
            }
        }
    }
    // Un titre propre vaut mieux qu'un titre égal à la série (« Lanfeust de Troy », $e « l'ivoire… »).
    // Une simple mention de genre (« roman », « récit ») n'est pas un titre : on garde alors le titre, sans elle.
    if n.subtitle.as_deref().is_some_and(is_genre) {
        n.subtitle = None;
    }
    if let (Some(s), Some(sub_t)) = (&n.series, &n.subtitle) {
        if crate::db::name_key(&s.title) == crate::db::name_key(&n.title) {
            n.title = sub_t.clone();
            n.subtitle = None;
        }
    }

    for (_, f) in fields.iter().filter(|(t, _)| matches!(*t, "700" | "701" | "702")) {
        let Some(last) = sub(Some(f), 'a') else { continue };
        let name = match sub(Some(f), 'b') {
            Some(firstname) => format!("{firstname} {last}"),
            None => last,
        };
        let role = role_name(sub(Some(f), '4').as_deref().unwrap_or(""));
        n.contributors.push((name, role.to_string()));
    }
    n
}

fn role_name(code: &str) -> &'static str {
    match code {
        "070" => "auteur",
        "690" => "scenario",
        "440" => "dessin",
        "730" => "traduction",
        "600" => "photographie",
        "520" | "523" => "illustration",
        _ => "contributeur",
    }
}

fn clean_title(s: impl AsRef<str>) -> String {
    // Les notices marquent les articles non classants avec des caractères de contrôle (« ˜ », U+0098/U+009C).
    s.as_ref()
        .chars()
        .filter(|c| !matches!(*c, '\u{0088}' | '\u{0089}' | '\u{0098}' | '\u{009c}'))
        .collect::<String>()
        .trim()
        .to_string()
}

fn first_year(s: &str) -> Option<String> {
    let b: Vec<char> = s.chars().collect();
    b.windows(4)
        .find(|w| w.iter().all(char::is_ascii_digit))
        .map(|w| w.iter().collect())
}

fn parse_pages(s: &str) -> Option<i64> {
    let s = s.trim_start_matches("1 vol.").trim();
    // « 3 vol. » : un coffret de plusieurs volumes, pas un livre de 3 pages.
    let lead: String = s.chars().take_while(char::is_ascii_digit).collect();
    if !lead.is_empty() && s[lead.len()..].trim_start().starts_with("vol") {
        return None;
    }
    let digits: String = s.chars().skip_while(|c| !c.is_ascii_digit()).take_while(char::is_ascii_digit).collect();
    digits.parse().ok().filter(|p| *p > 0)
}

fn parse_price(s: &str) -> Option<i64> {
    // Euros seulement : un prix en francs (« 4 F » en 1972) converti donnerait 0,61 €, absurde comme valeur à
    // neuf ; un livre épuisé prend plutôt le prix de son édition actuelle (resolve::fill_missing_prices).
    if !(s.contains("EUR") || s.contains('€')) {
        return None;
    }
    let num: String = s
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit() || *c == ',' || *c == '.')
        .collect();
    let v: f64 = num.replace(',', ".").parse().ok()?;
    Some((v * 100.0).round() as i64).filter(|c| *c > 0)
}

/// Collection d'éditeur (« Le Livre de poche ; 37711 ») plutôt que série : un poche n'est pas le tome 37711
/// d'une série. Reconnue à son nom, ou à un numéro qu'aucune série n'atteint.
/// Mention de genre ou de forme de la notice (« roman », « nouvelles », « bande dessinée »), pas un titre.
pub fn is_genre(t: &str) -> bool {
    const GENRES: &[&str] = &[
        "roman", "romans", "recit", "recits", "nouvelle", "nouvelles", "roman policier", "roman graphique", "thriller", "polar",
        "bande dessinee", "bd", "album", "conte", "contes", "poemes", "poesie", "theatre", "essai", "biographie", "temoignage",
        "roman jeunesse", "manga", "comics", "recueil", "chroniques", "memoires", "roman noir",
    ];
    GENRES.contains(&crate::db::name_key(t).as_str())
}

pub fn publisher_collection(title: &str, number: &str) -> bool {
    const NAMES: &[&str] = &[
        "le livre de poche", "livre de poche", "le livre de poche jeunesse", "pocket", "pocket jeunesse", "presses pocket",
        "folio", "folio sf", "folio policier", "folio junior", "folio cadet", "j ai lu", "points", "10 18", "babel",
        "garnier flammarion", "gf", "que sais je", "bibliotheque rose", "bibliotheque verte", "le livre de poche sf",
    ];
    let key = crate::db::name_key(title);
    let big = number.trim().split(|c: char| !c.is_ascii_digit()).next().and_then(|n| n.parse::<u32>().ok()).is_some_and(|n| n > 500);
    // Un mot de collection de poche dans le nom (« Hugo poche », « Babel noir ») suffit.
    const WORDS: &[&str] = &["poche", "pocket", "folio", "babel"];
    big || NAMES.contains(&key.as_str()) || key.split(' ').any(|w| WORDS.contains(&w))
}

#[cfg(test)]
mod tests {
    #[test]
    fn poche_is_not_a_series() {
        assert!(super::publisher_collection("Le Livre de poche", "37711"));
        assert!(super::publisher_collection("Folio", "12"));
        assert!(super::publisher_collection("Collection quelconque", "1802"));
        assert!(!super::publisher_collection("Lanfeust de Troy", "1"));
        assert!(!super::publisher_collection("Thorgal", "38"));
        assert!(super::publisher_collection("Hugo poche", "142"));
        assert!(super::publisher_collection("Babel noir", "12"));
        assert!(super::publisher_collection("HarperCollins Poche", "437"));
        assert!(!super::publisher_collection("Blake et Mortimer", "12"), "l'éditeur porte le nom de la série");
    }

    use super::*;

    const SAMPLE: &str = r#"<srw:searchRetrieveResponse xmlns:srw="http://www.loc.gov/zing/srw/">
<srw:numberOfRecords>1</srw:numberOfRecords><srw:records><srw:record><srw:recordData>
<mxc:record xmlns:mxc="info:lc/xmlns/marcxchange-v2" type="Bibliographic">
<mxc:controlfield tag="001">FRBNF358123450000004</mxc:controlfield>
<mxc:datafield tag="010"><mxc:subfield code="a">2-87764-257-7</mxc:subfield><mxc:subfield code="d">12,50 EUR</mxc:subfield></mxc:datafield>
<mxc:datafield tag="101"><mxc:subfield code="a">fre</mxc:subfield></mxc:datafield>
<mxc:datafield tag="200"><mxc:subfield code="a">L'Ivoire du Magohamoth</mxc:subfield><mxc:subfield code="f">scénario, Arleston</mxc:subfield></mxc:datafield>
<mxc:datafield tag="210"><mxc:subfield code="a">Toulon</mxc:subfield><mxc:subfield code="c">Soleil</mxc:subfield><mxc:subfield code="d">DL 1996</mxc:subfield></mxc:datafield>
<mxc:datafield tag="215"><mxc:subfield code="a">46 p.</mxc:subfield><mxc:subfield code="c">ill. en coul.</mxc:subfield></mxc:datafield>
<mxc:datafield tag="225"><mxc:subfield code="a">Lanfeust de Troy</mxc:subfield><mxc:subfield code="v">1</mxc:subfield></mxc:datafield>
<mxc:datafield tag="461"><mxc:subfield code="0">34346857</mxc:subfield><mxc:subfield code="t">Lanfeust de Troy</mxc:subfield><mxc:subfield code="v">1</mxc:subfield></mxc:datafield>
<mxc:datafield tag="700"><mxc:subfield code="a">Arleston</mxc:subfield><mxc:subfield code="b">Christophe</mxc:subfield><mxc:subfield code="4">070</mxc:subfield></mxc:datafield>
<mxc:datafield tag="702"><mxc:subfield code="a">Tarquin</mxc:subfield><mxc:subfield code="b">Didier</mxc:subfield><mxc:subfield code="4">440</mxc:subfield></mxc:datafield>
</mxc:record></srw:recordData></srw:record></srw:records></srw:searchRetrieveResponse>"#;

    #[test]
    fn parses_bd_notice() {
        let (total, notices) = parse_response(SAMPLE).unwrap();
        assert_eq!(total, 1);
        let n = &notices[0];
        assert_eq!(n.isbns, vec!["9782877642576"]);
        assert_eq!(n.title, "L'Ivoire du Magohamoth");
        assert_eq!(n.publisher.as_deref(), Some("Soleil"));
        assert_eq!(n.year.as_deref(), Some("1996"));
        assert_eq!(n.pages, Some(46));
        assert_eq!(n.price_cents, Some(1250));
        let s = n.series.as_ref().unwrap();
        assert_eq!((s.title.as_str(), s.number.as_deref(), s.bnf_id.as_deref()), ("Lanfeust de Troy", Some("1"), Some("34346857")));
        assert_eq!(n.contributors[1], ("Didier Tarquin".to_string(), "dessin".to_string()));
    }

    #[test]
    fn helpers() {
        assert_eq!(parse_pages("1 vol. (45-7 p.)"), Some(45));
        assert_eq!(parse_pages("3 vol. (481, 465, 503 p.)"), None);
        assert_eq!(parse_pages("2 vol."), None);
        assert_eq!(parse_price("18 EUR"), Some(1800));
        assert_eq!(parse_price("95 F"), None, "francs : pas une valeur à neuf");
        assert_eq!(parse_price("Br."), None);
    }
}
