//! Client HTTP/1.1 minimal (std) : une requête, `Connection: close`, réponse lue jusqu'à la fin.
//! Garde les octets du corps (aucune interprétation) ; décode `Transfer-Encoding: chunked`.

use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub struct Reponse {
    pub code: u16,
    pub entetes: Vec<(String, String)>,
    pub corps: Vec<u8>,
    pub chunked: bool,
}

impl Reponse {
    pub fn entete(&self, nom: &str) -> Option<&str> {
        self.entetes.iter().find(|(k, _)| k.eq_ignore_ascii_case(nom)).map(|(_, v)| v.as_str())
    }
}

pub fn requete(adresse: &str, methode: &str, chemin: &str, entetes: &[(String, String)], corps: &[u8]) -> Result<Reponse, String> {
    let sock = adresse.to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or("adresse vide")?;
    let mut flux = TcpStream::connect_timeout(&sock, Duration::from_secs(5)).map_err(|e| e.to_string())?;
    flux.set_read_timeout(Some(Duration::from_secs(30))).map_err(|e| e.to_string())?;
    let mut tete = format!("{methode} {chemin} HTTP/1.1\r\nHost: {adresse}\r\nConnection: close\r\n");
    for (k, v) in entetes {
        tete.push_str(&format!("{k}: {v}\r\n"));
    }
    if !corps.is_empty() {
        tete.push_str(&format!("Content-Length: {}\r\n", corps.len()));
    }
    tete.push_str("\r\n");
    flux.write_all(tete.as_bytes()).and_then(|_| flux.write_all(corps)).map_err(|e| e.to_string())?;
    let mut brut = Vec::new();
    flux.read_to_end(&mut brut).map_err(|e| e.to_string())?;
    analyser(&brut)
}

pub fn analyser(brut: &[u8]) -> Result<Reponse, String> {
    let coupe = brut.windows(4).position(|w| w == b"\r\n\r\n").ok_or("réponse sans fin d'en-têtes")?;
    let tete = String::from_utf8_lossy(&brut[..coupe]).to_string();
    let mut lignes = tete.split("\r\n");
    let statut = lignes.next().ok_or("réponse vide")?;
    let code = statut.split_whitespace().nth(1).and_then(|c| c.parse::<u16>().ok()).ok_or_else(|| format!("statut illisible : {statut}"))?;
    let entetes: Vec<(String, String)> = lignes.filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect();
    let chunked = entetes.iter().any(|(k, v)| k.eq_ignore_ascii_case("transfer-encoding") && v.eq_ignore_ascii_case("chunked"));
    let reste = &brut[coupe + 4..];
    let corps = if chunked { decoder_chunked(reste)? } else { reste.to_vec() };
    Ok(Reponse { code, entetes, corps, chunked })
}

fn decoder_chunked(mut b: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let fin = b.windows(2).position(|w| w == b"\r\n").ok_or("chunk sans taille")?;
        let taille_txt = String::from_utf8_lossy(&b[..fin]).to_string();
        let taille = usize::from_str_radix(taille_txt.split(';').next().unwrap_or("").trim(), 16).map_err(|_| format!("taille de chunk illisible : {taille_txt}"))?;
        b = &b[fin + 2..];
        if taille == 0 {
            return Ok(out);
        }
        if b.len() < taille + 2 {
            return Err("chunk tronqué".into());
        }
        out.extend_from_slice(&b[..taille]);
        b = &b[taille + 2..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corps_a_longueur() -> Result<(), String> {
        let r = analyser(b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nok")?;
        assert_eq!((r.code, r.corps.as_slice(), r.chunked), (200, &b"ok"[..], false));
        assert_eq!(r.entete("content-type"), Some("text/plain"));
        Ok(())
    }

    #[test]
    fn corps_chunked_decode() -> Result<(), String> {
        let r = analyser(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n3\r\n !!\r\n0\r\n\r\n")?;
        assert_eq!(r.corps, b"hello !!");
        assert!(r.chunked);
        Ok(())
    }

    #[test]
    fn chunk_tronque_refuse() {
        assert!(analyser(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\nabc").is_err());
    }
}
