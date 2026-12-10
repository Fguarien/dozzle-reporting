//! Faux serveur LiteLLM (compatible OpenAI) de l'unité 4. UN SEUL fichier, deux consommateurs : les tests de l'appli (en processus) et
//! `banc-capture llm-faux` (le même serveur, atteint par l'ANCIEN code TypeScript depuis un conteneur jetable). Jamais d'appel réel.
//!
//! Chaque requête reçue est JOURNALISÉE à l'octet (ligne de requête, en-têtes, corps) ; la seule chose masquée est la valeur de la
//! ligne `host:` (`<LLM>`), qui porte une adresse et un port différents à chaque essai (masque nommé, jamais appliqué au port).
//! Les réponses sont SCRIPTÉES par scénario : `POST /__scenario` `{"id": "...", "regles": [...]}` remet le journal à zéro et pose les règles ;
//! `GET /__journal` rend le journal du scénario (`["<requête brute>", ...]`). Ces deux chemins ne sont pas journalisés.
//! Une règle : `{"modele"?: str, "contient"?: str, "fois"?: n, "statut"?: 200, "corps": str, "delai_ms"?: n, "coupe"?: bool}`.
//! La première règle qui correspond (modèle de la requête, sous-chaîne du corps, compteur `fois` non épuisé) répond ; aucune → 500.

#![allow(dead_code)]

use serde_json::Value;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Default)]
struct Etat {
    regles: Vec<(Value, u64)>,
    journal: Vec<String>,
}

pub struct Faux {
    pub port: u16,
    etat: Arc<Mutex<Etat>>,
    arret: Arc<AtomicBool>,
}

impl Faux {
    /// Écoute sur `adresse` (`127.0.0.1:0` en test, `0.0.0.0:<port>` pour le banc), un fil par connexion.
    pub fn demarrer(adresse: &str) -> Result<Faux, String> {
        let ecoute = TcpListener::bind(adresse).map_err(|e| format!("faux LLM : {e}"))?;
        let port = ecoute.local_addr().map_err(|e| e.to_string())?.port();
        ecoute.set_nonblocking(true).map_err(|e| e.to_string())?;
        let (etat, arret) = (Arc::new(Mutex::new(Etat::default())), Arc::new(AtomicBool::new(false)));
        let (e2, a2) = (etat.clone(), arret.clone());
        std::thread::spawn(move || {
            while !a2.load(Ordering::SeqCst) {
                match ecoute.accept() {
                    Ok((flux, _)) => {
                        let e = e2.clone();
                        std::thread::spawn(move || servir(flux, &e));
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Ok(Faux { port, etat, arret })
    }

    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}", self.port)
    }

    /// Nouveau scénario : journal vide, règles posées, compteurs à zéro.
    pub fn scenario(&self, regles: &[Value]) {
        if let Ok(mut e) = self.etat.lock() {
            e.regles = regles.iter().map(|r| (r.clone(), 0)).collect();
            e.journal.clear();
        }
    }

    pub fn journal(&self) -> Vec<String> {
        self.etat.lock().map(|e| e.journal.clone()).unwrap_or_default()
    }

    pub fn arreter(&self) {
        self.arret.store(true, Ordering::SeqCst);
    }
}

impl Drop for Faux {
    fn drop(&mut self) {
        self.arreter();
    }
}

/// Lit une requête entière (en-têtes puis `content-length` octets) ; rend les octets bruts.
fn lire(flux: &mut TcpStream) -> Option<Vec<u8>> {
    let _ = flux.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buf = Vec::new();
    let mut un = [0u8; 4096];
    loop {
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
            let tete = String::from_utf8_lossy(&buf[..i]).to_ascii_lowercase();
            let n = tete.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()).unwrap_or(0);
            if buf.len() >= i + 4 + n {
                buf.truncate(i + 4 + n);
                return Some(buf);
            }
        }
        match flux.read(&mut un) {
            Ok(0) | Err(_) => return None,
            Ok(k) => buf.extend_from_slice(&un[..k]),
        }
    }
}

fn repondre(flux: &mut TcpStream, code: u16, corps: &str) {
    let raison = match code {
        200 => "OK",
        422 => "Unprocessable Entity",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        _ => "Status",
    };
    let r = format!("HTTP/1.1 {code} {raison}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{corps}", corps.len());
    let _ = flux.write_all(r.as_bytes());
}

fn servir(mut flux: TcpStream, etat: &Arc<Mutex<Etat>>) {
    let Some(brut) = lire(&mut flux) else { return };
    let i = brut.windows(4).position(|w| w == b"\r\n\r\n").unwrap_or(brut.len());
    let texte = String::from_utf8_lossy(&brut).into_owned();
    let corps = String::from_utf8_lossy(&brut[(i + 4).min(brut.len())..]).into_owned();
    let ligne = texte.lines().next().unwrap_or("");
    if ligne.starts_with("POST /__scenario") {
        let regles = serde_json::from_str::<Value>(&corps).ok().and_then(|v| v.get("regles").and_then(Value::as_array).cloned()).unwrap_or_default();
        if let Ok(mut e) = etat.lock() {
            e.regles = regles.into_iter().map(|r| (r, 0)).collect();
            e.journal.clear();
        }
        return repondre(&mut flux, 200, "{}");
    }
    if ligne.starts_with("GET /__journal") {
        let j = etat.lock().map(|e| e.journal.clone()).unwrap_or_default();
        return repondre(&mut flux, 200, &serde_json::to_string(&j).unwrap_or_default());
    }
    // Masque nommé : la valeur de la ligne `host:` seule.
    let masque: String = texte.split("\r\n").map(|l| if l.starts_with("host: ") { "host: <LLM>" } else { l }).collect::<Vec<_>>().join("\r\n");
    let requete: Value = serde_json::from_str(&corps).unwrap_or(Value::Null);
    let modele = requete.get("model").and_then(Value::as_str).unwrap_or("").to_string();
    let choix = {
        let Ok(mut e) = etat.lock() else { return };
        e.journal.push(masque);
        let mut trouve = None;
        for (r, n) in e.regles.iter_mut() {
            let ok_modele = r.get("modele").and_then(Value::as_str).is_none_or(|m| m == modele);
            let ok_texte = r.get("contient").and_then(Value::as_str).is_none_or(|c| corps.contains(c));
            let ok_fois = r.get("fois").and_then(Value::as_u64).is_none_or(|f| *n < f);
            if ok_modele && ok_texte && ok_fois {
                *n += 1;
                trouve = Some(r.clone());
                break;
            }
        }
        trouve
    };
    let Some(r) = choix else { return repondre(&mut flux, 500, "{\"error\":\"aucune regle\"}") };
    if let Some(d) = r.get("delai_ms").and_then(Value::as_u64) {
        std::thread::sleep(Duration::from_millis(d));
    }
    if r.get("coupe").and_then(Value::as_bool) == Some(true) {
        return;
    }
    let code = r.get("statut").and_then(Value::as_u64).unwrap_or(200) as u16;
    repondre(&mut flux, code, r.get("corps").and_then(Value::as_str).unwrap_or(""));
}

