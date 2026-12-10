//! Oracle OIDC de l'ancien (écart 55) : le port rejoue, en processus, les MÊMES scénarios que `banc-capture oidc` a joués contre l'ancien code TypeScript
//! (`oracle/auth/oidc-entrees.json` → `oidc-attendus.json`), contre le MÊME faux fournisseur HTTPS (`oidc_banc.rs`, un seul fichier). Comparaison À L'OCTET :
//! statut, en-têtes (location, set-cookie, cache-control, content-type), corps, requêtes reçues par le fournisseur, cohérence PKCE. Seul l'aléatoire est masqué
//! (masques nommés, voir `oidc_banc.rs`), des DEUX côtés.

use super::oidc::config_depuis;
use super::oidc_banc::{jouer, Idp, Rep};
use super::{poser_pair, Porte};
use crate::alerts::Options;
use crate::config::Config;
use crate::http::Requete;
use crate::pages::{servir, Env, Logos};
use crate::source::tls_essai::{fabriquer, VERROU_ENV};
use crate::store::open_db;
use crate::tz::Fuseau;
use crate::webhook::Etat;
use serde_json::Value;
use std::sync::Mutex;

const ENTREES: &str = include_str!("../../../oracle/auth/oidc-entrees.json");
const ATTENDUS: &str = include_str!("../../../oracle/auth/oidc-attendus.json");

fn chaine(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Rejoue tous les scénarios ; rend `(scénario, étapes)` du port.
fn rejouer() -> Vec<(String, Vec<Value>)> {
    let _g = VERROU_ENV.lock().unwrap_or_else(|p| p.into_inner());
    let e: Value = serde_json::from_str(ENTREES).unwrap_or_else(|e| panic!("oidc-entrees.json : {e}"));
    let now_s = e["now_s"].as_i64().unwrap_or_else(|| panic!("now_s"));
    assert_eq!(crate::horloge::parse_iso(&format!("{}Z", chaine(&e, "horloge").replace(' ', "T"))), Some(now_s * 1000), "`horloge` et `now_s` désignent le même instant");
    let cert = fabriquer(&["localhost"]);
    cert.faire_confiance();
    let secret = chaine(&e, "secret_session");
    let cfg = Config::depuis(&|k| (k == "DOZZLE_URL").then(|| "http://d".to_string())).unwrap_or_else(|e| panic!("{e}"));
    let etat = Etat { db: Mutex::new(open_db(":memory:").unwrap_or_else(|e| panic!("{e}"))), secret: None, instance: "main".into(), options: Options::default(), envoi: Box::new(|_| {}) };
    let (fz, logos) = (Fuseau::utc(), Logos::new());
    let mut sortie = Vec::new();
    for sc in e["scenarios"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let idp = Idp::demarrer("127.0.0.1:0", "localhost", &cert);
        let mut env: Vec<(String, String)> = sc["env"].as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
        env.extend([
            ("OIDC_ISSUER".to_string(), idp.emetteur()),
            ("OIDC_CLIENT_ID".to_string(), chaine(&e, "client_id")),
            ("OIDC_CLIENT_SECRET".to_string(), chaine(&e, "secret_client")),
            ("SESSION_SECRET".to_string(), secret.clone()),
        ]);
        let porte = Porte::nouvelle(
            config_depuis(&move |k| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()), &chaine(&e, "public_url"), "/reporting").unwrap_or_else(|m| panic!("{m}")).unwrap_or_else(|| panic!("pas de porte")),
        );
        poser_pair("172.17.0.1");
        let etapes = jouer(sc, &idp, now_s, &secret, &mut |methode, chemin, entetes, corps| {
            let (c, q) = chemin.split_once('?').map_or((chemin.to_string(), String::new()), |(a, b)| (a.to_string(), b.to_string()));
            let r = Requete { methode: methode.into(), chemin: c, requete: q, entetes: entetes.to_vec(), corps: corps.as_bytes().to_vec() };
            let env = Env { cfg: &cfg, etat: &etat, fz: &fz, logos: &logos, now: now_s * 1000, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth: false, porte: Some(&porte), en_tete_confiance: None };
            let rep = servir(&env, &r).unwrap_or_else(|| crate::http::Reponse::texte(404, "not found"));
            Ok(Rep { code: rep.code, entetes: rep.entetes, corps: rep.corps })
        })
        .unwrap_or_else(|m| panic!("scénario {} : {m}", chaine(sc, "id")));
        sortie.push((chaine(sc, "id"), etapes));
    }
    sortie
}

/// Écart 61 : la forme d'une requête vers le fournisseur. Le client du port n'est pas `undici` : il écrit `Host:`/`Connection: close` (pas de `keep-alive`) et n'envoie ni
/// `accept-language`, `sec-fetch-mode` ni `accept-encoding` (il ne sait pas décompresser). Les deux côtés sont ramenés à la même forme : ligne de requête, en-têtes
/// SAUF ces quatre-là (noms en minuscules, triés), corps. Chemin, hôte, `accept`, `content-type`, `user-agent`, `content-length` et le corps restent comparés à l'octet.
fn canon(requete: &str) -> String {
    let (tete, corps) = requete.split_once("\r\n\r\n").unwrap_or((requete, ""));
    let mut lignes = tete.split("\r\n");
    let premiere = lignes.next().unwrap_or("").to_string();
    let mut h: Vec<String> = lignes
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            let k = k.trim().to_ascii_lowercase();
            (!["connection", "accept-language", "sec-fetch-mode", "accept-encoding"].contains(&k.as_str())).then(|| format!("{k}:{}", v.trim()))
        })
        .collect();
    h.sort();
    format!("{premiere}\n{}\n\n{corps}", h.join("\n"))
}

/// Écarts 57 et 61 appliqués aux deux côtés : la liste des requêtes du fournisseur est mise en forme canonique, et la lecture des clés (`/jwks/`), que l'ancien ne fait pas
/// (il ne vérifie pas la signature), est retirée du côté du port.
fn forme(idp: &Value, port: bool) -> Value {
    let l: Vec<Value> = idp.as_array().map(Vec::as_slice).unwrap_or(&[]).iter().filter_map(Value::as_str).filter(|r| !(port && r.starts_with("GET /application/o/dozzle/jwks/ "))).map(|r| Value::String(canon(r))).collect();
    Value::Array(l)
}

/// Liste des écarts « scénario/étape : champ » avec le premier octet qui diffère.
fn ecarts(port: &[(String, Vec<Value>)], oracle: &[Value]) -> Vec<String> {
    let mut o = Vec::new();
    if port.len() != oracle.len() {
        o.push(format!("nombre de scénarios : port {} contre oracle {}", port.len(), oracle.len()));
    }
    for ((nom, etapes), a) in port.iter().zip(oracle) {
        if *nom != chaine(a, "scenario") {
            o.push(format!("scénario {nom} contre {}", chaine(a, "scenario")));
        }
        let attendues = a["etapes"].as_array().map(Vec::as_slice).unwrap_or(&[]);
        if etapes.len() != attendues.len() {
            o.push(format!("{nom} : {} étapes contre {}", etapes.len(), attendues.len()));
        }
        for (p, x) in etapes.iter().zip(attendues) {
            // Écart 57 : une signature de jeton fausse. L'ancien l'accepte (302, session ouverte), le port la refuse (400 « Login failed »). Cette étape ne se compare pas :
            // elle se vérifie ici, et `tests_tls.rs` porte la spécification de la vérification.
            if nom == "jetons" && chaine(x, "id") == "signature-fausse" {
                if (p["statut"].as_u64(), x["statut"].as_u64()) != (Some(400), Some(302)) {
                    o.push(format!("jetons/signature-fausse : l'écart 57 n'est plus celui décrit (port {}, ancien {})", p["statut"], x["statut"]));
                }
                continue;
            }
            for champ in ["id", "statut", "entetes", "corps", "idp", "pkce"] {
                let (vp, vx) = if champ == "idp" { (forme(&p[champ], true), forme(&x[champ], false)) } else { (p[champ].clone(), x[champ].clone()) };
                if vp != vx {
                    let (s, t) = (vp.to_string(), vx.to_string());
                    let i = s.chars().zip(t.chars()).position(|(c, d)| c != d).unwrap_or(0);
                    let debut = i.saturating_sub(70);
                    o.push(format!("{nom}/{} : {champ} diffère vers l'octet {i}\n   port   …{}\n   oracle …{}", chaine(x, "id"), s.chars().skip(debut).take(200).collect::<String>(), t.chars().skip(debut).take(200).collect::<String>()));
                }
            }
        }
    }
    o
}

#[test]
fn la_porte_rejoue_l_oidc_de_l_ancien_a_l_octet() {
    let attendus: Value = serde_json::from_str(ATTENDUS).unwrap_or_else(|e| panic!("oidc-attendus.json : {e}"));
    let oracle = attendus.as_array().map(Vec::as_slice).unwrap_or(&[]);
    assert!(oracle.len() >= 14, "l'oracle ne doit pas maigrir : {} scénarios", oracle.len());
    let port = rejouer();
    let e = ecarts(&port, oracle);
    assert!(e.is_empty(), "{} écarts avec l'ancien :\n{}", e.len(), e.join("\n"));
}
