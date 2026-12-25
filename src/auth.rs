//! Connexion et rôles.
//!
//! Trois modes, choisis par `TRANCHE_AUTH` :
//! - `proxy` (défaut) : un mandataire d'authentification (Authelia derrière Traefik) ajoute `Remote-User`,
//!   `Remote-Name` et `Remote-Groups` ; Tranche leur fait confiance (aucun port publié).
//! - `local` : comptes intégrés, mot de passe Argon2id, session par cookie ; le premier compte créé est
//!   administrateur, les suivants arrivent par une invitation.
//! - `oidc` : n'importe quel fournisseur OpenID Connect (Authelia, Authentik, Keycloak…) ; code d'autorisation
//!   avec PKCE, identité lue à l'endpoint userinfo, après contrôle de l'`issuer` (découverte, jeton d'identité) et
//!   du destinataire du jeton d'identité. Si un mandataire de confiance (`TRANCHE_TRUSTED_PROXIES`)
//!   transmet aussi `Remote-User` et `Remote-Groups` (forward-auth d'Authelia devant), chaque requête les compare à la
//!   session : un administrateur retiré du groupe admin perd ce rôle tout de suite.
//!
//! Les sessions (modes local et oidc) durent 30 jours au plus depuis la connexion, sans prolongation.
//!
//! Rôles : `admin` (tout, dont les membres), `member` (le catalogue et ses livres), `lecteur` (consulter, ses
//! lectures et ses envies). Les membres sans compte (enfants) n'ont pas de connexion.

use crate::db;
use anyhow::{anyhow, Context, Result};
use axum::http::{header, HeaderMap};
use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use rand_core::{OsRng, RngCore};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::net::IpAddr;

/// Cookie de session en HTTP (essai local, `TRANCHE_COOKIE_SECURE=0`), et ancien nom en HTTPS.
pub const COOKIE: &str = "tranche_session";
/// Cookie de session en HTTPS. Le préfixe `__Host-` impose `Secure`, `Path=/` et l'absence de `Domain` : une appli
/// sœur du même domaine (`*.exemple.org`) ne peut ni le poser ni l'écraser.
pub const HOST_COOKIE: &str = "__Host-tranche_session";
/// Connexion OIDC en cours : l'état (`state`) gardé dans le navigateur qui l'a commencée, comparé au retour.
const OIDC_COOKIE: &str = "tranche_oidc";
const HOST_OIDC_COOKIE: &str = "__Host-tranche_oidc";

/// Refus attendu (droits, saisie) : réponse 400 avec son message, pas une erreur du serveur.
#[derive(Debug)]
pub struct Refused(pub String);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Refused {}

pub fn refused(msg: &str) -> anyhow::Error {
    Refused(msg.to_string()).into()
}

/// Les gestes qui modifient le catalogue (couvertures, séries, partages d'un livre) : pas pour un lecteur.
pub fn require_edit(role: &str) -> Result<()> {
    if role == "lecteur" {
        return Err(refused("lecture seule : demandez à un membre du foyer"));
    }
    Ok(())
}
/// Une session dure 30 jours au plus depuis la connexion, sans prolongation : passé ce délai, on repasse par la
/// connexion (silencieuse en OIDC tant que la session du fournisseur vit), qui relit l'identité et les groupes.
pub const SESSION_DAYS: i64 = 30;
const DAY_MS: i64 = 86_400_000;
/// Ancien cookie de session accepté une fois : deux minutes de grâce pour les requêtes parties en même temps.
const LEGACY_GRACE_MS: i64 = 120_000;

#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    Proxy,
    Local,
    Oidc,
}

#[derive(Clone, Debug)]
pub struct Oidc {
    /// Identifiant du fournisseur (`issuer`), tel que configuré : la découverte et le jeton d'identité doivent
    /// l'annoncer au caractère près, barre finale comprise.
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    /// Adresse publique de Tranche (https://tranche.exemple.org) : le retour est `{public_url}/auth/callback`.
    pub public_url: String,
    /// Groupe qui donne le rôle admin, et groupes autorisés (vide : tous ceux que le fournisseur laisse passer).
    pub admin_group: String,
    pub allowed_groups: Vec<String>,
    /// Déconnexion chez le fournisseur quand sa découverte n'annonce pas d'`end_session_endpoint` (Authelia 4.39 :
    /// `https://auth.exemple.org/logout?rd=https://tranche.exemple.org/`). Absente : déconnexion de Tranche seule.
    pub logout_url: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Config {
    pub mode: Mode,
    pub oidc: Option<Oidc>,
    /// Cookie `Secure` (HTTPS) ; à couper seulement pour un essai en HTTP local.
    pub cookie_secure: bool,
    /// Mode proxy : groupe qui donne le rôle admin, et groupe des lecteurs.
    pub admin_group: String,
    pub reader_group: String,
    /// Mandataires de confiance (`TRANCHE_TRUSTED_PROXIES`) : seules les requêtes venues de ces adresses (adresse
    /// source de la connexion TCP, jamais un en-tête) peuvent transmettre `Remote-User` et `Remote-Groups`.
    pub trusted_proxies: Vec<Net>,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        let var = |k: &str| std::env::var(k).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        let mode = match var("TRANCHE_AUTH").as_deref().unwrap_or("proxy") {
            "proxy" => Mode::Proxy,
            "local" => Mode::Local,
            "oidc" => Mode::Oidc,
            m => anyhow::bail!("TRANCHE_AUTH inconnu : {m} (proxy, local ou oidc)"),
        };
        let admin_group = var("TRANCHE_ADMIN_GROUP").unwrap_or_else(|| "admins".into());
        let oidc = if mode == Mode::Oidc {
            Some(Oidc {
                issuer: var("TRANCHE_OIDC_ISSUER").context("TRANCHE_OIDC_ISSUER manquant")?,
                client_id: var("TRANCHE_OIDC_CLIENT_ID").context("TRANCHE_OIDC_CLIENT_ID manquant")?,
                client_secret: var("TRANCHE_OIDC_CLIENT_SECRET").context("TRANCHE_OIDC_CLIENT_SECRET manquant")?,
                public_url: var("TRANCHE_PUBLIC_URL").context("TRANCHE_PUBLIC_URL manquant")?.trim_end_matches('/').to_string(),
                admin_group: admin_group.clone(),
                allowed_groups: var("TRANCHE_OIDC_ALLOWED_GROUPS")
                    .map(|g| g.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
                    .unwrap_or_default(),
                logout_url: var("TRANCHE_OIDC_LOGOUT_URL").map(|u| absolute_url(&u).context("TRANCHE_OIDC_LOGOUT_URL")).transpose()?,
            })
        } else {
            None
        };
        Ok(Self {
            mode,
            oidc,
            cookie_secure: var("TRANCHE_COOKIE_SECURE").as_deref() != Some("0"),
            admin_group,
            reader_group: var("TRANCHE_READER_GROUP").unwrap_or_else(|| "lecteurs".into()),
            trusted_proxies: var("TRANCHE_TRUSTED_PROXIES").map(|v| Net::parse_list(&v)).unwrap_or_default(),
        })
    }

    /// La requête vient-elle d'un mandataire de confiance ? `peer` : adresse source de la connexion TCP.
    pub fn trusts(&self, peer: Option<IpAddr>) -> bool {
        peer.is_some_and(|ip| self.trusted_proxies.iter().any(|n| n.contains(ip)))
    }

    /// Identité transmise par le mandataire de confiance (`Remote-User`, `Remote-Groups`), si la requête vient de lui.
    pub fn forwarded(&self, peer: Option<IpAddr>, headers: &HeaderMap) -> Option<Forwarded> {
        let user = header_text(headers, "Remote-User")?;
        if !self.trusts(peer) {
            // Signalé une fois : TRANCHE_TRUSTED_PROXIES ne contient pas l'adresse réelle de Traefik.
            static SEEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
            if !self.trusted_proxies.is_empty() && !SEEN.swap(true, std::sync::atomic::Ordering::Relaxed) {
                tracing::warn!("en-têtes Remote-* venus de {peer:?}, hors de TRANCHE_TRUSTED_PROXIES : ignorés");
            }
            return None;
        }
        let groups = header_text(headers, "Remote-Groups")
            .map(|g| g.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
            .unwrap_or_default();
        Some(Forwarded { user, groups })
    }

    /// Nom du cookie de session : `__Host-` en HTTPS.
    pub fn session_cookie_name(&self) -> &'static str {
        if self.cookie_secure { HOST_COOKIE } else { COOKIE }
    }

    /// Jeton de session de la requête.
    pub fn session_token(&self, headers: &HeaderMap) -> Option<String> {
        cookie(headers, self.session_cookie_name())
    }

    /// Set-Cookie de la session : posée pour `max_age_s` secondes, ou effacée (None).
    pub fn session_cookie(&self, token: Option<&str>, max_age_s: i64) -> String {
        let sec = if self.cookie_secure { "; Secure" } else { "" };
        let name = self.session_cookie_name();
        match token {
            Some(t) => format!("{name}={t}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{sec}", max_age_s.max(0)),
            None => format!("{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{sec}"),
        }
    }

    /// Set-Cookie qui efface l'ancien cookie de session (`tranche_session`), en HTTPS seulement : en HTTP, c'est le
    /// cookie en cours.
    pub fn legacy_cookie_clear(&self) -> Option<String> {
        self.cookie_secure.then(|| format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0; Secure"))
    }

    fn oidc_cookie_name(&self) -> &'static str {
        if self.cookie_secure { HOST_OIDC_COOKIE } else { OIDC_COOKIE }
    }

    /// Set-Cookie de la connexion OIDC en cours (dix minutes, comme l'état en base), ou effacé (None).
    pub fn oidc_cookie(&self, state: Option<&str>) -> String {
        let sec = if self.cookie_secure { "; Secure" } else { "" };
        let name = self.oidc_cookie_name();
        match state {
            Some(s) => format!("{name}={s}; Path=/; HttpOnly; SameSite=Lax; Max-Age=600{sec}"),
            None => format!("{name}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{sec}"),
        }
    }

    /// Le retour du fournisseur arrive-t-il dans le navigateur qui a commencé la connexion ?
    pub fn oidc_state_matches(&self, headers: &HeaderMap, state: &str) -> bool {
        !state.is_empty() && cookie(headers, self.oidc_cookie_name()).is_some_and(|c| c == state)
    }

    pub fn mode_name(&self) -> &'static str {
        match self.mode {
            Mode::Proxy => "proxy",
            Mode::Local => "local",
            Mode::Oidc => "oidc",
        }
    }
}

/// Adresse ou réseau (`172.21.7.250`, `172.21.7.0/24`, `fd00::/8`).
#[derive(Clone, Debug, PartialEq)]
pub struct Net {
    addr: IpAddr,
    prefix: u8,
}

impl Net {
    pub fn parse(s: &str) -> Option<Self> {
        let (a, p) = match s.trim().split_once('/') {
            Some((a, p)) => (a, Some(p)),
            None => (s.trim(), None),
        };
        let addr = a.trim().parse::<IpAddr>().ok()?.to_canonical();
        let max = if addr.is_ipv4() { 32 } else { 128 };
        let prefix = match p {
            Some(p) => p.trim().parse::<u8>().ok().filter(|p| *p <= max)?,
            None => max,
        };
        Some(Self { addr, prefix })
    }

    /// Liste séparée par des virgules ; une entrée illisible est signalée et ignorée.
    pub fn parse_list(s: &str) -> Vec<Self> {
        s.split(',')
            .map(str::trim)
            .filter(|x| !x.is_empty())
            .filter_map(|x| {
                let n = Self::parse(x);
                if n.is_none() {
                    tracing::warn!("TRANCHE_TRUSTED_PROXIES : « {x} » ignoré, ni adresse ni réseau");
                }
                n
            })
            .collect()
    }

    pub fn contains(&self, ip: IpAddr) -> bool {
        match (self.addr, ip.to_canonical()) {
            (IpAddr::V4(n), IpAddr::V4(i)) => {
                let mask = if self.prefix == 0 { 0 } else { u32::MAX << (32 - self.prefix) };
                u32::from(n) & mask == u32::from(i) & mask
            }
            (IpAddr::V6(n), IpAddr::V6(i)) => {
                let mask = if self.prefix == 0 { 0 } else { u128::MAX << (128 - self.prefix) };
                u128::from(n) & mask == u128::from(i) & mask
            }
            _ => false,
        }
    }
}

/// Identité que le mandataire de confiance (forward-auth d'Authelia) ajoute à chaque requête.
#[derive(Clone, Debug)]
pub struct Forwarded {
    pub user: String,
    pub groups: Vec<String>,
}

/// En-tête en texte. Le mandataire envoie les noms en UTF-8 brut (« Léa ») : to_str() n'accepte que l'ASCII.
pub fn header_text(headers: &HeaderMap, name: &str) -> Option<String> {
    headers.get(name).and_then(|v| String::from_utf8(v.as_bytes().to_vec()).ok()).map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
}

/// Valeur d'un cookie de la requête, dans tous ses en-têtes `Cookie` (HTTP/2 peut les séparer).
pub fn cookie(headers: &HeaderMap, name: &str) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .map(str::trim)
        .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

// --- Jetons et mots de passe ---

/// Jeton aléatoire de 32 octets (base64url) et son empreinte, seule gardée en base.
pub fn new_token() -> (String, String) {
    let mut raw = [0u8; 32];
    OsRng.fill_bytes(&mut raw);
    let token = B64.encode(raw);
    let hash = token_hash(&token);
    (token, hash)
}

pub fn token_hash(token: &str) -> String {
    B64.encode(Sha256::digest(token.as_bytes()))
}

pub fn hash_password(password: &str) -> Result<String> {
    anyhow::ensure!(password.chars().count() >= 8, "mot de passe trop court (8 caractères au moins)");
    let salt = SaltString::generate(&mut OsRng);
    Ok(Argon2::default().hash_password(password.as_bytes(), &salt).map_err(|e| anyhow!("{e}"))?.to_string())
}

pub fn verify_password(password: &str, hash: &str) -> bool {
    PasswordHash::new(hash).is_ok_and(|h| Argon2::default().verify_password(password.as_bytes(), &h).is_ok())
}

/// Identifiant de compte : minuscules, lettres, chiffres, point, tiret (« alice », « marie.l »).
pub fn clean_login(s: &str) -> Option<String> {
    let s = s.trim().to_lowercase();
    let ok = !s.is_empty() && s.len() <= 40 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) && s != "commun";
    ok.then_some(s)
}

// --- Sessions ---

pub fn create_session(c: &Connection, user: &str, agent: &str) -> Result<String> {
    let (token, hash) = new_token();
    let now = db::now_ms();
    c.execute("DELETE FROM session WHERE expires_at < ?1", [now])?;
    c.execute(
        "INSERT INTO session (token_hash, user, created_at, expires_at, user_agent) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![hash, user, now, now + SESSION_DAYS * DAY_MS, agent.chars().take(120).collect::<String>()],
    )?;
    c.execute("UPDATE user SET last_login_at = ?2 WHERE name = ?1", rusqlite::params![user, now])?;
    Ok(token)
}

/// Personne de la session (et son rôle), si elle est valide. Jamais au-delà de 30 jours après la connexion, même
/// pour une session ouverte avant cette limite (son `expires_at` pouvait glisser sans fin).
pub fn session_user(c: &Connection, token: &str) -> Result<Option<(String, String)>> {
    let now = db::now_ms();
    let hash = token_hash(token);
    let row: Option<(String, i64, i64, String)> = c
        .query_row(
            "SELECT s.user, s.created_at, s.expires_at, u.role FROM session s JOIN user u ON u.name = s.user AND u.deleted_at IS NULL
              WHERE s.token_hash = ?1",
            [&hash],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let Some((user, created, expires, role)) = row else { return Ok(None) };
    if expires.min(created + SESSION_DAYS * DAY_MS) <= now {
        c.execute("DELETE FROM session WHERE token_hash = ?1", [&hash])?;
        return Ok(None);
    }
    Ok(Some((user, role)))
}

/// Session d'une requête, confrontée à ce que dit le mandataire de confiance quand il y en a un (mode oidc) :
/// - il voit une autre personne dans ce navigateur : la session de Tranche n'est plus la sienne, elle est fermée ;
/// - la personne n'est plus dans aucun groupe autorisé : session fermée ;
/// - un admin qui n'est plus dans le groupe admin redevient membre, tout de suite et en base.
///
/// Les groupes transmis ne font que retirer des droits, jamais en donner : le rôle admin ne s'obtient qu'à la
/// connexion OIDC, par userinfo. Un en-tête forgé (routeur sans forward-auth, adresse usurpée) ne peut donc rien gagner.
pub fn request_session(c: &Connection, token: &str, forwarded: Option<&Forwarded>, cfg: &Config) -> Result<Option<(String, String)>> {
    let Some((user, role)) = session_user(c, token)? else { return Ok(None) };
    let Some(f) = forwarded else { return Ok(Some((user, role))) };
    if clean_login(&f.user).as_deref() != Some(user.as_str()) {
        tracing::warn!("session de {user} fermée : le portail transmet une autre identité ({})", f.user.chars().take(40).collect::<String>());
        end_session(c, token)?;
        return Ok(None);
    }
    let allowed = cfg.oidc.as_ref().map(|o| o.allowed_groups.as_slice()).unwrap_or_default();
    if !allowed.is_empty() && !f.groups.iter().any(|g| allowed.contains(g)) {
        tracing::warn!("session de {user} fermée : plus dans aucun groupe autorisé d'après le portail");
        end_session(c, token)?;
        return Ok(None);
    }
    if role == "admin" && !f.groups.contains(&cfg.admin_group) {
        c.execute("UPDATE user SET role = 'member', updated_at = ?2 WHERE name = ?1 AND role = 'admin'", rusqlite::params![user, db::now_ms()])?;
        tracing::info!("{user} n'est plus dans le groupe {} : rôle admin retiré", cfg.admin_group);
        return Ok(Some((user, "member".into())));
    }
    Ok(Some((user, role)))
}

/// Ancien cookie (`tranche_session`, d'avant le préfixe `__Host-`) : accepté pour une session ouverte avant ce
/// changement, une seule fois (avec deux minutes de grâce pour les requêtes parties en même temps), puis remplacé par
/// le nouveau. Renvoie la durée de vie restante de la session (ms), ou None.
pub fn accept_legacy_cookie(c: &Connection, token: &str) -> Result<Option<i64>> {
    let now = db::now_ms();
    let hash = token_hash(token);
    let row: Option<(i64, i64, Option<i64>)> = c
        .query_row("SELECT created_at, expires_at, legacy_cookie_until FROM session WHERE token_hash = ?1", [&hash], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?;
    let Some((created, expires, until)) = row else { return Ok(None) };
    let end = expires.min(created + SESSION_DAYS * DAY_MS);
    if end <= now || until.is_none_or(|u| u <= now) {
        return Ok(None);
    }
    c.execute(
        "UPDATE session SET legacy_cookie_until = MIN(legacy_cookie_until, ?2) WHERE token_hash = ?1",
        rusqlite::params![hash, now + LEGACY_GRACE_MS],
    )?;
    Ok(Some(end - now))
}

pub fn end_session(c: &Connection, token: &str) -> Result<()> {
    c.execute("DELETE FROM session WHERE token_hash = ?1", [token_hash(token)])?;
    Ok(())
}

// --- Mode local ---

/// Aucun compte à mot de passe : l'installation n'est pas faite, la page de connexion propose de créer l'admin.
pub fn needs_setup(c: &Connection) -> Result<bool> {
    Ok(!c.query_row("SELECT EXISTS (SELECT 1 FROM user WHERE password_hash IS NOT NULL AND deleted_at IS NULL)", [], |r| r.get(0))?)
}

/// Premier compte : administrateur. Refusé dès qu'un compte existe (pas de seconde installation).
pub fn setup_admin(c: &Connection, login: &str, display: &str, password: &str) -> Result<String> {
    anyhow::ensure!(needs_setup(c)?, "l'installation est déjà faite");
    let name = clean_login(login).ok_or_else(|| anyhow!("identifiant invalide (lettres, chiffres, . - _)"))?;
    let hash = hash_password(password)?;
    let display = db::clean_display(display).unwrap_or_else(|| name.clone());
    let now = db::now_ms();
    c.execute(
        "INSERT INTO user (id, name, display, role, password_hash, created_at, updated_at) VALUES (?1, ?2, ?3, 'admin', ?4, ?5, ?5)
         ON CONFLICT (name) DO UPDATE SET role = 'admin', password_hash = excluded.password_hash, display = excluded.display, updated_at = excluded.updated_at",
        rusqlite::params![db::new_id(), name, display, hash, now],
    )?;
    Ok(name)
}

pub fn check_login(c: &Connection, login: &str, password: &str) -> Result<Option<String>> {
    let Some(name) = clean_login(login) else { return Ok(None) };
    let hash: Option<String> = c
        .query_row("SELECT password_hash FROM user WHERE name = ?1 AND deleted_at IS NULL", [&name], |r| r.get(0))
        .optional()?
        .flatten();
    // Même temps de calcul qu'un compte existe ou non (pas de devinette des identifiants par la durée).
    let ok = match &hash {
        Some(h) => verify_password(password, h),
        None => {
            static DUMMY: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            let _ = verify_password(password, DUMMY.get_or_init(|| hash_password("mot de passe factice").unwrap_or_default()));
            false
        }
    };
    Ok(ok.then_some(name))
}

/// Nouveau mot de passe ; les autres sessions de la personne sont fermées (celle en cours reste ouverte).
pub fn set_password(c: &Connection, user: &str, old: &str, new: &str, keep_session: Option<&str>) -> Result<()> {
    let hash: Option<String> = c.query_row("SELECT password_hash FROM user WHERE name = ?1", [user], |r| r.get(0))?;
    if !hash.as_deref().is_some_and(|h| verify_password(old, h)) {
        return Err(refused("mot de passe actuel incorrect"));
    }
    let new_hash = hash_password(new).map_err(|e| refused(&e.to_string()))?;
    c.execute("UPDATE user SET password_hash = ?2, updated_at = ?3 WHERE name = ?1", rusqlite::params![user, new_hash, db::now_ms()])?;
    c.execute("DELETE FROM session WHERE user = ?1 AND token_hash IS NOT ?2", rusqlite::params![user, keep_session])?;
    Ok(())
}

/// Invitation (admin) : un lien valable 7 jours, pour un nouveau compte ou un membre sans compte existant.
pub fn create_invite(c: &Connection, role: &str, member: Option<&str>, by: &str) -> Result<String> {
    anyhow::ensure!(matches!(role, "admin" | "member" | "lecteur"), "rôle inconnu");
    if let Some(m) = member {
        let exists: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM user WHERE name = ?1 AND deleted_at IS NULL)", [m], |r| r.get(0))?;
        anyhow::ensure!(exists, "membre inconnu");
    }
    let (token, hash) = new_token();
    let now = db::now_ms();
    c.execute(
        "INSERT INTO invite (token_hash, role, member, created_by, created_at, expires_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        rusqlite::params![hash, role, member, by, now, now + 7 * 86_400_000],
    )?;
    Ok(token)
}

/// L'invitation encore valable : (rôle, membre existant éventuel).
pub fn invite(c: &Connection, token: &str) -> Result<Option<(String, Option<String>)>> {
    Ok(c
        .query_row(
            "SELECT role, member FROM invite WHERE token_hash = ?1 AND used_at IS NULL AND expires_at > ?2",
            rusqlite::params![token_hash(token), db::now_ms()],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?)
}

/// Compte créé (ou donné au membre de l'invitation), invitation consommée. Renvoie l'identifiant.
pub fn accept_invite(c: &Connection, token: &str, login: &str, display: &str, password: &str) -> Result<String> {
    let (role, member) = invite(c, token)?.ok_or_else(|| anyhow!("invitation expirée ou déjà utilisée"))?;
    let hash = hash_password(password)?;
    let now = db::now_ms();
    let name = match member {
        Some(m) => {
            c.execute(
                "UPDATE user SET password_hash = ?2, role = ?3, display = COALESCE(NULLIF(?4, ''), display), updated_at = ?5 WHERE name = ?1",
                rusqlite::params![m, hash, role, db::clean_display(display).unwrap_or_default(), now],
            )?;
            m
        }
        None => {
            let name = clean_login(login).ok_or_else(|| anyhow!("identifiant invalide (lettres, chiffres, . - _)"))?;
            let taken: bool = c.query_row("SELECT EXISTS (SELECT 1 FROM user WHERE name = ?1)", [&name], |r| r.get(0))?;
            anyhow::ensure!(!taken, "identifiant déjà pris");
            let display = db::clean_display(display).unwrap_or_else(|| name.clone());
            c.execute(
                "INSERT INTO user (id, name, display, role, password_hash, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)",
                rusqlite::params![db::new_id(), name, display, role, hash, now],
            )?;
            name
        }
    };
    c.execute("UPDATE invite SET used_at = ?2 WHERE token_hash = ?1", rusqlite::params![token_hash(token), now])?;
    Ok(name)
}

// --- OIDC ---

pub struct Endpoints {
    pub authorization: String,
    pub token: String,
    pub userinfo: String,
    /// Déconnexion chez le fournisseur (OpenID Connect RP-Initiated Logout 1.0), s'il l'annonce.
    pub end_session: Option<String>,
}

/// Adresse absolue en http(s), telle quelle : une adresse de déconnexion mal saisie arrête le démarrage plutôt que
/// d'envoyer les gens n'importe où.
fn absolute_url(u: &str) -> Result<String> {
    let parsed = reqwest::Url::parse(u).map_err(|e| anyhow!("adresse invalide « {u} » : {e}"))?;
    anyhow::ensure!(matches!(parsed.scheme(), "https" | "http") && parsed.host_str().is_some(), "adresse http(s) attendue : « {u} »");
    Ok(u.to_string())
}

/// Où envoyer le navigateur après la déconnexion de Tranche, pour fermer aussi la session du fournisseur :
/// son `end_session_endpoint` s'il en annonce un (avec `client_id`, RP-Initiated Logout § 2), sinon l'adresse
/// configurée (`TRANCHE_OIDC_LOGOUT_URL`). None : rien de tel, la déconnexion reste locale.
pub fn provider_logout(cfg: &Oidc, ep: Option<&Endpoints>) -> Option<String> {
    if let Some(end) = ep.and_then(|e| e.end_session.as_deref()) {
        let mut u = reqwest::Url::parse(end).ok()?;
        u.query_pairs_mut().append_pair("client_id", &cfg.client_id);
        return Some(u.to_string());
    }
    cfg.logout_url.clone()
}

/// Découverte du fournisseur (OpenID Connect Discovery 1.0). La barre finale de l'issuer est retirée avant d'ajouter
/// le chemin (§ 4.1).
pub async fn discover(http: &reqwest::Client, issuer: &str) -> Result<Endpoints> {
    let url = format!("{}/.well-known/openid-configuration", issuer.trim_end_matches('/'));
    let v: Value = http.get(url).send().await?.error_for_status()?.json().await?;
    endpoints(&v, issuer)
}

/// Points d'accès lus dans les métadonnées, refusées si elles annoncent un autre `issuer` que celui configuré,
/// au caractère près (Discovery § 4.3 ; ASVS 5.0 V10.5.3) : un serveur ne peut pas se faire passer pour un autre.
fn endpoints(v: &Value, issuer: &str) -> Result<Endpoints> {
    let announced = v["issuer"].as_str().unwrap_or_default();
    anyhow::ensure!(
        announced == issuer,
        "découverte OIDC : le fournisseur annonce l'issuer « {announced} », TRANCHE_OIDC_ISSUER vaut « {issuer} » (ils doivent être identiques)"
    );
    let get = |k: &str| v[k].as_str().map(str::to_string).ok_or_else(|| anyhow!("découverte OIDC : {k} manquant"));
    let end_session = v["end_session_endpoint"].as_str().filter(|u| absolute_url(u).is_ok()).map(str::to_string);
    Ok(Endpoints { authorization: get("authorization_endpoint")?, token: get("token_endpoint")?, userinfo: get("userinfo_endpoint")?, end_session })
}

/// Contrôles du jeton d'identité (OpenID Connect Core 1.0, § 3.1.3.7) : émis exactement par l'issuer configuré
/// (point 2), destiné à ce client (`aud`, et `azp` s'il est présent : points 3 et 5 ; ASVS 5.0 V10.5.4). Il arrive
/// directement du point de jeton, en TLS : cela tient lieu de vérification de sa signature (point 6). Renvoie son `sub`.
fn id_token_subject(jwt: &str, cfg: &Oidc) -> Result<String> {
    let parts: Vec<&str> = jwt.split('.').collect();
    let claims: Value = (parts.len() == 3)
        .then(|| B64.decode(parts[1].trim_end_matches('=')).ok())
        .flatten()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .ok_or_else(|| anyhow!("jeton d'identité illisible"))?;
    let iss = claims["iss"].as_str().unwrap_or_default();
    anyhow::ensure!(iss == cfg.issuer, "jeton d'identité émis par « {iss} », et non par « {} »", cfg.issuer);
    let for_us = match &claims["aud"] {
        Value::String(a) => *a == cfg.client_id,
        Value::Array(a) => a.iter().any(|x| x.as_str() == Some(cfg.client_id.as_str())),
        _ => false,
    };
    anyhow::ensure!(for_us && claims["azp"].as_str().is_none_or(|a| a == cfg.client_id), "jeton d'identité destiné à un autre client");
    claims["sub"].as_str().filter(|s| !s.is_empty()).map(str::to_string).ok_or_else(|| anyhow!("jeton d'identité sans « sub »"))
}

/// Début de connexion : état et vérificateur PKCE gardés en base (dix minutes) ; renvoie l'adresse du fournisseur et
/// l'état, que le navigateur garde aussi en cookie (`Config::oidc_cookie`) : le retour n'est accepté que là.
pub fn oidc_start(c: &Connection, cfg: &Oidc, authorization: &str, next: &str) -> Result<(String, String)> {
    let (state, _) = new_token();
    let (verifier, _) = new_token();
    let challenge = B64.encode(Sha256::digest(verifier.as_bytes()));
    let now = db::now_ms();
    c.execute("DELETE FROM oidc_pending WHERE created_at < ?1", [now - 600_000])?;
    c.execute(
        "INSERT INTO oidc_pending (state, verifier, next, created_at) VALUES (?1, ?2, ?3, ?4)",
        rusqlite::params![state, verifier, safe_next(next), now],
    )?;
    let mut url = reqwest::Url::parse(authorization)?;
    url.query_pairs_mut()
        .append_pair("response_type", "code")
        .append_pair("client_id", &cfg.client_id)
        .append_pair("redirect_uri", &format!("{}/auth/callback", cfg.public_url))
        .append_pair("scope", "openid profile email groups")
        .append_pair("state", &state)
        .append_pair("code_challenge", &challenge)
        .append_pair("code_challenge_method", "S256");
    Ok((url.to_string(), state))
}

/// Retour du fournisseur : (vérificateur PKCE, adresse de retour), une seule fois.
pub fn oidc_take(c: &Connection, state: &str) -> Result<Option<(String, String)>> {
    let row: Option<(String, String, i64)> = c
        .query_row("SELECT verifier, next, created_at FROM oidc_pending WHERE state = ?1", [state], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
    c.execute("DELETE FROM oidc_pending WHERE state = ?1", [state])?;
    Ok(row.filter(|(_, _, at)| db::now_ms() - at < 600_000).map(|(v, n, _)| (v, n)))
}

/// Échange du code et lecture de l'identité : (identifiant, nom affiché, groupes, sub).
pub async fn oidc_identity(http: &reqwest::Client, cfg: &Oidc, ep: &Endpoints, code: &str, verifier: &str) -> Result<(String, String, Vec<String>, String)> {
    let tok: Value = http
        .post(&ep.token)
        .basic_auth(&cfg.client_id, Some(&cfg.client_secret))
        .form(&[
            ("grant_type", "authorization_code"),
            ("code", code),
            ("redirect_uri", &format!("{}/auth/callback", cfg.public_url)),
            ("code_verifier", verifier),
        ])
        .send()
        .await?
        .error_for_status()
        .context("échange du code refusé")?
        .json()
        .await?;
    let access = tok["access_token"].as_str().ok_or_else(|| anyhow!("pas de jeton d'accès"))?;
    let id_sub = id_token_subject(tok["id_token"].as_str().ok_or_else(|| anyhow!("pas de jeton d'identité"))?, cfg)?;
    let info: Value = http.get(&ep.userinfo).bearer_auth(access).send().await?.error_for_status()?.json().await?;
    let sub = info["sub"].as_str().ok_or_else(|| anyhow!("identité sans « sub »"))?.to_string();
    // userinfo doit décrire la personne du jeton d'identité (OIDC Core § 5.3.2).
    anyhow::ensure!(sub == id_sub, "l'identité lue (userinfo) n'est pas celle du jeton d'identité");
    // L'identifiant du fournisseur ; à défaut l'e-mail, seulement s'il est vérifié (sinon n'importe qui pourrait
    // se présenter « alice@ailleurs » et tomber sur le compte « alice »).
    let verified_email = info["email_verified"].as_bool() == Some(true);
    let login = info["preferred_username"]
        .as_str()
        .or(if verified_email { info["email"].as_str().and_then(|e| e.split('@').next()) } else { None })
        .ok_or_else(|| anyhow!("le fournisseur d'identité n'envoie ni « preferred_username » ni e-mail vérifié"))?;
    let name = clean_login(login).ok_or_else(|| anyhow!("identifiant OIDC inutilisable : {login}"))?;
    let display = info["name"].as_str().and_then(db::clean_display).unwrap_or_else(|| name.clone());
    let groups = info["groups"].as_array().map(|g| g.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    Ok((name, display, groups, sub))
}

/// Compte d'une identité OIDC : créé au premier passage (rôle d'après les groupes), sinon mis à jour ; un membre
/// sans compte du même identifiant (un enfant devenu grand) devient ce compte.
pub fn oidc_account(c: &Connection, cfg: &Oidc, name: &str, display: &str, groups: &[String], sub: &str) -> Result<String> {
    if !cfg.allowed_groups.is_empty()
        && !groups.iter().any(|g| cfg.allowed_groups.contains(g)) {
            return Err(refused("votre compte n’a pas accès à Tranche"));
        }
    // Un compte déjà lié à une identité du fournisseur (sub) ne se laisse pas prendre par une autre qui aurait le même
    // identifiant (compte recréé, renommé…) ; un membre sans compte, lui, devient ce compte au premier passage.
    let linked: Option<Option<String>> = c.query_row("SELECT oidc_sub FROM user WHERE name = ?1", [name], |r| r.get(0)).optional()?;
    if let Some(Some(known)) = linked
        && known != sub {
            return Err(refused("ce compte est déjà lié à une autre identité du fournisseur"));
        }
    let current: Option<String> = c.query_row("SELECT role FROM user WHERE name = ?1", [name], |r| r.get(0)).optional()?;
    let role = oidc_role(current.as_deref(), groups, &cfg.admin_group);
    let now = db::now_ms();
    c.execute(
        "INSERT INTO user (id, name, display, role, oidc_sub, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
         ON CONFLICT (name) DO UPDATE SET display = excluded.display, oidc_sub = excluded.oidc_sub, deleted_at = NULL,
           role = excluded.role, updated_at = excluded.updated_at",
        rusqlite::params![db::new_id(), name, display, role, sub, now],
    )?;
    Ok(name.to_string())
}

/// Rôle d'un compte OIDC d'après ses groupes chez le fournisseur : admin dans le groupe admin ; sinon, un ancien admin
/// (ou un nouveau compte) est membre, et les autres gardent le rôle réglé dans Tranche (membre ou lecteur).
pub fn oidc_role(current: Option<&str>, groups: &[String], admin_group: &str) -> &'static str {
    if groups.iter().any(|g| g == admin_group) {
        return "admin";
    }
    match current {
        Some("lecteur") => "lecteur",
        _ => "member",
    }
}

/// Adresse de retour après connexion : un chemin de Tranche seulement (jamais un autre site).
/// Ni espace, ni tabulation, ni retour à la ligne : un navigateur les retire avant de lire l'adresse (« /\t/ailleurs »
/// deviendrait « //ailleurs », un autre site).
pub fn safe_next(next: &str) -> String {
    let path_only = next.starts_with('/')
        && !next.starts_with("//")
        && !next.contains('\\')
        && !next.chars().any(|c| c.is_control() || c.is_whitespace());
    if path_only { next.to_string() } else { "/".into() }
}

// --- Rôles ---

/// Ce qu'un rôle peut faire, par opération. `admin` : tout ; `member` : tout sauf la gestion du foyer ;
/// `lecteur` : ses lectures, ses envies et le journal de scan, rien d'autre.
pub fn op_allowed(role: &str, kind: &str, op: &Value, user: &str) -> Result<()> {
    const ADMIN_ONLY: &[&str] = &["add_member", "set_role", "rename_member", "delete_series", "merge_series"];
    match role {
        "admin" => Ok(()),
        "member" if ADMIN_ONLY.contains(&kind) => Err(refused("réservé aux administrateurs du foyer")),
        "member" => Ok(()),
        _ => {
            let own = op["for"].as_str().is_none_or(|f| f == user);
            if matches!(kind, "set_read" | "set_reading" | "set_wish" | "scan") && own {
                Ok(())
            } else {
                Err(refused("lecture seule : demandez à un membre du foyer"))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn base() -> Connection {
        db::open(std::path::Path::new(":memory:")).unwrap()
    }

    #[test]
    fn passwords() {
        let h = hash_password("correct horse").unwrap();
        assert!(verify_password("correct horse", &h));
        assert!(!verify_password("mauvais", &h));
        assert!(hash_password("court").is_err());
    }

    #[test]
    fn setup_then_login_then_session() {
        let c = base();
        assert!(needs_setup(&c).unwrap());
        assert_eq!(setup_admin(&c, "Alice", "Alice", "correct horse").unwrap(), "alice");
        assert!(!needs_setup(&c).unwrap());
        assert!(setup_admin(&c, "autre", "", "correct horse").is_err(), "une seule installation");
        assert_eq!(check_login(&c, "ALICE", "correct horse").unwrap().as_deref(), Some("alice"));
        assert!(check_login(&c, "alice", "faux").unwrap().is_none());
        assert!(check_login(&c, "inconnu", "correct horse").unwrap().is_none());
        let t = create_session(&c, "alice", "test").unwrap();
        assert_eq!(session_user(&c, &t).unwrap(), Some(("alice".into(), "admin".into())));
        assert!(session_user(&c, "jeton-bidon").unwrap().is_none());
        c.execute("UPDATE session SET expires_at = 1", []).unwrap();
        assert!(session_user(&c, &t).unwrap().is_none(), "expirée");
        let t2 = create_session(&c, "alice", "test").unwrap();
        end_session(&c, &t2).unwrap();
        assert!(session_user(&c, &t2).unwrap().is_none(), "déconnecté");
        let ici = create_session(&c, "alice", "ici").unwrap();
        let ailleurs = create_session(&c, "alice", "ailleurs").unwrap();
        assert!(set_password(&c, "alice", "faux", "nouveau mot", Some(&token_hash(&ici))).is_err());
        set_password(&c, "alice", "correct horse", "nouveau mot", Some(&token_hash(&ici))).unwrap();
        assert!(session_user(&c, &ici).unwrap().is_some(), "la session en cours reste");
        assert!(session_user(&c, &ailleurs).unwrap().is_none(), "les autres sont fermées");
        assert!(check_login(&c, "alice", "nouveau mot").unwrap().is_some());
    }

    #[test]
    fn invitations() {
        let c = base();
        setup_admin(&c, "alice", "Alice", "correct horse").unwrap();
        db::declare_user(&c, "charlie", "Charlie").unwrap();
        let t = create_invite(&c, "lecteur", Some("charlie"), "alice").unwrap();
        assert_eq!(accept_invite(&c, &t, "", "", "son mot de passe").unwrap(), "charlie");
        assert!(accept_invite(&c, &t, "", "", "son mot de passe").is_err(), "usage unique");
        let role: String = c.query_row("SELECT role FROM user WHERE name = 'charlie'", [], |r| r.get(0)).unwrap();
        assert_eq!(role, "lecteur");
        let t = create_invite(&c, "member", None, "alice").unwrap();
        assert!(accept_invite(&c, &t, "alice", "", "un mot de passe").is_err(), "identifiant pris");
        assert_eq!(accept_invite(&c, &t, "bob", "Bob", "un mot de passe").unwrap(), "bob");
        assert!(create_invite(&c, "dieu", None, "alice").is_err());
    }

    #[test]
    fn roles() {
        let op = |v: Value| v;
        assert!(op_allowed("admin", "add_member", &op(json!({})), "a").is_ok());
        assert!(op_allowed("member", "add_member", &op(json!({})), "a").is_err());
        assert!(op_allowed("member", "add_copy", &op(json!({})), "a").is_ok());
        assert!(op_allowed("lecteur", "add_copy", &op(json!({})), "a").is_err());
        assert!(op_allowed("lecteur", "set_read", &op(json!({})), "a").is_ok());
        assert!(op_allowed("lecteur", "set_read", &op(json!({ "for": "b" })), "a").is_err(), "pas pour les autres");
    }

    #[test]
    fn oidc_accounts() {
        let c = base();
        let cfg = Oidc {
            issuer: "https://auth".into(),
            client_id: "tranche".into(),
            client_secret: "s".into(),
            public_url: "https://tranche".into(),
            admin_group: "admins".into(),
            allowed_groups: vec!["famille".into(), "admins".into()],
            logout_url: None,
        };
        db::declare_user(&c, "charlie", "Charlie").unwrap();
        assert_eq!(oidc_account(&c, &cfg, "alice", "Alice", &["admins".into()], "s1").unwrap(), "alice");
        assert_eq!(oidc_account(&c, &cfg, "charlie", "Charlie", &["famille".into()], "s2").unwrap(), "charlie", "le membre sans compte devient ce compte");
        assert!(oidc_account(&c, &cfg, "intrus", "X", &["autres".into()], "s3").is_err());
        let r: String = c.query_row("SELECT role FROM user WHERE name = 'alice'", [], |r| r.get(0)).unwrap();
        assert_eq!(r, "admin");
        // Retrait du groupe admins : redevient membre.
        oidc_account(&c, &cfg, "alice", "Alice", &["famille".into()], "s1").unwrap();
        let r: String = c.query_row("SELECT role FROM user WHERE name = 'alice'", [], |r| r.get(0)).unwrap();
        assert_eq!(r, "member");
        let (start, cookie_state) = oidc_start(&c, &cfg, "https://auth/authorize", "/#/acheter").unwrap();
        assert!(start.contains("code_challenge_method=S256") && start.contains("redirect_uri=https%3A%2F%2Ftranche%2Fauth%2Fcallback"));
        let state = reqwest::Url::parse(&start).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();
        assert_eq!(state, cookie_state, "l'état du cookie est celui de l'adresse");
        let (_, next) = oidc_take(&c, &state).unwrap().unwrap();
        assert_eq!(next, "/#/acheter");
        assert!(oidc_take(&c, &state).unwrap().is_none(), "usage unique");
        assert_eq!(safe_next("//evil.example"), "/");
        assert_eq!(safe_next("https://evil.example"), "/");
        assert_eq!(safe_next("/\t/evil.example"), "/", "tabulation retirée par le navigateur");
        assert_eq!(safe_next("/\n/evil.example"), "/");
        assert_eq!(safe_next("/ /evil.example"), "/");
        // Une autre identité du fournisseur ne reprend pas un compte déjà lié.
        assert!(oidc_account(&c, &cfg, "alice", "Alice", &["famille".into()], "autre-sub").is_err());
        assert!(oidc_account(&c, &cfg, "alice", "Alice", &["famille".into()], "s1").is_ok());
    }

    fn config(trusted: &str) -> Config {
        Config {
            mode: Mode::Oidc,
            oidc: Some(Oidc {
                issuer: "https://auth".into(),
                client_id: "tranche".into(),
                client_secret: "s".into(),
                public_url: "https://tranche".into(),
                admin_group: "admins".into(),
                allowed_groups: vec!["famille".into(), "admins".into()],
                logout_url: None,
            }),
            cookie_secure: true,
            admin_group: "admins".into(),
            reader_group: "lecteurs".into(),
            trusted_proxies: Net::parse_list(trusted),
        }
    }

    fn headers(pairs: &[(&'static str, &str)]) -> HeaderMap {
        let mut h = HeaderMap::new();
        for (k, v) in pairs {
            h.append(*k, v.parse().unwrap());
        }
        h
    }

    /// 30 jours au plus depuis la connexion, sans prolongation, même pour une session d'avant cette limite.
    #[test]
    fn sessions_bounded() {
        let c = base();
        db::declare_user(&c, "alice", "Alice").unwrap();
        let t = create_session(&c, "alice", "test").unwrap();
        let span = |c: &Connection| -> (i64, i64) { c.query_row("SELECT created_at, expires_at FROM session", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap() };
        let (created, expires) = span(&c);
        assert_eq!(expires - created, 30 * DAY_MS);
        c.execute("UPDATE session SET created_at = created_at - 10 * 86400000, expires_at = expires_at - 10 * 86400000", []).unwrap();
        let before = span(&c);
        assert!(session_user(&c, &t).unwrap().is_some());
        assert_eq!(span(&c), before, "l'usage ne prolonge plus la session");
        // Session d'avant la limite : ouverte il y a 31 jours, prolongée jusque dans 60 jours.
        let now = db::now_ms();
        c.execute("UPDATE session SET created_at = ?1, expires_at = ?2", [now - 31 * DAY_MS, now + 60 * DAY_MS]).unwrap();
        assert!(session_user(&c, &t).unwrap().is_none(), "au-delà de 30 jours");
        assert_eq!(c.query_row("SELECT count(*) FROM session", [], |r| r.get::<_, i64>(0)).unwrap(), 0, "effacée");
    }

    #[test]
    fn trusted_networks() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let nets = Net::parse_list("172.21.7.250, 10.0.0.0/8 ,fd00::/8, pas-une-adresse, 1.2.3.4/33");
        assert_eq!(nets.len(), 3, "les entrées illisibles sont ignorées");
        let cfg = Config { trusted_proxies: nets, ..config("") };
        assert!(cfg.trusts(Some(ip("172.21.7.250"))));
        assert!(cfg.trusts(Some(ip("::ffff:172.21.7.250"))), "adresse IPv4 vue par une socket IPv6");
        assert!(!cfg.trusts(Some(ip("172.21.7.251"))));
        assert!(cfg.trusts(Some(ip("10.200.1.2"))) && !cfg.trusts(Some(ip("11.0.0.1"))));
        assert!(cfg.trusts(Some(ip("fd12::1"))) && !cfg.trusts(Some(ip("fe80::1"))));
        assert!(!cfg.trusts(None), "adresse inconnue : pas de confiance");
        assert!(!config("").trusts(Some(ip("127.0.0.1"))), "sans liste, personne");
        assert!(Net::parse("0.0.0.0/0").unwrap().contains(ip("8.8.8.8")));
    }

    /// Les en-têtes Remote-* ne comptent que s'ils viennent du mandataire de confiance (adresse TCP).
    #[test]
    fn forwarded_only_from_trusted_proxy() {
        let cfg = config("172.21.7.250");
        let h = headers(&[("Remote-User", "alice"), ("Remote-Groups", "famille, admins")]);
        let f = cfg.forwarded(Some("172.21.7.250".parse().unwrap()), &h).unwrap();
        assert_eq!((f.user.as_str(), f.groups), ("alice", vec!["famille".to_string(), "admins".to_string()]));
        assert!(cfg.forwarded(Some("172.21.7.3".parse().unwrap()), &h).is_none(), "autre conteneur du réseau");
        assert!(cfg.forwarded(None, &h).is_none());
        assert!(cfg.forwarded(Some("172.21.7.250".parse().unwrap()), &headers(&[("Remote-Groups", "admins")])).is_none(), "sans Remote-User");
    }

    /// F1 : un admin retiré du groupe admin le perd à la requête suivante ; les groupes ne donnent jamais de droits.
    #[test]
    fn role_follows_forwarded_groups() {
        let c = base();
        let cfg = config("172.21.7.250");
        oidc_account(&c, cfg.oidc.as_ref().unwrap(), "alice", "Alice", &["famille".into(), "admins".into()], "s1").unwrap();
        let t = create_session(&c, "alice", "test").unwrap();
        let fwd = |groups: &[&str]| Forwarded { user: "alice".into(), groups: groups.iter().map(|g| g.to_string()).collect() };
        let role = |c: &Connection| -> String { c.query_row("SELECT role FROM user WHERE name = 'alice'", [], |r| r.get(0)).unwrap() };
        assert_eq!(request_session(&c, &t, None, &cfg).unwrap(), Some(("alice".into(), "admin".into())), "sans portail : le rôle de la connexion");
        assert_eq!(request_session(&c, &t, Some(&fwd(&["famille", "admins"])), &cfg).unwrap().unwrap().1, "admin");
        assert_eq!(request_session(&c, &t, Some(&fwd(&["famille"])), &cfg).unwrap().unwrap().1, "member", "retirée du groupe admins");
        assert_eq!(role(&c), "member", "et en base");
        assert_eq!(request_session(&c, &t, Some(&fwd(&["famille", "admins"])), &cfg).unwrap().unwrap().1, "member", "un en-tête ne rend pas admin");
        assert_eq!(request_session(&c, &t, None, &cfg).unwrap().unwrap().1, "member");
        // Un lecteur le reste.
        c.execute("UPDATE user SET role = 'lecteur' WHERE name = 'alice'", []).unwrap();
        assert_eq!(request_session(&c, &t, Some(&fwd(&["famille"])), &cfg).unwrap().unwrap().1, "lecteur");
        // Plus dans aucun groupe autorisé : session fermée.
        assert!(request_session(&c, &t, Some(&fwd(&["autres"])), &cfg).unwrap().is_none());
        assert!(session_user(&c, &t).unwrap().is_none(), "effacée");
        // Le portail connaît quelqu'un d'autre dans ce navigateur : session fermée.
        let t = create_session(&c, "alice", "test").unwrap();
        let bob = Forwarded { user: "Bob".into(), groups: vec!["famille".into()] };
        assert!(request_session(&c, &t, Some(&bob), &cfg).unwrap().is_none());
        assert!(session_user(&c, &t).unwrap().is_none());
        // La connexion OIDC suivante, elle, relit les groupes : admin de nouveau.
        oidc_account(&c, cfg.oidc.as_ref().unwrap(), "alice", "Alice", &["admins".into()], "s1").unwrap();
        assert_eq!(role(&c), "admin");
        assert_eq!(oidc_role(Some("lecteur"), &[], "admins"), "lecteur");
        assert_eq!(oidc_role(Some("admin"), &["famille".into()], "admins"), "member");
        assert_eq!(oidc_role(None, &[], "admins"), "member");
    }

    #[test]
    fn cookies() {
        let h = headers(&[("Cookie", "a=1; tranche_session=ancien"), ("Cookie", "__Host-tranche_session=neuf; tranche_session_x=2")]);
        assert_eq!(cookie(&h, COOKIE).as_deref(), Some("ancien"));
        assert_eq!(cookie(&h, HOST_COOKIE).as_deref(), Some("neuf"), "second en-tête Cookie (HTTP/2)");
        assert_eq!(cookie(&headers(&[("Cookie", "tranche_session=")]), COOKIE), None);
        let secure = config("");
        assert_eq!(secure.session_token(&h).as_deref(), Some("neuf"));
        let set = secure.session_cookie(Some("jeton"), 60);
        assert!(set.starts_with("__Host-tranche_session=jeton;") && set.contains("; Path=/;") && set.contains("; Secure") && !set.contains("Domain"), "{set}");
        assert!(set.contains("HttpOnly") && set.contains("SameSite=Lax") && set.contains("Max-Age=60"));
        assert!(secure.legacy_cookie_clear().unwrap().starts_with("tranche_session=;"));
        let http = Config { cookie_secure: false, ..config("") };
        assert_eq!(http.session_token(&h).as_deref(), Some("ancien"), "en HTTP, le nom sans préfixe");
        assert!(!http.session_cookie(Some("jeton"), 60).contains("Secure") && http.legacy_cookie_clear().is_none());
    }

    /// L'ancien cookie de session : accepté pour une session d'avant le changement, une fois (deux minutes de grâce).
    #[test]
    fn legacy_cookie_once() {
        let c = base();
        db::declare_user(&c, "alice", "Alice").unwrap();
        let t = create_session(&c, "alice", "test").unwrap();
        assert_eq!(accept_legacy_cookie(&c, &t).unwrap(), None, "session ouverte après le changement");
        c.execute("UPDATE session SET legacy_cookie_until = expires_at", []).unwrap(); // ce que fait la migration
        let left = accept_legacy_cookie(&c, &t).unwrap().unwrap();
        assert!(left > 29 * DAY_MS && left <= 30 * DAY_MS, "durée restante de la session : {left}");
        assert!(accept_legacy_cookie(&c, &t).unwrap().is_some(), "requêtes parties en même temps");
        let until: i64 = c.query_row("SELECT legacy_cookie_until FROM session", [], |r| r.get(0)).unwrap();
        assert!(until <= db::now_ms() + LEGACY_GRACE_MS);
        c.execute("UPDATE session SET legacy_cookie_until = ?1", [db::now_ms() - 1]).unwrap();
        assert_eq!(accept_legacy_cookie(&c, &t).unwrap(), None, "déjà remplacé");
        assert!(session_user(&c, &t).unwrap().is_some(), "la session elle-même continue");
        assert_eq!(accept_legacy_cookie(&c, "inconnu").unwrap(), None);
    }

    /// Déconnexion chez le fournisseur : son end_session_endpoint s'il l'annonce, sinon TRANCHE_OIDC_LOGOUT_URL ;
    /// ni l'un ni l'autre : déconnexion locale seulement.
    #[test]
    fn provider_logout_choice() {
        let cfg = config("");
        let mut oidc = cfg.oidc.clone().unwrap();
        let meta = |end: Option<&str>| {
            let mut m = json!({ "issuer": "https://auth", "authorization_endpoint": "https://auth/a", "token_endpoint": "https://auth/t", "userinfo_endpoint": "https://auth/u" });
            if let Some(e) = end {
                m["end_session_endpoint"] = e.into();
            }
            endpoints(&m, "https://auth").unwrap()
        };
        assert_eq!(provider_logout(&oidc, Some(&meta(None))), None);
        assert_eq!(provider_logout(&oidc, None), None, "découverte impossible");
        oidc.logout_url = Some("https://auth/logout?rd=https://tranche/".into());
        assert_eq!(provider_logout(&oidc, Some(&meta(None))).as_deref(), Some("https://auth/logout?rd=https://tranche/"));
        assert_eq!(provider_logout(&oidc, Some(&meta(Some("https://auth/end")))).as_deref(), Some("https://auth/end?client_id=tranche"));
        assert_eq!(provider_logout(&oidc, Some(&meta(Some("javascript:alert(1)")))).as_deref(), Some("https://auth/logout?rd=https://tranche/"), "adresse annoncée invalide : ignorée");
        assert!(absolute_url("auth.example.org/logout").is_err());
        assert!(absolute_url("ftp://auth.example.org/").is_err());
    }

    /// ASVS V10.5.3 et OIDC Core 3.1.3.7 : un autre issuer, à la découverte ou dans le jeton d'identité, est refusé ;
    /// de même un jeton d'identité destiné à un autre client.
    #[test]
    fn oidc_issuer_checked() {
        let cfg = config("");
        let oidc = cfg.oidc.as_ref().unwrap();
        let meta = |iss: &str| json!({ "issuer": iss, "authorization_endpoint": "https://auth/a", "token_endpoint": "https://auth/t", "userinfo_endpoint": "https://auth/u" });
        assert_eq!(endpoints(&meta("https://auth"), &oidc.issuer).unwrap().token, "https://auth/t");
        for faux in ["https://faux", "https://auth/", "https://AUTH", ""] {
            assert!(endpoints(&meta(faux), &oidc.issuer).is_err(), "découverte : « {faux} »");
        }
        let sans = json!({ "authorization_endpoint": "x", "token_endpoint": "x", "userinfo_endpoint": "x" });
        assert!(endpoints(&sans, &oidc.issuer).is_err(), "métadonnées sans issuer");
        // Issuer à barre finale (certains fournisseurs) : comparé tel quel.
        assert!(endpoints(&meta("https://auth/"), "https://auth/").is_ok());

        let jwt = |claims: &Value| format!("eyJhbGciOiJSUzI1NiJ9.{}.c2lnbmF0dXJl", B64.encode(claims.to_string()));
        assert_eq!(id_token_subject(&jwt(&json!({ "iss": "https://auth", "aud": "tranche", "sub": "s1" })), oidc).unwrap(), "s1");
        let several = json!({ "iss": "https://auth", "aud": ["autre", "tranche"], "azp": "tranche", "sub": "s1" });
        assert_eq!(id_token_subject(&jwt(&several), oidc).unwrap(), "s1");
        for bad in [
            json!({ "iss": "https://faux", "aud": "tranche", "sub": "s1" }),
            json!({ "iss": "https://auth/", "aud": "tranche", "sub": "s1" }),
            json!({ "aud": "tranche", "sub": "s1" }),
            json!({ "iss": "https://auth", "aud": "autre", "sub": "s1" }),
            json!({ "iss": "https://auth", "sub": "s1" }),
            json!({ "iss": "https://auth", "aud": ["tranche"], "azp": "autre", "sub": "s1" }),
            json!({ "iss": "https://auth", "aud": "tranche" }),
        ] {
            assert!(id_token_subject(&jwt(&bad), oidc).is_err(), "{bad}");
        }
        assert!(id_token_subject("pas-un-jeton", oidc).is_err());
        assert!(id_token_subject("a.b.c.d.e", oidc).is_err(), "jeton chiffré (JWE) : non lu");
    }

    /// V10 : le retour OIDC n'est accepté que si le cookie de l'état correspond.
    #[test]
    fn oidc_state_cookie() {
        let cfg = config("");
        let set = cfg.oidc_cookie(Some("etat"));
        assert!(set.starts_with("__Host-tranche_oidc=etat;") && set.contains("Max-Age=600") && set.contains("HttpOnly") && set.contains("Secure"), "{set}");
        assert!(cfg.oidc_state_matches(&headers(&[("Cookie", "__Host-tranche_oidc=etat")]), "etat"));
        assert!(!cfg.oidc_state_matches(&headers(&[("Cookie", "__Host-tranche_oidc=autre")]), "etat"));
        assert!(!cfg.oidc_state_matches(&HeaderMap::new(), "etat"), "navigateur qui n'a pas commencé la connexion");
        assert!(!cfg.oidc_state_matches(&headers(&[("Cookie", "tranche_oidc=etat")]), "etat"), "en HTTPS, le nom préfixé seulement");
        assert!(!cfg.oidc_state_matches(&headers(&[("Cookie", "__Host-tranche_oidc=")]), ""));
    }
}
