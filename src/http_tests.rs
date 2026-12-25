//! Essais de bout en bout sur un vrai serveur (127.0.0.1, port libre), application assemblée comme en production
//! (`api::app`) : sessions et mandataire de confiance, connexion OIDC avec un fournisseur simulé, pages partagées,
//! en-têtes de sécurité.

use crate::{api, auth, db, push, resolve, share};
use axum::{
    routing::{get, post},
    Json, Router,
};
use reqwest::{header, Client, Response, StatusCode};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};

/// Démarre `app` sur un port libre, avec l'adresse source de chaque connexion (comme `serve`).
async fn spawn(app: Router) -> SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap() });
    addr
}

/// Dossier temporaire d'un essai, effacé à la fin de l'essai (Drop), même en échec : `cargo test` ne laisse plus
/// une douzaine de dossiers dans /tmp (en mémoire sur certaines machines) à chaque passage.
struct TempDir(std::path::PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp_dir(tag: &str) -> TempDir {
    let d = std::env::temp_dir().join(format!("tranche-essai-{tag}-{}", db::new_id()));
    std::fs::create_dir_all(&d).unwrap();
    TempDir(d)
}

/// Fournisseur OIDC simulé : découverte, jeton (avec un jeton d'identité, non signé : Tranche n'en lit que les
/// revendications), userinfo. `identity` : ce que renvoie userinfo ; `forge` : ce qu'un faux fournisseur changerait,
/// l'`issuer` de la découverte et les revendications du jeton d'identité (qui remplacent les vraies). Les deux se
/// règlent à la volée.
async fn fake_idp(identity: Arc<Mutex<Value>>, forge: Arc<Mutex<Value>>) -> String {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
    let base = Arc::new(Mutex::new(String::new()));
    let (b, f) = (base.clone(), forge.clone());
    let discovery = get(move || {
        let b = b.lock().unwrap().clone();
        let issuer = f.lock().unwrap()["issuer"].as_str().map_or_else(|| b.clone(), str::to_string);
        let end = f.lock().unwrap()["end_session_endpoint"].clone();
        async move {
            let mut meta = json!({ "issuer": issuer, "authorization_endpoint": format!("{b}/authorize"), "token_endpoint": format!("{b}/token"), "userinfo_endpoint": format!("{b}/userinfo") });
            if !end.is_null() {
                meta["end_session_endpoint"] = end;
            }
            Json(meta)
        }
    });
    let (b, i) = (base.clone(), identity.clone());
    let token = post(move || {
        let mut claims = json!({ "iss": b.lock().unwrap().clone(), "aud": ["tranche"], "azp": "tranche", "sub": i.lock().unwrap()["sub"], "exp": 4_102_444_800u64 });
        if let Some(forged) = forge.lock().unwrap()["id_token"].as_object() {
            for (k, v) in forged {
                claims[k] = v.clone();
            }
        }
        let id_token = format!("eyJhbGciOiJSUzI1NiJ9.{}.c2lnbmF0dXJl", B64.encode(claims.to_string()));
        async move { Json(json!({ "access_token": "jeton-d-acces", "token_type": "Bearer", "id_token": id_token })) }
    });
    let app = Router::new()
        .route("/.well-known/openid-configuration", discovery)
        .route("/token", token)
        .route("/userinfo", get(move || {
            let v = identity.lock().unwrap().clone();
            async move { Json(v) }
        }));
    let addr = spawn(app).await;
    *base.lock().unwrap() = format!("http://{addr}");
    format!("http://{addr}")
}

struct Server {
    base: String,
    db: db::Db,
    http: Client,
    /// Données de l'essai (page d'accueil, couvertures, clé VAPID), effacées avec le serveur.
    _dir: TempDir,
}

impl Server {
    /// Tranche en mode oidc, cookies `__Host-`, `trusted` : mandataires de confiance.
    async fn start(trusted: &str, issuer: &str) -> Self {
        Self::start_mode(auth::Mode::Oidc, trusted, issuer).await
    }

    async fn start_mode(mode: auth::Mode, trusted: &str, issuer: &str) -> Self {
        Self::start_with(mode, trusted, issuer, None).await
    }

    /// `logout_url` : TRANCHE_OIDC_LOGOUT_URL.
    async fn start_with(mode: auth::Mode, trusted: &str, issuer: &str, logout_url: Option<&str>) -> Self {
        let tmp = temp_dir("serveur");
        let dir = tmp.0.clone();
        let web = dir.join("web");
        std::fs::create_dir_all(&web).unwrap();
        std::fs::write(web.join("index.html"), "<!DOCTYPE html><title>Tranche</title>").unwrap();
        let database: db::Db = Arc::new(Mutex::new(db::open(std::path::Path::new(":memory:")).unwrap()));
        let cfg = auth::Config {
            mode,
            oidc: Some(auth::Oidc {
                issuer: issuer.into(),
                client_id: "tranche".into(),
                client_secret: "secret".into(),
                public_url: "https://tranche.example.org".into(),
                admin_group: "admins".into(),
                allowed_groups: vec!["famille".into(), "admins".into()],
                logout_url: logout_url.map(str::to_string),
            }),
            cookie_secure: true,
            admin_group: "admins".into(),
            reader_group: "lecteurs".into(),
            trusted_proxies: auth::Net::parse_list(trusted),
        };
        let state = api::AppState {
            db: database.clone(),
            resolver: resolve::Resolver { http: Client::new(), covers_dir: dir.join("covers") },
            vapid: Arc::new(push::Vapid::load_or_create(&dir).unwrap()),
            auth: Arc::new(cfg),
            oidc: Default::default(),
        };
        let addr = spawn(api::app(state, web)).await;
        let http = Client::builder().redirect(reqwest::redirect::Policy::none()).build().unwrap();
        Self { base: format!("http://{addr}"), db: database, http, _dir: tmp }
    }

    fn sql<T>(&self, f: impl FnOnce(&rusqlite::Connection) -> T) -> T {
        f(&self.db.lock().unwrap())
    }

    async fn get(&self, path: &str, headers: &[(&str, &str)]) -> Response {
        let mut r = self.http.get(format!("{}{path}", self.base));
        for (k, v) in headers {
            r = r.header(*k, *v);
        }
        r.send().await.unwrap()
    }

    /// Rôle vu par /api/me, ou le statut HTTP en cas de refus.
    async fn role(&self, headers: &[(&str, &str)]) -> Result<String, StatusCode> {
        let r = self.get("/api/me", headers).await;
        if r.status() != StatusCode::OK {
            return Err(r.status());
        }
        Ok(r.json::<Value>().await.unwrap()["role"].as_str().unwrap().to_string())
    }
}

fn set_cookies(r: &Response) -> Vec<String> {
    r.headers().get_all(header::SET_COOKIE).iter().map(|v| v.to_str().unwrap().to_string()).collect()
}

fn location(r: &Response) -> String {
    r.headers()[header::LOCATION].to_str().unwrap().to_string()
}

/// F1 : un admin retiré du groupe admins d'Authelia perd le rôle à la requête suivante, si l'en-tête vient du
/// mandataire de confiance ; d'ailleurs, l'en-tête ne compte pas.
#[tokio::test]
async fn role_follows_trusted_proxy() {
    let s = Server::start("127.0.0.1/32", "http://127.0.0.1:1").await;
    let token = s.sql(|c| {
        db::ensure_user(c, "alice", "Alice", "admin").unwrap();
        auth::create_session(c, "alice", "essai").unwrap()
    });
    let cookie = format!("__Host-tranche_session={token}");
    let with = |groups: &'static str| [("Cookie", cookie.clone()), ("Remote-User", "alice".to_string()), ("Remote-Groups", groups.to_string())];
    fn h<'a>(a: &'a [(&'static str, String); 3]) -> Vec<(&'static str, &'a str)> {
        a.iter().map(|(k, v)| (*k, v.as_str())).collect()
    }
    assert_eq!(s.role(&[("Cookie", &cookie)]).await.unwrap(), "admin");
    assert_eq!(s.role(&h(&with("famille,admins"))).await.unwrap(), "admin");
    assert_eq!(s.role(&h(&with("famille"))).await.unwrap(), "member", "retirée du groupe admins");
    let r = s.http.post(format!("{}/api/ops", s.base)).header("Cookie", &cookie).header("X-Requested-With", "x")
        .header("Remote-User", "alice").header("Remote-Groups", "famille")
        .json(&json!({ "ops": [{ "op_id": "o1", "kind": "set_role", "name": "alice", "role": "admin" }] })).send().await.unwrap();
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["results"][0]["ok"], false, "set_role refusé : {body}");
    assert_eq!(s.role(&h(&with("famille,admins"))).await.unwrap(), "member", "un en-tête ne redonne pas le rôle");
    // Le portail voit une autre personne dans ce navigateur : la session est fermée.
    assert_eq!(s.role(&[("Cookie", &cookie), ("Remote-User", "bob"), ("Remote-Groups", "famille")]).await, Err(StatusCode::UNAUTHORIZED));
    assert_eq!(s.role(&[("Cookie", &cookie)]).await, Err(StatusCode::UNAUTHORIZED));

    // Même requête, mais le serveur ne fait confiance qu'à une autre adresse (un autre conteneur parle) : ignorée.
    let s = Server::start("172.21.7.250", "http://127.0.0.1:1").await;
    let token = s.sql(|c| {
        db::ensure_user(c, "alice", "Alice", "admin").unwrap();
        auth::create_session(c, "alice", "essai").unwrap()
    });
    let cookie = format!("__Host-tranche_session={token}");
    assert_eq!(s.role(&[("Cookie", &cookie), ("Remote-User", "alice"), ("Remote-Groups", "famille")]).await.unwrap(), "admin");
    assert_eq!(s.role(&[("Cookie", &cookie), ("Remote-User", "bob")]).await.unwrap(), "admin");
}

/// Mode proxy avec TRANCHE_TRUSTED_PROXIES : les en-têtes Remote-* ne comptent que venus du mandataire.
#[tokio::test]
async fn proxy_mode_trusts_only_its_proxy() {
    let headers = [("Remote-User", "alice"), ("Remote-Groups", "famille,admins")];
    let s = Server::start_mode(auth::Mode::Proxy, "127.0.0.1", "").await;
    assert_eq!(s.role(&headers).await.unwrap(), "admin");
    let s = Server::start_mode(auth::Mode::Proxy, "172.21.7.250", "").await;
    assert_eq!(s.role(&headers).await, Err(StatusCode::UNAUTHORIZED), "en-têtes venus d'une autre adresse");
}

/// Session de plus de 30 jours : refusée (401, la PWA propose alors de se reconnecter).
#[tokio::test]
async fn session_absolute_limit() {
    let s = Server::start("", "http://127.0.0.1:1").await;
    let token = s.sql(|c| {
        db::ensure_user(c, "alice", "Alice", "member").unwrap();
        auth::create_session(c, "alice", "essai").unwrap()
    });
    let cookie = format!("__Host-tranche_session={token}");
    assert!(s.role(&[("Cookie", &cookie)]).await.is_ok());
    let expires = || s.sql(|c| c.query_row("SELECT expires_at - created_at FROM session", [], |r| r.get::<_, i64>(0)).unwrap());
    assert_eq!(expires(), 30 * 86_400_000, "jamais prolongée");
    s.sql(|c| c.execute("UPDATE session SET created_at = created_at - 31 * 86400000", []).unwrap());
    let r = s.get("/api/sync?since=0", &[("Cookie", &cookie)]).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(r.json::<Value>().await.unwrap()["login"], "/api/login");
}

/// V10 et cookie `__Host-` : la connexion OIDC n'aboutit que dans le navigateur qui l'a commencée.
#[tokio::test]
async fn oidc_login_bound_to_browser() {
    let identity = Arc::new(Mutex::new(json!({ "sub": "s-alice", "preferred_username": "alice", "name": "Alice", "groups": ["famille", "admins"] })));
    let idp = fake_idp(identity.clone(), Default::default()).await;
    let s = Server::start("127.0.0.1/32", &idp).await;
    let start = s.get("/login?next=/%23/acheter", &[]).await;
    assert_eq!(start.status(), StatusCode::FOUND);
    let url = reqwest::Url::parse(&location(&start)).unwrap();
    assert!(url.as_str().starts_with(&format!("{idp}/authorize?")));
    let state = url.query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();
    let cookies = set_cookies(&start);
    assert!(cookies.iter().any(|c| c.starts_with(&format!("__Host-tranche_oidc={state};")) && c.contains("HttpOnly") && c.contains("Secure")), "{cookies:?}");
    let callback = format!("/auth/callback?code=code-1&state={state}");

    // CSRF de connexion : le code et l'état ouverts dans un autre navigateur (sans le cookie, ou avec un autre état).
    for jar in [vec![], vec![("Cookie", "__Host-tranche_oidc=un-autre-etat")]] {
        let r = s.get(&callback, &jar).await;
        assert_eq!(r.status(), StatusCode::OK);
        assert!(set_cookies(&r).iter().all(|c| !c.starts_with("__Host-tranche_session=")), "pas de session");
        assert!(r.text().await.unwrap().contains("Connexion expirée"));
    }
    assert_eq!(s.sql(|c| c.query_row("SELECT count(*) FROM session", [], |r| r.get::<_, i64>(0)).unwrap()), 0);

    // Le portail de confiance connaît quelqu'un d'autre dans ce navigateur : refusé, plutôt qu'une session aussitôt fermée.
    let oidc_cookie = format!("__Host-tranche_oidc={state}");
    let r = s.get(&callback, &[("Cookie", &oidc_cookie), ("Remote-User", "bob"), ("Remote-Groups", "famille")]).await;
    assert!(r.text().await.unwrap().contains("Le portail vous connaît comme « bob »"));

    // Reconnexion après une session expirée : retour à la page où l'on était (et jamais ailleurs que sur le site).
    let r = s.get("/api/login?next=%2F%23livre%2Fabc", &[]).await;
    assert_eq!(location(&r), "/login?next=%2F%23livre%2Fabc");
    let r = s.get("/api/login?next=https%3A%2F%2Fevil.example", &[]).await;
    assert_eq!(location(&r), "/login?next=%2F");

    // Le bon navigateur.
    let start = s.get("/login", &[]).await;
    let state = reqwest::Url::parse(&location(&start)).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();
    let oidc_cookie = format!("__Host-tranche_oidc={state}");
    let r = s.get(&format!("/auth/callback?code=code-2&state={state}"), &[("Cookie", &oidc_cookie), ("Remote-User", "alice"), ("Remote-Groups", "famille,admins")]).await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let cookies = set_cookies(&r);
    let session = cookies.iter().find(|c| c.starts_with("__Host-tranche_session=")).expect("session posée");
    assert!(session.contains("; Path=/;") && session.contains("HttpOnly") && session.contains("SameSite=Lax") && session.contains("Secure"), "{session}");
    assert!(session.contains(&format!("Max-Age={}", 30 * 86_400)) && !session.contains("Domain"), "{session}");
    assert!(cookies.iter().any(|c| c.starts_with("__Host-tranche_oidc=;") && c.contains("Max-Age=0")), "état effacé : {cookies:?}");
    assert!(cookies.iter().any(|c| c.starts_with("tranche_session=;") && c.contains("Max-Age=0")), "ancien nom effacé : {cookies:?}");
    let token = session.trim_start_matches("__Host-tranche_session=").split(';').next().unwrap();
    assert_eq!(s.role(&[("Cookie", &format!("__Host-tranche_session={token}"))]).await.unwrap(), "admin");
    // L'état a servi : rejouer le retour ne rouvre rien.
    let r = s.get(&format!("/auth/callback?code=code-2&state={state}"), &[("Cookie", &oidc_cookie)]).await;
    assert!(r.text().await.unwrap().contains("Connexion expirée"));
}

/// ASVS V10.5.3 et OIDC Core 3.1.3.7 : un fournisseur qui annonce un autre issuer à la découverte, ou un jeton
/// d'identité émis par un autre, pour un autre client ou pour une autre personne que userinfo, n'ouvre pas de session.
#[tokio::test]
async fn oidc_rejects_other_issuer() {
    let identity = Arc::new(Mutex::new(json!({ "sub": "s-alice", "preferred_username": "alice", "name": "Alice", "groups": ["famille"] })));
    let forge = Arc::new(Mutex::new(json!({ "issuer": "https://faux.example.org" })));
    let idp = fake_idp(identity, forge.clone()).await;
    let s = Server::start("", &idp).await;
    let r = s.get("/login", &[]).await;
    assert_eq!(r.status(), StatusCode::OK, "pas de redirection vers un fournisseur qui se dit un autre");
    let html = r.text().await.unwrap();
    // Un réglage à revoir, pas « ne répond pas » (Nielsen n° 9), et sans le détail technique (il est au journal).
    assert!(html.contains("Connexion impossible") && html.contains("mal réglée") && !html.contains("ne répond pas") && !html.contains("faux.example"), "{html}");

    /// Une connexion complète dans le même navigateur : /login, puis le retour du fournisseur.
    async fn callback(s: &Server) -> Response {
        let start = s.get("/login", &[]).await;
        assert_eq!(start.status(), StatusCode::FOUND);
        let state = reqwest::Url::parse(&location(&start)).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();
        s.get(&format!("/auth/callback?code=code-1&state={state}"), &[("Cookie", &format!("__Host-tranche_oidc={state}"))]).await
    }
    let forged = [
        json!({ "iss": "https://faux.example.org" }),
        json!({ "iss": format!("{idp}/") }),
        json!({ "aud": "autre-client", "azp": "autre-client" }),
        json!({ "sub": "s-mallory" }),
    ];
    for claims in forged {
        *forge.lock().unwrap() = json!({ "id_token": claims });
        let r = callback(&s).await;
        assert_eq!(r.status(), StatusCode::OK, "{claims}");
        assert!(set_cookies(&r).iter().all(|c| !c.starts_with("__Host-tranche_session=")), "pas de session : {claims}");
        let html = r.text().await.unwrap();
        assert!(html.contains("Connexion impossible") && html.contains("mal réglée") && !html.contains("jeton d"), "{claims} : {html}");
    }
    assert_eq!(s.sql(|c| c.query_row("SELECT count(*) FROM session", [], |r| r.get::<_, i64>(0)).unwrap()), 0);
    // Le vrai fournisseur : la session s'ouvre (le refus ci-dessus tient bien au faux issuer).
    *forge.lock().unwrap() = json!({});
    let r = callback(&s).await;
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    assert!(set_cookies(&r).iter().any(|c| c.starts_with("__Host-tranche_session=")));
}

/// OIDC : « Se déconnecter » ne rouvre pas aussitôt une session. Sans déconnexion connue du fournisseur, une page
/// « Vous êtes déconnecté » sans redirection ; avec TRANCHE_OIDC_LOGOUT_URL, ou un end_session_endpoint annoncé
/// (prioritaire), le navigateur y est envoyé. Toujours : session effacée, Clear-Site-Data.
#[tokio::test]
async fn oidc_logout() {
    let identity = Arc::new(Mutex::new(json!({ "sub": "s-alice", "preferred_username": "alice", "groups": ["famille"] })));
    let forge = Arc::new(Mutex::new(json!({})));
    let idp = fake_idp(identity, forge.clone()).await;
    async fn logout(s: &Server) -> Response {
        let token = s.sql(|c| {
            db::ensure_user(c, "alice", "Alice", "member").unwrap();
            auth::create_session(c, "alice", "essai").unwrap()
        });
        let r = s.get("/logout", &[("Cookie", &format!("__Host-tranche_session={token}"))]).await;
        assert_eq!(s.sql(|c| c.query_row("SELECT count(*) FROM session", [], |r| r.get::<_, i64>(0)).unwrap()), 0, "session effacée");
        assert_eq!(r.headers()["clear-site-data"], "\"cache\", \"storage\"");
        assert!(set_cookies(&r).iter().any(|c| c.starts_with("__Host-tranche_session=;") && c.contains("Max-Age=0")));
        r
    }
    let s = Server::start("", &idp).await;
    let r = logout(&s).await;
    assert_eq!(r.status(), StatusCode::OK, "pas de retour automatique vers /login");
    let html = r.text().await.unwrap();
    assert!(html.contains("Vous êtes déconnecté") && html.contains("href=\"/login\""), "{html}");

    let rd = "https://auth.example.org/logout?rd=https://tranche.example.org/";
    let s = Server::start_with(auth::Mode::Oidc, "", &idp, Some(rd)).await;
    let r = logout(&s).await;
    assert_eq!((r.status(), location(&r)), (StatusCode::SEE_OTHER, rd.to_string()));

    *forge.lock().unwrap() = json!({ "end_session_endpoint": format!("{idp}/end") });
    let s = Server::start_with(auth::Mode::Oidc, "", &idp, Some(rd)).await;
    let r = logout(&s).await;
    assert_eq!((r.status(), location(&r)), (StatusCode::SEE_OTHER, format!("{idp}/end?client_id=tranche")));
}

/// Cookie de session renommé : l'ancien est accepté une fois, puis remplacé ; pas de reconnexion.
#[tokio::test]
async fn legacy_cookie_replaced() {
    let s = Server::start("", "http://127.0.0.1:1").await;
    let token = s.sql(|c| {
        db::ensure_user(c, "alice", "Alice", "member").unwrap();
        let t = auth::create_session(c, "alice", "essai").unwrap();
        c.execute("UPDATE session SET legacy_cookie_until = expires_at", []).unwrap(); // session d'avant la migration
        t
    });
    let old = format!("tranche_session={token}");
    let r = s.get("/api/me", &[("Cookie", &old)]).await;
    assert_eq!(r.status(), StatusCode::OK, "ancien cookie accepté");
    let cookies = set_cookies(&r);
    assert!(cookies.iter().any(|c| c.starts_with(&format!("__Host-tranche_session={token};")) && c.contains("Secure")), "{cookies:?}");
    assert!(cookies.iter().any(|c| c.starts_with("tranche_session=;") && c.contains("Max-Age=0")), "{cookies:?}");
    // Grâce pour les requêtes parties en même temps (vignettes…), puis plus rien.
    assert_eq!(s.get("/api/me", &[("Cookie", &old)]).await.status(), StatusCode::OK);
    s.sql(|c| c.execute("UPDATE session SET legacy_cookie_until = 1", []).unwrap());
    let r = s.get("/api/me", &[("Cookie", &old)]).await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "ancien cookie déjà remplacé");
    assert!(set_cookies(&r).iter().any(|c| c.starts_with("tranche_session=;")));
    assert_eq!(s.get("/api/me", &[("Cookie", &format!("__Host-tranche_session={token}"))]).await.status(), StatusCode::OK);
    // Une session ouverte après le changement n'a jamais d'ancien cookie.
    let fresh = s.sql(|c| auth::create_session(c, "alice", "essai").unwrap());
    assert_eq!(s.get("/api/me", &[("Cookie", &format!("tranche_session={fresh}"))]).await.status(), StatusCode::UNAUTHORIZED);
}

/// F2 de bout en bout : connectée dans son navigateur, la personne qui reçoit ne voit pas qui offre, et ne peut pas
/// réserver ni annuler ; un donneur, lui, voit la réservation.
#[tokio::test]
async fn recipient_on_share_page() {
    let s = Server::start("", "http://127.0.0.1:1").await;
    let (token, link, ed) = s.sql(|c| {
        db::ensure_user(c, "alice", "Alice", "member").unwrap();
        let ed = db::new_id();
        c.execute("INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES (?1, '9782800117911', 'Un livre', 0, 0)", [&ed]).unwrap();
        c.execute("INSERT INTO wish (id, user, edition_id, created_at, updated_at) VALUES ('w', 'alice', ?1, 1, 1)", [&ed]).unwrap();
        c.execute("INSERT INTO gift (id, recipient, edition_id, giver, giver_key, created_at) VALUES ('g', 'alice', ?1, 'Mamie', 'cle-de-mamie-0123456789', 1)", [&ed]).unwrap();
        (auth::create_session(c, "alice", "essai").unwrap(), share::create(c, "envies", "alice", "alice").unwrap(), ed)
    });
    let page = format!("/partage/{link}");
    // Un prénom quelconque, donné par Alice (POST a=giver) : le cookie du donneur.
    let session = format!("__Host-tranche_session={token}");
    let r = s.http.post(format!("{}{page}", s.base)).header("Cookie", &session).form(&[("a", "giver"), ("name", "X")]).send().await.unwrap();
    let giver = set_cookies(&r).into_iter().find(|c| c.starts_with("__Host-tranche_don=")).unwrap();
    let giver = giver.split(';').next().unwrap().to_string();
    let both = format!("{session}; {giver}");
    let html = s.get(&page, &[("Cookie", &both)]).await.text().await.unwrap();
    assert!(!html.contains("Réservé") && !html.contains("Mamie") && !html.contains("Je l’offre"), "{html}");
    for a in ["offer", "cancel"] {
        let r = s.http.post(format!("{}{page}", s.base)).header("Cookie", &both).form(&[("a", a), ("who", "alice"), ("ed", ed.as_str())]).send().await.unwrap();
        assert_eq!(r.status(), StatusCode::SEE_OTHER);
    }
    let gifts = s.sql(|c| c.query_row("SELECT count(*), max(cancelled_at) FROM gift", [], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))).unwrap());
    assert_eq!(gifts, (1, None), "ni nouvelle réservation ni annulation");
    // Le même cookie de donneur, sans la session d'Alice : la réservation se voit (lien qui fait foi).
    let html = s.get(&page, &[("Cookie", &giver)]).await.text().await.unwrap();
    assert!(html.contains("Réservé par Mamie"));
}

/// ASVS V3.3.1 et V3.3.3 : cookies du donneur et du message des pages de partage en `__Host-` (Secure, Path=/, sans
/// Domain) ; l'ancien nom n'est plus lu ; le message ne vaut que pour la page qui l'a produit.
#[tokio::test]
async fn share_cookies_host_prefix() {
    let s = Server::start("", "http://127.0.0.1:1").await;
    let (link, other) = s.sql(|c| {
        db::declare_user(c, "alice", "Alice").unwrap();
        db::declare_user(c, "bob", "Bob").unwrap();
        (share::create(c, "envies", "alice", "alice").unwrap(), share::create(c, "envies", "bob", "bob").unwrap())
    });
    let page = format!("/partage/{link}");
    let post = |form: &'static [(&'static str, &'static str)]| s.http.post(format!("{}{page}", s.base)).form(form).send();
    let host_only = |c: &str| c.contains("; Path=/;") && c.contains("; Secure") && c.contains("HttpOnly") && !c.to_lowercase().contains("domain");

    let r = post(&[("a", "giver"), ("name", "Mamie")]).await.unwrap();
    let giver = set_cookies(&r).into_iter().find(|c| c.starts_with("__Host-tranche_don=")).expect("cookie du donneur");
    assert!(host_only(&giver) && giver.contains("Max-Age=31536000"), "{giver}");
    let giver = giver.split(';').next().unwrap().to_string();
    assert!(s.get(&page, &[("Cookie", &giver)]).await.text().await.unwrap().contains("Mamie"), "le donneur est reconnu");
    let old = giver.trim_start_matches("__Host-");
    assert!(!s.get(&page, &[("Cookie", old)]).await.text().await.unwrap().contains("Mamie"), "l'ancien nom, sans préfixe, n'est plus lu");

    let r = post(&[("a", "check"), ("code", "123")]).await.unwrap();
    assert_eq!(r.status(), StatusCode::SEE_OTHER);
    let flash = set_cookies(&r).into_iter().find(|c| c.starts_with("__Host-tranche_msg=")).expect("cookie du message");
    assert!(host_only(&flash) && flash.contains("Max-Age=60") && !flash.contains(&link), "{flash}");
    let flash = flash.split(';').next().unwrap().to_string();
    // Une autre page partagée ne le montre pas, et ne l'efface pas.
    let r = s.get(&format!("/partage/{other}"), &[("Cookie", &flash)]).await;
    assert!(set_cookies(&r).is_empty());
    assert!(!r.text().await.unwrap().contains("code-barre de livre"));
    // Sa page, si : une fois, puis il est effacé.
    let r = s.get(&page, &[("Cookie", &flash)]).await;
    let cleared = set_cookies(&r);
    assert!(cleared.iter().any(|c| c.starts_with("__Host-tranche_msg=;") && c.contains("Max-Age=0") && host_only(c)), "{cleared:?}");
    assert!(r.text().await.unwrap().contains("code-barre de livre"));
}

/// Deux onglets envoient en même temps la même file d'opérations : chaque opération est appliquée une fois, et
/// chaque envoi reçoit un succès (RFC 9110 § 9.2.2), jamais « UNIQUE constraint failed ».
#[tokio::test]
async fn concurrent_duplicate_ops() {
    let s = Server::start("", "http://127.0.0.1:1").await;
    let (token, ed) = s.sql(|c| {
        db::ensure_user(c, "alice", "Alice", "member").unwrap();
        let ed = db::new_id();
        c.execute("INSERT INTO edition (id, title, created_at, updated_at) VALUES (?1, 'Largo Winch 3', 0, 0)", [&ed]).unwrap();
        (auth::create_session(c, "alice", "essai").unwrap(), ed)
    });
    let cookie = format!("__Host-tranche_session={token}");
    let ops: Vec<Value> = (0..6).map(|i| json!({ "op_id": format!("panier-{i}"), "kind": "basket", "key": format!("t{i}"), "on": true })).chain([json!({ "op_id": "ajout", "kind": "add_copy", "copy_id": "c1", "edition_id": ed })]).collect();
    // Quatre envois partis ensemble (tâches distinctes), comme deux onglets qui reviennent en ligne.
    let tasks: Vec<_> = (0..4)
        .map(|_| {
            let req = s.http.post(format!("{}/api/ops", s.base)).header("Cookie", &cookie).header("X-Requested-With", "x").json(&json!({ "ops": ops }));
            tokio::spawn(async move { req.send().await.unwrap().json::<Value>().await.unwrap() })
        })
        .collect();
    for t in tasks {
        let body = t.await.unwrap();
        for res in body["results"].as_array().unwrap() {
            assert_eq!(res["ok"], true, "{res}");
        }
    }
    let (copies, applied) = s.sql(|c| {
        let n = |q: &str| c.query_row(q, [], |r| r.get::<_, i64>(0)).unwrap();
        (n("SELECT count(*) FROM copy"), n("SELECT count(*) FROM applied_op"))
    });
    assert_eq!((copies, applied), (1, 7));
}

/// Erreurs de la demande : 400 avec une phrase en français, jamais 500 ni le texte d'une bibliothèque (RFC 9110
/// § 15.5) : partage d'un objet absent, fichier qui n'est pas une image, couverture d'un livre inconnu.
#[tokio::test]
async fn client_errors_are_400() {
    let s = Server::start("", "http://127.0.0.1:1").await;
    let (token, ed) = s.sql(|c| {
        db::ensure_user(c, "alice", "Alice", "member").unwrap();
        let ed = db::new_id();
        c.execute("INSERT INTO edition (id, title, created_at, updated_at) VALUES (?1, 'Largo Winch 3', 0, 0)", [&ed]).unwrap();
        (auth::create_session(c, "alice", "essai").unwrap(), ed)
    });
    let cookie = format!("__Host-tranche_session={token}");
    let send = |req: reqwest::RequestBuilder| req.header("Cookie", &cookie).header("X-Requested-With", "x").send();
    let r = send(s.http.post(format!("{}/api/share", s.base)).json(&json!({ "kind": "livre", "target": "absent" }))).await.unwrap();
    assert_eq!(r.status(), StatusCode::BAD_REQUEST);
    assert!(r.json::<Value>().await.unwrap()["error"].as_str().unwrap().starts_with("rien à partager"));
    for id in [ed.as_str(), "inconnue"] {
        let r = send(s.http.put(format!("{}/api/covers/{id}", s.base)).body("ceci n'est pas une image")).await.unwrap();
        assert_eq!(r.status(), StatusCode::BAD_REQUEST, "{id}");
        let msg = r.json::<Value>().await.unwrap()["error"].as_str().unwrap().to_string();
        assert!(msg == "ce fichier n’est pas une image lisible (JPEG, PNG ou WebP)" || msg == "livre inconnu", "{msg}");
    }
}

/// Pages partagées : en prod, Traefik remplace l'en-tête Referrer-Policy de Tranche (no-referrer) par le sien sur
/// toutes les réponses. La balise <meta name="referrer"> l'emporte pour le document (Referrer Policy § 4.1, HTML) :
/// le jeton de l'adresse ne part chez aucun libraire ; les liens sortants portent aussi rel="noreferrer".
fn referrer_meta(html: &str) {
    assert!(html.contains(r#"<meta name="referrer" content="no-referrer">"#), "{html}");
    for link in html.split("<a ").skip(1) {
        let tag = &link[..link.find('>').unwrap()];
        if tag.contains("href=\"http") {
            assert!(tag.contains("noreferrer"), "lien sortant sans noreferrer : {tag}");
        }
    }
}

#[tokio::test]
async fn share_pages_referrer() {
    let s = Server::start("", "http://127.0.0.1:1").await;
    let links = s.sql(|c| {
        db::declare_user(c, "alice", "Alice").unwrap();
        let ed = db::new_id();
        c.execute("INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES (?1, '9782800117911', 'Un titre', 0, 0)", [&ed]).unwrap();
        c.execute("INSERT INTO wish (id, user, edition_id, created_at, updated_at) VALUES ('w', 'alice', ?1, 1, 1)", [&ed]).unwrap();
        let se = db::ensure_series(c, "Largo Winch", "bd").unwrap();
        [share::create(c, "envies", "alice", "alice").unwrap(), share::create(c, "livre", &ed, "alice").unwrap(), share::create(c, "serie", &se, "alice").unwrap()]
    });
    for link in links {
        let r = s.get(&format!("/partage/{link}"), &[]).await;
        assert_eq!(r.status(), StatusCode::OK);
        let html = r.text().await.unwrap();
        referrer_meta(&html);
    }
    let r = s.get("/partage/AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA", &[]).await;
    assert_eq!(r.status(), StatusCode::NOT_FOUND);
    assert_eq!(r.headers()[header::REFERRER_POLICY], "no-referrer");
    referrer_meta(&r.text().await.unwrap());
}

/// ASVS V14.3.2 : la synchronisation et les exports (tout le catalogue du foyer) ne restent dans aucun cache HTTP.
#[tokio::test]
async fn household_data_not_cached() {
    let s = Server::start("", "http://127.0.0.1:1").await;
    let token = s.sql(|c| {
        db::ensure_user(c, "alice", "Alice", "member").unwrap();
        auth::create_session(c, "alice", "essai").unwrap()
    });
    let cookie = format!("__Host-tranche_session={token}");
    for path in ["/api/sync?since=0", "/api/export.json", "/api/export.csv"] {
        for jar in [vec![("Cookie", cookie.as_str())], vec![]] {
            let r = s.get(path, &jar).await;
            assert_eq!(r.status(), if jar.is_empty() { StatusCode::UNAUTHORIZED } else { StatusCode::OK }, "{path}");
            assert_eq!(r.headers().get(header::CACHE_CONTROL).map(|v| v.to_str().unwrap()), Some("no-store"), "{path} ({})", r.status());
        }
    }
}

/// V3 : CSP et en-têtes associés, partout ; les pages du serveur n'autorisent que leur propre style.
#[tokio::test]
async fn security_headers() {
    let s = Server::start("", "http://127.0.0.1:1").await;
    let link = s.sql(|c| {
        db::declare_user(c, "alice", "Alice").unwrap();
        share::create(c, "envies", "alice", "alice").unwrap()
    });
    for path in ["/", "/index.html", "/api/me", "/vignettes/x.jpg"] {
        let r = s.get(path, &[]).await;
        let csp = r.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("frame-ancestors 'none'") && csp.contains("script-src 'self' 'wasm-unsafe-eval';") && csp.contains("object-src 'none'"), "{path} : {csp}");
        assert!(!csp.contains("'unsafe-eval'") && !csp.contains("script-src 'self' 'unsafe-inline'") && !csp.contains("style-src 'self' 'unsafe-inline'"), "{csp}");
        assert_eq!(r.headers()[header::X_FRAME_OPTIONS], "DENY");
        assert_eq!(r.headers()[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
        assert!(r.headers().contains_key("permissions-policy") && r.headers().contains_key(header::REFERRER_POLICY));
    }
    // Page partagée : sa CSP autorise exactement son style (empreinte), aucun script.
    let r = s.get(&format!("/partage/{link}"), &[]).await;
    let csp = r.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_string();
    assert_eq!(r.headers()[header::REFERRER_POLICY], "no-referrer");
    let html = r.text().await.unwrap();
    referrer_meta(&html);
    let css = &html[html.find("<style>").unwrap() + 7..html.find("</style>").unwrap()];
    assert_eq!(csp, crate::headers::page_csp(css));
    assert!(csp.starts_with("default-src 'none'; style-src 'sha256-") && csp.contains("frame-ancestors 'none'") && !csp.contains("script-src"), "{csp}");
    // Page de connexion (ici : fournisseur injoignable) : de même.
    let r = s.get("/login", &[]).await;
    let csp = r.headers()[header::CONTENT_SECURITY_POLICY].to_str().unwrap().to_string();
    let html = r.text().await.unwrap();
    let css = &html[html.find("<style>").unwrap() + 7..html.find("</style>").unwrap()];
    assert_eq!(csp, crate::headers::page_csp(css));
}
