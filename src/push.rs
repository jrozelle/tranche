//! Notifications Web Push (« le nouveau tome de ta série est sorti »), sans service tiers ni OpenSSL :
//! chiffrement du message selon RFC 8291 (aes128gcm) et identification du serveur selon RFC 8292 (VAPID).
//! Sur iPhone, il faut l'application ajoutée à l'écran d'accueil (iOS 16.4 et plus).

use crate::{db, resolve};
use aes_gcm::{aead::Aead, Aes128Gcm, KeyInit, Nonce};
use anyhow::{anyhow, Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use hkdf::Hkdf;
use p256::{
    ecdsa::{signature::Signer, Signature, SigningKey},
    elliptic_curve::sec1::ToEncodedPoint,
    PublicKey, SecretKey,
};
use rand_core::{OsRng, RngCore};
use rusqlite::Connection;
use serde_json::{json, Value};
use sha2::Sha256;
use std::path::Path;

/// Clé du serveur (VAPID), créée au premier usage et gardée dans le dossier des données.
pub struct Vapid {
    key: SigningKey,
}

impl Vapid {
    pub fn load_or_create(data_dir: &Path) -> Result<Self> {
        let path = data_dir.join("vapid.key");
        let secret = match std::fs::read_to_string(&path) {
            Ok(s) => SecretKey::from_slice(&B64.decode(s.trim())?).context("vapid.key illisible")?,
            Err(_) => {
                let k = SecretKey::random(&mut OsRng);
                // Clé privée : lisible par le seul compte du serveur.
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?.write_all(B64.encode(k.to_bytes()).as_bytes())?;
                k
            }
        };
        Ok(Self { key: SigningKey::from(secret) })
    }

    /// Clé publique (point non compressé, base64url) : l'`applicationServerKey` de l'abonnement.
    pub fn public_key(&self) -> String {
        B64.encode(self.key.verifying_key().to_encoded_point(false).as_bytes())
    }

    /// En-tête Authorization pour un service de push : jeton ES256 limité à son origine, valable 12 h.
    fn authorization(&self, endpoint: &str, subject: &str) -> Result<String> {
        let url = reqwest::Url::parse(endpoint)?;
        let aud = format!("{}://{}", url.scheme(), url.host_str().ok_or_else(|| anyhow!("adresse de push sans hôte"))?);
        let exp = db::now_ms() / 1000 + 12 * 3600;
        let header = B64.encode(br#"{"typ":"JWT","alg":"ES256"}"#);
        let claims = B64.encode(serde_json::to_vec(&json!({ "aud": aud, "exp": exp, "sub": subject }))?);
        let signing_input = format!("{header}.{claims}");
        let sig: Signature = self.key.sign(signing_input.as_bytes());
        Ok(format!("vapid t={signing_input}.{}, k={}", B64.encode(sig.to_bytes()), self.public_key()))
    }
}

/// Message chiffré pour un abonnement (clé publique p256dh et secret auth du navigateur), RFC 8291.
pub fn encrypt(payload: &[u8], p256dh: &str, auth: &str) -> Result<Vec<u8>> {
    let mut salt = [0u8; 16];
    OsRng.fill_bytes(&mut salt);
    encrypt_with(payload, p256dh, auth, &SecretKey::random(&mut OsRng), salt)
}

fn encrypt_with(payload: &[u8], p256dh: &str, auth: &str, as_secret: &SecretKey, salt: [u8; 16]) -> Result<Vec<u8>> {
    let ua_bytes = B64.decode(p256dh.trim_end_matches('='))?;
    let ua_public = PublicKey::from_sec1_bytes(&ua_bytes).context("clé p256dh invalide")?;
    let auth_secret = B64.decode(auth.trim_end_matches('='))?;
    let as_public = as_secret.public_key().to_encoded_point(false);

    let shared = p256::ecdh::diffie_hellman(as_secret.to_nonzero_scalar(), ua_public.as_affine());
    let mut key_info = b"WebPush: info\0".to_vec();
    key_info.extend_from_slice(&ua_bytes);
    key_info.extend_from_slice(as_public.as_bytes());
    let mut ikm = [0u8; 32];
    Hkdf::<Sha256>::new(Some(&auth_secret), &shared.raw_secret_bytes()[..])
        .expand(&key_info, &mut ikm)
        .map_err(|_| anyhow!("HKDF"))?;
    let hk = Hkdf::<Sha256>::new(Some(&salt), &ikm);
    let (mut cek, mut nonce) = ([0u8; 16], [0u8; 12]);
    hk.expand(b"Content-Encoding: aes128gcm\0", &mut cek).map_err(|_| anyhow!("HKDF"))?;
    hk.expand(b"Content-Encoding: nonce\0", &mut nonce).map_err(|_| anyhow!("HKDF"))?;

    let mut plain = payload.to_vec();
    plain.push(2); // dernier (et seul) enregistrement, sans bourrage
    let cipher = Aes128Gcm::new_from_slice(&cek)?.encrypt(&Nonce::from(nonce), plain.as_slice()).map_err(|_| anyhow!("AES-GCM"))?;

    let mut body = salt.to_vec();
    body.extend_from_slice(&4096u32.to_be_bytes());
    body.push(as_public.as_bytes().len() as u8);
    body.extend_from_slice(as_public.as_bytes());
    body.extend_from_slice(&cipher);
    Ok(body)
}

pub enum Sent {
    Ok,
    /// Abonnement expiré ou retiré par le navigateur : à oublier.
    Gone,
}

/// Services de push des navigateurs, seules adresses que le serveur contacte : Chrome et ses dérivés (FCM,
/// `fcm.googleapis.com/fcm/send/…` ou `/wp/…`), Firefox (Mozilla autopush), Safari macOS et iOS (`web.push.apple.com` ;
/// Apple demande d'autoriser `*.push.apple.com`), Edge (WNS, `wns2-….notify.windows.com`).
const PUSH_HOSTS: &[&str] = &["fcm.googleapis.com", "updates.push.services.mozilla.com"];
const PUSH_HOST_SUFFIXES: &[&str] = &[".push.apple.com", ".notify.windows.com"];

/// Adresse d'abonnement acceptable : https, port par défaut, sans identifiants, sur un service de push connu
/// (jamais une IP littérale). Sans cela, n'importe quel compte ferait contacter au serveur l'adresse de son choix.
pub fn endpoint_allowed(endpoint: &str) -> bool {
    if endpoint.len() > 2048 {
        return false;
    }
    let Ok(url) = reqwest::Url::parse(endpoint) else { return false };
    if url.scheme() != "https" || !url.username().is_empty() || url.password().is_some() || url.port().is_some_and(|p| p != 443) {
        return false;
    }
    let Some(host) = url.host_str() else { return false };
    if host.starts_with('[') || host.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    let host = host.to_ascii_lowercase();
    PUSH_HOSTS.contains(&host.as_str()) || PUSH_HOST_SUFFIXES.iter().any(|s| host.ends_with(s) && host.len() > s.len())
}

pub async fn send(http: &reqwest::Client, vapid: &Vapid, sub: &Subscription, payload: &Value) -> Result<Sent> {
    // Garde-fou pour les abonnements enregistrés avant la liste des services connus.
    anyhow::ensure!(endpoint_allowed(&sub.endpoint), "adresse de push hors des services connus");
    let body = encrypt(&serde_json::to_vec(payload)?, &sub.p256dh, &sub.auth)?;
    let res = http
        .post(&sub.endpoint)
        .header("Authorization", vapid.authorization(&sub.endpoint, &sub.origin)?)
        .header("Content-Encoding", "aes128gcm")
        .header("Content-Type", "application/octet-stream")
        .header("TTL", "86400")
        .header("Urgency", "normal")
        .body(body)
        .send()
        .await
        // L'adresse est le jeton de l'abonnement : ni dans les journaux, ni ailleurs.
        .map_err(|e| e.without_url())?;
    match res.status().as_u16() {
        200..=299 => Ok(Sent::Ok),
        404 | 410 => Ok(Sent::Gone),
        s => Err(anyhow!("service de push : HTTP {s} {}", res.text().await.unwrap_or_default().chars().take(200).collect::<String>())),
    }
}

pub struct Subscription {
    pub user: String,
    pub endpoint: String,
    pub p256dh: String,
    pub auth: String,
    /// Adresse du site (https://…), donnée comme « sub » du jeton VAPID.
    pub origin: String,
}

pub fn subscriptions(c: &Connection, user: Option<&str>) -> Result<Vec<Subscription>> {
    let mut q = c.prepare(
        "SELECT user, endpoint, p256dh, auth, origin FROM push_sub WHERE deleted_at IS NULL AND (?1 IS NULL OR user = ?1)",
    )?;
    let rows = q
        .query_map([user], |r| {
            Ok(Subscription { user: r.get(0)?, endpoint: r.get(1)?, p256dh: r.get(2)?, auth: r.get(3)?, origin: r.get(4)? })
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

pub fn subscribe(c: &Connection, user: &str, endpoint: &str, p256dh: &str, auth: &str, origin: &str) -> Result<()> {
    if !endpoint_allowed(endpoint) {
        return Err(crate::auth::refused("adresse de push refusée : seuls les services de notification des navigateurs sont acceptés"));
    }
    // La clé doit être un vrai point P-256 : un abonnement inutilisable serait refusé à chaque envoi.
    PublicKey::from_sec1_bytes(&B64.decode(p256dh.trim_end_matches('='))?).context("clé p256dh invalide")?;
    anyhow::ensure!(B64.decode(auth.trim_end_matches('='))?.len() == 16, "secret auth invalide");
    let now = db::now_ms();
    c.execute(
        "INSERT INTO push_sub (id, user, endpoint, p256dh, auth, origin, created_at, updated_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         ON CONFLICT (endpoint) DO UPDATE SET user = excluded.user, p256dh = excluded.p256dh, auth = excluded.auth,
           origin = excluded.origin, updated_at = excluded.updated_at, deleted_at = NULL",
        rusqlite::params![db::new_id(), user, endpoint, p256dh, auth, origin, now],
    )?;
    Ok(())
}

pub fn unsubscribe(c: &Connection, endpoint: &str) -> Result<()> {
    c.execute("UPDATE push_sub SET deleted_at = ?2, updated_at = ?2 WHERE endpoint = ?1 AND deleted_at IS NULL", rusqlite::params![endpoint, db::now_ms()])?;
    Ok(())
}

/// Désabonnement demandé par une personne : seulement ses propres appareils.
pub fn unsubscribe_own(c: &Connection, user: &str, endpoint: &str) -> Result<()> {
    c.execute(
        "UPDATE push_sub SET deleted_at = ?3, updated_at = ?3 WHERE endpoint = ?1 AND user = ?2 AND deleted_at IS NULL",
        rusqlite::params![endpoint, user, db::now_ms()],
    )?;
    Ok(())
}

/// Nouveaux tomes à annoncer : (utilisateur, tome, série, numéro, titre). Comme l'étagère de la Bibliothèque : un tome
/// découvert depuis moins de 90 jours ou sorti (date précise) depuis moins de 90 jours, que personne n'a, dans une
/// série dont l'utilisateur possède des tomes et les a tous lus. Une fois par personne et par tome.
/// (utilisateur, tome, id de série, série, numéro, titre).
pub type Due = (String, String, String, String, String, Option<String>);

pub fn due(c: &Connection) -> Result<Vec<Due>> {
    let now = db::now_ms();
    let since = now - 90 * 24 * 3600 * 1000;
    let today: String = c.query_row("SELECT date('now')", [], |r| r.get(0))?;
    let year: String = c.query_row("SELECT strftime('%Y', 'now')", [], |r| r.get(0))?;
    let mut q = c.prepare(
        "SELECT u.name, e.id, s.id, s.name, e.number, e.title
           FROM series_entry e
           JOIN series s ON s.id = e.series_id AND s.deleted_at IS NULL AND COALESCE(s.collect, '') <> 'integrales'
           JOIN user u ON u.deleted_at IS NULL
          WHERE e.deleted_at IS NULL AND e.out_of_numbering = 0
            AND (e.discovered_at > ?1
                 OR (length(e.published) >= 10 AND substr(e.published, 1, 10) <= ?2 AND julianday(substr(e.published, 1, 10)) >= julianday(?2) - 90))
            AND (e.published IS NULL OR (length(e.published) >= 10 AND substr(e.published, 1, 10) <= ?2) OR (length(e.published) < 10 AND substr(e.published, 1, 4) <= ?3))
            -- personne ne l'a
            AND NOT EXISTS (SELECT 1 FROM series_entry_edition l JOIN copy k ON k.edition_id = l.edition_id AND k.deleted_at IS NULL
                             WHERE l.entry_id = e.id AND l.deleted_at IS NULL)
            -- déjà annoncé à cette personne
            AND NOT EXISTS (SELECT 1 FROM push_sent p WHERE p.user = u.name AND p.entry_id = e.id)
            -- elle a des tomes de la série…
            AND EXISTS (SELECT 1 FROM series_entry o JOIN series_entry_edition l ON l.entry_id = o.id AND l.deleted_at IS NULL
                          JOIN copy k ON k.edition_id = l.edition_id AND k.deleted_at IS NULL AND k.owner = u.name
                         WHERE o.series_id = s.id AND o.deleted_at IS NULL AND o.out_of_numbering = 0)
            -- … et les a tous lus (dans cette édition ou une autre du même tome, intégrale comprise)
            AND NOT EXISTS (SELECT 1 FROM series_entry o JOIN series_entry_edition l ON l.entry_id = o.id AND l.deleted_at IS NULL
                              JOIN copy k ON k.edition_id = l.edition_id AND k.deleted_at IS NULL AND k.owner = u.name
                             WHERE o.series_id = s.id AND o.deleted_at IS NULL AND o.out_of_numbering = 0
                               AND NOT EXISTS (SELECT 1 FROM series_entry_edition l2 JOIN read_mark m ON m.edition_id = l2.edition_id
                                                 AND m.user = u.name AND m.deleted_at IS NULL
                                                WHERE l2.entry_id = o.id AND l2.deleted_at IS NULL))",
    )?;
    let rows = q
        .query_map(rusqlite::params![since, today, year], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)))?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Envoie les annonces dues aux personnes abonnées ; une annonce est retenue même sans abonnement (pas de rafale
/// le jour où l'on s'abonne). Renvoie le nombre de notifications parties.
pub async fn notify_new_tomes(database: &db::Db, http: &reqwest::Client, vapid: &Vapid) -> Result<usize> {
    let due = resolve::with_db(database, |c| due(c)).await?;
    let mut sent = 0;
    for (user, entry, sid, series, number, title) in due {
        let u = user.clone();
        let subs = resolve::with_db(database, move |c| subscriptions(c, Some(&u))).await?;
        let payload = json!({
            "title": format!("Nouveau tome : {series} T.{number}"),
            "body": title.clone().unwrap_or_else(|| "Il est sorti, et vous avez lu toute la série.".into()),
            "url": format!("/#serie/{sid}"),
            "tag": format!("tome-{entry}"),
        });
        for sub in &subs {
            match send(http, vapid, sub, &payload).await {
                Ok(Sent::Ok) => sent += 1,
                Ok(Sent::Gone) => {
                    let e = sub.endpoint.clone();
                    resolve::with_db(database, move |c| unsubscribe(c, &e)).await?;
                }
                Err(e) => tracing::warn!("notification à {} : {e:#}", sub.user),
            }
        }
        let (u, e) = (user.clone(), entry.clone());
        resolve::with_db(database, move |c| {
            c.execute("INSERT OR IGNORE INTO push_sent (user, entry_id, sent_at) VALUES (?1, ?2, ?3)", rusqlite::params![u, e, db::now_ms()])?;
            Ok(())
        })
        .await?;
    }
    Ok(sent)
}

/// Prêts dont la date de retour est passée : un rappel au propriétaire du livre, une seule fois.
pub async fn notify_overdue_loans(database: &db::Db, http: &reqwest::Client, vapid: &Vapid) -> Result<usize> {
    let due: Vec<(String, String, String, String, String)> = resolve::with_db(database, |c| {
        let mut q = c.prepare(
            "SELECT l.id, k.owner, l.borrower, l.due_at, e.title FROM loan l
               JOIN copy k ON k.id = l.copy_id AND k.deleted_at IS NULL JOIN edition e ON e.id = k.edition_id
              WHERE l.deleted_at IS NULL AND l.returned_at IS NULL AND l.reminded_at IS NULL
                AND l.due_at IS NOT NULL AND l.due_at < date('now')",
        )?;
        Ok(q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<rusqlite::Result<_>>()?)
    })
    .await?;
    let mut sent = 0;
    for (loan, owner, borrower, due_at, title) in due {
        let o = owner.clone();
        let subs = resolve::with_db(database, move |c| subscriptions(c, Some(&o))).await?;
        let payload = json!({
            "title": format!("Retour attendu : {title}"),
            "body": format!("Prêté à {borrower}, à rendre le {due_at}."),
            "url": "/#/collection",
            "tag": format!("pret-{loan}"),
        });
        for sub in &subs {
            match send(http, vapid, sub, &payload).await {
                Ok(Sent::Ok) => sent += 1,
                Ok(Sent::Gone) => {
                    let e = sub.endpoint.clone();
                    resolve::with_db(database, move |c| unsubscribe(c, &e)).await?;
                }
                Err(e) => tracing::warn!("rappel de prêt à {owner} : {e:#}"),
            }
        }
        resolve::with_db(database, move |c| {
            c.execute("UPDATE loan SET reminded_at = ?2 WHERE id = ?1", rusqlite::params![loan, db::now_ms()])?;
            Ok(())
        })
        .await?;
    }
    Ok(sent)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Vecteur de l'annexe A de la RFC 8291.
    #[test]
    fn rfc8291_vector() {
        let as_secret = SecretKey::from_slice(&B64.decode("yfWPiYE-n46HLnH0KqZOF1fJJU3MYrct3AELtAQ-oRw").unwrap()).unwrap();
        let salt: [u8; 16] = B64.decode("DGv6ra1nlYgDCS1FRnbzlw").unwrap().try_into().unwrap();
        let body = encrypt_with(
            b"When I grow up, I want to be a watermelon",
            "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4",
            "BTBZMqHH6r4Tts7J_aSIgg",
            &as_secret,
            salt,
        )
        .unwrap();
        assert_eq!(
            B64.encode(body),
            "DGv6ra1nlYgDCS1FRnbzlwAAEABBBP4z9KsN6nGRTbVYI_c7VJSPQTBtkgcy27mlmlMoZIIgDll6e3vCYLocInmYWAmS6TlzAC8wEqKK6PBru3jl7A_yl95bQpu6cVPTpK4Mqgkf1CXztLVBSt2Ks3oZwbuwXPXLWyouBWLVWGNWQexSgSxsj_Qulcy4a-fN"
        );
    }

    /// Annoncé à qui a lu tous ses tomes de la série, une seule fois ; pas à qui n'a rien lu ni rien.
    #[test]
    fn due_only_when_series_read() {
        let c = db::open(Path::new(":memory:")).unwrap();
        db::declare_user(&c, "alice", "Alice").unwrap();
        db::declare_user(&c, "bob", "Bob").unwrap();
        let s = db::ensure_series(&c, "Série A", "bd").unwrap();
        let t1 = db::ensure_entry(&c, &s, Some("1"), Some("Un"), false).unwrap();
        let ed = db::new_id();
        c.execute("INSERT INTO edition (id, title, created_at, updated_at) VALUES (?1, 'Un', 0, 0)", [&ed]).unwrap();
        db::link_entry_edition(&c, &t1, &ed).unwrap();
        c.execute("INSERT INTO copy (id, edition_id, owner, status, created_at, updated_at) VALUES ('k', ?1, 'alice', 'possede', 0, 0)", [&ed]).unwrap();
        let t2 = db::ensure_entry(&c, &s, Some("2"), Some("Deux"), false).unwrap();
        c.execute("UPDATE series_entry SET discovered_at = ?2 WHERE id = ?1", rusqlite::params![t2, db::now_ms()]).unwrap();
        assert!(due(&c).unwrap().is_empty(), "T.1 pas lu");
        c.execute("INSERT INTO read_mark (id, user, edition_id, read_at, created_at, updated_at) VALUES ('m', 'alice', ?1, 0, 0, 0)", [&ed]).unwrap();
        let d = due(&c).unwrap();
        assert_eq!(d.len(), 1);
        assert_eq!((d[0].0.as_str(), d[0].1.as_str()), ("alice", t2.as_str()));
        c.execute("INSERT INTO push_sent (user, entry_id, sent_at) VALUES ('alice', ?1, 0)", [&t2]).unwrap();
        assert!(due(&c).unwrap().is_empty(), "une seule fois");
        // Tome annoncé pour plus tard : pas encore.
        let t3 = db::ensure_entry(&c, &s, Some("3"), None, false).unwrap();
        c.execute("UPDATE series_entry SET published = '2999-01-01', discovered_at = ?2 WHERE id = ?1", rusqlite::params![t3, db::now_ms()]).unwrap();
        assert!(due(&c).unwrap().is_empty());
    }

    /// Seuls les services de push des navigateurs : jamais une adresse choisie par l'utilisateur (SSRF).
    #[test]
    fn endpoint_only_browser_push_services() {
        for ok in [
            "https://fcm.googleapis.com/fcm/send/dGVzdA:APA91bH",
            "https://fcm.googleapis.com/wp/dGVzdA",
            "https://updates.push.services.mozilla.com/wpush/v2/gAAAAABk",
            "https://web.push.apple.com/QGxN9c0bUjFOsWmrZoUIfx3e",
            "https://WEB.push.apple.com:443/abc",
            "https://wns2-par02p.notify.windows.com/w/?token=BQYAAAB",
        ] {
            assert!(endpoint_allowed(ok), "{ok}");
        }
        for bad in [
            "http://fcm.googleapis.com/fcm/send/x",
            "https://127.0.0.1/x",
            "https://[::1]/x",
            "https://0x7f.1/x",
            "https://localhost/x",
            "https://tranche.lan/x",
            "https://fcm.googleapis.com:8443/x",
            "https://user:pw@fcm.googleapis.com/x",
            "https://fcm.googleapis.com.evil.example/x",
            "https://fcm.googleapis.com@evil.example/x",
            "https://evil.example#@fcm.googleapis.com/x",
            "https://evilpush.apple.com/x",
            "https://push.apple.com.evil.example/x",
            "https://notify.windows.com/x",
            "https://googleapis.com/x",
            "ftp://web.push.apple.com/x",
            "pas une adresse",
        ] {
            assert!(!endpoint_allowed(bad), "{bad}");
        }
    }

    /// L'abonnement refuse une adresse inconnue (400, pas d'écriture), et chacun ne retire que ses appareils.
    #[test]
    fn subscribe_refuses_unknown_endpoint() {
        let c = db::open(Path::new(":memory:")).unwrap();
        let key = "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4";
        let auth = "BTBZMqHH6r4Tts7J_aSIgg";
        let err = subscribe(&c, "alice", "https://127.0.0.1:18099/", key, auth, "https://t.example").unwrap_err();
        assert!(err.downcast_ref::<crate::auth::Refused>().is_some(), "refus attendu, pas une erreur du serveur");
        assert!(subscriptions(&c, None).unwrap().is_empty());
        let ep = "https://web.push.apple.com/abc";
        subscribe(&c, "alice", ep, key, auth, "https://t.example").unwrap();
        unsubscribe_own(&c, "bob", ep).unwrap();
        assert_eq!(subscriptions(&c, Some("alice")).unwrap().len(), 1, "bob ne désabonne pas alice");
        unsubscribe_own(&c, "alice", ep).unwrap();
        assert!(subscriptions(&c, Some("alice")).unwrap().is_empty());
    }

    /// Un abonnement ancien hors liste n'est jamais contacté.
    #[tokio::test]
    async fn send_refuses_unknown_endpoint() {
        let dir = std::env::temp_dir().join(format!("tranche-vapid-{}", db::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let v = Vapid::load_or_create(&dir).unwrap();
        let sub = Subscription {
            user: "alice".into(),
            endpoint: "https://127.0.0.1:9/".into(),
            p256dh: "BCVxsr7N_eNgVRqvHtD0zTZsEc6-VV-JvLexhqUzORcxaOzi6-AYWXvTBHm4bjyPjs7Vd8pZGH6SRpkNtoIAiw4".into(),
            auth: "BTBZMqHH6r4Tts7J_aSIgg".into(),
            origin: "https://t.example".into(),
        };
        let err = send(&reqwest::Client::new(), &v, &sub, &json!({})).await.err().unwrap();
        assert!(format!("{err:#}").contains("services connus"), "{err:#}");
        std::fs::remove_dir_all(dir).ok();
    }

    /// Le jeton VAPID se vérifie avec la clé publique annoncée.
    #[test]
    fn vapid_token_verifies() {
        use p256::ecdsa::{signature::Verifier, VerifyingKey};
        let dir = std::env::temp_dir().join(format!("tranche-vapid-{}", db::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let v = Vapid::load_or_create(&dir).unwrap();
        assert_eq!(Vapid::load_or_create(&dir).unwrap().public_key(), v.public_key(), "clé gardée");
        let h = v.authorization("https://web.push.apple.com/abc", "https://exemple.org").unwrap();
        let t = h.strip_prefix("vapid t=").unwrap().split(", k=").next().unwrap();
        let (input, sig) = t.rsplit_once('.').unwrap();
        let claims: Value = serde_json::from_slice(&B64.decode(input.split('.').nth(1).unwrap()).unwrap()).unwrap();
        assert_eq!(claims["aud"], "https://web.push.apple.com");
        let vk = VerifyingKey::from_sec1_bytes(&B64.decode(v.public_key()).unwrap()).unwrap();
        vk.verify(input.as_bytes(), &Signature::from_slice(&B64.decode(sig).unwrap()).unwrap()).unwrap();
        std::fs::remove_dir_all(dir).ok();
    }
}
