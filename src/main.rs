//! Tranche : le catalogue de la bibliothèque du foyer.

mod api;
mod auth;
mod bnf;
mod db;
mod headers;
#[cfg(test)]
mod http_tests;
mod import;
mod isbn;
mod libraires;
mod ocr;
mod pages;
mod push;
mod resolve;
mod series;
mod share;
mod sources;
mod wikidata;

use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

const USAGE: &str = "\
tranche <commande>

  serve                                   lance le serveur (TRANCHE_ADDR, défaut 0.0.0.0:8080)
  user-add <identifiant> <nom affiché>    déclare un compte avant sa première visite (identifiant Authelia)
  import-xlsx <fichier> --owner <nom> [--force]
                                          importe l'inventaire existant
  healthcheck                             vérifie que le serveur répond (healthcheck Docker)
  refresh-series [nom de série]           récupère les tomes à la BnF (toutes les séries suivies par défaut)
  reconcile                               range par leur titre les livres importés sans numéro de tome
  wikidata [nom de série]                 complète les tomes d'après Wikidata, sans appeler la BnF, puis range
                                          par leur titre les livres sans série
  universe <univers> <série>…             range des séries d'un même monde ensemble (Descender et Ascender)
  fetch-covers [--pace <secondes>]        cherche les couvertures manquantes (BnF, 480 px), une toutes les 30 s
                                          par défaut : la BnF bloque l'adresse IP au-delà ; le serveur le fait
                                          aussi tout seul, en tâche de fond

Les comptes viennent d'Authelia : chacun est créé à sa première visite (en-têtes Remote-User, Remote-Name,
Remote-Groups ; le groupe « admins » donne le rôle d'administrateur).

Variables : TRANCHE_DATA (défaut ./data), TRANCHE_WEB (défaut ./web), TRANCHE_GOOGLE_KEY (facultative),
TRANCHE_DEV_USER (développement local sans Authelia : tout visiteur est cet utilisateur), TRANCHE_AUTH et les
suivantes (voir le README), dont TRANCHE_TRUSTED_PROXIES (adresse de Traefik : seuls ses en-têtes Remote-* comptent).";

fn data_dir() -> PathBuf {
    std::env::var_os("TRANCHE_DATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("data"))
}

fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent(concat!("Tranche/", env!("CARGO_PKG_VERSION"), " (catalogue personnel)"))
        .timeout(std::time::Duration::from_secs(20))
        .build()?)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter(
        tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "tranche=info,tower_http=warn".into()),
    ).init();

    let args: Vec<String> = std::env::args().skip(1).collect();
    let flag = |name: &str| args.iter().any(|a| a == name);
    let option = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    let positional: Vec<&String> = {
        let mut out = Vec::new();
        let mut skip = false;
        for a in &args {
            if skip {
                skip = false;
            } else if a == "--owner" || a == "--publisher" || a == "--pace" {
                skip = true;
            } else if !a.starts_with("--") {
                out.push(a);
            }
        }
        out
    };

    // Healthcheck Docker : interroge le serveur en marche, sans ouvrir la base (l'image n'a ni curl ni wget).
    if positional.first().map(|s| s.as_str()) == Some("healthcheck") {
        let addr = std::env::var("TRANCHE_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
        let port = addr.rsplit(':').next().unwrap_or("8080");
        let res = http_client()?.get(format!("http://127.0.0.1:{port}/healthz")).send().await?;
        anyhow::ensure!(res.status().is_success(), "healthz : {}", res.status());
        return Ok(());
    }

    let data = data_dir();
    let conn = db::open(&data.join("tranche.db"))?;
    let database: db::Db = Arc::new(Mutex::new(conn));
    let resolver = resolve::Resolver { http: http_client()?, covers_dir: data.join("covers") };

    match positional.first().map(|s| s.as_str()) {
        Some("serve") => {
            for p in api::reconcile_titles(&database.lock().unwrap())? {
                tracing::info!("{p}");
            }
            serve(database, resolver).await
        }
        Some("reconcile") => {
            for p in api::reconcile_titles(&database.lock().unwrap())? {
                println!("{p}");
            }
            Ok(())
        }
        Some("user-add") => {
            let (Some(name), Some(display)) = (positional.get(1), positional.get(2)) else { bail!("{USAGE}") };
            let c = database.lock().unwrap();
            db::declare_user(&c, &name.to_lowercase(), display)?;
            println!("Compte « {display} » ({}) déclaré ; il sera complété par Authelia à sa première visite.", name.to_lowercase());
            Ok(())
        }
        Some("import-xlsx") => {
            let Some(path) = positional.get(1) else { bail!("{USAGE}") };
            let owner = option("--owner").context("--owner est obligatoire (nom d'utilisateur ou « commun »)")?.to_lowercase();
            let mut c = database.lock().unwrap();
            if owner != "commun" {
                // Le compte n'a peut-être pas encore visité Tranche : on le déclare, Authelia complétera son nom.
                let display: String = owner.chars().take(1).flat_map(char::to_uppercase).chain(owner.chars().skip(1)).collect();
                db::declare_user(&c, &owner, &display)?;
            }
            let r = import::import_xlsx(&mut c, std::path::Path::new(path), &owner, flag("--force"))?;
            println!("{} exemplaires, {} fiches, {} séries importés.", r.copies, r.editions, r.series);
            for s in r.skipped {
                println!("  attention : {s}");
            }
            Ok(())
        }
        Some("wikidata") => {
            let wanted = positional.get(1).map(|s| db::name_key(s));
            let ids: Vec<(String, String)> = {
                let c = database.lock().unwrap();
                let mut q = c.prepare("SELECT id, name FROM series WHERE deleted_at IS NULL ORDER BY name")?;
                let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<(String, String)>>>()?;
                rows.into_iter().filter(|(_, n)| wanted.as_ref().is_none_or(|w| &db::name_key(n) == w)).collect()
            };
            for (id, name) in ids {
                match series::complete_from_wikidata(&database, &resolver.http, &id).await {
                    Ok(0) => {}
                    Ok(n) => println!("{name} : {n} tome(s) ajouté(s) d'après Wikidata"),
                    Err(e) => println!("{name} : échec, {e:#}"),
                }
                match series::editions_for_bare_tomes(&database, &resolver.http, Some(&id), 100).await {
                    Ok(0) => {}
                    Ok(n) => println!("{name} : édition trouvée pour {n} tome(s)"),
                    Err(e) => println!("{name} : éditions des tomes, échec, {e:#}"),
                }
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            let c = database.lock().unwrap();
            let lone: Vec<(String, String)> = c
                .prepare(
                    "SELECT ed.id, ed.title FROM edition ed WHERE ed.deleted_at IS NULL
                       AND NOT EXISTS (SELECT 1 FROM series_entry_edition l WHERE l.edition_id = ed.id)",
                )?
                .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<_>>()?;
            for (eid, title) in lone {
                if resolve::attach_by_title(&c, &eid)?.is_some() {
                    println!("« {title} » rangé par son titre");
                }
            }
            Ok(())
        }
        Some("refresh-series") => {
            let wanted = positional.get(1).map(|s| db::name_key(s));
            let ids: Vec<(String, String)> = {
                let c = database.lock().unwrap();
                let mut q = c.prepare("SELECT id, name FROM series WHERE followed = 1 AND deleted_at IS NULL ORDER BY name")?;
                let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<(String, String)>>>()?;
                rows.into_iter().filter(|(_, n)| wanted.as_ref().is_none_or(|w| &db::name_key(n) == w)).collect()
            };
            if ids.is_empty() {
                bail!("aucune série correspondante");
            }
            for (id, name) in ids {
                match series::refresh(&database, &resolver.http, &id).await {
                    Ok(r) => println!("{name} : {} notices BnF, {} retenues, {} tomes connus (dont {} d'après Wikidata)", r.notices, r.kept, r.entries, r.wikidata),
                    Err(e) => println!("{name} : échec, {e:#}"),
                }
                // La BnF est un service public gratuit : on reste raisonnable.
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            }
            Ok(())
        }
        Some("universe") => {
            // tranche universe "Monde de Troy" "Lanfeust de Troy" "Trolls de Troy" …
            let (Some(universe), series) = (positional.get(1), &positional[2.min(positional.len())..]) else { bail!("{USAGE}") };
            anyhow::ensure!(!series.is_empty(), "indiquer au moins une série");
            let c = database.lock().unwrap();
            for name in series {
                let n = c.execute(
                    "UPDATE series SET universe = ?2, updated_at = ?3 WHERE name_key = ?1 AND deleted_at IS NULL",
                    rusqlite::params![db::name_key(name), universe, db::now_ms()],
                )?;
                println!("{name} : {}", if n == 1 { "rangée dans « ".to_string() + universe + " »" } else { "série introuvable".into() });
            }
            Ok(())
        }
        Some("fetch-covers") => {
            let pace: u64 = option("--pace").and_then(|p| p.parse().ok()).unwrap_or(30);
            let (tried, found) = resolver.fill_covers(&database, 0, std::time::Duration::from_secs(pace), usize::MAX).await?;
            println!("{found} couvertures trouvées sur {tried} éditions sans couverture.");
            Ok(())
        }
        Some("details") => {
            // Diagnostic : la fiche des libraires pour un ISBN.
            let Some(isbn) = positional.get(1) else { bail!("{USAGE}") };
            println!("{:#?}", libraires::fetch(&resolver.http, isbn).await?);
            Ok(())
        }
        Some("bnf-search") => {
            // Diagnostic : les notices telles que Tranche les comprend.
            let words: Vec<String> = positional[1..].iter().map(|s| s.to_string()).collect();
            let publishers: Vec<String> = option("--publisher").map(|p| p.split(' ').map(str::to_string).collect()).unwrap_or_default();
            for n in bnf::Client::new(resolver.http.clone()).by_title(&words.join(" "), &publishers, 50).await? {
                println!(
                    "{:?} | {} | {:?} | {:?} {:?} | ill={} lang={:?} p={:?} public={:?} type={} | série={:?}",
                    n.isbns, n.title, n.publisher, n.year, n.price_cents, n.illustrated, n.language, n.pages, n.audience, resolve::guess_type(&n),
                    n.series.as_ref().map(|s| (&s.title, &s.number, db::name_key(&s.title)))
                );
            }
            Ok(())
        }
        _ => {
            println!("{USAGE}");
            Ok(())
        }
    }
}

async fn with_db_types(db: &db::Db) -> Result<Vec<String>> {
    resolve::with_db(db, |c| resolve::guess_unknown_types(c)).await
}

async fn serve(database: db::Db, resolver: resolve::Resolver) -> Result<()> {
    let web = std::env::var_os("TRANCHE_WEB").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("web"));
    // Couvertures au compte-gouttes (TRANCHE_COVER_PACE secondes entre deux appels, 30 par défaut ; 0 désactive).
    let pace: u64 = std::env::var("TRANCHE_COVER_PACE").ok().and_then(|p| p.parse().ok()).unwrap_or(30);
    if pace > 0 {
        tokio::spawn(resolver.clone().cover_trickle(database.clone(), std::time::Duration::from_secs(pace)));
        // Fiches détaillées des libraires (résumé, format, dimensions) : un appel toutes les 6 s.
        tokio::spawn(libraires::details_trickle(database.clone(), resolver.http.clone(), std::time::Duration::from_secs(6)));
        // Prix manquants des livres possédés : une recherche par livre, une seule fois, 20 s entre deux.
        let (r, db) = (resolver.clone(), database.clone());
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            // D'abord Google (fiches incomplètes : éditeur, résumé, pages, auteurs), puis le prix à la BnF.
            match r.complete_from_google(&db, std::time::Duration::from_secs(2)).await {
                Ok(0) => {}
                Ok(n) => tracing::info!("{n} fiche(s) complétée(s) par Google Books"),
                Err(e) => tracing::warn!("fiches à compléter : {e:#}"),
            }
            match r.fill_missing_prices(&db, std::time::Duration::from_secs(20)).await {
                Ok(0) => {}
                Ok(n) => tracing::info!("{n} prix manquant(s) retrouvé(s)"),
                Err(e) => tracing::warn!("prix manquants : {e:#}"),
            }
            // Le type d'une fiche tout juste complétée (éditeur de photographie…) se déduit maintenant.
            if let Ok(v) = with_db_types(&db).await {
                v.iter().for_each(|t| tracing::info!("« {t} » : type déduit de sa collection ou de son éditeur"));
            }
        });
        // Séries jamais passées par la BnF : une toutes les 3 minutes.
        tokio::spawn(series::refresh_trickle(database.clone(), resolver.http.clone(), std::time::Duration::from_secs(180)));
    }
    match resolve::with_db(&database, |c| resolve::relink_by_title(c)).await {
        Ok(v) => v.iter().for_each(|t| tracing::info!("« {t} » : rangé sur le tome dont il porte le titre")),
        Err(e) => tracing::warn!("rangements par titre : {e:#}"),
    }
    match resolve::with_db(&database, |c| resolve::drop_publisher_collections(c)).await {
        Ok(v) => v.iter().for_each(|t| tracing::info!("« {t} » : collection d'éditeur, plus une série")),
        Err(e) => tracing::warn!("collections d'éditeur : {e:#}"),
    }
    match resolve::with_db(&database, |c| resolve::collapse_thin_ranges(c)).await {
        Ok(v) => v.iter().for_each(|t| tracing::info!("« {t} » : un seul tome, pas une intégrale")),
        Err(e) => tracing::warn!("plages minces : {e:#}"),
    }
    match resolve::with_db(&database, |c| resolve::fix_genre_titles(c)).await {
        Ok(v) => v.iter().for_each(|t| tracing::info!("« {t} » : titre qui n'était qu'un genre, remplacé")),
        Err(e) => tracing::warn!("titres de genre : {e:#}"),
    }
    match resolve::with_db(&database, |c| resolve::number_first_volume(c)).await {
        Ok(v) => v.iter().for_each(|t| tracing::info!("« {t} » : sans numéro, devient le T.1 de sa série")),
        Err(e) => tracing::warn!("premiers tomes sans numéro : {e:#}"),
    }
    match resolve::with_db(&database, |c| resolve::attach_lone(c)).await {
        Ok(v) => v.iter().for_each(|t| tracing::info!("« {t} » : rangé dans sa série par son titre")),
        Err(e) => tracing::warn!("livres seuls rangés par leur titre : {e:#}"),
    }
    match resolve::with_db(&database, |c| resolve::guess_unknown_types(c)).await {
        Ok(v) => v.iter().for_each(|t| tracing::info!("« {t} » : type déduit de sa collection ou de son éditeur")),
        Err(e) => tracing::warn!("types inconnus : {e:#}"),
    }
    match resolve::with_db(&database, |c| resolve::align_all_types(c)).await {
        Ok(v) => v.iter().for_each(|t| tracing::info!("« {t} » : type aligné sur sa série")),
        Err(e) => tracing::warn!("types alignés sur les séries : {e:#}"),
    }
    match resolve::with_db(&database, |c| resolve::align_series_types(c)).await {
        Ok(v) => v.iter().for_each(|t| tracing::info!("série « {t} » : type aligné sur ses livres")),
        Err(e) => tracing::warn!("types des séries : {e:#}"),
    }
    // Notifications « nouveau tome » : clé du serveur gardée dans les données ; un passage toutes les 10 minutes.
    let vapid = std::sync::Arc::new(push::Vapid::load_or_create(&data_dir())?);
    if pace > 0 {
        let (db, http, v) = (database.clone(), resolver.http.clone(), vapid.clone());
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(120)).await;
                match push::notify_new_tomes(&db, &http, &v).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!("{n} notification(s) de nouveau tome envoyée(s)"),
                    Err(e) => tracing::warn!("notifications : {e:#}"),
                }
                match push::notify_overdue_loans(&db, &http, &v).await {
                    Ok(0) => {}
                    Ok(n) => tracing::info!("{n} rappel(s) de prêt envoyé(s)"),
                    Err(e) => tracing::warn!("rappels de prêt : {e:#}"),
                }
                tokio::time::sleep(std::time::Duration::from_secs(480)).await;
            }
        });
    }
    let auth_cfg = std::sync::Arc::new(auth::Config::from_env()?);
    tracing::info!("connexion : mode {}", auth_cfg.mode_name());
    match (&auth_cfg.mode, auth_cfg.trusted_proxies.is_empty()) {
        (auth::Mode::Oidc, true) => tracing::info!("rôle relu à la connexion seulement : TRANCHE_TRUSTED_PROXIES (adresse de Traefik) le fait suivre les groupes d'Authelia à chaque requête"),
        (auth::Mode::Proxy, true) => tracing::warn!("mode proxy sans TRANCHE_TRUSTED_PROXIES : les en-têtes Remote-* sont crus d'où qu'ils viennent"),
        (_, false) => tracing::info!("mandataires de confiance : {} adresse(s) ou réseau(x)", auth_cfg.trusted_proxies.len()),
        _ => {}
    }
    let state = api::AppState { db: database, resolver, vapid, auth: auth_cfg, oidc: Default::default() };
    let app = api::app(state, web).layer(tower_http::trace::TraceLayer::new_for_http());
    let addr = std::env::var("TRANCHE_ADDR").unwrap_or_else(|_| "0.0.0.0:8080".into());
    let listener = tokio::net::TcpListener::bind(&addr).await?;
    tracing::info!("Tranche écoute sur http://{addr}");
    // L'adresse source de chaque connexion (ConnectInfo) dit si la requête vient du mandataire de confiance.
    axum::serve(listener, app.into_make_service_with_connect_info::<std::net::SocketAddr>()).await?;
    Ok(())
}
