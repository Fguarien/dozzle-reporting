//! Faux fournisseur OIDC (tests) : un serveur HTTP local qui sert la découverte et le point de terminaison de jeton, et JOURNALISE chaque requête reçue À
//! L'OCTET (ligne de requête, en-têtes, corps). Jamais l'Authentik réel : l'émetteur annoncé est `https://idp.test/…`, joint par l'adresse interne du faux.

use super::octets::b64u;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

pub struct FauxIdp {
    pub adresse: String,
    pub journal: Arc<Mutex<Vec<String>>>,
    /// Revendications servies dans le jeton d'identité (JSON) ; absent : le point de terminaison de jeton répond 400.
    pub revendications: Arc<Mutex<Option<String>>>,
}

pub const EMETTEUR: &str = "https://idp.test/application/o/dozzle/";

impl FauxIdp {
    pub fn demarrer() -> FauxIdp {
        let ecoute = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("faux IdP : {e}"));
        let adresse = format!("http://{}", ecoute.local_addr().map_or_else(|_| String::new(), |a| a.to_string()));
        let (journal, revendications) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(None::<String>)));
        let (j, r) = (journal.clone(), revendications.clone());
        std::thread::spawn(move || {
            for mut flux in ecoute.incoming().flatten() {
                let mut brut: Vec<u8> = Vec::new();
                let mut tampon = [0u8; 4096];
                let (tete_fin, longueur) = loop {
                    let Ok(n) = flux.read(&mut tampon) else { break (0, 0) };
                    if n == 0 {
                        break (0, 0);
                    }
                    brut.extend_from_slice(&tampon[..n]);
                    if let Some(i) = brut.windows(4).position(|w| w == b"\r\n\r\n") {
                        let tete = String::from_utf8_lossy(&brut[..i]).to_ascii_lowercase();
                        let l = tete.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
                        break (i + 4, l);
                    }
                };
                while tete_fin > 0 && brut.len() < tete_fin + longueur {
                    let Ok(n) = flux.read(&mut tampon) else { break };
                    if n == 0 {
                        break;
                    }
                    brut.extend_from_slice(&tampon[..n]);
                }
                let texte = String::from_utf8_lossy(&brut).into_owned();
                let chemin = texte.split(' ').nth(1).unwrap_or("").to_string();
                j.lock().unwrap_or_else(|p| p.into_inner()).push(texte);
                let (code, corps) = match chemin.as_str() {
                    "/application/o/dozzle/.well-known/openid-configuration" => (
                        200,
                        format!(
                            r#"{{"issuer":"{EMETTEUR}","authorization_endpoint":"https://idp.test/application/o/authorize/","token_endpoint":"https://idp.test/application/o/token/","end_session_endpoint":"https://idp.test/application/o/dozzle/end-session/","id_token_signing_alg_values_supported":["RS256"]}}"#
                        ),
                    ),
                    "/application/o/token/" => match r.lock().unwrap_or_else(|p| p.into_inner()).clone() {
                        Some(c) => (200, format!(r#"{{"access_token":"at","token_type":"Bearer","expires_in":300,"id_token":"{}.{}.c2ln"}}"#, b64u(br#"{"alg":"RS256","typ":"JWT"}"#), b64u(c.as_bytes()))),
                        None => (400, r#"{"error":"invalid_grant"}"#.to_string()),
                    },
                    _ => (404, "not found".to_string()),
                };
                let rep = format!("HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{corps}", corps.len());
                let _ = flux.write_all(rep.as_bytes());
            }
        });
        FauxIdp { adresse, journal, revendications }
    }

    pub fn requetes(&self) -> Vec<String> {
        self.journal.lock().unwrap_or_else(|p| p.into_inner()).clone()
    }
}
