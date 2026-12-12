//! Lire le texte d'une photo de couverture ou de tranche (Tesseract), pour retrouver un livre sans code-barre.
//! Une tranche se lit de bas en haut ou de haut en bas : l'image est essayée droite et tournée d'un quart de tour
//! dans les deux sens ; on garde la lecture qui contient le plus de vrais mots.

use anyhow::{anyhow, Context, Result};
use std::io::Write;
use std::process::{Command, Stdio};

/// Texte lu, nettoyé : une ligne par ligne lue, sans les lignes de bruit.
pub fn read_text(bytes: &[u8]) -> Result<String> {
    let img = image::load_from_memory(bytes).context("image illisible")?;
    // Assez pour lire un titre, assez peu pour la mémoire du conteneur.
    let img = if img.width().max(img.height()) > 1600 { img.resize(1600, 1600, image::imageops::FilterType::Triangle) } else { img };
    let mut best = (0usize, String::new());
    for rotated in [img.clone(), img.rotate90(), img.rotate270()] {
        let mut png = Vec::new();
        rotated.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)?;
        let text = tesseract(&png)?;
        let clean = clean(&text);
        let score = clean.split_whitespace().filter(|w| real_word(w)).count();
        if score > best.0 {
            best = (score, clean);
        }
    }
    Ok(best.1)
}

fn tesseract(png: &[u8]) -> Result<String> {
    // Entrée et sortie par les tubes : le conteneur est en lecture seule, sans dossier temporaire.
    let mut child = Command::new("tesseract")
        .args(["stdin", "stdout", "-l", "fra+eng", "--psm", "11"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| anyhow!("Tesseract indisponible : {e}"))?;
    child.stdin.take().ok_or_else(|| anyhow!("tube"))?.write_all(png)?;
    let out = child.wait_with_output()?;
    anyhow::ensure!(out.status.success(), "Tesseract a échoué");
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Au moins trois lettres, surtout des lettres : un mot plutôt qu'un débris de lecture.
fn real_word(w: &str) -> bool {
    let letters = w.chars().filter(|c| c.is_alphabetic()).count();
    letters >= 3 && letters * 10 >= w.chars().count() * 8
}

/// Lignes gardées : celles qui ont au moins un vrai mot ; espaces et débris retirés.
pub fn clean(text: &str) -> String {
    text.lines()
        .map(|l| l.split_whitespace().filter(|w| w.chars().any(|c| c.is_alphanumeric())).collect::<Vec<_>>().join(" "))
        .filter(|l| l.split_whitespace().any(real_word))
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    #[test]
    fn noise_removed() {
        assert_eq!(super::clean("  LA  PSY \n ~ | . \nFREIDA McFADDEN\n1l |"), "LA PSY\nFREIDA McFADDEN");
    }
}
