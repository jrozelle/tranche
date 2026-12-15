//! En-têtes de sécurité de toutes les réponses : politique de contenu (CSP), cadres interdits, type MIME, référent,
//! permissions. Une réponse qui pose déjà l'un d'eux le garde (pages de connexion et de partage : leur propre CSP).

use axum::{
    extract::Request,
    http::{header, HeaderName, HeaderValue},
    middleware::Next,
    response::Response,
};
use base64::{engine::general_purpose::STANDARD, Engine};
use sha2::{Digest, Sha256};

/// Hôtes des couvertures montrées telles quelles par l'application (recherche en ligne, « Changer la couverture ») :
/// les sources de `resolve::cover_host_allowed`, plus archive.org, où Open Library redirige ses images.
pub const COVER_HOSTS: &[&str] = &[
    "https://images.epagine.fr",
    "https://covers.openlibrary.org",
    "https://archive.org",
    "https://*.archive.org",
    "https://books.google.com",
    "https://books.googleusercontent.com",
    "https://catalogue.bnf.fr",
];

/// CSP de l'application. Scripts : seulement les fichiers du site, plus la compilation du lecteur de codes-barres
/// en WebAssembly (`'wasm-unsafe-eval'`, qui n'autorise pas `eval`). Ni script en ligne, ni gestionnaire `on…=`.
/// Styles : la feuille du site ; les attributs `style` restent permis (proportions des couvertures, barres des
/// statistiques), pas les balises `<style>`. Rien ne peut afficher Tranche dans un cadre.
pub fn app_csp() -> &'static str {
    static CSP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CSP.get_or_init(|| {
        format!(
            "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self'; style-src-attr 'unsafe-inline'; \
             img-src 'self' blob: {}; connect-src 'self'; font-src 'self'; manifest-src 'self'; worker-src 'self'; \
             object-src 'none'; base-uri 'none'; form-action 'self'; frame-src 'none'; frame-ancestors 'none'",
            COVER_HOSTS.join(" ")
        )
    })
}

/// CSP d'une page servie par le serveur (connexion, partage) : aucun script, son style en ligne seulement, reconnu
/// par son empreinte SHA-256.
pub fn page_csp(css: &str) -> String {
    format!(
        "default-src 'none'; style-src 'sha256-{}'; img-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
        STANDARD.encode(Sha256::digest(css.as_bytes()))
    )
}

pub async fn security(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    let fixed: [(HeaderName, &str); 6] = [
        (header::CONTENT_SECURITY_POLICY, app_csp()),
        // Pour les navigateurs qui ignorent frame-ancestors.
        (header::X_FRAME_OPTIONS, "DENY"),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::REFERRER_POLICY, "same-origin"),
        (HeaderName::from_static("permissions-policy"), "camera=(self), microphone=(), geolocation=(), payment=(), usb=()"),
        (HeaderName::from_static("cross-origin-opener-policy"), "same-origin"),
    ];
    let h = res.headers_mut();
    for (name, value) in fixed {
        if !h.contains_key(&name)
            && let Ok(v) = HeaderValue::from_str(value)
        {
            h.insert(name, v);
        }
    }
    res
}
