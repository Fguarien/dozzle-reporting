//! dozzle-reporting — port Rust de l'appli TypeScript (`10-stacks/dozzle-reporting/src`, ticket 4216).
//!
//! PHASE 1 (squelette) : le binaire démarre, lit sa configuration, sert `/healthz` et les fichiers
//! statiques du frontend (`web/static`). Le reste du périmètre est décrit dans `docs/inventaire.md`
//! et ordonné dans `docs/plan-de-port.md`. Aucun écart assumé n'est encore posé : ils seront
//! numérotés ICI, en tête de ce fichier, au fil des unités (règle du parc : un écart non nommé est un bug).
//!
//! ÉCARTS ASSUMÉS (numérotés ; un écart non nommé est un bug)
//!  1. `build.rs` appelle `cc` et `ar` directement : pas de crate `cc` (aucune ligne de plus au Cargo.lock).
//!  2. L'ordre des ex æquo de `ts` dans la page Logs n'est pas un contrat (le TS les rend dans un ordre indéterminé, bruit
//!     d'ordre mesuré sur le cas `logs`) : tri par `ts DESC` seul, comme le TS, sans départage.
//!  3. Journal d'accès : `ip=` est l'adresse du pair TCP tant que `clientIp` (X-Forwarded-For de confiance) n'est pas porté (U6) ;
//!     `user=` vaut `-` tant que l'auth n'est pas portée.
//!  4. Un substitut UTF-16 isolé (tronquage `slice(0, n)` au milieu d'un emoji : 200 pour le journal, 500 pour les logs) est écrit
//!     U+FFFD : une `String` Rust ne peut pas en porter. C'est aussi ce que node écrit sur stdout ; l'oracle est normalisé par
//!     `toWellFormed()` dans le cas, jamais dans le port.
//!  5. Arrêt : SIGTERM/SIGINT sortent en code 0 sous 100 ms (le TS ferme ses serveurs, sort au plus tard à 2 s) ; SQLite est
//!     transactionnel, rien à vider.
//!  6. `config_json` (table containers) : clés triées, le TS garde l'ordre d'insertion de Dozzle ; même JSON, comparé comme tel.
//!  7. `update-host` (rafraîchissement des hôtes) appartient à la source de données, pas au cœur du collecteur.
//!  8. EXTENSION 4317 : label `dozzle.reporting.niveau` (debug/info, warn, error, off) ; aucun oracle TS, tests de spécification.

// Squelette de phase 1 : la plupart des éléments ne sont pas encore appelés.
#![allow(dead_code)]

mod alerts;
mod auth;
mod collector;
mod config;
mod horloge;
mod http;
mod llm;
mod mcp;
mod source;
mod store;
mod ui;

use http::{Reponse, Requete};
use std::net::TcpListener;
use std::path::{Component, Path};

fn type_de(nom: &str) -> &'static str {
    match nom.rsplit('.').next().unwrap_or("") {
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "html" => "text/html; charset=utf-8",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

/// Fichier statique sous `<web_dir>/static`, sans sortie du dossier (`..`, chemin absolu).
fn statique(web_dir: &str, relatif: &str) -> Reponse {
    let p = Path::new(relatif);
    if relatif.is_empty() || !p.components().all(|c| matches!(c, Component::Normal(_))) {
        return Reponse::texte(404, "not found");
    }
    match std::fs::read(Path::new(web_dir).join("static").join(p)) {
        Ok(corps) => Reponse { code: 200, entetes: vec![("Content-Type".into(), type_de(relatif).into())], corps },
        Err(_) => Reponse::texte(404, "not found"),
    }
}

fn traiter(cfg: &config::Config, r: &Requete) -> Reponse {
    if r.chemin == "/healthz" {
        // Phase 1 : pas encore de collecteur ; le champ `collectors` reste à 0.
        let corps = serde_json::json!({ "ok": true, "collectors": 0, "version": env!("CARGO_PKG_VERSION") }).to_string();
        return Reponse { code: 200, entetes: vec![("Content-Type".into(), "application/json".into())], corps: corps.into_bytes() };
    }
    let prefixe = format!("{}/static/", cfg.base_path);
    if r.methode == "GET" {
        if let Some(rel) = r.chemin.strip_prefix(&prefixe) {
            return statique(&cfg.web_dir, rel);
        }
    }
    Reponse::texte(404, "not found")
}

fn main() {
    let env = |k: &str| std::env::var(k).ok();
    let cfg = match config::Config::depuis(&env) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("fatal: {e}");
            std::process::exit(1);
        }
    };
    let ecoute = match TcpListener::bind(("0.0.0.0", cfg.port)) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("fatal: écoute sur :{} impossible : {e}", cfg.port);
            std::process::exit(1);
        }
    };
    println!("dozzle-reporting {} (squelette) écoute sur :{}", env!("CARGO_PKG_VERSION"), cfg.port);
    let cfg = std::sync::Arc::new(cfg);
    arret_propre();
    for flux in ecoute.incoming().flatten() {
        let cfg = cfg.clone();
        let pair = flux.peer_addr().map(|a| a.ip().to_string()).unwrap_or_default();
        std::thread::spawn(move || {
            http::servir(flux, &|r| {
                let rep = traiter(&cfg, r);
                if r.chemin != "/healthz" {
                    let l = auth::access_line(Some(&r.methode), &r.chemin, rep.code, None, Some(&pair));
                    println!("{} {l}", horloge::iso(horloge::maintenant_ms()));
                }
                rep
            })
        });
    }
}

static ARRET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

extern "C" fn sur_signal(_: i32) {
    ARRET.store(true, std::sync::atomic::Ordering::SeqCst);
}

extern "C" {
    fn signal(signum: i32, handler: usize) -> usize;
}

/// SIGTERM/SIGINT : un fil guette le drapeau posé par le gestionnaire (seule opération sûre dans un gestionnaire) puis sort à 0.
fn arret_propre() {
    // SAFETY: `signal` (libc, déjà liée par std) reçoit un gestionnaire `extern "C"` qui ne fait qu'une écriture atomique.
    unsafe {
        let h: extern "C" fn(i32) = sur_signal;
        signal(15, h as usize);
        signal(2, h as usize);
    }
    std::thread::spawn(|| {
        while !ARRET.load(std::sync::atomic::Ordering::SeqCst) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        println!("{} stopping", horloge::iso(horloge::maintenant_ms()));
        std::process::exit(0);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> config::Config {
        config::Config::depuis(&|k| if k == "DOZZLE_URL" { Some("http://d".into()) } else { None }).unwrap_or_else(|e| panic!("{e}"))
    }

    fn get(chemin: &str) -> Requete {
        Requete { methode: "GET".into(), chemin: chemin.into(), requete: String::new(), entetes: vec![], corps: vec![] }
    }

    #[test]
    fn healthz_repond_json() {
        let r = traiter(&cfg(), &get("/healthz"));
        assert_eq!(r.code, 200);
        assert!(String::from_utf8_lossy(&r.corps).contains("\"ok\":true"));
    }

    #[test]
    fn statique_refuse_la_sortie_du_dossier() {
        assert_eq!(statique("./web", "../Cargo.toml").code, 404);
        assert_eq!(statique("./web", "/etc/passwd").code, 404);
        assert_eq!(statique("./web", "").code, 404);
    }
}
