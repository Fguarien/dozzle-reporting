//! U6b (écarts 35, 53, 56, 57) : l'échange OIDC par HTTPS direct (aucun `OIDC_INTERNAL_URL`), contre un faux fournisseur TLS (certificat auto-signé fabriqué par l'essai,
//! racine injectée par `TLS_CA_FILE`), et la vérification de la signature du jeton d'identité. Tests de SPÉCIFICATION (écart 55 : pas d'oracle de l'ancien pour l'OIDC).
//! La clé RSA de `cle_essai_rsa.der` est une clé d'essai jetable, sans valeur ailleurs.

use super::oidc::config_depuis;
use super::octets::{b64u, hmac_sha256};
use crate::jsjson::J;
use crate::source::tls_essai::{fabriquer, http, serveur, VERROU_ENV};
use ring::rand::SystemRandom;
use ring::signature::{RsaKeyPair, RSA_PKCS1_SHA256};
use std::sync::atomic::{AtomicBool, AtomicU16, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const NOW: i64 = 1_796_700_000_000;
const SECRET: &str = "secret-client-de-test";
const N_RSA: &str = "881tpixV-ILItiztA4vRmbtF0PK_RZVhyKVDSmASHhDea7nrUQzw4QdvE1mopHeIc3wpGCH1rdNaM5Iw1zuVzjzJ9QuDG0uJGtDlZGvDcTUvAWjZ5L_usrwex67TCaaPdHU0bWu1-hO9WOeYvUhW9N4-LtWvMkQ1BrP-V3gvSXWsXdMp0FQzX5TNrE27hKwqWcGL6TreSZv-Kb6Rc0CteO6SpGzTqypFU1RsV4UzJibXaUjdoRPCbiH_gEt0Fk7VHcbvacW5zQEfb7pQu-DjFXh6CEuMoWhl3ZUjlkTymGGSYVXVc0e9g1ncLXVqCXbU_xWA42E9PdAegYQjv-sbBQ";
const D: Duration = Duration::from_secs(5);

fn rsa() -> RsaKeyPair {
    RsaKeyPair::from_der(include_bytes!("cle_essai_rsa.der")).unwrap_or_else(|e| panic!("clé d'essai : {e}"))
}

fn signer_rs256(entete: &str, claims: &str) -> String {
    let m = format!("{}.{}", b64u(entete.as_bytes()), b64u(claims.as_bytes()));
    let mut sig = vec![0u8; 256];
    rsa().sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), m.as_bytes(), &mut sig).unwrap_or_else(|e| panic!("signature : {e}"));
    format!("{m}.{}", b64u(&sig))
}

fn signer_hs256(claims: &str, secret: &str) -> String {
    let m = format!("{}.{}", b64u(br#"{"alg":"HS256","typ":"JWT"}"#), b64u(claims.as_bytes()));
    format!("{m}.{}", b64u(&hmac_sha256(secret.as_bytes(), m.as_bytes())))
}

struct Banc {
    port: u16,
    journal: Arc<Mutex<Vec<String>>>,
    jeton: Arc<Mutex<String>>,
    avec_jwks: Arc<AtomicBool>,
}

fn demarrer() -> Banc {
    let cert = fabriquer(&["localhost", "127.0.0.1"]);
    cert.faire_confiance();
    let port = Arc::new(AtomicU16::new(0));
    let (jeton, avec_jwks) = (Arc::new(Mutex::new(String::new())), Arc::new(AtomicBool::new(true)));
    let (p, j, a) = (port.clone(), jeton.clone(), avec_jwks.clone());
    let (portl, journal) = serveur(&cert, true, move |req| {
        let chemin = req.split(' ').nth(1).unwrap_or("");
        let base = format!("https://localhost:{}", p.load(Ordering::SeqCst));
        match chemin {
            "/application/o/dozzle/.well-known/openid-configuration" => {
                let jwks = if a.load(Ordering::SeqCst) { format!(r#","jwks_uri":"{base}/application/o/dozzle/jwks/""#) } else { String::new() };
                http(
                    200,
                    "Content-Type: application/json\r\n",
                    &format!(r#"{{"issuer":"{base}/application/o/dozzle/","authorization_endpoint":"{base}/application/o/authorize/","token_endpoint":"{base}/application/o/token/","id_token_signing_alg_values_supported":["RS256","HS256"]{jwks}}}"#),
                )
            }
            "/application/o/token/" => http(200, "Content-Type: application/json\r\n", &format!(r#"{{"access_token":"at","token_type":"Bearer","id_token":"{}"}}"#, j.lock().unwrap_or_else(|e| e.into_inner()))),
            "/application/o/dozzle/jwks/" => http(200, "Content-Type: application/json\r\n", &format!(r#"{{"keys":[{{"kty":"EC","kid":"k0","crv":"P-256","x":"AA","y":"AA"}},{{"kty":"RSA","kid":"k1","use":"sig","alg":"RS256","n":"{N_RSA}","e":"AQAB"}}]}}"#)),
            _ => http(404, "", "not found"),
        }
    });
    port.store(portl, Ordering::SeqCst);
    Banc { port: portl, journal, jeton, avec_jwks }
}

fn claims(port: u16) -> String {
    format!(r#"{{"iss":"https://localhost:{port}/application/o/dozzle/","sub":"u-9","aud":"dzr","exp":{},"iat":{},"nonce":"N1","preferred_username":"eve"}}"#, NOW / 1000 + 300, NOW / 1000)
}

fn echange(b: &Banc) -> Result<J, String> {
    let env = vec![
        ("OIDC_ISSUER".to_string(), format!("https://localhost:{}/application/o/dozzle/", b.port)),
        ("OIDC_CLIENT_ID".to_string(), "dzr".to_string()),
        ("OIDC_CLIENT_SECRET".to_string(), SECRET.to_string()),
        ("SESSION_SECRET".to_string(), "0123456789abcdef0123456789abcdef".to_string()),
    ];
    let cfg = config_depuis(&move |k| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone()), "https://dozzle.example.org", "/reporting").unwrap_or_else(|e| panic!("{e}")).unwrap_or_else(|| panic!("pas de porte"));
    assert!(cfg.interne.is_none(), "aucun saut interne : HTTPS direct");
    let f = cfg.decouvrir(D)?;
    cfg.echanger(&f, "code=c1&state=S1", ("verif", "S1", "N1"), NOW, D)
}

fn pose(b: &Banc, jeton: String) {
    *b.jeton.lock().unwrap_or_else(|e| e.into_inner()) = jeton;
}

fn chemins(b: &Banc) -> Vec<String> {
    b.journal.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|r| r.split(' ').nth(1).unwrap_or("").to_string()).collect()
}

#[test]
fn echange_https_direct_et_signature_rs256_valide() {
    let _g = VERROU_ENV.lock().unwrap_or_else(|p| p.into_inner());
    let b = demarrer();
    pose(&b, signer_rs256(r#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#, &claims(b.port)));
    let c = echange(&b).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(c.get("sub").and_then(J::as_str), Some("u-9"));
    assert_eq!(chemins(&b), ["/application/o/dozzle/.well-known/openid-configuration", "/application/o/token/", "/application/o/dozzle/jwks/"]);
    let j = b.journal.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert!(j[1].starts_with(&format!("POST /application/o/token/ HTTP/1.1\r\nHost: localhost:{}\r\nConnection: close\r\n", b.port)), "{}", j[1]);
    assert!(j[1].ends_with("redirect_uri=https%3A%2F%2Fdozzle.example.org%2Freporting%2Fauth%2Fcallback&code=c1&code_verifier=verif&grant_type=authorization_code&client_id=dzr&client_secret=secret-client-de-test"), "{}", j[1]);
}

#[test]
fn signature_rs256_alteree_ou_payload_change_refuses() {
    let _g = VERROU_ENV.lock().unwrap_or_else(|p| p.into_inner());
    let b = demarrer();
    let bon = signer_rs256(r#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#, &claims(b.port));
    // 1. Un octet de la signature change.
    let (tete, sig) = bon.rsplit_once('.').unwrap_or(("", ""));
    let mut s = sig.to_string();
    s.replace_range(10..11, if &s[10..11] == "A" { "B" } else { "A" });
    pose(&b, format!("{tete}.{s}"));
    assert_eq!(echange(&b).err().as_deref(), Some("JWT signature verification failed"));
    // 2. Les revendications changent après la signature (même entête, même signature).
    let autre = signer_rs256(r#"{"alg":"RS256","kid":"k1","typ":"JWT"}"#, &claims(b.port).replace("u-9", "root"));
    let mut p: Vec<&str> = autre.split('.').collect();
    let bon_p: Vec<&str> = bon.split('.').collect();
    p[2] = bon_p[2];
    pose(&b, p.join("."));
    assert_eq!(echange(&b).err().as_deref(), Some("JWT signature verification failed"));
    // 3. Un `kid` inconnu : aucune clé ne convient.
    pose(&b, signer_rs256(r#"{"alg":"RS256","kid":"inconnu","typ":"JWT"}"#, &claims(b.port)));
    assert_eq!(echange(&b).err().as_deref(), Some("JWT signature verification failed"));
}

#[test]
fn signature_hs256_par_le_secret_du_client() {
    let _g = VERROU_ENV.lock().unwrap_or_else(|p| p.into_inner());
    let b = demarrer();
    pose(&b, signer_hs256(&claims(b.port), SECRET));
    assert_eq!(echange(&b).map(|c| c.get("sub").and_then(J::as_str).map(str::to_string)), Ok(Some("u-9".to_string())));
    pose(&b, signer_hs256(&claims(b.port), "autre-secret"));
    assert_eq!(echange(&b).err().as_deref(), Some("JWT signature verification failed"));
}

#[test]
fn sans_jwks_uri_la_signature_n_est_pas_verifiee_ecart_57() {
    let _g = VERROU_ENV.lock().unwrap_or_else(|p| p.into_inner());
    let b = demarrer();
    b.avec_jwks.store(false, Ordering::SeqCst);
    pose(&b, format!("{}.{}.c2ln", b64u(br#"{"alg":"RS256","typ":"JWT"}"#), b64u(claims(b.port).as_bytes())));
    assert!(echange(&b).is_ok());
    assert!(!chemins(&b).iter().any(|c| c.contains("jwks")));
}

#[test]
fn racine_inconnue_la_decouverte_echoue() {
    let _g = VERROU_ENV.lock().unwrap_or_else(|p| p.into_inner());
    let b = demarrer();
    std::env::remove_var("TLS_CA_FILE");
    assert!(echange(&b).is_err());
    assert!(chemins(&b).is_empty(), "aucune requête vers un fournisseur non reconnu");
}
