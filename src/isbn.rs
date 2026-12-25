//! Normalisation des codes lus : EAN-13 (978/979) et ISBN-10.

/// Renvoie l'ISBN-13 sans tirets, ou None si le code n'est pas un ISBN valide.
pub fn normalize(code: &str) -> Option<String> {
    let clean: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_uppercase();
    match clean.len() {
        13 if clean.chars().all(|c| c.is_ascii_digit())
            && (clean.starts_with("978") || clean.starts_with("979"))
            && check13(&clean[..12]) == clean.as_bytes()[12] - b'0' =>
        {
            Some(clean)
        }
        10 if valid10(&clean) => {
            let body = format!("978{}", &clean[..9]);
            let c = check13(&body);
            Some(format!("{body}{c}"))
        }
        _ => None,
    }
}

/// Code-barre d'un livre : son ISBN-13, ou à défaut un EAN-13 valide (livre offert par un libraire, édition de
/// club, vieux livre à code interne). Aucun catalogue ne le connaît : la fiche se remplit à la main.
pub fn book_code(code: &str) -> Option<String> {
    normalize(code).or_else(|| {
        let clean: String = code.chars().filter(|c| !c.is_whitespace() && *c != '-').collect();
        (clean.len() == 13 && clean.chars().all(|c| c.is_ascii_digit()) && check13(&clean[..12]) == clean.as_bytes()[12] - b'0').then_some(clean)
    })
}

fn check13(first12: &str) -> u8 {
    let sum: u32 = first12
        .bytes()
        .enumerate()
        .map(|(i, b)| (b - b'0') as u32 * if i % 2 == 0 { 1 } else { 3 })
        .sum();
    ((10 - sum % 10) % 10) as u8
}

fn valid10(s: &str) -> bool {
    let b = s.as_bytes();
    if !b[..9].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let last = match b[9] {
        b'X' => 10,
        d if d.is_ascii_digit() => (d - b'0') as u32,
        _ => return false,
    };
    let sum: u32 = b[..9].iter().enumerate().map(|(i, d)| (10 - i as u32) * (d - b'0') as u32).sum::<u32>() + last;
    sum.is_multiple_of(11)
}

#[cfg(test)]
mod tests {
    #[test]
    fn ean_without_isbn() {
        assert_eq!(super::book_code("3010000092094").as_deref(), Some("3010000092094"));
        assert_eq!(super::book_code("3010000092095"), None, "clé fausse");
        assert_eq!(super::normalize("3010000092094"), None);
        assert_eq!(super::book_code("978-2-253-00910-8").as_deref(), Some("9782253009108"));
    }

    use super::*;

    #[test]
    fn normalizes() {
        assert_eq!(normalize("2-87764-257-7").as_deref(), Some("9782877642576"));
        assert_eq!(normalize("978-2-87764-257-6").as_deref(), Some("9782877642576"));
        assert_eq!(normalize("9782877642572"), None);
        assert_eq!(normalize("3780128001994"), None); // EAN de kiosque, pas un ISBN
    }
}
