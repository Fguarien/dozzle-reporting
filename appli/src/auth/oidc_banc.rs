//! Banc de l'oracle OIDC (écart 55, ticket 4216) : UN SEUL fichier, deux consommateurs. L'ancien code TypeScript (conteneur jetable de vm-compute-01,
//! `banc-capture oidc`) et le port (`oracle_oidc.rs`, en processus) rejouent les MÊMES scénarios (`oracle/auth/oidc-entrees.json`) contre le MÊME faux
//! fournisseur d'identité HTTPS (certificat auto-signé, jeton RS256 de la clé d'essai `cle_essai_rsa.der`, jetable, sans valeur ailleurs), qui journalise
//! chaque requête reçue À L'OCTET. Aucun Authentik réel, aucun secret du parc.
//!
//! Masques NOMMÉS (l'aléatoire seul, jamais une tolérance) : `<IDP>` (hôte:port du faux fournisseur), `<STATE>`, `<NONCE>`, `<CHALLENGE>`, `<VERIFIER>` (valeurs
//! tirées au hasard par chaque côté, relevées dans le cookie de flux et la redirection), `<FLUX …>` (le cookie de flux : sa charge masquée, et si sa signature HMAC
//! est bonne). La cohérence PKCE (SHA-256 du vérificateur = défi) est CALCULÉE ici, jamais supposée : champ `pkce`.

#![allow(dead_code)]

use crate::tls_essai::{http, serveur_sur, Certificat};
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use ring::{digest, hmac};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU16, Ordering};
use std::sync::{Arc, Mutex};

const CLE_RSA: &[u8] = include_bytes!("cle_essai_rsa.der");
const N_RSA: &str = "881tpixV-ILItiztA4vRmbtF0PK_RZVhyKVDSmASHhDea7nrUQzw4QdvE1mopHeIc3wpGCH1rdNaM5Iw1zuVzjzJ9QuDG0uJGtDlZGvDcTUvAWjZ5L_usrwex67TCaaPdHU0bWu1-hO9WOeYvUhW9N4-LtWvMkQ1BrP-V3gvSXWsXdMp0FQzX5TNrE27hKwqWcGL6TreSZv-Kb6Rc0CteO6SpGzTqypFU1RsV4UzJibXaUjdoRPCbiH_gEt0Fk7VHcbvacW5zQEfb7pQu-DjFXh6CEuMoWhl3ZUjlkTymGGSYVXVc0e9g1ncLXVqCXbU_xWA42E9PdAegYQjv-sbBQ";

pub fn b64u(o: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut s = String::new();
    for c in o.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            }
        }
    }
    s
}

pub fn b64u_dec(t: &str) -> Option<Vec<u8>> {
    let mut sortie = Vec::new();
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in t.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            b'=' => continue,
            _ => return None,
        };
        acc = ((acc << 6) | u32::from(v)) & 0x00ff_ffff;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            sortie.push(((acc >> bits) & 0xff) as u8);
        }
    }
    Some(sortie)
}

fn signer_rs256(claims: &str, fausse: bool) -> String {
    let cle = RsaKeyPair::from_der(CLE_RSA).unwrap_or_else(|e| panic!("clé d'essai : {e}"));
    let m = format!("{}.{}", b64u(br#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#), b64u(claims.as_bytes()));
    let mut sig = vec![0u8; 256];
    cle.sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), m.as_bytes(), &mut sig).unwrap_or_else(|e| panic!("signature : {e}"));
    if fausse {
        sig[10] ^= 1;
    }
    format!("{m}.{}", b64u(&sig))
}

/// Ce que le faux fournisseur répond à l'étape courante.
#[derive(Clone)]
pub struct Reglage {
    /// Revendications du jeton d'identité (JSON, déjà substitué).
    pub claims: String,
    pub signature_fausse: bool,
    pub token_statut: u16,
    pub decouverte_statut: u16,
}

impl Default for Reglage {
    fn default() -> Reglage {
        Reglage { claims: "{}".into(), signature_fausse: false, token_statut: 200, decouverte_statut: 200 }
    }
}

pub struct Idp {
    pub hote: String,
    pub port: u16,
    pub journal: Arc<Mutex<Vec<String>>>,
    reglage: Arc<Mutex<Reglage>>,
}

impl Idp {
    /// `adresse` : `0.0.0.0:0` pour le banc (un conteneur d'un autre hôte le joint), `127.0.0.1:0` pour les tests. `hote` : le nom que porte le certificat.
    pub fn demarrer(adresse: &str, hote: &str, cert: &Certificat) -> Idp {
        let (port_a, reglage) = (Arc::new(AtomicU16::new(0)), Arc::new(Mutex::new(Reglage::default())));
        let (p, r, h) = (port_a.clone(), reglage.clone(), hote.to_string());
        let (port, journal) = serveur_sur(adresse, cert, true, move |req| {
            let chemin = req.split(' ').nth(1).unwrap_or("");
            let base = format!("https://{h}:{}", p.load(Ordering::SeqCst));
            let g = r.lock().unwrap_or_else(|e| e.into_inner()).clone();
            match chemin {
                "/application/o/dozzle/.well-known/openid-configuration" if g.decouverte_statut != 200 => http(g.decouverte_statut, "Content-Type: text/plain\r\n", "indisponible"),
                "/application/o/dozzle/.well-known/openid-configuration" => http(
                    200,
                    "Content-Type: application/json\r\n",
                    &format!(
                        r#"{{"issuer":"{base}/application/o/dozzle/","authorization_endpoint":"{base}/application/o/authorize/","token_endpoint":"{base}/application/o/token/","jwks_uri":"{base}/application/o/dozzle/jwks/","end_session_endpoint":"{base}/application/o/dozzle/end-session/","id_token_signing_alg_values_supported":["RS256"]}}"#
                    ),
                ),
                "/application/o/token/" if g.token_statut != 200 => http(g.token_statut, "Content-Type: application/json\r\n", r#"{"error":"invalid_grant"}"#),
                "/application/o/token/" => http(200, "Content-Type: application/json\r\n", &format!(r#"{{"access_token":"at","token_type":"Bearer","id_token":"{}"}}"#, signer_rs256(&g.claims, g.signature_fausse))),
                "/application/o/dozzle/jwks/" => http(200, "Content-Type: application/json\r\n", &format!(r#"{{"keys":[{{"kty":"RSA","kid":"k1","use":"sig","alg":"RS256","n":"{N_RSA}","e":"AQAB"}}]}}"#)),
                _ => http(404, "", "not found"),
            }
        });
        port_a.store(port, Ordering::SeqCst);
        Idp { hote: hote.to_string(), port, journal, reglage }
    }

    pub fn emetteur(&self) -> String {
        format!("https://{}:{}/application/o/dozzle/", self.hote, self.port)
    }

    pub fn regler(&self, r: Reglage) {
        *self.reglage.lock().unwrap_or_else(|e| e.into_inner()) = r;
    }
}

pub type Envoi<'a> = dyn FnMut(&str, &str, &[(String, String)], &str) -> Result<Rep, String> + 'a;

pub struct Rep {
    pub code: u16,
    pub entetes: Vec<(String, String)>,
    pub corps: Vec<u8>,
}

/// `"{now}"`, `"{now+300}"`, `"{now-10}"` (entre guillemets) deviennent des nombres de secondes.
fn temps(mut t: String, now: i64) -> String {
    while let Some(d) = t.find("\"{now") {
        let Some(f) = t[d..].find("}\"") else { break };
        let delta: i64 = t[d + 5..d + f].parse().unwrap_or(0);
        t.replace_range(d..d + f + 2, &(now + delta).to_string());
    }
    t
}

fn champ_json(t: &str, cle: &str) -> String {
    let motif = format!("\"{cle}\":\"");
    t.find(&motif)
        .map(|i| {
            let r = &t[i + motif.len()..];
            r[..r.find('"').unwrap_or(r.len())].to_string()
        })
        .unwrap_or_default()
}

fn valeur_de(requete: &str, cle: &str) -> String {
    let motif = format!("{cle}=");
    requete
        .split(['?', '&'])
        .find_map(|p| p.strip_prefix(&motif))
        .map(|v| v.split(['\r', '\n', ' ']).next().unwrap_or("").to_string())
        .unwrap_or_default()
}

fn signer_charge(secret: &str, charge: &str) -> String {
    let corps = b64u(charge.as_bytes());
    let mac = b64u(hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()), corps.as_bytes()).as_ref());
    format!("{corps}.{mac}")
}

/// Joue un scénario : `envoyer(méthode, chemin?requête, en-têtes, corps)` est l'ancien (HTTP vers le conteneur) ou le port (en processus).
/// Rend, par étape : statut, en-têtes comparés, corps (`null` si `sans_corps`), requêtes reçues par le faux fournisseur pendant l'étape, cohérence PKCE.
pub fn jouer(sc: &Value, idp: &Idp, now_s: i64, secret: &str, envoyer: &mut Envoi) -> Result<Vec<Value>, String> {
    let texte = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut jar: Vec<(String, String)> = Vec::new();
    let mut secrets: Vec<(String, &str)> = Vec::new();
    let (mut state, mut nonce, mut defi) = (String::new(), String::new(), String::new());
    let mut sortie = Vec::new();
    for e in sc.get("etapes").and_then(Value::as_array).ok_or("etapes absentes")? {
        if let Some(i) = e.get("idp") {
            let claims = i.get("claims").map(Value::to_string).unwrap_or_else(|| "{}".into());
            let claims = temps(claims.replace("{iss}", &idp.emetteur()).replace("{nonce}", &nonce), now_s);
            idp.regler(Reglage {
                claims,
                signature_fausse: i.get("signature_fausse").and_then(Value::as_bool).unwrap_or(false),
                token_statut: i.get("token_statut").and_then(Value::as_u64).unwrap_or(200) as u16,
                decouverte_statut: i.get("decouverte_statut").and_then(Value::as_u64).unwrap_or(200) as u16,
            });
        }
        let sub = |t: &str| t.replace("{state}", &state).replace("{nonce}", &nonce).replace("{defi}", &defi).replace("{iss}", &idp.emetteur());
        let chemin = sub(&texte(e, "chemin"));
        let corps = sub(&texte(e, "corps"));
        let mut entetes: Vec<(String, String)> = e.get("entetes").and_then(Value::as_object).map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
        let mut cookies: Vec<String> = Vec::new();
        for nom in e.get("cookies").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]) {
            let nom = nom.as_str().unwrap_or("");
            if let Some((_, v)) = jar.iter().find(|(n, _)| n == nom) {
                cookies.push(format!("{nom}={v}"));
            }
        }
        if let Some(nom) = e.get("alterer").and_then(Value::as_str) {
            if let Some((_, v)) = jar.iter().find(|(n, _)| n == nom) {
                let mut v = v.clone();
                let dernier = v.pop().unwrap_or('A');
                v.push(if dernier == 'A' { 'B' } else { 'A' });
                cookies.push(format!("{nom}={v}"));
            }
        }
        if let Some(c) = e.get("cookie_brut").and_then(Value::as_str) {
            cookies.push(sub(c));
        }
        if let Some(s) = e.get("signer") {
            let charge = temps(s.get("charge").and_then(Value::as_str).unwrap_or("{}").to_string(), now_s);
            cookies.push(format!("{}={}", texte(s, "nom"), signer_charge(secret, &charge)));
        }
        if !cookies.is_empty() {
            entetes.push(("Cookie".to_string(), cookies.join("; ")));
        }
        let avant = idp.journal.lock().unwrap_or_else(|p| p.into_inner()).len();
        let rep = envoyer(&texte(e, "methode"), &chemin, &entetes, &corps)?;
        // Carnet de cookies, et relevé de l'aléatoire de CE côté.
        let mut flux_vu: Option<(String, bool)> = None;
        for (_, v) in rep.entetes.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")) {
            let (nv, attrs) = v.split_once(';').unwrap_or((v.as_str(), ""));
            let (nom, val) = nv.split_once('=').unwrap_or((nv, ""));
            jar.retain(|(n, _)| n != nom);
            if !val.is_empty() && !attrs.contains("Max-Age=0") {
                jar.push((nom.to_string(), val.to_string()));
            }
            if nom == "dzr_flow" && !val.is_empty() {
                let (c, mac) = val.split_once('.').unwrap_or((val, ""));
                let charge = String::from_utf8_lossy(&b64u_dec(c).unwrap_or_default()).into_owned();
                for (cle, nom_masque) in [("verifier", "<VERIFIER>"), ("state", "<STATE>"), ("nonce", "<NONCE>")] {
                    let x = champ_json(&charge, cle);
                    if !x.is_empty() {
                        if cle == "state" {
                            state = x.clone();
                        }
                        if cle == "nonce" {
                            nonce = x.clone();
                        }
                        secrets.push((x, nom_masque));
                    }
                }
                let ok = b64u_dec(mac).is_some_and(|m| hmac::verify(&hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()), c.as_bytes(), &m).is_ok());
                flux_vu = Some((charge, ok));
            }
        }
        for (_, v) in rep.entetes.iter().filter(|(k, _)| k.eq_ignore_ascii_case("location")) {
            let d = valeur_de(v, "code_challenge");
            if !d.is_empty() {
                defi = d.clone();
                secrets.push((d, "<CHALLENGE>"));
            }
        }
        let masquer = |t: &str| {
            let mut t = t.replace(&format!("{}:{}", idp.hote, idp.port), "<IDP>");
            for (v, n) in &secrets {
                t = t.replace(v.as_str(), n);
            }
            t
        };
        let mut hdr: Vec<Value> = Vec::new();
        for k in ["content-type", "cache-control", "location", "set-cookie"] {
            for (_, v) in rep.entetes.iter().filter(|(n, _)| n.eq_ignore_ascii_case(k)) {
                let v = match (&flux_vu, v.strip_prefix("dzr_flow=")) {
                    (Some((charge, ok)), Some(reste)) => format!("dzr_flow=<FLUX {} mac={}>;{}", masquer(charge), if *ok { "ok" } else { "FAUX" }, reste.split_once(';').map_or("", |(_, a)| a)),
                    _ => masquer(v),
                };
                hdr.push(json!([k, v]));
            }
        }
        let journal: Vec<String> = idp.journal.lock().unwrap_or_else(|p| p.into_inner()).iter().skip(avant).cloned().collect();
        let mut pkce = Value::Null;
        for l in &journal {
            let v = valeur_de(l.split("\r\n\r\n").nth(1).unwrap_or(""), "code_verifier");
            if !v.is_empty() {
                let h = b64u(digest::digest(&digest::SHA256, v.as_bytes()).as_ref());
                pkce = json!(if h == defi { "coherent" } else { "INCOHERENT" });
            }
        }
        let corps_rep = if e.get("sans_corps").and_then(Value::as_bool).unwrap_or(false) { Value::Null } else { json!(masquer(&String::from_utf8_lossy(&rep.corps))) };
        sortie.push(json!({"id": texte(e, "id"), "statut": rep.code, "entetes": hdr, "corps": corps_rep, "idp": journal.iter().map(|l| masquer(l)).collect::<Vec<_>>(), "pkce": pkce}));
    }
    Ok(sortie)
}
