//! Serveur HTTP/1.1 minimal écrit à la main (aucune crate : précédent `alerts-hub/src/serveur.rs`).
//! Un fil par connexion, `Content-Length` seul pour le corps, `Connection: close`.
//! Phase 1 : analyse de requête et écriture de réponse, testées ; routage dans `main.rs`.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

pub const CORPS_MAX: usize = 2_000_000;
pub const INACTIVITE: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub struct Requete {
    pub methode: String,
    pub chemin: String,
    pub requete: String,
    pub entetes: Vec<(String, String)>,
    pub corps: Vec<u8>,
}

impl Requete {
    pub fn entete(&self, nom: &str) -> Option<&str> {
        self.entetes.iter().find(|(k, _)| k.eq_ignore_ascii_case(nom)).map(|(_, v)| v.as_str())
    }
}

pub struct Reponse {
    pub code: u16,
    pub entetes: Vec<(String, String)>,
    pub corps: Vec<u8>,
}

impl Reponse {
    pub fn texte(code: u16, corps: &str) -> Reponse {
        Reponse { code, entetes: vec![("Content-Type".into(), "text/plain; charset=utf-8".into())], corps: corps.as_bytes().to_vec() }
    }
    pub fn avec(mut self, nom: &str, valeur: &str) -> Reponse {
        self.entetes.push((nom.into(), valeur.into()));
        self
    }
}

fn motif(code: u16) -> &'static str {
    match code {
        200 => "OK",
        202 => "Accepted",
        302 => "Found",
        303 => "See Other",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        413 => "Payload Too Large",
        429 => "Too Many Requests",
        503 => "Service Unavailable",
        _ => "Internal Server Error",
    }
}

pub fn lire_requete<R: Read>(flux: R) -> Result<Requete, String> {
    let mut lecteur = BufReader::new(flux);
    let mut ligne = String::new();
    lecteur.read_line(&mut ligne).map_err(|e| e.to_string())?;
    let mut mots = ligne.split_whitespace();
    let (methode, cible) = match (mots.next(), mots.next()) {
        (Some(m), Some(c)) => (m.to_string(), c.to_string()),
        _ => return Err("ligne de requête illisible".into()),
    };
    let (chemin, requete) = match cible.split_once('?') {
        Some((c, q)) => (c.to_string(), q.to_string()),
        None => (cible, String::new()),
    };
    let mut entetes = Vec::new();
    loop {
        let mut l = String::new();
        let n = lecteur.read_line(&mut l).map_err(|e| e.to_string())?;
        let l = l.trim_end_matches(['\r', '\n']);
        if n == 0 || l.is_empty() {
            break;
        }
        if let Some((k, v)) = l.split_once(':') {
            entetes.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    let longueur = entetes
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, v)| v.parse::<usize>().ok())
        .unwrap_or(0);
    if longueur > CORPS_MAX {
        return Err("corps trop grand".into());
    }
    let mut corps = vec![0u8; longueur];
    lecteur.read_exact(&mut corps).map_err(|e| e.to_string())?;
    Ok(Requete { methode, chemin, requete, entetes, corps })
}

pub fn ecrire_reponse<W: Write>(mut flux: W, r: &Reponse) -> std::io::Result<()> {
    write!(flux, "HTTP/1.1 {} {}\r\n", r.code, motif(r.code))?;
    for (k, v) in &r.entetes {
        write!(flux, "{k}: {v}\r\n")?;
    }
    write!(flux, "Content-Length: {}\r\nConnection: close\r\n\r\n", r.corps.len())?;
    flux.write_all(&r.corps)?;
    flux.flush()
}

pub fn servir(flux: TcpStream, traiter: &dyn Fn(&Requete) -> Reponse) {
    let _ = flux.set_read_timeout(Some(INACTIVITE));
    let lecture = match flux.try_clone() {
        Ok(f) => f,
        Err(_) => return,
    };
    let reponse = match lire_requete(lecture) {
        Ok(r) => traiter(&r),
        Err(e) => Reponse::texte(400, &e),
    };
    let _ = ecrire_reponse(flux, &reponse);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requete_avec_corps_et_query() {
        let brut = b"POST /reporting/hooks/dozzle/main?x=1 HTTP/1.1\r\nHost: a\r\nContent-Length: 5\r\nAuthorization: Bearer t\r\n\r\nhello";
        let r = lire_requete(&brut[..]).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.methode.as_str(), r.chemin.as_str(), r.requete.as_str()), ("POST", "/reporting/hooks/dozzle/main", "x=1"));
        assert_eq!(r.corps, b"hello");
        assert_eq!(r.entete("authorization"), Some("Bearer t"));
    }

    #[test]
    fn reponse_porte_longueur_et_fermeture() {
        let mut sortie = Vec::new();
        ecrire_reponse(&mut sortie, &Reponse::texte(404, "not found")).unwrap_or_else(|e| panic!("{e}"));
        let s = String::from_utf8_lossy(&sortie);
        assert!(s.starts_with("HTTP/1.1 404 Not Found\r\n") && s.contains("Content-Length: 9\r\n") && s.ends_with("not found"));
    }

    #[test]
    fn requete_illisible_refusee() {
        assert!(lire_requete(&b"\r\n"[..]).is_err());
    }
}
