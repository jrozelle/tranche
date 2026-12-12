//! Connexion et rôles.
//!
//! Trois modes, choisis par `TRANCHE_AUTH` :
//! - `proxy` (défaut) : un mandataire d'authentification (Authelia derrière Traefik) ajoute `Remote-User`,
//!   `Remote-Name` et `Remote-Groups` ; Tranche leur fait confiance (aucun port publié).
//! - `local` : comptes intégrés, mot de passe Argon2id, session par cookie ; le premier compte créé est
//!   administrateur, les suivants arrivent par une invitation.
//! - `oidc` : n'importe quel fournisseur OpenID Connect (Authelia, Authentik, Keycloak…) ; code d'autorisation
//!   avec PKCE, identité lue à l'endpoint userinfo.
//!
//! Rôles : `admin` (tout, dont les membres), `member` (le catalogue et ses livres), `lecteur` (consulter, ses
//! lectures et ses envies). Les membres sans compte (enfants) n'ont pas de connexion.

use crate::db;
use anyhow::{anyhow, Context, Result};
use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use rand_core::{OsRng, RngCore};
use rusqlite::{Connection, OptionalExtension};
use serde_json::Value;
use sha2::{Digest, Sha256};

pub const COOKIE: &str = "tranche_session";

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
/// Une session dure 90 jours et se prolonge à l'usage (on se connecte une fois par appareil).
pub const SESSION_DAYS: i64 = 90;

#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    Proxy,
    Local,
    Oidc,
}

#[derive(Clone, Debug)]
pub struct Oidc {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    /// Adresse publique de Tranche (https://tranche.exemple.org) : le retour est `{public_url}/auth/callback`.
    pub public_url: String,
    /// Groupe qui donne le rôle admin, et groupes autorisés (vide : tous ceux que le fournisseur laisse passer).
    pub admin_group: String,
    pub allowed_groups: Vec<String>,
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
                issuer: var("TRANCHE_OIDC_ISSUER").context("TRANCHE_OIDC_ISSUER manquant")?.trim_end_matches('/').to_string(),
                client_id: var("TRANCHE_OIDC_CLIENT_ID").context("TRANCHE_OIDC_CLIENT_ID manquant")?,
                client_secret: var("TRANCHE_OIDC_CLIENT_SECRET").context("TRANCHE_OIDC_CLIENT_SECRET manquant")?,
                public_url: var("TRANCHE_PUBLIC_URL").context("TRANCHE_PUBLIC_URL manquant")?.trim_end_matches('/').to_string(),
                admin_group: admin_group.clone(),
                allowed_groups: var("TRANCHE_OIDC_ALLOWED_GROUPS")
                    .map(|g| g.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect())
                    .unwrap_or_default(),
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
        })
    }

    pub fn mode_name(&self) -> &'static str {
        match self.mode {
            Mode::Proxy => "proxy",
            Mode::Local => "local",
            Mode::Oidc => "oidc",
        }
    }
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
    c.execute(
        "INSERT INTO session (token_hash, user, created_at, expires_at, user_agent) VALUES (?1, ?2, ?3, ?4, ?5)",
        rusqlite::params![hash, user, now, now + SESSION_DAYS * 86_400_000, agent.chars().take(120).collect::<String>()],
    )?;
    c.execute("UPDATE user SET last_login_at = ?2 WHERE name = ?1", rusqlite::params![user, now])?;
    Ok(token)
}

/// Personne de la session (et son rôle), si elle est valide ; prolonge la session au passage (une fois par jour).
pub fn session_user(c: &Connection, token: &str) -> Result<Option<(String, String)>> {
    let now = db::now_ms();
    let hash = token_hash(token);
    let row: Option<(String, i64, String)> = c
        .query_row(
            "SELECT s.user, s.expires_at, u.role FROM session s JOIN user u ON u.name = s.user AND u.deleted_at IS NULL
              WHERE s.token_hash = ?1",
            [&hash],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((user, expires, role)) = row else { return Ok(None) };
    if expires < now {
        c.execute("DELETE FROM session WHERE token_hash = ?1", [&hash])?;
        return Ok(None);
    }
    let renewed = now + SESSION_DAYS * 86_400_000;
    if renewed - expires > 86_400_000 {
        c.execute("UPDATE session SET expires_at = ?2 WHERE token_hash = ?1", rusqlite::params![hash, renewed])?;
    }
    Ok(Some((user, role)))
}

pub fn end_session(c: &Connection, token: &str) -> Result<()> {
    c.execute("DELETE FROM session WHERE token_hash = ?1", [token_hash(token)])?;
    Ok(())
}

/// Valeur de l'en-tête Set-Cookie (vide = effacer).
pub fn cookie_header(token: Option<&str>, secure: bool) -> String {
    let sec = if secure { "; Secure" } else { "" };
    match token {
        Some(t) => format!("{COOKIE}={t}; Path=/; HttpOnly; SameSite=Lax; Max-Age={}{sec}", SESSION_DAYS * 86_400),
        None => format!("{COOKIE}=; Path=/; HttpOnly; SameSite=Lax; Max-Age=0{sec}"),
    }
}

pub fn cookie_value(cookies: &str) -> Option<String> {
    cookies.split(';').map(str::trim).find_map(|kv| kv.strip_prefix(&format!("{COOKIE}="))).map(str::to_string).filter(|v| !v.is_empty())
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
}

pub async fn discover(http: &reqwest::Client, issuer: &str) -> Result<Endpoints> {
    let v: Value = http.get(format!("{issuer}/.well-known/openid-configuration")).send().await?.error_for_status()?.json().await?;
    let get = |k: &str| v[k].as_str().map(str::to_string).ok_or_else(|| anyhow!("découverte OIDC : {k} manquant"));
    Ok(Endpoints { authorization: get("authorization_endpoint")?, token: get("token_endpoint")?, userinfo: get("userinfo_endpoint")? })
}

/// Début de connexion : état et vérificateur PKCE gardés en base (dix minutes), adresse du fournisseur.
pub fn oidc_start(c: &Connection, cfg: &Oidc, authorization: &str, next: &str) -> Result<String> {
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
    Ok(url.to_string())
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
    let info: Value = http.get(&ep.userinfo).bearer_auth(access).send().await?.error_for_status()?.json().await?;
    let sub = info["sub"].as_str().ok_or_else(|| anyhow!("identité sans « sub »"))?.to_string();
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
    if !cfg.allowed_groups.is_empty() {
        anyhow::ensure!(groups.iter().any(|g| cfg.allowed_groups.contains(g)), "votre compte n'a pas accès à Tranche");
    }
    // Un compte déjà lié à une identité du fournisseur (sub) ne se laisse pas prendre par une autre qui aurait le même
    // identifiant (compte recréé, renommé…) ; un membre sans compte, lui, devient ce compte au premier passage.
    let linked: Option<Option<String>> = c.query_row("SELECT oidc_sub FROM user WHERE name = ?1", [name], |r| r.get(0)).optional()?;
    if let Some(Some(known)) = linked {
        anyhow::ensure!(known == sub, "ce compte est déjà lié à une autre identité du fournisseur");
    }
    let admin = groups.iter().any(|g| *g == cfg.admin_group);
    let now = db::now_ms();
    c.execute(
        "INSERT INTO user (id, name, display, role, oidc_sub, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?6)
         ON CONFLICT (name) DO UPDATE SET display = excluded.display, oidc_sub = excluded.oidc_sub, deleted_at = NULL,
           role = CASE WHEN ?7 THEN 'admin' WHEN user.role = 'admin' THEN 'member' ELSE user.role END, updated_at = excluded.updated_at",
        rusqlite::params![db::new_id(), name, display, if admin { "admin" } else { "member" }, sub, now, admin],
    )?;
    Ok(name.to_string())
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
            if matches!(kind, "set_read" | "set_reading" | "set_wish" | "scan" | "basket") && own {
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
        let start = oidc_start(&c, &cfg, "https://auth/authorize", "/#/acheter").unwrap();
        assert!(start.contains("code_challenge_method=S256") && start.contains("redirect_uri=https%3A%2F%2Ftranche%2Fauth%2Fcallback"));
        let state = reqwest::Url::parse(&start).unwrap().query_pairs().find(|(k, _)| k == "state").unwrap().1.to_string();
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
}
