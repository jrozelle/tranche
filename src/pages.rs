//! Pages de connexion (modes « local » et « oidc ») : installation, connexion, invitation, retour du fournisseur.
//! Des pages simples servies par le serveur, sans l'application : elles marchent avant toute session.

use crate::api::AppState;
use crate::{auth, resolve};
use axum::{
    extract::{Form, Path, Query, State},
    http::{header, Extensions, HeaderMap, HeaderName, HeaderValue, StatusCode},
    response::{IntoResponse, Response},
};
use serde::Deserialize;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn page(title: &str, body: &str) -> Response {
    let html = format!(
        r##"<!DOCTYPE html><html lang="fr"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="robots" content="noindex, nofollow"><link rel="icon" href="/icons/icon.svg"><meta name="theme-color" content="#16171b"><title>{t} · Tranche</title><style>{CSS}</style></head>
<body><main><p class="brand">Tranche</p><h1>{t}</h1>{body}</main></body></html>"##,
        t = esc(title)
    );
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store"), (header::CONTENT_SECURITY_POLICY, csp())], html)
        .into_response()
}

/// Content-Security-Policy de ces pages : aucun script, leur style en ligne seulement.
fn csp() -> &'static str {
    static CSP: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    CSP.get_or_init(|| crate::headers::page_csp(CSS))
}

/// Ajoute des Set-Cookie à une réponse.
fn with_cookies(mut res: Response, cookies: impl IntoIterator<Item = String>) -> Response {
    for c in cookies {
        if let Ok(v) = HeaderValue::from_str(&c) {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    res
}

const CSS: &str = "
:root{color-scheme:dark;--bg:#16171b;--fg:#ececef;--mut:#a0a3ab;--line:#33363e;--card:#1e2025;--acc:#e9a640;--err:#ef6b5b}
*{box-sizing:border-box}body{margin:0;background:var(--bg);color:var(--fg);font:16px/1.45 -apple-system,BlinkMacSystemFont,'Segoe UI',system-ui,sans-serif}
main{max-width:420px;margin:0 auto;padding:3rem 1.2rem}.brand{color:var(--acc);font-weight:800;letter-spacing:.02em;margin:0}
h1{font-size:1.5rem;margin:.3rem 0 1.2rem}p{color:var(--mut)}label{display:block;margin:.9rem 0 .3rem;font-weight:600}
input{width:100%;font:inherit;padding:.75rem .8rem;border-radius:10px;border:1px solid var(--line);background:var(--card);color:var(--fg)}
input:focus{outline:2px solid var(--acc);outline-offset:1px}
button,.btn{display:block;width:100%;margin-top:1.4rem;padding:.8rem;border:0;border-radius:10px;background:var(--acc);color:#1d1406;font:inherit;font-weight:700;text-align:center;text-decoration:none;cursor:pointer}
.err{color:var(--err);font-weight:600}.hint{font-size:.85rem}
";

#[derive(Deserialize, Default)]
pub struct LoginQuery {
    #[serde(default)]
    next: String,
    #[serde(default)]
    e: String,
}

/// Connexion : en local, le formulaire (ou l'installation au tout premier passage) ; en OIDC, le fournisseur.
pub async fn login_page(State(st): State<AppState>, headers: HeaderMap, Query(q): Query<LoginQuery>) -> Response {
    let next = auth::safe_next(&q.next);
    // Déjà connecté : pas de formulaire, retour direct.
    if let Some(token) = st.auth.session_token(&headers)
        && let Ok(Some(_)) = resolve::with_db(&st.db, move |c| auth::session_user(c, &token)).await {
            return (StatusCode::FOUND, [(header::LOCATION, next)]).into_response();
        }
    match st.auth.mode {
        auth::Mode::Proxy => (StatusCode::FOUND, [(header::LOCATION, "/")]).into_response(),
        auth::Mode::Oidc => {
            let Some(cfg) = st.auth.oidc.clone() else { return StatusCode::INTERNAL_SERVER_ERROR.into_response() };
            let http = st.resolver.http.clone();
            let ep = match st.oidc.get_or_try_init(|| auth::discover(&http, &cfg.issuer)).await {
                Ok(ep) => ep,
                Err(e) => {
                    tracing::warn!("découverte OIDC : {e:#}");
                    return login_failed(&e);
                }
            };
            let auth_url = ep.authorization.clone();
            match resolve::with_db(&st.db, move |c| auth::oidc_start(c, &cfg, &auth_url, &next)).await {
                // L'état part aussi en cookie : le retour ne sera accepté que dans ce navigateur.
                Ok((url, state)) => with_cookies((StatusCode::FOUND, [(header::LOCATION, url)]).into_response(), [st.auth.oidc_cookie(Some(&state))]),
                Err(e) => {
                    tracing::warn!("OIDC : {e:#}");
                    StatusCode::INTERNAL_SERVER_ERROR.into_response()
                }
            }
        }
        auth::Mode::Local => {
            let setup = resolve::with_db(&st.db, |c| auth::needs_setup(c)).await.unwrap_or(false);
            if setup {
                return page(
                    "Installation",
                    &format!(
                        r#"<p>Premier compte de ce Tranche : il en sera l’administrateur (il invitera ensuite les autres membres du foyer).</p>
<form method="post" action="/login/setup"><label for="d">Votre prénom</label><input id="d" name="display" autocomplete="name" required>
<label for="l">Identifiant</label><input id="l" name="login" autocomplete="username" autocapitalize="none" required pattern="[A-Za-z0-9._\-]+">
<label for="p">Mot de passe</label><input id="p" name="password" type="password" autocomplete="new-password" minlength="8" required>
<p class="hint">8 caractères au moins.</p>{err}<button>Créer le compte</button></form>"#,
                        err = if q.e.is_empty() || q.e == "1" { String::new() } else { format!("<p class=\"err\">{}</p>", esc(&q.e)) }
                    ),
                );
            }
            page(
                "Connexion",
                &format!(
                    r#"<form method="post" action="/login"><input type="hidden" name="next" value="{next}">
<label for="l">Identifiant</label><input id="l" name="login" autocomplete="username" autocapitalize="none" required autofocus>
<label for="p">Mot de passe</label><input id="p" name="password" type="password" autocomplete="current-password" required>
{err}<button>Se connecter</button></form><p class="hint">Pas de compte ? Demandez une invitation à un administrateur du foyer.</p>"#,
                    next = esc(&next),
                    err = match q.e.as_str() {
                        "" => String::new(),
                        "1" => "<p class=\"err\">Identifiant ou mot de passe incorrect.</p>".into(),
                        e => format!("<p class=\"err\">{}</p>", esc(e)),
                    }
                ),
            )
        }
    }
}

fn agent(h: &HeaderMap) -> String {
    h.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).unwrap_or_default().to_string()
}

/// Session ouverte : cookie (l'ancien nom et l'état OIDC effacés), puis retour dans l'application.
fn signed_in(st: &AppState, token: &str, next: &str) -> Response {
    let mut cookies = vec![st.auth.session_cookie(Some(token), auth::SESSION_DAYS * 86_400)];
    cookies.extend(st.auth.legacy_cookie_clear());
    if st.auth.mode == auth::Mode::Oidc {
        cookies.push(st.auth.oidc_cookie(None));
    }
    with_cookies((StatusCode::SEE_OTHER, [(header::LOCATION, auth::safe_next(next))]).into_response(), cookies)
}

#[derive(Deserialize)]
pub struct LoginForm {
    login: String,
    password: String,
    #[serde(default)]
    next: String,
}

pub async fn login_post(State(st): State<AppState>, headers: HeaderMap, Form(f): Form<LoginForm>) -> Response {
    if st.auth.mode != auth::Mode::Local {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ua = agent(&headers);
    let r = resolve::with_db(&st.db, move |c| {
        Ok(match auth::check_login(c, &f.login, &f.password)? {
            Some(name) => Some((auth::create_session(c, &name, &ua)?, f.next)),
            None => None,
        })
    })
    .await;
    match r {
        Ok(Some((token, next))) => signed_in(&st, &token, &next),
        _ => {
            // Un échec coûte un peu de temps : pas d'essais en rafale.
            tokio::time::sleep(std::time::Duration::from_millis(700)).await;
            (StatusCode::SEE_OTHER, [(header::LOCATION, "/login?e=1")]).into_response()
        }
    }
}

#[derive(Deserialize)]
pub struct SetupForm {
    login: String,
    #[serde(default)]
    display: String,
    password: String,
}

pub async fn setup_post(State(st): State<AppState>, headers: HeaderMap, Form(f): Form<SetupForm>) -> Response {
    if st.auth.mode != auth::Mode::Local {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ua = agent(&headers);
    match resolve::with_db(&st.db, move |c| {
        let name = auth::setup_admin(c, &f.login, &f.display, &f.password)?;
        auth::create_session(c, &name, &ua)
    })
    .await
    {
        Ok(token) => signed_in(&st, &token, "/"),
        Err(e) => (StatusCode::SEE_OTHER, [(header::LOCATION, format!("/login?e={}", urlencode(&format!("{e:#}"))))]).into_response(),
    }
}

pub fn urlencode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Déconnexion : session effacée, cookies retirés (l'ancien nom compris), données du site effacées du navigateur.
/// En OIDC, retourner à /login rouvrait aussitôt une session sans rien demander tant que celle du fournisseur
/// vivait : on passe donc par la déconnexion du fournisseur (auth::provider_logout), ou à défaut on s'arrête sur
/// une page « Vous êtes déconnecté », sans redirection automatique (OpenID Connect RP-Initiated Logout 1.0 ;
/// ASVS 5.0 V7.4.1).
pub async fn logout(State(st): State<AppState>, headers: HeaderMap) -> Response {
    for token in [st.auth.session_token(&headers), auth::cookie(&headers, auth::COOKIE)].into_iter().flatten() {
        let _ = resolve::with_db(&st.db, move |c| auth::end_session(c, &token)).await;
    }
    let mut cookies = vec![st.auth.session_cookie(None, 0)];
    cookies.extend(st.auth.legacy_cookie_clear());
    let mut res = match (&st.auth.mode, st.auth.oidc.clone()) {
        (auth::Mode::Oidc, Some(cfg)) => {
            let http = st.resolver.http.clone();
            let ep = st.oidc.get_or_try_init(|| auth::discover(&http, &cfg.issuer)).await.ok();
            match auth::provider_logout(&cfg, ep) {
                Some(url) => (StatusCode::SEE_OTHER, [(header::LOCATION, url)]).into_response(),
                None => page(
                    "Vous êtes déconnecté",
                    "<p>Tranche est fermé sur cet appareil : le catalogue, la file d’envoi et les couvertures gardées hors ligne en ont été effacés.</p>\
<p class=\"hint\">Votre session chez le fournisseur d’identité reste ouverte : « Se reconnecter » ne vous demandera sans doute pas de mot de passe. Pour la fermer aussi, déconnectez-vous de son portail.</p>\
<a class=\"btn\" href=\"/login\">Se reconnecter</a>",
                ),
            }
        }
        (auth::Mode::Local, _) => (StatusCode::SEE_OTHER, [(header::LOCATION, "/login")]).into_response(),
        _ => (StatusCode::SEE_OTHER, [(header::LOCATION, "/")]).into_response(),
    };
    // Rien de la personne ne reste dans ce navigateur : cache HTTP, IndexedDB, couvertures (Cache Storage) et service
    // worker. L'application vide déjà IndexedDB et les couvertures avant de venir ici ; l'en-tête couvre une
    // déconnexion ouverte directement. Pas "cookies" : il effacerait ceux des autres applications du domaine.
    res.headers_mut().insert(HeaderName::from_static("clear-site-data"), HeaderValue::from_static("\"cache\", \"storage\""));
    with_cookies(res, cookies)
}

pub async fn invitation_page(State(st): State<AppState>, Path(token): Path<String>) -> Response {
    if st.auth.mode != auth::Mode::Local {
        return StatusCode::NOT_FOUND.into_response();
    }
    let t = token.clone();
    let found = resolve::with_db(&st.db, move |c| {
        let inv = auth::invite(c, &t)?;
        Ok(match inv {
            Some((role, Some(m))) => Some((role, Some(c.query_row("SELECT display FROM user WHERE name = ?1", [&m], |r| r.get::<_, String>(0))?))),
            Some((role, None)) => Some((role, None)),
            None => None,
        })
    })
    .await
    .ok()
    .flatten();
    let Some((role, member)) = found else {
        return page("Invitation expirée", "<p>Ce lien a déjà servi ou a expiré (7 jours). Demandez-en un nouveau.</p>");
    };
    let what = match role.as_str() {
        "admin" => "administrateur du foyer",
        "lecteur" => "lecteur (consulter, marquer ses lectures et ses envies)",
        _ => "membre du foyer",
    };
    let who = match &member {
        Some(d) => format!("<p>Ce compte sera celui de <b>{}</b>, déjà membre du foyer : ses livres et ses lectures restent les siens.</p>", esc(d)),
        None => r#"<label for="d">Votre prénom</label><input id="d" name="display" autocomplete="name" required>
<label for="l">Identifiant</label><input id="l" name="login" autocomplete="username" autocapitalize="none" required pattern="[A-Za-z0-9._\-]+">"#
            .to_string(),
    };
    page(
        "Rejoindre le foyer",
        &format!(
            r#"<p>Vous êtes invité comme {what}.</p><form method="post" action="/invitation/{t}">{who}
<label for="p">Mot de passe</label><input id="p" name="password" type="password" autocomplete="new-password" minlength="8" required>
<p class="hint">8 caractères au moins.</p><button>Créer mon compte</button></form>"#,
            t = esc(&token)
        ),
    )
}

#[derive(Deserialize)]
pub struct InviteForm {
    #[serde(default)]
    login: String,
    #[serde(default)]
    display: String,
    password: String,
}

pub async fn invitation_post(State(st): State<AppState>, Path(token): Path<String>, headers: HeaderMap, Form(f): Form<InviteForm>) -> Response {
    if st.auth.mode != auth::Mode::Local {
        return StatusCode::NOT_FOUND.into_response();
    }
    let ua = agent(&headers);
    let back = format!("/invitation/{}", urlencode(&token));
    match resolve::with_db(&st.db, move |c| {
        let name = auth::accept_invite(c, &token, &f.login, &f.display, &f.password)?;
        auth::create_session(c, &name, &ua)
    })
    .await
    {
        Ok(t) => signed_in(&st, &t, "/"),
        // Un lien ordinaire : la CSP interdit « javascript: ».
        Err(e) => page("Compte non créé", &format!("<p class=\"err\">{}</p><a class=\"btn\" href=\"{}\">Revenir</a>", esc(&format!("{e:#}")), esc(&back))),
    }
}

#[derive(Deserialize)]
pub struct Callback {
    #[serde(default)]
    code: String,
    #[serde(default)]
    state: String,
    #[serde(default)]
    error: String,
}

/// Retour du fournisseur OIDC : code échangé, identité lue, compte créé ou mis à jour, session ouverte.
/// Seulement dans le navigateur qui a commencé la connexion (cookie de l'état) : un `code` et un `state` valides,
/// ouverts dans le navigateur d'un autre, n'y ouvrent pas de session (CSRF de connexion).
pub async fn oidc_callback(State(st): State<AppState>, headers: HeaderMap, ext: Extensions, Query(q): Query<Callback>) -> Response {
    let Some(cfg) = st.auth.oidc.clone() else { return StatusCode::NOT_FOUND.into_response() };
    if !q.error.is_empty() {
        return page("Connexion refusée", &format!("<p class=\"err\">Le fournisseur d’identité a refusé la connexion ({}).</p><a class=\"btn\" href=\"/login\">Réessayer</a>", esc(&q.error)));
    }
    if !st.auth.oidc_state_matches(&headers, &q.state) {
        tracing::warn!("retour OIDC sans le cookie de l'état : refusé");
        return page("Connexion expirée", "<p>Ce retour de connexion ne correspond pas à une connexion commencée dans ce navigateur.</p><a class=\"btn\" href=\"/login\">Se connecter</a>");
    }
    // Le portail de confiance (forward-auth) connaît déjà la personne : ce doit être la même, sinon la session serait
    // fermée dès la requête suivante (auth::request_session), et l'on tournerait en rond.
    let forwarded = st.auth.forwarded(crate::api::peer(&ext), &headers);
    let state = q.state.clone();
    let Ok(Some((verifier, next))) = resolve::with_db(&st.db, move |c| auth::oidc_take(c, &state)).await else {
        return page("Connexion expirée", "<p>Ce retour de connexion a expiré ou a déjà servi.</p><a class=\"btn\" href=\"/login\">Se connecter</a>");
    };
    let http = st.resolver.http.clone();
    let result = async {
        let ep = st.oidc.get_or_try_init(|| auth::discover(&http, &cfg.issuer)).await?;
        let (name, display, groups, sub) = auth::oidc_identity(&http, &cfg, ep, &q.code, &verifier).await?;
        if let Some(f) = &forwarded
            && auth::clean_login(&f.user).as_deref() != Some(name.as_str())
        {
            return Err(auth::refused(&format!("le portail vous connaît comme « {} », le fournisseur d’identité comme « {name} » : reconnectez-vous", f.user)));
        }
        let ua = agent(&headers);
        resolve::with_db(&st.db, move |c| {
            let user = auth::oidc_account(c, &cfg, &name, &display, &groups, &sub)?;
            auth::create_session(c, &user, &ua)
        })
        .await
    }
    .await;
    match result {
        Ok(token) => signed_in(&st, &token, &next),
        Err(e) => {
            tracing::warn!("connexion OIDC : {e:#}");
            login_failed(&e)
        }
    }
}

/// Connexion OIDC impossible, dit à la personne sans détail technique (le journal le garde) : ce qui la concerne
/// (compte sans accès, autre personne au portail) tel quel ; un fournisseur injoignable ; sinon une configuration à
/// revoir (issuer, jeton d'identité…), que seule une personne qui administre Tranche peut corriger (Nielsen n° 9).
fn login_failed(e: &anyhow::Error) -> Response {
    let msg = if let Some(r) = e.chain().find_map(|c| c.downcast_ref::<auth::Refused>()) {
        format!("{}.", capitalize(&r.0))
    } else if e.chain().any(|c| c.downcast_ref::<reqwest::Error>().is_some()) {
        "Le fournisseur d’identité ne répond pas. Réessayez dans un instant.".into()
    } else {
        "La connexion au fournisseur d’identité est mal réglée : prévenez la personne qui administre Tranche (le détail est dans le journal du serveur).".into()
    };
    page("Connexion impossible", &format!("<p class=\"err\">{}</p><a class=\"btn\" href=\"/login\">Réessayer</a>", esc(&msg)))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}
