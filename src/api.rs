//! API HTTP : authentification par Authelia, synchronisation, opérations, recherche en ligne, export.

use crate::{auth, db, isbn, ocr, push, resolve, series, share, sources};
use anyhow::{anyhow, bail, Result};
use axum::{
    extract::{FromRequestParts, Path, Query, State},
    http::{header, request::Parts, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use rusqlite::{types::ValueRef, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Map, Value};

#[derive(Clone)]
pub struct AppState {
    pub db: db::Db,
    pub resolver: resolve::Resolver,
    pub vapid: std::sync::Arc<push::Vapid>,
    pub auth: std::sync::Arc<auth::Config>,
    /// Points d'accès du fournisseur OIDC, découverts au premier besoin.
    pub oidc: std::sync::Arc<tokio::sync::OnceCell<auth::Endpoints>>,
}

pub struct AppError(anyhow::Error);

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        // Une demande refusée (saisie, rôle, objet absent) : 400 et sa phrase, jamais 500 (RFC 9110 § 15.5).
        if let Some(r) = self.0.chain().find_map(|c| c.downcast_ref::<auth::Refused>()) {
            tracing::info!("refusé : {r}");
            return (StatusCode::BAD_REQUEST, Json(json!({ "error": r.0 }))).into_response();
        }
        tracing::error!("{}", describe(&self.0, true));
        (StatusCode::INTERNAL_SERVER_ERROR, Json(json!({ "error": describe(&self.0, false) }))).into_response()
    }
}

/// Texte d'une erreur, sans l'adresse des appels réseau : reqwest la cite, clé d'API comprise (Google Books).
/// Pour le client, une erreur réseau devient une phrase en français, de même une erreur de la base (« FOREIGN KEY
/// constraint failed : Error code 787 ») ou d'une image ; le journal (`technical`) garde les causes.
pub fn describe(err: &anyhow::Error, technical: bool) -> String {
    let mut parts = Vec::new();
    for cause in err.chain() {
        if !technical {
            if cause.downcast_ref::<rusqlite::Error>().is_some() {
                parts.push("le serveur n’a pas pu enregistrer ce changement (livre ou série introuvable, ou déjà modifié ailleurs)".to_string());
                break;
            }
            if cause.downcast_ref::<image::ImageError>().is_some() {
                parts.push("image illisible".to_string());
                break;
            }
        }
        let Some(r) = cause.downcast_ref::<reqwest::Error>() else {
            parts.push(cause.to_string());
            continue;
        };
        parts.push(network_message(r));
        if technical {
            // Causes de la couche réseau (hyper, rustls, io) : elles ne contiennent pas l'adresse.
            let mut src = std::error::Error::source(r);
            while let Some(s) = src {
                parts.push(s.to_string());
                src = s.source();
            }
        }
        break;
    }
    parts.join(" : ")
}

fn network_message(e: &reqwest::Error) -> String {
    match e.status() {
        Some(s) if s.as_u16() == 429 => "trop de demandes au service en ligne, réessayez plus tard".into(),
        Some(s) => format!("le service en ligne a répondu par une erreur (HTTP {})", s.as_u16()),
        None if e.is_timeout() => "le service en ligne ne répond pas (délai dépassé)".into(),
        None if e.is_decode() => "réponse illisible du service en ligne".into(),
        None => "service en ligne injoignable".into(),
    }
}

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(e: E) -> Self {
        Self(e.into())
    }
}

type ApiResult<T> = Result<T, AppError>;

/// Utilisateur authentifié.
///
/// Mode proxy : Traefik passe chaque requête au middleware forward-auth d'Authelia, qui ajoute `Remote-User`,
/// `Remote-Name` et `Remote-Groups`. Tranche fait confiance à ces en-têtes : le conteneur ne doit donc être joignable
/// que par Traefik (aucun port publié), et avec `TRANCHE_TRUSTED_PROXIES`, seulement s'ils viennent de son adresse.
/// En local, `TRANCHE_DEV_USER` tient lieu d'Authelia.
/// Modes local et oidc : session par cookie ; en oidc, les en-têtes du mandataire de confiance peuvent encore retirer
/// des droits à chaque requête (voir auth::request_session).
pub struct Auth {
    pub user: String,
    pub device_id: String,
    /// admin, member ou lecteur (voir auth::op_allowed).
    pub role: String,
    /// Empreinte de la session par cookie (modes local et oidc).
    pub session: Option<String>,
}

fn header_str(parts: &Parts, name: &str) -> Option<String> {
    auth::header_text(&parts.headers, name)
}

/// Adresse source de la connexion TCP (celle de Traefik derrière lui), jamais un en-tête du client.
pub fn peer(ext: &axum::http::Extensions) -> Option<std::net::IpAddr> {
    ext.get::<axum::extract::ConnectInfo<std::net::SocketAddr>>().map(|ci| ci.0.ip())
}

impl FromRequestParts<AppState> for Auth {
    type Rejection = (StatusCode, Json<Value>);

    async fn from_request_parts(parts: &mut Parts, state: &AppState) -> Result<Self, Self::Rejection> {
        let unauthorized = || (StatusCode::UNAUTHORIZED, Json(json!({ "error": "session absente ou expirée", "login": "/api/login" })));
        let agent = header_str(parts, "User-Agent").unwrap_or_default();
        let device = |user: &str| format!("{user} · {}", agent.chars().take(80).collect::<String>());
        let peer = peer(&parts.extensions);
        if state.auth.mode != auth::Mode::Proxy {
            // Session par cookie. Une requête qui modifie doit venir de l'application (en-tête ajouté par
            // fetch, qu'un autre site ne peut pas envoyer) : pas de modification par un formulaire piégé.
            if parts.method != axum::http::Method::GET && header_str(parts, "X-Requested-With").is_none() {
                return Err((StatusCode::FORBIDDEN, Json(json!({ "error": "requête refusée (origine inconnue)" }))));
            }
            let token = state.auth.session_token(&parts.headers).ok_or_else(unauthorized)?;
            let session = Some(auth::token_hash(&token));
            // Mode oidc : ce que le portail sait de la personne (groupes) prime sur le rôle gardé depuis la connexion.
            let forwarded = if state.auth.mode == auth::Mode::Oidc { state.auth.forwarded(peer, &parts.headers) } else { None };
            let cfg = state.auth.clone();
            let found = resolve::with_db(&state.db, move |c| auth::request_session(c, &token, forwarded.as_ref(), &cfg)).await.map_err(|_| unauthorized())?;
            let (user, role) = found.ok_or_else(unauthorized)?;
            return Ok(Auth { device_id: device(&user), user, role, session });
        }
        // Sans liste de mandataires de confiance, les en-têtes sont crus d'où qu'ils viennent (aucun port publié).
        let from_proxy = state.auth.trusted_proxies.is_empty() || state.auth.trusts(peer);
        let remote = |name: &str| if from_proxy { header_str(parts, name) } else { None };
        let user = remote("Remote-User")
            .or_else(|| std::env::var("TRANCHE_DEV_USER").ok())
            .ok_or_else(unauthorized)?
            .to_lowercase();
        let display = remote("Remote-Name").and_then(|d| db::clean_display(&d)).unwrap_or_else(|| user.clone());
        let groups: Vec<String> = remote("Remote-Groups").map(|g| g.split(',').map(|x| x.trim().to_string()).collect()).unwrap_or_default();
        // Rôle d'après les groupes du mandataire (la source de vérité dans ce mode).
        let role = if groups.contains(&state.auth.admin_group) || std::env::var("TRANCHE_DEV_USER").is_ok() {
            "admin"
        } else if groups.contains(&state.auth.reader_group) {
            "lecteur"
        } else {
            "member"
        };
        let name = user.clone();
        resolve::with_db(&state.db, move |c| db::ensure_user(c, &name, &display, role))
            .await
            .map_err(|_| unauthorized())?;
        Ok(Auth { device_id: device(&user), user, role: role.into(), session: None })
    }
}

#[derive(Deserialize)]
struct LoginNext {
    #[serde(default)]
    next: String,
}

/// Après une session expirée, la PWA ouvre cette adresse en navigation complète (`next` : la page où l'on était) :
/// Traefik renvoie vers la page de connexion d'Authelia, qui ramène ici, puis à cette page. Le service worker ne
/// l'intercepte pas.
async fn login(State(st): State<AppState>, Query(q): Query<LoginNext>) -> Response {
    let next = auth::safe_next(&q.next);
    // Mode proxy : on n'arrive ici qu'authentifié (Authelia a fait le reste) ; sinon la page de connexion de Tranche.
    let to = if st.auth.mode == auth::Mode::Proxy { next } else { format!("/login?next={}", crate::pages::urlencode(&next)) };
    (StatusCode::FOUND, [(header::LOCATION, to)]).into_response()
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/api/me", get(me))
        .route("/api/login", get(login))
        .route("/healthz", get(healthz))
        .route("/api/sync", get(sync).layer(axum::middleware::map_response(no_store)))
        .route("/api/ops", post(ops))
        .route("/api/lookup/{code}", get(lookup))
        .route("/api/scans", get(scans))
        .route("/api/push", get(push_key).post(push_subscribe).delete(push_unsubscribe))
        .route("/api/push/test", post(push_test))
        .route("/api/ocr", post(ocr_photo).layer(axum::extract::DefaultBodyLimit::max(12 << 20)))
        .route("/api/search", get(search_online))
        .route("/api/share", post(share_create).delete(share_revoke))
        // Connexion sans Authelia (modes local et oidc) ; inertes en mode proxy.
        .route("/login", get(crate::pages::login_page).post(crate::pages::login_post))
        .route("/login/setup", post(crate::pages::setup_post))
        .route("/logout", get(crate::pages::logout).post(crate::pages::logout))
        .route("/invitation/{token}", get(crate::pages::invitation_page).post(crate::pages::invitation_post))
        .route("/auth/callback", get(crate::pages::oidc_callback))
        .route("/api/password", post(change_password))
        .route("/api/invites", post(create_invite))
        // Seules adresses ouvertes sans connexion (exception dans Authelia) : pages partagées, en lecture seule.
        .route("/partage/{token}", get(share_page).post(share_post))
        .route("/partage/{token}/c/{name}", get(share_cover))
        .route(
            "/api/covers/{id}",
            get(cover_candidates).post(cover_from_url).put(cover_upload).layer(axum::extract::DefaultBodyLimit::max(12 << 20)),
        )
        .route("/api/series/{id}/refresh", post(refresh_series))
        .route("/api/editions/{id}/complete", post(complete_edition))
        .route("/api/export.json", get(export_json).layer(axum::middleware::map_response(no_store)))
        .route("/api/export.csv", get(export_csv).layer(axum::middleware::map_response(no_store)))
        .route("/vignettes/{name}", get(vignette))
        .with_state(state)
}

/// Catalogue du foyer (synchronisation, exports) : `Cache-Control: no-store` sur toutes leurs réponses, refus compris,
/// pour qu'aucun cache, du navigateur ou intermédiaire, n'en garde de copie (OWASP ASVS 5.0 V14.3.2).
async fn no_store(mut res: Response) -> Response {
    res.headers_mut().insert(header::CACHE_CONTROL, axum::http::HeaderValue::from_static("no-store"));
    res
}

/// L'application entière : API, pages, couvertures et fichiers de `web`, avec les gardes et les en-têtes de sécurité.
pub fn app(state: AppState, web: std::path::PathBuf) -> Router {
    use tower_http::services::ServeDir;
    let covers = state.resolver.covers_dir.clone();
    router(state.clone())
        .nest_service("/covers", ServeDir::new(covers))
        .fallback_service(ServeDir::new(web))
        .layer(axum::middleware::from_fn_with_state(state.clone(), guard_media))
        // Avant la garde des couvertures : elle doit voir le cookie sous son nouveau nom.
        .layer(axum::middleware::from_fn_with_state(state, upgrade_cookie))
        .layer(axum::middleware::from_fn(crate::headers::security))
        // gzip : la synchro complète (2 Mo de JSON) en pèse dix fois moins ; les images ne sont pas recompressées.
        .layer(tower_http::compression::CompressionLayer::new())
}

/// Modes local et oidc : les couvertures (/covers, /vignettes) demandent une session, comme le reste du catalogue.
/// En mode proxy, Authelia protège déjà tout.
pub async fn guard_media(State(st): State<AppState>, req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let path = req.uri().path();
    if st.auth.mode == auth::Mode::Proxy || !(path.starts_with("/covers/") || path.starts_with("/vignettes/")) {
        return next.run(req).await;
    }
    let ok = match st.auth.session_token(req.headers()) {
        Some(t) => resolve::with_db(&st.db, move |c| auth::session_user(c, &t)).await.ok().flatten().is_some(),
        None => false,
    };
    if ok { next.run(req).await } else { StatusCode::UNAUTHORIZED.into_response() }
}

/// Passage au cookie `__Host-tranche_session` (HTTPS, modes local et oidc) : une requête qui n'a que l'ancien cookie
/// d'une session ouverte avant ce changement est acceptée une fois (auth::accept_legacy_cookie). Le jeton est
/// présenté à la suite sous le nouveau nom, et la réponse pose le nouveau cookie et efface l'ancien : pas de
/// reconnexion. Un ancien cookie refusé est seulement effacé.
pub async fn upgrade_cookie(State(st): State<AppState>, mut req: axum::extract::Request, next: axum::middleware::Next) -> Response {
    let Some(clear) = st.auth.legacy_cookie_clear().filter(|_| st.auth.mode != auth::Mode::Proxy) else { return next.run(req).await };
    let Some(old) = auth::cookie(req.headers(), auth::COOKIE) else { return next.run(req).await };
    let mut set = Vec::new();
    if st.auth.session_token(req.headers()).is_none() {
        let t = old.clone();
        if let Ok(Some(left_ms)) = resolve::with_db(&st.db, move |c| auth::accept_legacy_cookie(c, &t)).await
            && let Ok(v) = axum::http::HeaderValue::from_str(&format!("{}={old}", auth::HOST_COOKIE))
        {
            req.headers_mut().append(header::COOKIE, v);
            set.push(st.auth.session_cookie(Some(&old), left_ms / 1000));
        }
    }
    set.push(clear);
    let mut res = next.run(req).await;
    // La réponse pose déjà la session (connexion, déconnexion) : elle prime.
    let host = format!("{}=", auth::HOST_COOKIE);
    if res.headers().get_all(header::SET_COOKIE).iter().any(|v| v.as_bytes().starts_with(host.as_bytes())) {
        set.retain(|c| !c.starts_with(&host));
    }
    for c in set {
        if let Ok(v) = axum::http::HeaderValue::from_str(&c) {
            res.headers_mut().append(header::SET_COOKIE, v);
        }
    }
    res
}

/// Miniature d'une couverture (cartes, listes) ; la couverture entière reste sous /covers/.
async fn vignette(State(st): State<AppState>, Path(name): Path<String>) -> Response {
    let dir = st.resolver.covers_dir.clone();
    match tokio::task::spawn_blocking(move || resolve::thumbnail(&dir, &name)).await {
        Ok(Ok(Some(bytes))) => ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "public, max-age=86400")], bytes).into_response(),
        Ok(Ok(None)) => StatusCode::NOT_FOUND.into_response(),
        Ok(Err(e)) => {
            tracing::warn!("vignette impossible : {e:#}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

/// Pour le healthcheck Docker : sans authentification, vérifie que la base répond.
async fn healthz(State(st): State<AppState>) -> Response {
    match resolve::with_db(&st.db, |c| Ok(c.query_row("SELECT 1", [], |r| r.get::<_, i64>(0))?)).await {
        Ok(_) => (StatusCode::OK, "ok").into_response(),
        Err(e) => (StatusCode::SERVICE_UNAVAILABLE, format!("{e:#}")).into_response(),
    }
}

async fn me(auth: Auth, State(st): State<AppState>) -> ApiResult<Json<Value>> {
    let users = resolve::with_db(&st.db, |c| users(c)).await?;
    Ok(Json(json!({ "user": auth.user, "device": auth.device_id, "users": users, "auth": st.auth.mode_name(), "role": auth.role })))
}

fn users(c: &Connection) -> Result<Vec<Value>> {
    // « color » : rang d'arrivée dans le foyer ; la couleur d'une personne ne change pas quand on en ajoute une.
    let mut st = c.prepare(
        "SELECT name, display, role, ROW_NUMBER() OVER (ORDER BY created_at, name) - 1,
                password_hash IS NOT NULL OR oidc_sub IS NOT NULL OR last_login_at IS NOT NULL
           FROM user WHERE deleted_at IS NULL ORDER BY name",
    )?;
    // « account » : la personne se connecte (sinon c'est un membre sans compte, un enfant par exemple).
    let rows = st.query_map([], |r| {
        Ok(json!({ "name": r.get::<_, String>(0)?, "display": r.get::<_, String>(1)?, "role": r.get::<_, String>(2)?, "color": r.get::<_, i64>(3)?, "account": r.get::<_, bool>(4)? }))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Tables copiées sur les appareils pour le fonctionnement hors ligne.
const SYNCED: &[&str] =
    &["edition", "contributor", "edition_contributor", "series", "series_entry", "series_entry_edition", "copy", "read_mark", "loan", "wish", "basket", "reading"];

/// Colonnes d'une table envoyées aux appareils : celles dont l'application se sert. Pour les éditions, restent sur le
/// serveur l'adresse d'origine de la couverture, les champs verrouillés, les dates de contrôle des tâches de fond, et
/// le détail des sources, dont l'application ne lit que celle du prix (« edition_actuelle ») : la synchronisation
/// complète, refaite à chaque nouvel appareil et après chaque déconnexion, pèse ainsi environ 15 % de moins.
fn synced_columns(table: &str) -> &'static str {
    match table {
        "edition" => {
            "id, isbn13, title, subtitle, publisher, published, pages, language, book_type, cover_path, price_cents, description,
             CASE WHEN json_valid(sources) THEN
               CASE WHEN json_extract(sources, '$.price_cents') IS NOT NULL THEN json_object('price_cents', json_extract(sources, '$.price_cents')) END
             END AS sources,
             fetched_at, created_at, updated_at, deleted_at, format, dimensions, collection, current_price_cents"
        }
        _ => "*",
    }
}

fn rows_as_json(c: &Connection, sql: &str, params: &[&dyn rusqlite::ToSql]) -> Result<Vec<Value>> {
    let mut st = c.prepare(sql)?;
    let names: Vec<String> = st.column_names().map(|s| s.to_string()).collect();
    let mut rows = st.query(params)?;
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let mut m = Map::new();
        for (i, n) in names.iter().enumerate() {
            let v = match r.get_ref(i)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(x) => x.into(),
                ValueRef::Real(x) => x.into(),
                ValueRef::Text(t) => String::from_utf8_lossy(t).into_owned().into(),
                ValueRef::Blob(_) => Value::Null,
            };
            m.insert(n.clone(), v);
        }
        out.push(Value::Object(m));
    }
    Ok(out)
}

#[derive(Deserialize)]
struct SyncQuery {
    since: Option<i64>,
}

/// Tout ce qui a changé depuis `since`, suppressions marquées comprises. Le client garde `now` pour la prochaine fois.
async fn sync(auth: Auth, State(st): State<AppState>, Query(q): Query<SyncQuery>) -> ApiResult<Json<Value>> {
    let since = q.since.unwrap_or(0);
    let me = auth.user.clone();
    let (mode, role) = (st.auth.mode_name(), auth.role.clone());
    let me2 = auth.user.clone();
    let body = resolve::with_db(&st.db, move |c| {
        // L'heure est prise sous le verrou : aucune écriture ne peut se glisser entre elle et la lecture.
        let now = db::now_ms();
        let mut out = Map::new();
        out.insert("now".into(), now.into());
        out.insert("full".into(), (since == 0).into());
        out.insert("me".into(), me.into());
        out.insert("auth".into(), mode.into());
        out.insert("role".into(), role.into());
        for t in SYNCED {
            let rows = rows_as_json(c, &format!("SELECT {} FROM {t} WHERE updated_at > ?1", synced_columns(t)), &[&since])?;
            out.insert(t.to_string(), rows.into());
        }
        out.insert("users".into(), users(c)?.into());
        // Cadeaux réservés sur les listes partagées : ceux des autres seulement (la surprise reste entière).
        let gifts: Vec<Value> = c
            .prepare("SELECT recipient, edition_id, giver FROM gift WHERE cancelled_at IS NULL AND recipient <> ?1")?
            .query_map([&me2], |r| Ok(json!({ "recipient": r.get::<_, String>(0)?, "edition_id": r.get::<_, String>(1)?, "giver": r.get::<_, String>(2)? })))?
            .collect::<rusqlite::Result<_>>()?;
        out.insert("gifts".into(), gifts.into());
        Ok(Value::Object(out))
    })
    .await?;
    Ok(Json(body))
}

#[derive(Deserialize)]
struct OpsBody {
    ops: Vec<Value>,
}

/// Opérations envoyées par un appareil, éventuellement après un passage hors ligne.
/// Chaque opération porte un `op_id` : la rejouer ne change rien.
async fn ops(auth: Auth, State(st): State<AppState>, Json(body): Json<OpsBody>) -> ApiResult<Json<Value>> {
    let mut results = Vec::new();
    for op in body.ops {
        let op_id = op["op_id"].as_str().unwrap_or_default().to_string();
        let res = apply_op(&st, &auth, &op_id, &op).await;
        results.push(match res {
            Ok(v) => json!({ "op_id": op_id, "ok": true, "result": v }),
            Err(e) => {
                tracing::warn!("opération {op_id} refusée : {}", describe(&e, true));
                json!({ "op_id": op_id, "ok": false, "error": describe(&e, false) })
            }
        });
    }
    Ok(Json(json!({ "results": results })))
}

async fn apply_op(st: &AppState, auth: &Auth, op_id: &str, op: &Value) -> Result<Value> {
    if op_id.is_empty() {
        bail!("op_id manquant");
    }
    auth::op_allowed(&auth.role, op["kind"].as_str().unwrap_or_default(), op, &auth.user)?;

    // La fiche en ligne (BnF, Open Library, Google) est cherchée après coup, en arrière-plan : un scan en rafale
    // ne doit jamais attendre la BnF, que le régulateur de bnf.rs fait patienter plusieurs secondes par appel.
    let kind = op["kind"].as_str().unwrap_or_default().to_string();
    let isbn = op["isbn"].as_str().and_then(isbn::book_code);
    // Un scan « inconnu » fait hors ligne : la fiche est cherchée quand il arrive, pour la prochaine fois.
    let unknown_scan = kind == "scan" && op["verdict"].as_str() == Some("unknown");
    // Un EAN qui n'est pas un ISBN : aucun catalogue à interroger.
    let to_resolve = (matches!(kind.as_str(), "add_copy" | "confirm_copy" | "set_wish" | "set_read") || unknown_scan)
        .then(|| isbn.clone().filter(|i| isbn::normalize(i).is_some()))
        .flatten();

    let is_add = kind == "add_copy";
    let op = op.clone();
    let proxy = st.auth.mode == auth::Mode::Proxy;
    let user = auth.user.clone();
    let device = auth.device_id.clone();
    let oid = op_id.to_string();
    let (result, replayed) = resolve::with_db(&st.db, move |c| apply_op_once(c, &oid, &kind, &op, isbn.as_deref(), &user, &device, proxy)).await?;
    if replayed {
        return Ok(result);
    }

    if let Some(i) = to_resolve {
        let (resolver, database) = (st.resolver.clone(), st.db.clone());
        let added = is_add.then(|| result["copy_id"].as_str().map(str::to_string)).flatten();
        tokio::spawn(async move {
            match resolver.resolve(&database, &i).await {
                Ok(Some(eid)) => {
                    // Rafale : un livre importé du même tome est confirmé plutôt que dédoublé.
                    if let Some(copy_id) = added
                        && let Err(e) = resolve::with_db(&database, move |c| {
                            let tx = c.transaction()?;
                            let r = merge_imported(&tx, &copy_id)?;
                            tx.commit()?;
                            Ok(r)
                        })
                        .await {
                            tracing::warn!("fusion après {i} : {e:#}");
                        }
                    resolver.fetch_cover(&database, &eid).await;
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("résolution {i} : {e:#}"),
            }
        });
    } else if let Some(eid) = result["edition_id"].as_str() {
        st.resolver.fetch_cover(&st.db, eid).await;
    }
    Ok(result)
}

/// Une opération appliquée une seule fois, de façon atomique : l'`op_id` est cherché puis l'opération appliquée et notée
/// dans la même transaction, sous le verrou de la base. Deux envois de la même opération (deux onglets qui partagent
/// leur file, un renvoi après une coupure) ne peuvent donc pas l'appliquer deux fois, ni se heurter sur la clé
/// d'`applied_op` : le second reçoit le résultat gardé du premier (RFC 9110 § 9.2.2, idempotence). Renvoie le
/// résultat, et vrai s'il s'agit d'une opération déjà appliquée.
#[allow(clippy::too_many_arguments)]
fn apply_op_once(c: &mut Connection, op_id: &str, kind: &str, op: &Value, isbn: Option<&str>, user: &str, device: &str, proxy: bool) -> Result<(Value, bool)> {
    let tx = c.transaction()?;
    if let Some(r) = tx.query_row("SELECT result FROM applied_op WHERE op_id = ?1", [op_id], |r| r.get::<_, String>(0)).optional()? {
        return Ok((serde_json::from_str(&r).unwrap_or(Value::Null), true));
    }
    let result = match kind {
        "add_copy" => add_copy(&tx, op, isbn, user)?,
        "confirm_copy" => confirm_copy(&tx, op, isbn)?,
        "update_copy" => update_copy(&tx, op)?,
        "delete_copy" => set_deleted(&tx, op, true)?,
        "restore_copy" => set_deleted(&tx, op, false)?,
        "update_edition" => update_edition(&tx, op)?,
        "update_series" => update_series(&tx, op)?,
        "merge_series" => merge_series(&tx, op)?,
        "delete_series" => delete_series(&tx, op)?,
        "place_edition" => place_edition(&tx, op)?,
        "scan" => record_scan(&tx, op, device, user)?,
        "set_read" => set_read(&tx, op, isbn, user)?,
        "add_member" => add_member(&tx, op)?,
        "set_role" => set_role(&tx, op, user, proxy)?,
        "rename_member" => rename_member(&tx, op, proxy)?,
        "announce_entry" => announce_entry(&tx, op)?,
        "set_wish" => set_wish(&tx, op, isbn, user)?,
        "basket" => set_basket(&tx, op, user)?,
        "set_reading" => set_reading(&tx, op, user)?,
        "lend" => lend(&tx, op, user)?,
        "return_loan" => return_loan(&tx, op)?,
        other => bail!("opération inconnue « {other} »"),
    };
    tx.execute(
        "INSERT INTO applied_op (op_id, device_id, applied_at, result) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![op_id, device, db::now_ms(), result.to_string()],
    )?;
    tx.commit()?;
    Ok((result, false))
}

fn check_owner(c: &Connection, owner: &str) -> Result<()> {
    if owner == "commun" {
        return Ok(());
    }
    let ok: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM user WHERE name = ?1 AND deleted_at IS NULL)", [owner], |r| r.get(0))?;
    if ok { Ok(()) } else { Err(anyhow!("propriétaire inconnu « {owner} »")) }
}

/// Édition pour un ISBN : celle que la résolution a créée, sinon une fiche minimale à compléter.
fn edition_for(c: &Connection, isbn13: &str, op: &Value) -> Result<String> {
    if let Some(id) = c.query_row("SELECT id FROM edition WHERE isbn13 = ?1", [isbn13], |r| r.get::<_, String>(0)).optional()? {
        return Ok(id);
    }
    let id = db::new_id();
    let now = db::now_ms();
    let title = op["edition"]["title"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string).unwrap_or_else(|| if isbn::normalize(isbn13).is_some() { format!("ISBN {isbn13} (à compléter)") } else { format!("Code-barre {isbn13} (à compléter)") });
    c.execute(
        "INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)",
        rusqlite::params![id, isbn13, title, now],
    )?;
    Ok(id)
}

fn add_copy(c: &Connection, op: &Value, isbn13: Option<&str>, user: &str) -> Result<Value> {
    let copy_id = op["copy_id"].as_str().ok_or_else(|| anyhow!("copy_id manquant"))?;
    let owner = op["owner"].as_str().unwrap_or(user);
    check_owner(c, owner)?;
    let edition_id = match (isbn13, op["edition_id"].as_str()) {
        (Some(i), _) => edition_for(c, i, op)?,
        (None, Some(e)) => e.to_string(),
        (None, None) => bail!("ni ISBN ni édition"),
    };
    if let Some(fields) = op["edition"].as_object() {
        // Fiche d'ajout : un titre fait d'espaces n'efface pas celui de la fiche, et ne fait pas refuser l'ajout.
        let mut fields = fields.clone();
        if fields.get("title").and_then(Value::as_str).is_some_and(|t| t.trim().is_empty()) {
            fields.remove("title");
        }
        apply_edition_fields(c, &edition_id, &Value::Object(fields))?;
    }
    // Un deuxième exemplaire de la même édition CHEZ LA MÊME PERSONNE est un doublon ; celui d'un autre membre
    // du foyer est son exemplaire à lui.
    let owned: bool = c.query_row(
        "SELECT EXISTS (SELECT 1 FROM copy WHERE edition_id = ?1 AND owner = ?3 AND deleted_at IS NULL AND id <> ?2)",
        [edition_id.as_str(), copy_id, owner],
        |r| r.get(0),
    )?;
    let status = op["status"].as_str().unwrap_or(if owned { "doublon" } else { "possede" });
    check_status(status)?;
    let now = db::now_ms();
    c.execute(
        "INSERT INTO copy (id, edition_id, owner, status, purchase_price_cents, purchase_date, notes, created_by, created_at, updated_at, edition_verified)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?9, ?10)
         ON CONFLICT (id) DO NOTHING",
        rusqlite::params![
            copy_id,
            edition_id,
            owner,
            status,
            checked_cents("purchase_price_cents", &op["purchase_price_cents"])?,
            op["purchase_date"].as_str(),
            op["notes"].as_str(),
            user,
            now,
            // « Je les ai » (cochés sur la carte de la série, sans scan) : l'édition est supposée, pas vérifiée.
            op["edition_verified"].as_bool().unwrap_or(true)
        ],
    )?;
    Ok(json!({ "copy_id": copy_id, "edition_id": edition_id, "status": status }))
}

/// Un livre importé sans ISBN vient d'être scanné : l'exemplaire passe sur l'édition scannée.
fn confirm_copy(c: &Connection, op: &Value, isbn13: Option<&str>) -> Result<Value> {
    let copy_id = op["copy_id"].as_str().ok_or_else(|| anyhow!("copy_id manquant"))?;
    let isbn13 = isbn13.ok_or_else(|| anyhow!("ISBN manquant ou invalide"))?;
    let new_edition = edition_for(c, isbn13, op)?;
    // « guess » : édition déduite (recherche, inventaire), pas encore confirmée par un scan du code-barre.
    confirm_copy_to(c, copy_id, &new_edition, !op["guess"].as_bool().unwrap_or(false))
}

/// Passe un exemplaire sur une autre édition (celle du code scanné) et reprend ce que l'ancienne savait.
fn confirm_copy_to(c: &Connection, copy_id: &str, new_edition: &str, verified: bool) -> Result<Value> {
    let new_edition = new_edition.to_string();
    let old_edition: String = c.query_row("SELECT edition_id FROM copy WHERE id = ?1", [copy_id], |r| r.get(0))?;
    let now = db::now_ms();
    c.execute(
        "UPDATE copy SET edition_id = ?2, edition_verified = ?4, updated_at = ?3 WHERE id = ?1",
        rusqlite::params![copy_id, new_edition, now, verified],
    )?;
    if old_edition != new_edition {
        // L'édition sans ISBN venait de l'import : on lui reprend ce que la nouvelle fiche n'a pas.
        c.execute(
            "UPDATE edition SET
                price_cents = COALESCE(price_cents, (SELECT price_cents FROM edition WHERE id = ?2)),
                updated_at = ?3
             WHERE id = ?1",
            rusqlite::params![new_edition, old_edition, now],
        )?;
        inherit_blank(c, &old_edition, &new_edition, now)?;
        // Lu sur l'ancienne édition : lu sur la nouvelle aussi (confirmer un livre ne le rend pas « pas lu »).
        c.execute(
            "INSERT INTO read_mark (id, user, edition_id, read_at, source, created_at, updated_at)
             SELECT lower(hex(randomblob(16))), user, ?2, read_at, source, ?3, ?3 FROM read_mark WHERE edition_id = ?1 AND deleted_at IS NULL
             ON CONFLICT (user, edition_id) DO NOTHING",
            rusqlite::params![old_edition, new_edition, now],
        )?;
        let mut links = c.prepare("SELECT entry_id FROM series_entry_edition WHERE edition_id = ?1 AND deleted_at IS NULL")?;
        let entries: Vec<String> = links.query_map([&old_edition], |r| r.get(0))?.collect::<rusqlite::Result<_>>()?;
        for e in &entries {
            db::link_entry_edition(c, e, &new_edition)?;
        }
        let still_used: bool = c.query_row(
            "SELECT EXISTS (SELECT 1 FROM copy WHERE edition_id = ?1 AND deleted_at IS NULL)",
            [&old_edition],
            |r| r.get(0),
        )?;
        // L'édition sans ISBN de l'import disparaît avec ses liens. Une édition avec ISBN (deviné à l'import,
        // ou celle d'un code scanné par erreur) reste une vraie édition de son tome : on garde son rangement.
        if !still_used
            && c.execute(
                "UPDATE edition SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND isbn13 IS NULL",
                rusqlite::params![old_edition, now],
            )? > 0
        {
            c.execute(
                "UPDATE series_entry_edition SET deleted_at = ?2, updated_at = ?2 WHERE edition_id = ?1",
                rusqlite::params![old_edition, now],
            )?;
        }
    }
    Ok(json!({ "copy_id": copy_id, "edition_id": new_edition }))
}

/// Code introuvable dans les catalogues : la fiche minimale (« ISBN … (à compléter) ») reprend ce que l'ancienne
/// édition savait du livre (titre, auteurs, couverture…), sans source : une résolution réussie plus tard la remplace.
fn inherit_blank(c: &Connection, old: &str, new: &str, now: i64) -> Result<()> {
    let blank: bool = c.query_row(
        "SELECT fetched_at IS NULL AND sources = '{}' AND title LIKE 'ISBN % (à compléter)' FROM edition WHERE id = ?1",
        [new],
        |r| r.get(0),
    )?;
    if !blank {
        return Ok(());
    }
    c.execute(
        "UPDATE edition SET (title, subtitle, publisher, book_type, language, description, cover_path, collection, updated_at) =
           (SELECT title, subtitle, publisher, book_type, language, description, cover_path, collection, ?3 FROM edition WHERE id = ?2)
         WHERE id = ?1",
        rusqlite::params![new, old, now],
    )?;
    let mut q = c.prepare("SELECT contributor_id, role, position FROM edition_contributor WHERE edition_id = ?1 AND deleted_at IS NULL")?;
    let people: Vec<(String, String, i64)> = q.query_map([old], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<rusqlite::Result<_>>()?;
    for (who, role, pos) in people {
        c.execute(
            "INSERT INTO edition_contributor (id, edition_id, contributor_id, role, position, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6) ON CONFLICT (edition_id, contributor_id, role) DO NOTHING",
            rusqlite::params![db::new_id(), new, who, role, pos, now],
        )?;
    }
    Ok(())
}

/// Après un ajout par code-barre (rafale) : si le même propriétaire avait déjà ce tome en exemplaire importé
/// non vérifié, c'est le même livre. L'ancien exemplaire est confirmé sur la nouvelle édition et le neuf retiré.
/// Une seule fusion par ajout. Renvoie l'id de l'exemplaire confirmé.
pub fn merge_imported(c: &Connection, copy_id: &str) -> Result<Option<String>> {
    let Some((edition, owner)): Option<(String, String)> = c
        .query_row("SELECT edition_id, owner FROM copy WHERE id = ?1 AND deleted_at IS NULL", [copy_id], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?
    else {
        return Ok(None);
    };
    let old: Option<String> = c
        .query_row(
            "SELECT DISTINCT o.id FROM copy o
               JOIN series_entry_edition lo ON lo.edition_id = o.edition_id AND lo.deleted_at IS NULL
               JOIN series_entry_edition ln ON ln.entry_id = lo.entry_id AND ln.deleted_at IS NULL AND ln.edition_id = ?1
             WHERE o.id <> ?2 AND o.owner = ?3 AND o.edition_verified = 0 AND o.deleted_at IS NULL
             ORDER BY o.created_at LIMIT 1",
            rusqlite::params![edition, copy_id, owner],
            |r| r.get(0),
        )
        .optional()?;
    let Some(old) = old else { return Ok(None) };
    let now = db::now_ms();
    c.execute("UPDATE copy SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1", rusqlite::params![copy_id, now])?;
    confirm_copy_to(c, &old, &edition, true)?;
    Ok(Some(old))
}

/// Lu / pas lu, pour la personne connectée. Pas lu efface la marque (supprimée, pour que la synchro la propage).
/// Envie (ou plus d'envie) d'un livre, pour soi ou pour un autre membre du foyer (`for`, un enfant).
fn set_wish(c: &Connection, op: &Value, isbn13: Option<&str>, me: &str) -> Result<Value> {
    // Par édition connue, ou par ISBN (livre scanné ou trouvé en ligne, fiche créée puis complétée en arrière-plan).
    let by_isbn;
    let edition_id = match (op["edition_id"].as_str(), isbn13) {
        (Some(e), _) => e,
        (None, Some(i)) => {
            by_isbn = edition_for(c, i, op)?;
            by_isbn.as_str()
        }
        (None, None) => bail!("ni édition ni ISBN"),
    };
    let user = op["for"].as_str().unwrap_or(me);
    if user != me {
        anyhow::ensure!(user != "commun", "« commun » n'a pas d'envies");
        check_owner(c, user)?;
    }
    let on = op["on"].as_bool().unwrap_or(true);
    let now = db::now_ms();
    if on {
        // Note pour qui offre (« en poche », « l'édition reliée ») : présente dans l'opération, elle remplace
        // l'ancienne (vide = effacée) ; absente, elle reste.
        let has_note = op.get("note").is_some();
        let note = op["note"].as_str().map(str::trim).filter(|n| !n.is_empty()).map(|n| n.chars().take(200).collect::<String>());
        c.execute(
            "INSERT INTO wish (id, user, edition_id, note, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
             ON CONFLICT (user, edition_id) DO UPDATE SET deleted_at = NULL, note = CASE WHEN ?6 THEN excluded.note ELSE note END, updated_at = excluded.updated_at",
            rusqlite::params![op["wish_id"].as_str().map(str::to_string).unwrap_or_else(db::new_id), user, edition_id, note, now, has_note],
        )?;
    } else {
        c.execute(
            "UPDATE wish SET deleted_at = ?3, updated_at = ?3 WHERE user = ?1 AND edition_id = ?2 AND deleted_at IS NULL",
            rusqlite::params![user, edition_id, now],
        )?;
    }
    Ok(json!({ "edition_id": edition_id, "user": user, "on": on }))
}

/// Panier commun : mettre ou retirer un tome (ou une intégrale « ed:<id> »).
fn set_basket(c: &Connection, op: &Value, user: &str) -> Result<Value> {
    let key = op["key"].as_str().filter(|k| !k.is_empty() && k.len() <= 80).ok_or_else(|| anyhow!("clé du panier manquante"))?;
    let on = op["on"].as_bool().unwrap_or(true);
    let now = db::now_ms();
    if on {
        c.execute(
            "INSERT INTO basket (id, added_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?3)
             ON CONFLICT (id) DO UPDATE SET deleted_at = NULL, added_by = excluded.added_by, updated_at = excluded.updated_at WHERE basket.deleted_at IS NOT NULL",
            rusqlite::params![key, user, now],
        )?;
    } else {
        c.execute("UPDATE basket SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND deleted_at IS NULL", rusqlite::params![key, now])?;
    }
    Ok(json!({ "key": key, "on": on }))
}

/// Prêter un exemplaire : à qui (un nom libre), depuis quand, retour prévu facultatif (AAAA-MM-JJ). Un seul prêt
/// en cours par exemplaire.
fn lend(c: &Connection, op: &Value, user: &str) -> Result<Value> {
    let loan_id = op["loan_id"].as_str().ok_or_else(|| anyhow!("loan_id manquant"))?;
    let copy_id = op["copy_id"].as_str().ok_or_else(|| anyhow!("copy_id manquant"))?;
    let borrower = op["borrower"].as_str().map(str::trim).filter(|b| !b.is_empty()).ok_or_else(|| anyhow!("à qui ?"))?;
    anyhow::ensure!(borrower.chars().count() <= 80, "nom trop long");
    let exists: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM copy WHERE id = ?1 AND deleted_at IS NULL)", [copy_id], |r| r.get(0))?;
    anyhow::ensure!(exists, "exemplaire inconnu");
    let open: bool = c.query_row(
        "SELECT EXISTS (SELECT 1 FROM loan WHERE copy_id = ?1 AND returned_at IS NULL AND deleted_at IS NULL AND id <> ?2)",
        [copy_id, loan_id],
        |r| r.get(0),
    )?;
    anyhow::ensure!(!open, "ce livre est déjà prêté");
    let due = op["due_at"].as_str().map(str::trim).filter(|d| !d.is_empty());
    if let Some(d) = due {
        anyhow::ensure!(d.len() == 10 && d.chars().enumerate().all(|(i, ch)| if i == 4 || i == 7 { ch == '-' } else { ch.is_ascii_digit() }), "date de retour invalide");
    }
    let now = db::now_ms();
    let lent_at = op["lent_at"].as_i64().unwrap_or(now);
    c.execute(
        "INSERT INTO loan (id, copy_id, borrower, lent_at, due_at, created_by, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         ON CONFLICT (id) DO NOTHING",
        rusqlite::params![loan_id, copy_id, borrower, lent_at, due, user, now],
    )?;
    Ok(json!({ "loan_id": loan_id }))
}

/// Livre rendu (ou prêt annulé avec `cancel` : le prêt disparaît).
fn return_loan(c: &Connection, op: &Value) -> Result<Value> {
    let loan_id = op["loan_id"].as_str().ok_or_else(|| anyhow!("loan_id manquant"))?;
    let now = db::now_ms();
    if op["cancel"].as_bool() == Some(true) {
        c.execute("UPDATE loan SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1", rusqlite::params![loan_id, now])?;
    } else if op["undo"].as_bool() == Some(true) {
        // « Rendu » annulé : le même prêt reprend (le rappel de retard aussi, s'il n'était pas encore parti).
        c.execute("UPDATE loan SET returned_at = NULL, updated_at = ?2 WHERE id = ?1", rusqlite::params![loan_id, now])?;
    } else {
        let at = op["returned_at"].as_i64().unwrap_or(now);
        c.execute("UPDATE loan SET returned_at = ?2, updated_at = ?3 WHERE id = ?1 AND returned_at IS NULL", rusqlite::params![loan_id, at, now])?;
    }
    Ok(json!({ "loan_id": loan_id }))
}

/// Tome annoncé, saisi à la main (aucune source fiable des sorties à venir) : numéro, titre facultatif, date de
/// sortie (AAAA, AAAA-MM ou AAAA-MM-JJ). Il est « à paraître » jusqu'à cette date, puis « manquant », et l'alerte
/// « nouveau tome » se déclenche à sa sortie pour qui a tout lu.
fn announce_entry(c: &Connection, op: &Value) -> Result<Value> {
    let series_id = op["series_id"].as_str().ok_or_else(|| anyhow!("series_id manquant"))?;
    let number = op["number"].as_str().map(str::trim).unwrap_or("");
    anyhow::ensure!(db::is_regular_number(number), "numéro de tome invalide");
    let published = op["published"].as_str().map(str::trim).unwrap_or("");
    let ok_date = |d: &str| {
        let parts: Vec<&str> = d.split('-').collect();
        (1..=3).contains(&parts.len()) && parts[0].len() == 4 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
    };
    anyhow::ensure!(ok_date(published), "date de sortie invalide");
    let title = op["title"].as_str().map(str::trim).filter(|t| !t.is_empty());
    // Un tome qui a déjà une édition est paru : on ne le fait pas redevenir « à paraître » en silence.
    let known: bool = c.query_row(
        "SELECT EXISTS (SELECT 1 FROM series_entry e JOIN series_entry_edition l ON l.entry_id = e.id AND l.deleted_at IS NULL
                         WHERE e.series_id = ?1 AND e.number = ?2 AND e.out_of_numbering = 0 AND e.deleted_at IS NULL)",
        [series_id, number],
        |r| r.get(0),
    )?;
    anyhow::ensure!(!known, "le T.{number} est déjà paru");
    let entry = db::ensure_entry(c, series_id, Some(number), title, false)?;
    let now = db::now_ms();
    c.execute(
        "UPDATE series_entry SET published = ?2, title = COALESCE(?3, title), updated_at = ?4 WHERE id = ?1",
        rusqlite::params![entry, published, title, now],
    )?;
    Ok(json!({ "entry_id": entry }))
}

/// Rôle d'un membre (admin seulement). En mode proxy, les rôles suivent les groupes du mandataire.
fn set_role(c: &Connection, op: &Value, me: &str, proxy: bool) -> Result<Value> {
    anyhow::ensure!(!proxy, "les rôles viennent des groupes d'Authelia");
    let name = op["name"].as_str().ok_or_else(|| anyhow!("membre manquant"))?;
    let role = op["role"].as_str().unwrap_or_default();
    anyhow::ensure!(matches!(role, "admin" | "member" | "lecteur"), "rôle inconnu");
    anyhow::ensure!(name != me || role == "admin", "on ne retire pas son propre rôle d'administrateur");
    let n = c.execute("UPDATE user SET role = ?2, updated_at = ?3 WHERE name = ?1 AND deleted_at IS NULL", rusqlite::params![name, role, db::now_ms()])?;
    anyhow::ensure!(n == 1, "membre inconnu");
    Ok(json!({ "name": name, "role": role }))
}

fn rename_member(c: &Connection, op: &Value, proxy: bool) -> Result<Value> {
    let name = op["name"].as_str().ok_or_else(|| anyhow!("membre manquant"))?;
    // En mode proxy, le nom d'un compte vient du mandataire et serait réécrit à sa visite suivante.
    let account: bool = c.query_row("SELECT last_login_at IS NOT NULL FROM user WHERE name = ?1", [name], |r| r.get(0)).optional()?.unwrap_or(false);
    anyhow::ensure!(!(proxy && account), "ce nom vient d'Authelia : changez-le là-bas");
    let display = op["display"].as_str().filter(|d| d.trim().chars().count() <= 40).and_then(db::clean_display).ok_or_else(|| anyhow!("nom invalide"))?;
    let display = display.as_str();
    c.execute("UPDATE user SET display = ?2, updated_at = ?3 WHERE name = ?1", rusqlite::params![name, display, db::now_ms()])?;
    Ok(json!({ "name": name, "display": display }))
}

/// Membre du foyer sans compte (un enfant) : il peut posséder des livres et avoir ses lectures. Son identifiant
/// est tiré du prénom (« Éloïse » → « eloise ») ; un compte Authelia du même identifiant le reprendrait.
fn add_member(c: &Connection, op: &Value) -> Result<Value> {
    anyhow::ensure!(op["display"].as_str().is_none_or(|d| d.trim().chars().count() <= 40), "prénom trop long");
    let display = op["display"].as_str().and_then(db::clean_display).ok_or_else(|| anyhow!("prénom manquant"))?;
    let display = display.as_str();
    let name: String = db::name_key(display).chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    anyhow::ensure!(!name.is_empty() && name != "commun", "prénom invalide");
    let exists: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM user WHERE name = ?1)", [&name], |r| r.get(0))?;
    anyhow::ensure!(!exists, "« {display} » fait déjà partie du foyer");
    db::declare_user(c, &name, display)?;
    Ok(json!({ "name": name, "display": display }))
}

fn set_read(c: &Connection, op: &Value, isbn13: Option<&str>, me: &str) -> Result<Value> {
    // Par édition connue, ou par ISBN : un livre lu qui n'est pas à nous (emprunté, de la bibliothèque) n'est pas
    // forcément au catalogue ; sa fiche est créée puis complétée en arrière-plan, comme une envie.
    let by_isbn;
    let edition_id = match (op["edition_id"].as_str(), isbn13) {
        (Some(e), _) => e,
        (None, Some(i)) => {
            by_isbn = edition_for(c, i, op)?;
            by_isbn.as_str()
        }
        (None, None) => bail!("ni édition ni ISBN"),
    };
    // « Lu par… » : un parent marque la lecture d'un enfant (membre du foyer, avec ou sans compte).
    let user = op["for"].as_str().unwrap_or(me);
    if user != me {
        anyhow::ensure!(user != "commun", "« commun » ne lit pas");
        check_owner(c, user)?;
    }
    let read = op["read"].as_bool().unwrap_or(true);
    let now = db::now_ms();
    if read {
        let at = op["read_at"].as_i64().unwrap_or(now);
        // Provenance (« Bibliothèque », « Prêté par Marc ») : présente dans l'opération, elle remplace l'ancienne ;
        // absente, elle reste (changer la date ne l'efface pas).
        let has_source = op.get("source").is_some();
        let source = op["source"].as_str().and_then(db::clean_display).map(|s| s.chars().take(60).collect::<String>());
        c.execute(
            "INSERT INTO read_mark (id, user, edition_id, read_at, source, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
             ON CONFLICT (user, edition_id) DO UPDATE SET read_at = excluded.read_at, deleted_at = NULL, updated_at = excluded.updated_at,
               source = CASE WHEN ?7 THEN excluded.source ELSE read_mark.source END",
            rusqlite::params![db::new_id(), user, edition_id, at, source, now, has_source],
        )?;
        // Lu : ni « à lire » ni « en cours ».
        c.execute(
            "UPDATE reading SET deleted_at = ?3, updated_at = ?3 WHERE user = ?1 AND edition_id = ?2 AND deleted_at IS NULL",
            rusqlite::params![user, edition_id, now],
        )?;
    } else {
        c.execute(
            "UPDATE read_mark SET deleted_at = ?3, updated_at = ?3 WHERE user = ?1 AND edition_id = ?2 AND deleted_at IS NULL",
            rusqlite::params![user, edition_id, now],
        )?;
    }
    Ok(json!({ "edition_id": edition_id, "read": read, "user": user }))
}

/// « À lire » ou « En cours » (state), ou rien (state absent ou nul) ; pour soi ou un membre du foyer (« for »).
fn set_reading(c: &Connection, op: &Value, me: &str) -> Result<Value> {
    let edition_id = op["edition_id"].as_str().ok_or_else(|| anyhow!("edition_id manquant"))?;
    let user = op["for"].as_str().unwrap_or(me);
    if user != me {
        anyhow::ensure!(user != "commun", "« commun » ne lit pas");
        check_owner(c, user)?;
    }
    let now = db::now_ms();
    match op["state"].as_str() {
        Some(state @ ("a_lire" | "en_cours")) => {
            c.execute(
                "INSERT INTO reading (id, user, edition_id, state, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?5)
                 ON CONFLICT (user, edition_id) DO UPDATE SET state = excluded.state, deleted_at = NULL, updated_at = excluded.updated_at",
                rusqlite::params![db::new_id(), user, edition_id, state, now],
            )?;
        }
        None => {
            c.execute(
                "UPDATE reading SET deleted_at = ?3, updated_at = ?3 WHERE user = ?1 AND edition_id = ?2 AND deleted_at IS NULL",
                rusqlite::params![user, edition_id, now],
            )?;
        }
        Some(other) => bail!("état de lecture inconnu : {other}"),
    }
    Ok(json!({ "edition_id": edition_id, "user": user, "state": op["state"] }))
}

fn update_copy(c: &Connection, op: &Value) -> Result<Value> {
    let copy_id = op["copy_id"].as_str().ok_or_else(|| anyhow!("copy_id manquant"))?;
    let now = db::now_ms();
    if let Some(owner) = op["owner"].as_str() {
        check_owner(c, owner)?;
        c.execute("UPDATE copy SET owner = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![copy_id, owner, now])?;
    }
    if let Some(v) = op["status"].as_str() {
        check_status(v)?;
        c.execute("UPDATE copy SET status = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![copy_id, v, now])?;
    }
    // Champs facultatifs : une valeur nulle (ou un texte vide) efface vraiment le champ.
    for field in ["notes", "condition", "purchase_date"] {
        let v = match op.get(field) {
            Some(Value::String(s)) if !s.trim().is_empty() => Some(Some(s.as_str())),
            Some(Value::String(_)) | Some(Value::Null) => Some(None),
            _ => None,
        };
        if let Some(v) = v {
            c.execute(&format!("UPDATE copy SET {field} = ?2, updated_at = ?3 WHERE id = ?1"), rusqlite::params![copy_id, v, now])?;
        }
    }
    for field in ["purchase_price_cents", "estimated_value_cents"] {
        // Absent : rien ; null : champ vidé ; sinon un montant dans les bornes.
        let v = match op.get(field) {
            Some(x) => Some(checked_cents(field, x)?),
            None => None,
        };
        if let Some(v) = v {
            c.execute(&format!("UPDATE copy SET {field} = ?2, updated_at = ?3 WHERE id = ?1"), rusqlite::params![copy_id, v, now])?;
        }
    }
    Ok(json!({ "copy_id": copy_id }))
}

fn set_deleted(c: &Connection, op: &Value, deleted: bool) -> Result<Value> {
    let copy_id = op["copy_id"].as_str().ok_or_else(|| anyhow!("copy_id manquant"))?;
    let now = db::now_ms();
    c.execute(
        "UPDATE copy SET deleted_at = ?2, updated_at = ?3 WHERE id = ?1",
        rusqlite::params![copy_id, deleted.then_some(now), now],
    )?;
    Ok(json!({ "copy_id": copy_id }))
}

/// Correction manuelle : les champs modifiés sont verrouillés contre les mises à jour automatiques.
fn apply_edition_fields(c: &Connection, edition_id: &str, fields: &Value) -> Result<()> {
    const EDITABLE: &[&str] = &["title", "subtitle", "publisher", "published", "pages", "language", "book_type", "price_cents"];
    let (locked, sources): (String, String) =
        c.query_row("SELECT locked, sources FROM edition WHERE id = ?1", [edition_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
    let mut locked: Vec<String> = serde_json::from_str(&locked).unwrap_or_default();
    let mut sources: Map<String, Value> = serde_json::from_str(&sources).unwrap_or_default();
    let now = db::now_ms();
    for f in EDITABLE {
        // Absent : rien ; null explicite : champ vidé à la main (sauf le titre et le type, toujours requis).
        let Some(v) = fields.get(*f) else { continue };
        let v = &checked_field(f, v)?;
        let sql = format!("UPDATE edition SET {f} = ?2, updated_at = ?3 WHERE id = ?1");
        match v {
            Value::Null if !matches!(*f, "title" | "book_type") => c.execute(&sql, rusqlite::params![edition_id, rusqlite::types::Null, now])?,
            Value::Number(n) => c.execute(&sql, rusqlite::params![edition_id, n.as_i64(), now])?,
            Value::String(s) => c.execute(&sql, rusqlite::params![edition_id, s, now])?,
            _ => continue,
        };
        if !locked.iter().any(|l| l == f) {
            locked.push(f.to_string());
        }
        sources.insert(f.to_string(), "manuel".into());
    }
    c.execute(
        "UPDATE edition SET locked = ?2, sources = ?3, updated_at = ?4 WHERE id = ?1",
        rusqlite::params![edition_id, serde_json::to_string(&locked)?, Value::Object(sources).to_string(), now],
    )?;
    // Série et tome saisis à la main.
    if let Some(name) = fields["series"].as_str().filter(|s| !s.trim().is_empty()) {
        let number = fields["number"].as_str().map(str::to_string);
        let s = crate::bnf::SeriesRef { title: name.to_string(), number, bnf_id: None };
        resolve::attach_series(c, edition_id, &s)?;
    }
    Ok(())
}

/// Bornes d'une saisie à la main (« Corriger la fiche », fiche d'ajout) ; l'appli applique les mêmes.
const TEXT_MAX: usize = 300;
const PAGES_MAX: i64 = 5000;
const PRICE_MAX_CENTS: i64 = 500_000;

/// Valeur saisie vérifiée et nettoyée : texte sans espaces autour (vide → null), titre jamais vide, année de
/// parution lisible, pages et prix dans des bornes plausibles. Sinon un refus (400) qui dit quoi corriger.
fn checked_field(f: &str, v: &Value) -> Result<Value> {
    let refuse = |msg: &str| Err(auth::refused(msg));
    match (f, v) {
        (_, Value::Null) => Ok(Value::Null),
        ("title" | "subtitle" | "publisher" | "published" | "language" | "book_type", Value::String(s)) => {
            let s = s.trim();
            if s.chars().count() > TEXT_MAX {
                return refuse("texte trop long (300 caractères au plus)");
            }
            match f {
                "title" if s.is_empty() => refuse("le titre ne peut pas être vide"),
                "published" if !s.is_empty() && !is_year_date(s) => refuse("parution : une année (2004), ou une date (2004-03-15)"),
                _ if s.is_empty() => Ok(Value::Null),
                _ => Ok(Value::String(s.to_string())),
            }
        }
        ("pages", Value::Number(n)) => match n.as_i64() {
            Some(p) if (1..=PAGES_MAX).contains(&p) => Ok(v.clone()),
            _ => refuse("nombre de pages : un entier entre 1 et 5 000"),
        },
        ("price_cents", Value::Number(n)) => match n.as_i64() {
            Some(p) if (0..=PRICE_MAX_CENTS).contains(&p) => Ok(v.clone()),
            _ => refuse("prix éditeur : entre 0 et 5 000 €"),
        },
        _ => refuse(&format!("valeur invalide pour {f}")),
    }
}

/// Montant d'un exemplaire (prix payé, cote de revente) en centimes : null, ou un entier de 0 à 5 000 €, comme le
/// prix éditeur. Sinon un refus (400) : ni « -5 € », ni « 1e6 » (1 M€) n'entrent dans la valeur de la Collection.
/// Statuts d'un exemplaire : ceux que l'interface propose (`STATUS` de `web/js/app.js`). « Prêté » ne se stocke pas
/// ici (il vient des prêts), « sans code-barre » non plus (`edition_verified`).
const COPY_STATUSES: &[&str] = &["possede", "doublon", "a_vendre"];

fn check_status(status: &str) -> Result<()> {
    if COPY_STATUSES.contains(&status) { Ok(()) } else { Err(auth::refused("statut d'exemplaire inconnu")) }
}

fn checked_cents(field: &str, v: &Value) -> Result<Option<i64>> {
    match v {
        Value::Null => Ok(None),
        Value::Number(n) if n.as_i64().is_some_and(|c| (0..=PRICE_MAX_CENTS).contains(&c)) => Ok(n.as_i64()),
        _ => Err(auth::refused(if field == "estimated_value_cents" { "cote de revente : entre 0 et 5 000 €" } else { "prix payé : entre 0 et 5 000 €" })),
    }
}

/// « 2004 », « 2004-03 » ou « 2004-03-15 ».
fn is_year_date(s: &str) -> bool {
    let b = s.as_bytes();
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    match b.len() {
        4 => digits(0..4),
        7 => digits(0..4) && b[4] == b'-' && digits(5..7),
        10 => digits(0..4) && b[4] == b'-' && digits(5..7) && b[7] == b'-' && digits(8..10),
        _ => false,
    }
}

fn update_edition(c: &Connection, op: &Value) -> Result<Value> {
    let edition_id = op["edition_id"].as_str().ok_or_else(|| anyhow!("edition_id manquant"))?;
    apply_edition_fields(c, edition_id, &op["edition"])?;
    Ok(json!({ "edition_id": edition_id }))
}

/// Univers (regroupement de séries d'un même monde) et suivi d'une série. Un univers vide la sort de son groupe.
fn update_series(c: &Connection, op: &Value) -> Result<Value> {
    let series_id = op["series_id"].as_str().ok_or_else(|| anyhow!("series_id manquant"))?;
    let now = db::now_ms();
    if let Some(u) = op.get("universe") {
        let u = u.as_str().map(str::trim).filter(|s| !s.is_empty());
        c.execute("UPDATE series SET universe = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![series_id, u, now])?;
    }
    if let Some(v) = op.get("collect") {
        let v = v.as_str().filter(|v| *v == "integrales");
        c.execute("UPDATE series SET collect = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![series_id, v, now])?;
    }
    if let Some(f) = op["followed"].as_bool() {
        c.execute("UPDATE series SET followed = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![series_id, f, now])?;
    }
    Ok(json!({ "series_id": series_id }))
}

/// Fusionne une série dans une autre (doublon créé par la BnF sous un autre intitulé) : chaque tome rejoint
/// le tome de même numéro de la série cible, ou y est déplacé ; la série absorbée renvoie vers la cible.
fn merge_series(c: &Connection, op: &Value) -> Result<Value> {
    let from = op["series_id"].as_str().ok_or_else(|| anyhow!("series_id manquant"))?;
    let into = op["into_series_id"].as_str().ok_or_else(|| anyhow!("into_series_id manquant"))?;
    anyhow::ensure!(from != into, "une série ne peut pas être fusionnée avec elle-même");
    let alive: bool = c
        .query_row("SELECT EXISTS (SELECT 1 FROM series WHERE id = ?1 AND deleted_at IS NULL)", [into], |r| r.get(0))?;
    anyhow::ensure!(alive, "série cible introuvable");
    let now = db::now_ms();
    let entries: Vec<(String, Option<String>, bool)> = c
        .prepare("SELECT id, number, out_of_numbering FROM series_entry WHERE series_id = ?1 AND deleted_at IS NULL")?
        .query_map([from], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for (entry, number, oon) in entries {
        let target: Option<String> = match (&number, oon) {
            (Some(n), false) => c
                .query_row(
                    "SELECT id FROM series_entry WHERE series_id = ?1 AND number = ?2 AND out_of_numbering = 0 AND deleted_at IS NULL",
                    [into, n.as_str()],
                    |r| r.get(0),
                )
                .optional()?,
            _ => None,
        };
        match target {
            Some(t) => {
                let editions: Vec<String> = c
                    .prepare("SELECT edition_id FROM series_entry_edition WHERE entry_id = ?1 AND deleted_at IS NULL")?
                    .query_map([&entry], |r| r.get(0))?
                    .collect::<rusqlite::Result<_>>()?;
                for ed in editions {
                    c.execute(
                        "INSERT INTO series_entry_edition (id, entry_id, edition_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)
                         ON CONFLICT (entry_id, edition_id) DO UPDATE SET deleted_at = NULL, updated_at = ?4",
                        rusqlite::params![db::new_id(), t, ed, now],
                    )?;
                }
                c.execute(
                    "UPDATE series_entry_edition SET deleted_at = ?2, updated_at = ?2 WHERE entry_id = ?1 AND deleted_at IS NULL",
                    rusqlite::params![entry, now],
                )?;
                c.execute("UPDATE series_entry SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1", rusqlite::params![entry, now])?;
            }
            None => {
                c.execute("UPDATE series_entry SET series_id = ?2, updated_at = ?3 WHERE id = ?1", rusqlite::params![entry, into, now])?;
            }
        }
    }
    c.execute(
        "UPDATE series SET deleted_at = ?2, merged_into = ?3, updated_at = ?2 WHERE id = ?1",
        rusqlite::params![from, now, into],
    )?;
    // Les autres séries déjà fusionnées dans celle-ci suivent.
    c.execute("UPDATE series SET merged_into = ?2, updated_at = ?3 WHERE merged_into = ?1", rusqlite::params![from, into, now])?;
    Ok(json!({ "series_id": into }))
}

/// Supprime une série sans livre possédé (tomes et liens compris). Avec des livres, il faut fusionner.
fn delete_series(c: &Connection, op: &Value) -> Result<Value> {
    let id = op["series_id"].as_str().ok_or_else(|| anyhow!("series_id manquant"))?;
    let owned: bool = c.query_row(
        "SELECT EXISTS (SELECT 1 FROM copy k JOIN series_entry_edition l ON l.edition_id = k.edition_id AND l.deleted_at IS NULL
                         JOIN series_entry e ON e.id = l.entry_id AND e.deleted_at IS NULL
                        WHERE e.series_id = ?1 AND k.deleted_at IS NULL)",
        [id],
        |r| r.get(0),
    )?;
    anyhow::ensure!(!owned, "cette série contient des livres : fusionnez-la dans une autre série");
    let now = db::now_ms();
    c.execute(
        "UPDATE series_entry_edition SET deleted_at = ?2, updated_at = ?2
          WHERE deleted_at IS NULL AND entry_id IN (SELECT id FROM series_entry WHERE series_id = ?1)",
        rusqlite::params![id, now],
    )?;
    c.execute("UPDATE series_entry SET deleted_at = ?2, updated_at = ?2 WHERE series_id = ?1 AND deleted_at IS NULL", rusqlite::params![id, now])?;
    c.execute("UPDATE series SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1", rusqlite::params![id, now])?;
    Ok(json!({ "series_id": id }))
}

/// Range une édition comme tome N de sa série : sert aux livres importés sans numéro (« hors numérotation »)
/// et aux erreurs de rangement. Les anciens tomes hors numérotation de cette édition, devenus vides, disparaissent.
/// « 3 » : un tome ; « 1-3 » : une intégrale des tomes 1 à 3 ; « 10,11,12 » ou « 2,4-6 » : une liste.
fn parse_numbers(raw: &str) -> Result<Vec<String>> {
    let mut numbers: Vec<String> = Vec::new();
    for part in raw.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                let (a, b): (u32, u32) = (a.trim().parse()?, b.trim().parse()?);
                anyhow::ensure!(a >= 1 && a < b && b - a < 50, "plage de tomes invalide");
                numbers.extend((a..=b).map(|n| n.to_string()));
            }
            None => {
                anyhow::ensure!(db::is_regular_number(part), "numéro de tome invalide");
                numbers.push(part.to_string());
            }
        }
    }
    anyhow::ensure!(!numbers.is_empty(), "numéro de tome invalide");
    anyhow::ensure!(numbers.len() <= 50, "trop de tomes");
    numbers.dedup();
    Ok(numbers)
}

/// Tome « HS » propre à ce livre : son tome hors numérotation actuel s'il en a un, sinon un nouveau. Jamais un HS
/// partagé : deux hors-séries d'une série sont deux livres différents.
fn hors_serie_entry(c: &Connection, edition_id: &str, series_id: &str, now: i64) -> Result<String> {
    let own: Option<String> = c
        .query_row(
            "SELECT e.id FROM series_entry_edition l JOIN series_entry e ON e.id = l.entry_id AND e.deleted_at IS NULL
              WHERE l.edition_id = ?1 AND l.deleted_at IS NULL AND e.series_id = ?2 AND e.out_of_numbering = 1
                AND NOT EXISTS (SELECT 1 FROM series_entry_edition o WHERE o.entry_id = e.id AND o.deleted_at IS NULL AND o.edition_id <> ?1)",
            [edition_id, series_id],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(id) = own {
        c.execute("UPDATE series_entry SET number = 'HS', updated_at = ?2 WHERE id = ?1", rusqlite::params![id, now])?;
        return Ok(id);
    }
    let id = db::new_id();
    let title: String = c.query_row("SELECT title FROM edition WHERE id = ?1", [edition_id], |r| r.get(0))?;
    c.execute(
        "INSERT INTO series_entry (id, series_id, number, title, out_of_numbering, created_at, updated_at) VALUES (?1, ?2, 'HS', ?3, 1, ?4, ?4)",
        rusqlite::params![id, series_id, title, now],
    )?;
    Ok(id)
}

fn place_edition(c: &Connection, op: &Value) -> Result<Value> {
    let edition_id = op["edition_id"].as_str().ok_or_else(|| anyhow!("edition_id manquant"))?;
    let series_id = op["series_id"].as_str().ok_or_else(|| anyhow!("series_id manquant"))?;
    let raw = op["number"].as_str().map(str::trim).unwrap_or("");
    let now = db::now_ms();
    let entries: Vec<String> = if raw.eq_ignore_ascii_case("hs") {
        vec![hors_serie_entry(c, edition_id, series_id, now)?]
    } else {
        let numbers = parse_numbers(raw)?;
        numbers.iter().map(|n| db::ensure_entry(c, series_id, Some(n), None, false)).collect::<Result<_>>()?
    };
    let old: Vec<String> = c
        .prepare(
            "SELECT l.entry_id FROM series_entry_edition l JOIN series_entry e ON e.id = l.entry_id
             WHERE l.edition_id = ?1 AND e.series_id = ?2 AND l.deleted_at IS NULL",
        )?
        .query_map([edition_id, series_id], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for e in old.iter().filter(|e| !entries.contains(e)) {
        c.execute(
            "UPDATE series_entry_edition SET deleted_at = ?3, updated_at = ?3 WHERE entry_id = ?1 AND edition_id = ?2",
            rusqlite::params![e, edition_id, now],
        )?;
        c.execute(
            "UPDATE series_entry SET deleted_at = ?2, updated_at = ?2 WHERE id = ?1 AND out_of_numbering = 1
             AND NOT EXISTS (SELECT 1 FROM series_entry_edition l WHERE l.entry_id = series_entry.id AND l.deleted_at IS NULL)",
            rusqlite::params![e, now],
        )?;
    }
    for entry in &entries {
        c.execute(
            "INSERT INTO series_entry_edition (id, entry_id, edition_id, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?4)
             ON CONFLICT (entry_id, edition_id) DO UPDATE SET deleted_at = NULL, updated_at = excluded.updated_at",
            rusqlite::params![db::new_id(), entry, edition_id, now],
        )?;
    }
    Ok(json!({ "edition_id": edition_id, "entries": entries }))
}

/// Livres possédés rangés hors numérotation (import sans numéro de tome) dont le titre est celui
/// d'un tome numéroté de la même série : on les y range. Renvoie une ligne par livre rangé.
pub fn reconcile_titles(c: &Connection) -> Result<Vec<String>> {
    let mut q = c.prepare(
        "SELECT DISTINCT e.id, e.title, se.series_id, s.name
           FROM copy cp
           JOIN edition e ON e.id = cp.edition_id AND e.deleted_at IS NULL
           JOIN series_entry_edition l ON l.edition_id = e.id AND l.deleted_at IS NULL
           JOIN series_entry se ON se.id = l.entry_id AND se.deleted_at IS NULL AND se.out_of_numbering = 1
           JOIN series s ON s.id = se.series_id
          WHERE cp.deleted_at IS NULL
            AND NOT EXISTS (SELECT 1 FROM series_entry_edition l2 JOIN series_entry x ON x.id = l2.entry_id
                             WHERE l2.edition_id = e.id AND l2.deleted_at IS NULL AND x.series_id = se.series_id
                               AND x.out_of_numbering = 0 AND x.deleted_at IS NULL)",
    )?;
    let todo: Vec<(String, String, String, String)> =
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<rusqlite::Result<_>>()?;
    let mut done = Vec::new();
    for (edition_id, title, series_id, series_name) in todo {
        let key = db::name_key(&title);
        if key.is_empty() || key == db::name_key(&series_name) {
            continue;
        }
        let mut q = c.prepare(
            "SELECT number, title FROM series_entry WHERE series_id = ?1 AND out_of_numbering = 0 AND deleted_at IS NULL AND title IS NOT NULL",
        )?;
        let matches: Vec<String> = q
            .query_map([&series_id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?
            .filter_map(|r| r.ok())
            .filter(|(_, t)| db::name_key(t) == key)
            .map(|(n, _)| n)
            .collect();
        // Un seul tome du même titre : sans ambiguïté. Plusieurs (« Journal de guerre » 4 et 5) : on laisse l'humain choisir.
        if let [number] = matches.as_slice() {
            place_edition(c, &json!({ "edition_id": edition_id, "series_id": series_id, "number": number }))?;
            done.push(format!("{series_name} : « {title} » rangé comme tome {number}"));
        }
    }
    Ok(done)
}

fn record_scan(c: &Connection, op: &Value, device: &str, user: &str) -> Result<Value> {
    let now = db::now_ms();
    c.execute(
        "INSERT INTO scan_event (id, code, verdict, mode, device_id, scanned_at, created_at, updated_at, user, copy_id, detail)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7, ?8, ?9, ?10) ON CONFLICT (id) DO NOTHING",
        rusqlite::params![
            op["op_id"].as_str(),
            op["code"].as_str().unwrap_or(""),
            op["verdict"].as_str().unwrap_or(""),
            op["mode"].as_str().unwrap_or(""),
            device,
            op["scanned_at"].as_i64().unwrap_or(now),
            now,
            user,
            op["copy_id"].as_str(),
            op["detail"].as_str().map(|d| d.chars().take(300).collect::<String>()),
        ],
    )?;
    Ok(Value::Null)
}

#[derive(Deserialize)]
struct ScansQuery {
    before: Option<i64>,
}

/// Journal des scans, du plus récent au plus ancien (200 par page) : le code, quand, qui, ce que l'app en a
/// fait, et la fiche qu'il désigne aujourd'hui.
async fn scans(_auth: Auth, State(st): State<AppState>, Query(q): Query<ScansQuery>) -> ApiResult<Json<Value>> {
    let before = q.before.unwrap_or(i64::MAX);
    let rows = resolve::with_db(&st.db, move |c| journal(c, before)).await?;
    Ok(Json(json!({ "scans": rows })))
}

fn journal(c: &Connection, before: i64) -> Result<Vec<Value>> {
    rows_as_json(
        c,
        "SELECT s.id, s.code, s.verdict, s.mode, s.user, s.scanned_at, s.detail, s.copy_id,
                ed.id AS edition_id, ed.title, ed.cover_path,
                (SELECT sr.name || CASE WHEN se.out_of_numbering = 0 AND se.number IS NOT NULL THEN ' · T.' || se.number ELSE '' END
                   FROM series_entry_edition l
                   JOIN series_entry se ON se.id = l.entry_id AND se.deleted_at IS NULL
                   JOIN series sr ON sr.id = se.series_id
                  WHERE l.edition_id = ed.id AND l.deleted_at IS NULL LIMIT 1) AS series
           FROM scan_event s
           LEFT JOIN copy k ON k.id = s.copy_id
           LEFT JOIN edition ed ON ed.id = COALESCE((SELECT id FROM edition WHERE isbn13 = s.code AND deleted_at IS NULL), k.edition_id)
          WHERE s.deleted_at IS NULL AND s.scanned_at < ?1
          ORDER BY s.scanned_at DESC LIMIT 200",
        &[&before],
    )
}

/// Recherche en ligne d'un code lu, pour le verdict « inconnu » quand le réseau le permet.
async fn lookup(_auth: Auth, State(st): State<AppState>, Path(code): Path<String>) -> ApiResult<Response> {
    let Some(isbn13) = isbn::normalize(&code) else {
        return Ok((StatusCode::BAD_REQUEST, Json(json!({ "error": "ce code n’est pas un ISBN" }))).into_response());
    };
    let id = st.resolver.resolve(&st.db, &isbn13).await?;
    // Une nouvelle série connue : on va chercher ses autres tomes, sans faire attendre le verdict.
    if let Some(eid) = &id {
        let eid = eid.clone();
        let stale = resolve::with_db(&st.db, move |c| {
            let mut q = c.prepare(
                "SELECT DISTINCT s.id FROM series s JOIN series_entry e ON e.series_id = s.id
                 JOIN series_entry_edition l ON l.entry_id = e.id WHERE l.edition_id = ?1 AND s.refreshed_at IS NULL",
            )?;
            Ok(q.query_map([&eid], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?)
        })
        .await?;
        for sid in stale {
            let (db, http) = (st.db.clone(), st.resolver.http.clone());
            tokio::spawn(async move {
                if let Err(e) = series::refresh(&db, &http, &sid).await {
                    tracing::warn!("tomes de la série {sid} : {e:#}");
                }
            });
        }
    }
    Ok(Json(json!({ "isbn13": isbn13, "edition_id": id })).into_response())
}

#[derive(Deserialize)]
struct PasswordChange {
    old: String,
    new: String,
}

async fn change_password(auth: Auth, State(st): State<AppState>, Json(b): Json<PasswordChange>) -> ApiResult<Json<Value>> {
    if st.auth.mode != auth::Mode::Local {
        return Err(auth::refused("le mot de passe est géré par votre fournisseur d'identité").into());
    }
    let user = auth.user.clone();
    let keep = auth.session.clone();
    resolve::with_db(&st.db, move |c| auth::set_password(c, &user, &b.old, &b.new, keep.as_deref())).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct InviteReq {
    role: String,
    member: Option<String>,
}

/// Lien d'invitation (admin, mode local) : nouveau compte, ou compte d'un membre sans compte.
async fn create_invite(auth: Auth, State(st): State<AppState>, Json(b): Json<InviteReq>) -> ApiResult<Json<Value>> {
    if auth.role != "admin" {
        return Err(auth::refused("réservé aux administrateurs du foyer").into());
    }
    if st.auth.mode != auth::Mode::Local {
        return Err(auth::refused("les comptes viennent de votre fournisseur d'identité").into());
    }
    let by = auth.user.clone();
    let token = resolve::with_db(&st.db, move |c| auth::create_invite(c, &b.role, b.member.as_deref(), &by).map_err(|e| auth::refused(&e.to_string()))).await?;
    Ok(Json(json!({ "url": format!("/invitation/{token}") })))
}

#[derive(Deserialize)]
struct ShareReq {
    kind: String,
    target: String,
}

async fn share_create(auth: Auth, State(st): State<AppState>, Json(b): Json<ShareReq>) -> ApiResult<Json<Value>> {
    // Un lecteur ne partage que ses propres envies.
    if auth.role == "lecteur" && !(b.kind == "envies" && b.target == auth.user) {
        return Err(auth::refused("lecture seule : demandez à un membre du foyer").into());
    }
    let user = auth.user.clone();
    let token = resolve::with_db(&st.db, move |c| share::create(c, &b.kind, &b.target, &user)).await?;
    Ok(Json(json!({ "token": token, "url": format!("/partage/{token}") })))
}

#[derive(Deserialize)]
struct ShareToken {
    token: String,
}

async fn share_revoke(auth: Auth, State(st): State<AppState>, Json(b): Json<ShareToken>) -> ApiResult<Json<Value>> {
    let lecteur = auth.role == "lecteur";
    let user = auth.user.clone();
    resolve::with_db(&st.db, move |c| {
        if lecteur {
            let own: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM share WHERE token = ?1 AND kind = 'envies' AND target = ?2)", rusqlite::params![b.token, user], |r| r.get(0))?;
            if !own {
                return Err(auth::refused("lecture seule : demandez à un membre du foyer"));
            }
        }
        share::revoke(c, &b.token)
    })
    .await?;
    Ok(Json(json!({ "ok": true })))
}

// Cookies des pages de partage. En HTTPS, préfixe `__Host-` (RFC 6265bis § 4.1.3.2) : `Secure`, `Path=/`, sans
// `Domain` ; une appli sœur du domaine (`*.exemple.org`) ne peut ni les poser ni les écraser. En HTTP (essai local,
// `TRANCHE_COOKIE_SECURE=0`), le nom sans préfixe, comme le cookie de session.

/// Donneur d'une page d'envies : « prénom (base64) . clé », gardé un an.
fn giver_cookie_name(secure: bool) -> &'static str {
    if secure { "__Host-tranche_don" } else { "tranche_don" }
}

/// Message d'après un formulaire de la page partagée, lu une fois au retour (redirection après envoi : recharger la
/// page ne renvoie pas le formulaire).
fn flash_cookie_name(secure: bool) -> &'static str {
    if secure { "__Host-tranche_msg" } else { "tranche_msg" }
}

/// Le message vaut pour la page qui l'a produit : `Path=/` l'envoie partout, sa valeur commence donc par une empreinte
/// courte du lien (pas le lien lui-même).
fn flash_tag(token: &str) -> String {
    auth::token_hash(token)[..16].to_string()
}

fn flash_of(headers: &axum::http::HeaderMap, token: &str, secure: bool) -> Option<String> {
    use base64::Engine;
    let v = auth::cookie(headers, flash_cookie_name(secure))?;
    let (tag, msg) = v.split_once('.')?;
    if tag != flash_tag(token) {
        return None; // message d'une autre page partagée
    }
    String::from_utf8(base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(msg).ok()?).ok().filter(|m| !m.is_empty() && m.len() < 400)
}

fn flash_cookie(token: &str, msg: Option<&str>, secure: bool) -> String {
    use base64::Engine;
    let (name, sec) = (flash_cookie_name(secure), if secure { "; Secure" } else { "" });
    match msg {
        Some(m) => format!(
            "{name}={}.{}; Path=/; HttpOnly; SameSite=Lax; Max-Age=60{sec}",
            flash_tag(token),
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(m.as_bytes())
        ),
        None => format!("{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{sec}"),
    }
}

fn giver_of(headers: &axum::http::HeaderMap, secure: bool) -> Option<share::Giver> {
    use base64::Engine;
    let v = auth::cookie(headers, giver_cookie_name(secure))?;
    let (name, key) = v.split_once('.')?;
    let name = String::from_utf8(base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(name).ok()?).ok()?;
    (!name.is_empty() && key.len() >= 16).then(|| share::Giver { name, key: key.to_string() })
}

fn giver_cookie(g: Option<&share::Giver>, secure: bool) -> String {
    use base64::Engine;
    let (name, sec) = (giver_cookie_name(secure), if secure { "; Secure" } else { "" });
    match g {
        Some(g) => format!(
            "{name}={}.{}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000{sec}",
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(g.name.as_bytes()),
            g.key
        ),
        None => format!("{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{sec}"),
    }
}

/// Personne connectée à Tranche dans ce navigateur, sur une page partagée : le cookie de session est envoyé à
/// `/partage/…` aussi (Path=/). Sert à cacher à la personne qui reçoit les réservations de ses envies.
async fn share_viewer(st: &AppState, headers: &axum::http::HeaderMap) -> Option<String> {
    let token = st.auth.session_token(headers)?;
    resolve::with_db(&st.db, move |c| auth::session_user(c, &token)).await.ok().flatten().map(|(user, _)| user)
}

/// Formulaires de la page des envies (prénom, « Je l'offre », annuler, vérifier un livre). Sans compte : le lien
/// fait foi, comme pour la lecture ; mais la personne qui reçoit, connectée, ne peut ni réserver ni annuler.
async fn share_post(
    State(st): State<AppState>,
    Path(token): Path<String>,
    headers: axum::http::HeaderMap,
    axum::extract::Form(form): axum::extract::Form<std::collections::HashMap<String, String>>,
) -> Response {
    let giver = giver_of(&headers, st.auth.cookie_secure);
    let viewer = share_viewer(&st, &headers).await;
    let back = format!("/partage/{token}");
    let t = token.clone();
    let res = resolve::with_db(&st.db, move |c| share::act(c, &t, &form, giver.as_ref(), viewer.as_deref())).await;
    let secure = st.auth.cookie_secure;
    // Toujours une redirection vers la page (recharger ne renvoie pas le formulaire) ; le message suit en cookie.
    let redirect = |cookie: String| (StatusCode::SEE_OTHER, [(header::SET_COOKIE, cookie), (header::LOCATION, back.clone())]).into_response();
    match res {
        Ok(Some(share::Act::Giver(g))) => redirect(giver_cookie(Some(&g), secure)),
        Ok(Some(share::Act::Forget)) => redirect(giver_cookie(None, secure)),
        Ok(Some(share::Act::Message(m))) => redirect(flash_cookie(&token, Some(&m), secure)),
        Ok(None) => StatusCode::NOT_FOUND.into_response(),
        Err(e) => redirect(flash_cookie(&token, Some(&format!("{e:#}")), secure)),
    }
}

/// Page partagée : pas d'`Auth` ici, le visiteur n'a pas forcément de compte. Un lien inconnu ou retiré répond 404.
async fn share_page(State(st): State<AppState>, Path(token): Path<String>, headers: axum::http::HeaderMap) -> Response {
    let giver = giver_of(&headers, st.auth.cookie_secure);
    let viewer = share_viewer(&st, &headers).await;
    let flash = flash_of(&headers, &token, st.auth.cookie_secure);
    let clear = flash.as_ref().map(|_| flash_cookie(&token, None, st.auth.cookie_secure));
    match resolve::with_db(&st.db, move |c| share::page_for(c, &token, giver.as_ref(), viewer.as_deref(), flash.as_deref())).await {
        Ok(Some((html, _))) => {
            let mut resp = (
                [
                    (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                    (header::CACHE_CONTROL, "no-store"),
                    (header::REFERRER_POLICY, "no-referrer"),
                    (header::CONTENT_SECURITY_POLICY, share::csp()),
                ],
                html,
            )
                .into_response();
            if let Some(c) = clear.and_then(|c| axum::http::HeaderValue::from_str(&c).ok()) {
                resp.headers_mut().insert(header::SET_COOKIE, c);
            }
            resp
        }
        Ok(None) => (
            StatusCode::NOT_FOUND,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-store"), (header::REFERRER_POLICY, "no-referrer")],
            "<!DOCTYPE html><meta charset=utf-8><meta name=\"referrer\" content=\"no-referrer\"><title>Lien retiré</title><p>Ce lien de partage n’existe pas ou a été retiré.",
        )
            .into_response(),
        Err(e) => {
            tracing::warn!("page partagée : {e:#}");
            StatusCode::INTERNAL_SERVER_ERROR.into_response()
        }
    }
}

/// Couverture d'une page partagée : seulement celles que la page affiche.
async fn share_cover(State(st): State<AppState>, Path((token, name)): Path<(String, String)>) -> Response {
    let allowed = match resolve::with_db(&st.db, move |c| share::page(c, &token)).await {
        Ok(Some((_, covers))) => covers.contains(&name),
        _ => false,
    };
    if !allowed {
        return StatusCode::NOT_FOUND.into_response();
    }
    let dir = st.resolver.covers_dir.clone();
    match tokio::task::spawn_blocking(move || resolve::thumbnail(&dir, &name)).await {
        Ok(Ok(Some(bytes))) => ([(header::CONTENT_TYPE, "image/jpeg"), (header::CACHE_CONTROL, "public, max-age=86400")], bytes).into_response(),
        _ => StatusCode::NOT_FOUND.into_response(),
    }
}

/// Photo d'une couverture ou d'une tranche : le texte lu, à chercher ensuite (catalogue local, puis en ligne).
async fn ocr_photo(_auth: Auth, body: axum::body::Bytes) -> ApiResult<Json<Value>> {
    let text = tokio::task::spawn_blocking(move || ocr::read_text(&body)).await??;
    Ok(Json(json!({ "text": text })))
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
}

/// Recherche en ligne (Google Books, livres en français) d'un livre sans code-barre : titre, auteur, ISBN.
async fn search_online(_auth: Auth, State(st): State<AppState>, Query(q): Query<SearchQuery>) -> ApiResult<Json<Value>> {
    let q = q.q.split_whitespace().take(12).collect::<Vec<_>>().join(" ");
    if q.chars().count() < 3 {
        return Err(anyhow!("recherche trop courte").into());
    }
    let hits = sources::google_search(&st.resolver.http, &q).await?;
    let mut seen = std::collections::HashSet::new();
    let out: Vec<Value> = hits
        .into_iter()
        // Livres papier seulement (un ebook n'est ni un livre à ranger ni une envie à offrir).
        .filter(|(i, p)| !p.ebook && isbn::normalize(i).is_some() && seen.insert(i.clone()))
        .take(15)
        .map(|(isbn13, p)| json!({
            "isbn13": isbn13, "title": p.title, "subtitle": p.subtitle, "authors": p.authors,
            "publisher": p.publisher, "published": p.published, "cover_url": p.cover_url,
            // Pour comparer les éditions sans quitter la recherche : pages, langue, prix, résumé, catégories.
            "pages": p.pages, "language": p.language, "price_cents": p.price_cents, "categories": p.categories,
            "description": p.description.map(|d| d.chars().take(2000).collect::<String>()),
        }))
        .collect();
    // Les éditions françaises d'abord (Google glisse des éditions italiennes ou anglaises malgré le filtre de langue).
    let mut out = out;
    out.sort_by_key(|r| r["language"].as_str().is_some_and(|l| l != "fr"));
    Ok(Json(json!({ "results": out })))
}

async fn push_key(_auth: Auth, State(st): State<AppState>) -> Json<Value> {
    Json(json!({ "key": st.vapid.public_key() }))
}

#[derive(Deserialize)]
struct PushKeys {
    p256dh: String,
    auth: String,
}

#[derive(Deserialize)]
struct PushSub {
    endpoint: String,
    keys: PushKeys,
}

/// Abonnement de ce navigateur. L'adresse du site (en-tête Origin) sert d'identité VAPID auprès du service de push.
async fn push_subscribe(auth: Auth, State(st): State<AppState>, headers: axum::http::HeaderMap, Json(b): Json<PushSub>) -> ApiResult<Json<Value>> {
    let origin = headers
        .get("Origin")
        .and_then(|v| v.to_str().ok())
        .filter(|o| o.starts_with("https://"))
        .map(str::to_string)
        .or_else(|| headers.get("Host").and_then(|v| v.to_str().ok()).map(|h| format!("https://{h}")))
        .ok_or_else(|| anyhow!("origine inconnue"))?;
    let user = auth.user.clone();
    resolve::with_db(&st.db, move |c| push::subscribe(c, &user, &b.endpoint, &b.keys.p256dh, &b.keys.auth, &origin)).await?;
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
struct PushEndpoint {
    endpoint: String,
}

async fn push_unsubscribe(auth: Auth, State(st): State<AppState>, Json(b): Json<PushEndpoint>) -> ApiResult<Json<Value>> {
    resolve::with_db(&st.db, move |c| push::unsubscribe_own(c, &auth.user, &b.endpoint)).await?;
    Ok(Json(json!({ "ok": true })))
}

/// Notification d'essai vers les appareils abonnés de la personne connectée. Un échec n'est compté que par son
/// nombre : le détail (réseau, réponse du service) reste dans le journal du serveur.
async fn push_test(auth: Auth, State(st): State<AppState>) -> ApiResult<Json<Value>> {
    let user = auth.user.clone();
    let subs = resolve::with_db(&st.db, move |c| push::subscriptions(c, Some(&user))).await?;
    let payload = json!({ "title": "Tranche", "body": "Les notifications marchent : vous serez prévenu des nouveaux tomes.", "url": "/#/collection", "tag": "essai" });
    let (mut ok, mut failed) = (0, 0);
    for sub in &subs {
        match push::send(&st.resolver.http, &st.vapid, sub, &payload).await {
            Ok(push::Sent::Ok) => ok += 1,
            Ok(push::Sent::Gone) => {
                let e = sub.endpoint.clone();
                resolve::with_db(&st.db, move |c| push::unsubscribe(c, &e)).await?;
            }
            Err(e) => {
                failed += 1;
                tracing::warn!("essai de notification pour {} : {e:#}", auth.user);
            }
        }
    }
    Ok(Json(json!({ "sent": ok, "failed": failed, "devices": subs.len() })))
}

async fn cover_candidates(auth: Auth, State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth::require_edit(&auth.role)?;
    let list = st.resolver.cover_candidates(&st.db, &id).await?;
    Ok(Json(json!({ "candidates": list.into_iter().map(|(source, url)| json!({ "source": source, "url": url })).collect::<Vec<_>>() })))
}

#[derive(Deserialize)]
struct CoverUrl {
    url: String,
}

async fn cover_from_url(auth: Auth, State(st): State<AppState>, Path(id): Path<String>, Json(b): Json<CoverUrl>) -> ApiResult<Response> {
    auth::require_edit(&auth.role)?;
    if !resolve::cover_host_allowed(&b.url) {
        return Ok((StatusCode::BAD_REQUEST, Json(json!({ "error": "source d’image inconnue" }))).into_response());
    }
    let bytes = st.resolver.http.get(&b.url).send().await?.error_for_status()?.bytes().await?;
    let name = st.resolver.save_cover(&st.db, &id, bytes.to_vec()).await?;
    Ok(Json(json!({ "cover_path": name })).into_response())
}

async fn cover_upload(auth: Auth, State(st): State<AppState>, Path(id): Path<String>, body: axum::body::Bytes) -> ApiResult<Json<Value>> {
    auth::require_edit(&auth.role)?;
    let name = st.resolver.save_cover(&st.db, &id, body.to_vec()).await?;
    Ok(Json(json!({ "cover_path": name })))
}

/// « Chercher les infos » d'une fiche : ce qui s'est rempli.
async fn complete_edition(auth: Auth, State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Response> {
    auth::require_edit(&auth.role)?;
    match crate::libraires::complete_now(&st.db, &st.resolver, &id).await {
        Ok(filled) => Ok(Json(json!({ "filled": filled })).into_response()),
        Err(e) => {
            tracing::info!("infos demandées, {id} : {e:#}");
            Ok((StatusCode::SERVICE_UNAVAILABLE, Json(json!({ "error": "le libraire ne répond pas pour l’instant, réessayez dans une minute" }))).into_response())
        }
    }
}

async fn refresh_series(auth: Auth, State(st): State<AppState>, Path(id): Path<String>) -> ApiResult<Json<Value>> {
    auth::require_edit(&auth.role)?;
    let r = series::refresh(&st.db, &st.resolver.http, &id).await?;
    // Les tomes nouvellement connus permettent souvent de ranger des livres importés sans numéro.
    let placed = resolve::with_db(&st.db, |c| reconcile_titles(c)).await.unwrap_or_default();
    for p in &placed {
        tracing::info!("{p}");
    }
    // Les couvertures des tomes nouvellement connus arrivent par la tâche de fond du serveur.
    Ok(Json(json!({ "series": r.series, "notices": r.notices, "kept": r.kept, "entries": r.entries })))
}

async fn export_json(_auth: Auth, State(st): State<AppState>) -> ApiResult<Response> {
    let body = resolve::with_db(&st.db, |c| {
        let mut out = Map::new();
        out.insert("exported_at".into(), db::now_ms().into());
        for t in SYNCED.iter().chain(&["scan_event"]) {
            out.insert(t.to_string(), rows_as_json(c, &format!("SELECT * FROM {t}"), &[])?.into());
        }
        out.insert("users".into(), users(c)?.into());
        Ok(Value::Object(out))
    })
    .await?;
    Ok((
        [(header::CONTENT_DISPOSITION, "attachment; filename=\"tranche.json\"")],
        Json(body),
    )
        .into_response())
}

/// Champ CSV. Un texte qui commence par =, +, -, @, une tabulation ou un retour chariot serait lu comme une formule
/// par un tableur (« =HYPERLINK(…) » dans un titre venu d'une source) : il est préfixé d'une apostrophe, comme dans
/// l'export de l'application (OWASP, CSV Injection). Les nombres restent des nombres.
fn csv_field(v: &Value) -> String {
    let s = match v {
        Value::Null => String::new(),
        Value::String(s) if s.starts_with(['=', '+', '-', '@', '\t', '\r']) => format!("'{s}"),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    };
    if s.contains([',', '"', '\n', '\r', ';']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s
    }
}

/// Un exemplaire par ligne, avec sa fiche, sa série et ses auteurs : de quoi tout reprendre dans un tableur.
async fn export_csv(_auth: Auth, State(st): State<AppState>) -> ApiResult<Response> {
    let rows = resolve::with_db(&st.db, |c| {
        rows_as_json(
            c,
            "SELECT c.id AS copy_id, e.isbn13, e.title, e.subtitle,
                    (SELECT group_concat(name, ' / ') FROM (SELECT ct.name FROM edition_contributor ec
                        JOIN contributor ct ON ct.id = ec.contributor_id
                        WHERE ec.edition_id = e.id AND ec.deleted_at IS NULL ORDER BY ec.position)) AS authors,
                    e.publisher, e.published, e.book_type,
                    (SELECT s.name FROM series_entry_edition l JOIN series_entry se ON se.id = l.entry_id
                        JOIN series s ON s.id = se.series_id WHERE l.edition_id = e.id AND l.deleted_at IS NULL LIMIT 1) AS series,
                    (SELECT se.number FROM series_entry_edition l JOIN series_entry se ON se.id = l.entry_id
                        WHERE l.edition_id = e.id AND l.deleted_at IS NULL LIMIT 1) AS number,
                    c.owner, c.status, e.price_cents, c.purchase_price_cents, c.purchase_date,
                    c.estimated_value_cents, c.edition_verified, c.notes
             FROM copy c JOIN edition e ON e.id = c.edition_id
             WHERE c.deleted_at IS NULL ORDER BY series, number, e.title",
            &[],
        )
    })
    .await?;
    let cols = [
        "copy_id", "isbn13", "title", "subtitle", "authors", "publisher", "published", "book_type", "series", "number",
        "owner", "status", "price_cents", "purchase_price_cents", "purchase_date", "estimated_value_cents",
        "edition_verified", "notes",
    ];
    let mut out = cols.join(",") + "\n";
    for r in rows {
        out += &cols.iter().map(|c| csv_field(&r[*c])).collect::<Vec<_>>().join(",");
        out.push('\n');
    }
    Ok((
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8"),
            (header::CONTENT_DISPOSITION, "attachment; filename=\"tranche.csv\""),
        ],
        out,
    )
        .into_response())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// Une erreur réseau ne renvoie ni l'adresse (clé d'API comprise) ni le détail technique au client.
    #[tokio::test]
    async fn network_error_hides_url() {
        let err = reqwest::Client::new().get("http://127.0.0.1:1/books/v1/volumes?q=x&key=CLE-TEST-123").send().await.unwrap_err();
        assert!(err.to_string().contains("CLE-TEST-123"), "reqwest cite bien l'adresse : le test a un sens");
        let err = anyhow::Error::from(err).context("recherche Google");
        let journal = describe(&err, true);
        assert!(!journal.contains("CLE-TEST-123") && !journal.contains("127.0.0.1"), "{journal}");
        assert!(journal.starts_with("recherche Google : service en ligne injoignable"), "{journal}");
        let res = AppError(err).into_response();
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
        let body = String::from_utf8(axum::body::to_bytes(res.into_body(), 4096).await.unwrap().to_vec()).unwrap();
        assert!(!body.contains("CLE-TEST-123") && !body.contains("http"), "{body}");
        assert!(body.contains("service en ligne injoignable"), "{body}");
        // Les messages de l'appli restent tels quels.
        assert_eq!(describe(&anyhow!("recherche trop courte"), false), "recherche trop courte");
    }

    /// Cookies des pages de partage : `__Host-` en HTTPS ; en HTTP (essai local), le nom sans préfixe ni `Secure`,
    /// comme le cookie de session. Le message n'est lu que sur sa page.
    #[test]
    fn share_cookies() {
        let g = share::Giver { name: "Mamie".into(), key: "cle-de-mamie-0123456789".into() };
        for (secure, prefix) in [(true, "__Host-"), (false, "")] {
            let set = giver_cookie(Some(&g), secure);
            assert!(set.starts_with(&format!("{prefix}tranche_don=")) && set.contains("; Path=/;") && set.contains("Secure") == secure, "{set}");
            let jar = |set: &str| {
                let mut h = axum::http::HeaderMap::new();
                h.insert(header::COOKIE, set.split(';').next().unwrap().parse().unwrap());
                h
            };
            assert_eq!(giver_of(&jar(&set), secure).map(|g| g.name).as_deref(), Some("Mamie"));
            let msg = flash_cookie("lien-a", Some("Réservation annulée."), secure);
            assert!(msg.starts_with(&format!("{prefix}tranche_msg=")) && msg.contains("; Path=/;") && msg.contains("Secure") == secure, "{msg}");
            assert_eq!(flash_of(&jar(&msg), "lien-a", secure).as_deref(), Some("Réservation annulée."));
            assert_eq!(flash_of(&jar(&msg), "lien-b", secure), None, "message d'une autre page");
            assert!(giver_cookie(None, secure).contains("Max-Age=0") && flash_cookie("lien-a", None, secure).contains("Max-Age=0"));
        }
        let mut old = axum::http::HeaderMap::new();
        old.insert(header::COOKIE, "tranche_don=TWFtaWU.cle-de-mamie-0123456789".parse().unwrap());
        assert!(giver_of(&old, true).is_none(), "en HTTPS, le nom préfixé seulement");
    }

    #[test]
    fn numbers_list() {
        assert_eq!(parse_numbers("2,4-6").unwrap(), vec!["2", "4", "5", "6"]);
        assert_eq!(parse_numbers("1-3").unwrap(), vec!["1", "2", "3"]);
        assert_eq!(parse_numbers(" 10, 11 ,12,13").unwrap(), vec!["10", "11", "12", "13"]);
        assert_eq!(parse_numbers("7").unwrap(), vec!["7"]);
        assert!(parse_numbers("").is_err());
        assert!(parse_numbers("3-1").is_err());
        assert!(parse_numbers("1-60").is_err());
        assert!(parse_numbers("HS").is_err());
    }

    fn base() -> Connection {
        let c = db::open(Path::new(":memory:")).unwrap();
        db::declare_user(&c, "alice", "Alice").unwrap();
        c
    }

    fn edition(c: &Connection, isbn: Option<&str>, title: &str) -> String {
        let id = db::new_id();
        c.execute("INSERT INTO edition (id, isbn13, title, created_at, updated_at) VALUES (?1, ?2, ?3, 0, 0)", rusqlite::params![id, isbn, title]).unwrap();
        id
    }

    #[test]
    fn place_list_links_entries() {
        let c = base();
        let s = db::ensure_series(&c, "Descender", "comics").unwrap();
        let ed = edition(&c, None, "Descender intégrale");
        place_edition(&c, &json!({ "edition_id": ed, "series_id": s, "number": "2,4-6" })).unwrap();
        let mut nums: Vec<String> = c
            .prepare("SELECT e.number FROM series_entry e JOIN series_entry_edition l ON l.entry_id = e.id WHERE l.edition_id = ?1 AND l.deleted_at IS NULL")
            .unwrap()
            .query_map([&ed], |r| r.get(0))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        nums.sort();
        assert_eq!(nums, vec!["2", "4", "5", "6"]);
    }

    /// « Hors-série » : le livre sans numéro garde son tome à lui, marqué HS ; un tome numéroté le perd.
    #[test]
    fn place_hors_serie() {
        let c = base();
        let s = db::ensure_series(&c, "Civil War", "comics").unwrap();
        let t1 = db::ensure_entry(&c, &s, Some("1"), Some("Civil War"), false).unwrap();
        let loose = db::ensure_entry(&c, &s, None, Some("Prélude"), true).unwrap();
        let ed = edition(&c, None, "Prélude");
        db::link_entry_edition(&c, &loose, &ed).unwrap();
        place_edition(&c, &json!({ "edition_id": ed, "series_id": s, "number": "HS" })).unwrap();
        let n: String = c.query_row("SELECT number FROM series_entry WHERE id = ?1", [&loose], |r| r.get(0)).unwrap();
        assert_eq!(n, "HS");
        // Un livre rangé au tome 1 qui devient hors-série : nouveau tome HS, le tome 1 reste.
        let ed1 = edition(&c, None, "Civil War");
        db::link_entry_edition(&c, &t1, &ed1).unwrap();
        let r = place_edition(&c, &json!({ "edition_id": ed1, "series_id": s, "number": "hs" })).unwrap();
        let hs = r["entries"][0].as_str().unwrap().to_string();
        assert_ne!(hs, loose);
        assert_ne!(hs, t1);
        let linked_t1: bool = c
            .query_row("SELECT EXISTS (SELECT 1 FROM series_entry_edition WHERE entry_id = ?1 AND edition_id = ?2 AND deleted_at IS NULL)", [&t1, &ed1], |r| r.get(0))
            .unwrap();
        assert!(!linked_t1);
    }

    /// Garde-fou du double envoi : l'appli renvoie le même exemplaire (même copy_id) ; le serveur n'en crée qu'un.
    #[test]
    fn add_copy_twice_same_id() {
        let c = base();
        let ed = edition(&c, Some("9782070612758"), "Le Petit Prince");
        let op = json!({ "copy_id": "k1", "edition_id": ed, "owner": "alice" });
        let a = add_copy(&c, &op, None, "alice").unwrap();
        let b = add_copy(&c, &op, None, "alice").unwrap();
        assert_eq!(a["status"], "possede");
        assert_eq!(b["copy_id"], "k1");
        let n: i64 = c.query_row("SELECT count(*) FROM copy WHERE edition_id = ?1 AND deleted_at IS NULL", [&ed], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    /// Corriger la fiche : titre fait d'espaces, pages et prix impossibles refusés, sans rien écrire.
    #[test]
    fn edition_fields_checked() {
        let c = base();
        let ed = edition(&c, Some("9782070612758"), "Le Petit Prince");
        let get = |c: &Connection| -> (String, Option<i64>, Option<i64>, Option<String>, Option<String>) {
            c.query_row("SELECT title, pages, price_cents, published, subtitle FROM edition WHERE id = ?1", [&ed], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
            })
            .unwrap()
        };
        for bad in [
            json!({ "title": "   " }),
            json!({ "title": "x".repeat(301) }),
            json!({ "pages": -12 }),
            json!({ "pages": 0 }),
            json!({ "pages": 12.5 }),
            json!({ "price_cents": 100_000_000 }),
            json!({ "price_cents": -1 }),
            json!({ "published": "deux mille" }),
            json!({ "title": 12 }),
        ] {
            let err = update_edition(&c, &json!({ "edition_id": ed, "edition": bad })).unwrap_err();
            assert!(err.downcast_ref::<auth::Refused>().is_some(), "{bad} : {err:#}");
        }
        assert_eq!(get(&c), ("Le Petit Prince".into(), None, None, None, None), "rien d'écrit");
        let ok = json!({ "title": "  Le Petit Prince  ", "subtitle": " ", "pages": 96, "price_cents": 1450, "published": "1946" });
        update_edition(&c, &json!({ "edition_id": ed, "edition": ok })).unwrap();
        assert_eq!(get(&c), ("Le Petit Prince".into(), Some(96), Some(1450), Some("1946".into()), None));
        // Fiche d'ajout : un titre vide est ignoré, l'ajout passe.
        add_copy(&c, &json!({ "copy_id": "k", "edition_id": ed, "edition": { "title": "  ", "book_type": "roman" } }), None, "alice").unwrap();
        assert_eq!(get(&c).0, "Le Petit Prince");
    }

    /// Lu, pas lu, relu : une seule marque par personne et par édition ; celle des autres ne bouge pas.
    #[test]
    fn read_elsewhere() {
        let c = base();
        // Lu sans l'avoir : par ISBN (fiche créée), avec sa provenance ; changer la date garde la provenance.
        let r = set_read(&c, &json!({ "isbn": "9782070612758", "source": "Bibliothèque", "read_at": 0 }), Some("9782070612758"), "alice").unwrap();
        let ed = r["edition_id"].as_str().unwrap().to_string();
        set_read(&c, &json!({ "edition_id": ed, "read_at": 7 }), None, "alice").unwrap();
        let (src, at): (Option<String>, i64) = c.query_row("SELECT source, read_at FROM read_mark WHERE user = 'alice'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((src.as_deref(), at), (Some("Bibliothèque"), 7));
        set_read(&c, &json!({ "edition_id": ed, "source": "" }), None, "alice").unwrap();
        let src: Option<String> = c.query_row("SELECT source FROM read_mark WHERE user = 'alice'", [], |r| r.get(0)).unwrap();
        assert_eq!(src, None, "provenance effacée");
    }

    #[test]
    fn reading_states() {
        let c = base();
        let ed = edition(&c, None, "OPA");
        let state = || -> Option<String> {
            c.query_row("SELECT state FROM reading WHERE user = 'alice' AND deleted_at IS NULL", [], |r| r.get(0)).optional().unwrap()
        };
        set_reading(&c, &json!({ "edition_id": ed, "state": "a_lire" }), "alice").unwrap();
        assert_eq!(state().as_deref(), Some("a_lire"));
        set_reading(&c, &json!({ "edition_id": ed, "state": "en_cours" }), "alice").unwrap();
        assert_eq!(state().as_deref(), Some("en_cours"));
        assert!(set_reading(&c, &json!({ "edition_id": ed, "state": "fini" }), "alice").is_err());
        // Lu : plus « en cours ».
        set_read(&c, &json!({ "edition_id": ed }), None, "alice").unwrap();
        assert_eq!(state(), None);
        set_reading(&c, &json!({ "edition_id": ed, "state": "a_lire" }), "alice").unwrap();
        set_reading(&c, &json!({ "edition_id": ed }), "alice").unwrap();
        assert_eq!(state(), None);
    }

    #[test]
    fn read_marks() {
        let c = base();
        db::declare_user(&c, "bob", "Bob").unwrap();
        let ed = edition(&c, None, "OPA");
        set_read(&c, &json!({ "edition_id": ed, "read_at": 5 }), None, "alice").unwrap();
        set_read(&c, &json!({ "edition_id": ed }), None, "bob").unwrap();
        set_read(&c, &json!({ "edition_id": ed, "read": false }), None, "alice").unwrap();
        let live = |u: &str| -> i64 {
            c.query_row("SELECT count(*) FROM read_mark WHERE user = ?1 AND deleted_at IS NULL", [u], |r| r.get(0)).unwrap()
        };
        assert_eq!((live("alice"), live("bob")), (0, 1));
        set_read(&c, &json!({ "edition_id": ed, "read_at": 9 }), None, "alice").unwrap();
        let (n, at): (i64, i64) = c.query_row("SELECT count(*), max(read_at) FROM read_mark WHERE user = 'alice'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!((n, at), (1, 9));
        // Pour un enfant du foyer ; jamais pour un inconnu ni pour « commun ».
        set_read(&c, &json!({ "edition_id": ed, "for": "bob" }), None, "alice").unwrap();
        assert!(set_read(&c, &json!({ "edition_id": ed, "for": "inconnu" }), None, "alice").is_err());
        assert!(set_read(&c, &json!({ "edition_id": ed, "for": "commun" }), None, "alice").is_err());
    }

    #[test]
    fn edition_field_cleared() {
        let c = base();
        let ed = edition(&c, None, "OPA");
        c.execute("UPDATE edition SET price_cents = 650, pages = 48 WHERE id = ?1", [&ed]).unwrap();
        apply_edition_fields(&c, &ed, &json!({ "price_cents": null, "title": null })).unwrap();
        let (p, n, t): (Option<i64>, Option<i64>, String) = c.query_row("SELECT price_cents, pages, title FROM edition WHERE id = ?1", [&ed], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
        assert_eq!((p, n, t.as_str()), (None, Some(48), "OPA"), "prix vidé, pages intactes, titre jamais vidé");
        let locked: String = c.query_row("SELECT locked FROM edition WHERE id = ?1", [&ed], |r| r.get(0)).unwrap();
        assert!(locked.contains("price_cents"), "le prix vidé reste vide (verrouillé)");
    }

    #[test]
    fn wishes() {
        let c = base();
        db::declare_user(&c, "bob", "Bob").unwrap();
        let ed = edition(&c, None, "OPA");
        set_wish(&c, &json!({ "edition_id": ed }), None, "alice").unwrap();
        set_wish(&c, &json!({ "edition_id": ed, "for": "bob", "note": "pour Noël" }), None, "alice").unwrap();
        set_wish(&c, &json!({ "edition_id": ed, "on": false }), None, "alice").unwrap();
        set_wish(&c, &json!({ "edition_id": ed }), None, "alice").unwrap();
        let n: i64 = c.query_row("SELECT count(*) FROM wish WHERE deleted_at IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 2);
        assert!(set_wish(&c, &json!({ "edition_id": ed, "for": "inconnu" }), None, "alice").is_err());
        // Par ISBN : la fiche est créée (à compléter en arrière-plan).
        let r = set_wish(&c, &json!({}), Some("9782070360024"), "alice").unwrap();
        let t: String = c.query_row("SELECT title FROM edition WHERE id = ?1", [r["edition_id"].as_str().unwrap()], |r| r.get(0)).unwrap();
        assert!(t.contains("9782070360024"));
    }

    #[test]
    fn loans() {
        let c = base();
        let ed = edition(&c, None, "OPA");
        c.execute("INSERT INTO copy (id, edition_id, owner, status, created_at, updated_at) VALUES ('k', ?1, 'alice', 'possede', 0, 0)", [&ed]).unwrap();
        lend(&c, &json!({ "loan_id": "l1", "copy_id": "k", "borrower": "Marc", "due_at": "2027-01-15" }), "alice").unwrap();
        assert!(lend(&c, &json!({ "loan_id": "l2", "copy_id": "k", "borrower": "Léa" }), "alice").is_err(), "déjà prêté");
        lend(&c, &json!({ "loan_id": "l1", "copy_id": "k", "borrower": "Marc" }), "alice").unwrap();
        assert!(lend(&c, &json!({ "loan_id": "l3", "copy_id": "k", "borrower": "Léa", "due_at": "demain" }), "alice").is_err());
        return_loan(&c, &json!({ "loan_id": "l1" })).unwrap();
        return_loan(&c, &json!({ "loan_id": "l1", "undo": true })).unwrap();
        let back: Option<i64> = c.query_row("SELECT returned_at FROM loan WHERE id = 'l1'", [], |r| r.get(0)).unwrap();
        assert_eq!(back, None, "rendu annulé : le prêt reprend");
        return_loan(&c, &json!({ "loan_id": "l1" })).unwrap();
        lend(&c, &json!({ "loan_id": "l2", "copy_id": "k", "borrower": "Léa" }), "alice").unwrap();
        let open: i64 = c.query_row("SELECT count(*) FROM loan WHERE returned_at IS NULL AND deleted_at IS NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(open, 1);
    }

    #[test]
    fn announced_tome() {
        let c = base();
        let s = db::ensure_series(&c, "Série A", "bd").unwrap();
        let r = announce_entry(&c, &json!({ "series_id": s, "number": "7", "title": "Le retour", "published": "2027-03-15" })).unwrap();
        let (n, p, t): (String, String, String) = c
            .query_row("SELECT number, published, title FROM series_entry WHERE id = ?1", [r["entry_id"].as_str().unwrap()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!((n.as_str(), p.as_str(), t.as_str()), ("7", "2027-03-15", "Le retour"));
        assert!(announce_entry(&c, &json!({ "series_id": s, "number": "8", "published": "mars" })).is_err());
        let ed = edition(&c, None, "Sept");
        db::link_entry_edition(&c, r["entry_id"].as_str().unwrap(), &ed).unwrap();
        assert!(announce_entry(&c, &json!({ "series_id": s, "number": "7", "published": "2028-01-01" })).is_err(), "déjà paru");
        assert!(announce_entry(&c, &json!({ "series_id": s, "number": "HS", "published": "2027" })).is_err());
    }

    #[test]
    fn member_without_account() {
        let c = base();
        assert_eq!(add_member(&c, &json!({ "display": "Éloïse" })).unwrap()["name"], "eloise");
        assert!(add_member(&c, &json!({ "display": "éloïse" })).is_err(), "déjà là");
        assert!(add_member(&c, &json!({ "display": "  " })).is_err());
        check_owner(&c, "eloise").unwrap();
    }

    /// Un livre lu puis confirmé par son code-barre (autre édition) reste lu.
    #[test]
    fn read_mark_follows_confirmation() {
        let c = base();
        let old = edition(&c, None, "OPA");
        c.execute("INSERT INTO copy (id, edition_id, owner, status, edition_verified, created_at, updated_at) VALUES ('k', ?1, 'alice', 'possede', 0, 0, 0)", [&old]).unwrap();
        set_read(&c, &json!({ "edition_id": old }), None, "alice").unwrap();
        let r = confirm_copy(&c, &json!({ "copy_id": "k" }), Some("9782803612345")).unwrap();
        let new = r["edition_id"].as_str().unwrap();
        let n: i64 = c.query_row("SELECT count(*) FROM read_mark WHERE edition_id = ?1 AND user = 'alice' AND deleted_at IS NULL", [new], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn add_copy_unverified() {
        let c = base();
        let ed = edition(&c, None, "Largo Winch 3");
        add_copy(&c, &json!({ "copy_id": "c1", "edition_id": ed, "edition_verified": false }), None, "alice").unwrap();
        add_copy(&c, &json!({ "copy_id": "c2", "edition_id": ed }), None, "alice").unwrap();
        let v = |id: &str| c.query_row("SELECT edition_verified FROM copy WHERE id = ?1", [id], |r| r.get::<_, bool>(0)).unwrap();
        assert!(!v("c1"));
        assert!(v("c2"));
    }

    /// Une même opération envoyée deux fois (deux onglets, un renvoi) : appliquée une fois, le second envoi reçoit le
    /// résultat gardé, sans erreur de clé dans applied_op.
    #[test]
    fn op_applied_once() {
        let mut c = base();
        let ed = edition(&c, None, "Largo Winch 3");
        let op = json!({ "op_id": "o1", "kind": "add_copy", "copy_id": "c1", "edition_id": ed });
        let (first, replayed) = apply_op_once(&mut c, "o1", "add_copy", &op, None, "alice", "essai", false).unwrap();
        assert!(!replayed);
        let (again, replayed) = apply_op_once(&mut c, "o1", "add_copy", &op, None, "alice", "essai", false).unwrap();
        assert!(replayed);
        assert_eq!(first, again);
        let n: i64 = c.query_row("SELECT count(*) FROM copy", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1);
    }

    #[test]
    fn update_copy_clears_fields() {
        let c = base();
        let ed = edition(&c, None, "Largo Winch 3");
        add_copy(&c, &json!({ "copy_id": "c1", "edition_id": ed }), None, "alice").unwrap();
        update_copy(&c, &json!({ "copy_id": "c1", "purchase_price_cents": 500, "condition": "bon", "notes": "[EO]" })).unwrap();
        update_copy(&c, &json!({ "copy_id": "c1", "purchase_price_cents": null, "condition": null, "notes": "" })).unwrap();
        let (p, cond, n): (Option<i64>, Option<String>, Option<String>) = c
            .query_row("SELECT purchase_price_cents, condition, notes FROM copy WHERE id = 'c1'", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        assert_eq!((p, cond, n), (None, None, None));
        // Un champ absent de l'opération ne change pas.
        update_copy(&c, &json!({ "copy_id": "c1", "estimated_value_cents": 1200 })).unwrap();
        update_copy(&c, &json!({ "copy_id": "c1", "status": "doublon" })).unwrap();
        let v: Option<i64> = c.query_row("SELECT estimated_value_cents FROM copy WHERE id = 'c1'", [], |r| r.get(0)).unwrap();
        assert_eq!(v, Some(1200));
    }

    /// Un statut hors de ceux que l'interface propose est refusé (400), à l'ajout comme à la modification, et rien
    /// ne change.
    #[test]
    fn copy_status_checked() {
        let c = base();
        let ed = edition(&c, None, "Largo Winch 3");
        let e = add_copy(&c, &json!({ "copy_id": "c0", "edition_id": ed, "status": "<b>vole</b>" }), None, "alice").unwrap_err();
        assert!(e.downcast_ref::<auth::Refused>().is_some(), "{e}");
        let n: i64 = c.query_row("SELECT count(*) FROM copy WHERE id = 'c0'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 0);
        add_copy(&c, &json!({ "copy_id": "c1", "edition_id": ed, "status": "a_vendre" }), None, "alice").unwrap();
        let e = update_copy(&c, &json!({ "copy_id": "c1", "status": "perdu" })).unwrap_err();
        assert!(e.downcast_ref::<auth::Refused>().is_some(), "{e}");
        let st: String = c.query_row("SELECT status FROM copy WHERE id = 'c1'", [], |r| r.get(0)).unwrap();
        assert_eq!(st, "a_vendre");
    }

    /// Synchronisation : les colonnes dont l'application se sert, sans les données internes des éditions ; des sources,
    /// seulement celle du prix.
    #[test]
    fn sync_columns_light() {
        let c = base();
        let ed = edition(&c, Some("9782800117911"), "Largo Winch 3");
        c.execute(
            "UPDATE edition SET sources = '{\"price_cents\":\"edition_actuelle\",\"title\":\"bnf\"}', cover_url = 'https://x/y.jpg', details_checked_at = 1 WHERE id = ?1",
            [&ed],
        )
        .unwrap();
        let ed2 = edition(&c, None, "Sans source");
        c.execute("UPDATE edition SET sources = 'pas du json' WHERE id = ?1", [&ed2]).unwrap();
        let rows = rows_as_json(&c, &format!("SELECT {} FROM edition ORDER BY title", synced_columns("edition")), &[]).unwrap();
        assert_eq!(rows[0]["sources"], "{\"price_cents\":\"edition_actuelle\"}");
        assert!(rows[0].get("cover_url").is_none() && rows[0].get("details_checked_at").is_none() && rows[0].get("locked").is_none());
        assert_eq!(rows[0]["title"], "Largo Winch 3");
        assert!(rows[1]["sources"].is_null(), "sources illisibles : rien, sans faire échouer la synchro");
        // Toutes les colonnes nommées existent (une migration qui en renommerait une casserait la synchro).
        for t in SYNCED {
            rows_as_json(&c, &format!("SELECT {} FROM {t} LIMIT 1", synced_columns(t)), &[]).unwrap();
        }
    }

    /// Export CSV du serveur : aucune cellule ne devient une formule dans un tableur.
    #[test]
    fn csv_neutralizes_formulas() {
        assert_eq!(csv_field(&json!("=HYPERLINK(\"https://x\",\"clic\")")), "\"'=HYPERLINK(\"\"https://x\"\",\"\"clic\"\")\"");
        for f in ["+1+1", "-2+3", "@SUM(A1)", "\tx"] {
            assert!(csv_field(&json!(f)).starts_with('\''), "{f}");
        }
        assert_eq!(csv_field(&json!(-500)), "-500", "un nombre reste un nombre");
        assert_eq!(csv_field(&json!("Astérix, le Gaulois")), "\"Astérix, le Gaulois\"");
    }

    /// Erreurs montrées au client : en français, sans le texte de SQLite ni de la bibliothèque d'images ; le journal
    /// (technique) les garde.
    #[test]
    fn describe_hides_internals() {
        let c = base();
        let sql = c.execute("INSERT INTO copy (id, edition_id, owner, status, created_at, updated_at) VALUES ('x', 'absente', 'alice', 'possede', 0, 0)", []).unwrap_err();
        let e = anyhow::Error::from(sql).context("ajout");
        assert!(describe(&e, false).starts_with("ajout : le serveur n’a pas pu enregistrer"), "{}", describe(&e, false));
        assert!(describe(&e, true).contains("FOREIGN KEY"), "{}", describe(&e, true));
        let img = image::load_from_memory(b"pas une image").unwrap_err();
        assert_eq!(describe(&anyhow::Error::from(img), false), "image illisible");
        // Partage d'un objet qui n'existe pas : un refus (400), pas une erreur du serveur.
        let r = share::create(&c, "livre", "absent", "alice").unwrap_err();
        assert!(r.downcast_ref::<auth::Refused>().is_some(), "{r}");
    }

    /// Prix payé et cote de revente : bornés comme le prix éditeur, refusés en 400 au-delà (ni négatif, ni 1 M€).
    #[test]
    fn copy_amounts_bounded() {
        let c = base();
        let ed = edition(&c, None, "Largo Winch 3");
        let refused = |r: Result<Value>| r.err().and_then(|e| e.downcast::<auth::Refused>().ok()).map(|r| r.0);
        assert!(refused(add_copy(&c, &json!({ "copy_id": "c0", "edition_id": ed, "purchase_price_cents": -500 }), None, "alice")).is_some());
        add_copy(&c, &json!({ "copy_id": "c1", "edition_id": ed, "purchase_price_cents": 1499 }), None, "alice").unwrap();
        for bad in [json!(-1200), json!(100_000_000), json!(12.5), json!("12")] {
            assert!(refused(update_copy(&c, &json!({ "copy_id": "c1", "estimated_value_cents": bad }))).is_some(), "{bad}");
            assert!(refused(update_copy(&c, &json!({ "copy_id": "c1", "purchase_price_cents": bad }))).is_some(), "{bad}");
        }
        update_copy(&c, &json!({ "copy_id": "c1", "estimated_value_cents": 500_000, "purchase_price_cents": 0 })).unwrap();
        let v: (i64, i64) = c.query_row("SELECT purchase_price_cents, estimated_value_cents FROM copy WHERE id = 'c1'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(v, (0, 500_000));
    }

    /// Rafale : la résolution (simulée) rattache l'ISBN au tome 3 ; l'exemplaire importé du tome 3 est confirmé,
    /// le nouvel exemplaire disparaît.
    #[test]
    fn burst_merges_imported_copy() {
        let c = base();
        let s = db::ensure_series(&c, "Largo Winch", "bd").unwrap();
        let entry = db::ensure_entry(&c, &s, Some("3"), Some("OPA"), false).unwrap();
        let imported = edition(&c, None, "OPA");
        db::link_entry_edition(&c, &entry, &imported).unwrap();
        c.execute(
            "INSERT INTO copy (id, edition_id, owner, status, edition_verified, created_at, updated_at) VALUES ('old', ?1, 'alice', 'possede', 0, 0, 0)",
            [&imported],
        )
        .unwrap();
        // L'ajout par code-barre arrive avant la fiche : édition minimale, pas encore dans la série.
        add_copy(&c, &json!({ "copy_id": "new", "isbn": "9782803612345" }), Some("9782803612345"), "alice").unwrap();
        assert_eq!(merge_imported(&c, "new").unwrap(), None);
        // La résolution a trouvé la fiche et la range dans la série.
        let scanned: String = c.query_row("SELECT id FROM edition WHERE isbn13 = '9782803612345'", [], |r| r.get(0)).unwrap();
        db::link_entry_edition(&c, &entry, &scanned).unwrap();
        assert_eq!(merge_imported(&c, "new").unwrap().as_deref(), Some("old"));
        let (ed, ok): (String, bool) = c.query_row("SELECT edition_id, edition_verified FROM copy WHERE id = 'old'", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        assert_eq!(ed, scanned);
        assert!(ok);
        let gone: bool = c.query_row("SELECT deleted_at IS NOT NULL FROM copy WHERE id = 'new'", [], |r| r.get(0)).unwrap();
        assert!(gone);
        // Une seule fusion : rien d'autre à fusionner ensuite.
        assert_eq!(merge_imported(&c, "old").unwrap(), None);
    }

    /// Un exemplaire rangé sur l'édition (avec ISBN) d'un tome reçoit le code d'un autre tome : l'édition quittée
    /// reste rangée à son tome, sinon une erreur de scan efface ce que le catalogue savait.
    #[test]
    fn confirm_keeps_links_of_isbn_edition() {
        let c = base();
        let s = db::ensure_series(&c, "Largo Winch", "bd").unwrap();
        let t3 = db::ensure_entry(&c, &s, Some("3"), Some("OPA"), false).unwrap();
        let t4 = db::ensure_entry(&c, &s, Some("4"), Some("Business Blues"), false).unwrap();
        let ed3 = edition(&c, Some("9782803612345"), "OPA");
        let ed4 = edition(&c, Some("9782803612352"), "Business Blues");
        db::link_entry_edition(&c, &t3, &ed3).unwrap();
        db::link_entry_edition(&c, &t4, &ed4).unwrap();
        c.execute(
            "INSERT INTO copy (id, edition_id, owner, status, edition_verified, created_at, updated_at) VALUES ('k', ?1, 'alice', 'possede', 0, 0, 0)",
            [&ed4],
        )
        .unwrap();
        confirm_copy_to(&c, "k", &ed3, true).unwrap();
        let linked = |ed: &str, en: &str| -> bool {
            c.query_row(
                "SELECT EXISTS (SELECT 1 FROM series_entry_edition WHERE edition_id = ?1 AND entry_id = ?2 AND deleted_at IS NULL)",
                [ed, en],
                |r| r.get(0),
            )
            .unwrap()
        };
        assert!(linked(&ed4, &t4), "l'édition du tome 4 reste au tome 4");
        let alive: bool = c.query_row("SELECT deleted_at IS NULL FROM edition WHERE id = ?1", [&ed4], |r| r.get(0)).unwrap();
        assert!(alive);
    }

    /// Code introuvable : la fiche minimale du code scanné reprend le titre et les auteurs de l'édition quittée.
    #[test]
    fn confirm_fills_blank_edition() {
        let c = base();
        let old = edition(&c, Some("9782810208005"), "Silent Jenny");
        db::add_edition_contributor(&c, &old, "Mathieu Bablet", "auteur", 0).unwrap();
        c.execute(
            "INSERT INTO copy (id, edition_id, owner, status, edition_verified, created_at, updated_at) VALUES ('k', ?1, 'alice', 'possede', 0, 0, 0)",
            [&old],
        )
        .unwrap();
        confirm_copy(&c, &json!({ "copy_id": "k" }), Some("9782810211494")).unwrap();
        let (title, n): (String, i64) = c
            .query_row(
                "SELECT title, (SELECT count(*) FROM edition_contributor k WHERE k.edition_id = e.id) FROM edition e WHERE isbn13 = '9782810211494'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((title.as_str(), n), ("Silent Jenny", 1));
    }

    /// Journal : un scan d'association garde qui, l'exemplaire et le détail, et montre la fiche du code.
    #[test]
    fn journal_lists_scans() {
        let c = base();
        let s = db::ensure_series(&c, "Largo Winch", "bd").unwrap();
        let t3 = db::ensure_entry(&c, &s, Some("3"), Some("OPA"), false).unwrap();
        let ed = edition(&c, Some("9782803612345"), "OPA");
        db::link_entry_edition(&c, &t3, &ed).unwrap();
        record_scan(&c, &json!({ "op_id": "a", "code": "9782803612345", "verdict": "associe", "mode": "associer", "scanned_at": 10, "copy_id": "k", "detail": "associé au T.3" }), "tel", "alice").unwrap();
        record_scan(&c, &json!({ "op_id": "b", "code": "9782000000001", "verdict": "unknown", "mode": "verifier", "scanned_at": 20 }), "tel", "alice").unwrap();
        let rows = journal(&c, i64::MAX).unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["code"], "9782000000001");
        assert!(rows[0]["title"].is_null());
        assert_eq!(rows[1]["title"], "OPA");
        assert_eq!(rows[1]["series"], "Largo Winch · T.3");
        assert_eq!(rows[1]["user"], "alice");
        assert_eq!(rows[1]["detail"], "associé au T.3");
        assert_eq!(journal(&c, 20).unwrap().len(), 1);
    }

    #[test]
    fn merge_series_moves_entries() {
        let c = base();
        let a = db::ensure_series(&c, "Astérix", "bd").unwrap();
        let b = db::ensure_series(&c, "Une aventure d'Astérix le Gaulois", "bd").unwrap();
        let a29 = db::ensure_entry(&c, &a, Some("29"), Some("La Rose et le glaive"), false).unwrap();
        let b29 = db::ensure_entry(&c, &b, Some("29"), None, false).unwrap();
        let b30 = db::ensure_entry(&c, &b, Some("30"), None, false).unwrap();
        let ed = edition(&c, Some("9782864970361"), "La Rose et le glaive");
        db::link_entry_edition(&c, &b29, &ed).unwrap();
        add_copy(&c, &json!({ "copy_id": "c1", "edition_id": ed }), None, "alice").unwrap();
        assert!(delete_series(&c, &json!({ "series_id": b })).is_err());
        merge_series(&c, &json!({ "series_id": b, "into_series_id": a })).unwrap();
        let linked: bool = c
            .query_row("SELECT EXISTS (SELECT 1 FROM series_entry_edition WHERE entry_id = ?1 AND edition_id = ?2 AND deleted_at IS NULL)", [&a29, &ed], |r| r.get(0))
            .unwrap();
        assert!(linked);
        let moved: String = c.query_row("SELECT series_id FROM series_entry WHERE id = ?1", [&b30], |r| r.get(0)).unwrap();
        assert_eq!(moved, a);
        // La BnF renvoie encore l'ancien intitulé : on retombe sur la série fusionnée.
        assert_eq!(db::ensure_series(&c, "Une aventure d'Astérix le Gaulois", "bd").unwrap(), a);
        // Une série vide se supprime ; un nouveau livre la fait réapparaître.
        let v = db::ensure_series(&c, "Vide", "bd").unwrap();
        delete_series(&c, &json!({ "series_id": v })).unwrap();
        assert_eq!(db::ensure_series(&c, "Vide", "bd").unwrap(), v);
        let dead: bool = c.query_row("SELECT deleted_at IS NOT NULL FROM series WHERE id = ?1", [&v], |r| r.get(0)).unwrap();
        assert!(!dead);
    }
}
