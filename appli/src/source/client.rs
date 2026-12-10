//! Client HTTP/1.1 minimal (http seul, aucune crate) pour les sources du collecteur : Prometheus et Dozzle sont sur le réseau
//! interne du parc. `Connection: close`, corps lu jusqu'à la fin ; `Content-Length`, `chunked` et corps délimité par la
//! fermeture sont compris. Un corps de plus de `CORPS_MAX` est une erreur (la liste de Dozzle pèse ~0,5 Mo).

use std::io::{Read, Write};
use super::tls::{self, Flux};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

pub const CORPS_MAX: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Rep {
    pub code: u16,
    pub entetes: Vec<(String, String)>,
    pub corps: Vec<u8>,
}

impl Rep {
    pub fn entete(&self, nom: &str) -> Option<&str> {
        self.entetes.iter().find(|(k, _)| k.eq_ignore_ascii_case(nom)).map(|(_, v)| v.as_str())
    }
    pub fn texte(&self) -> String {
        String::from_utf8_lossy(&self.corps).into_owned()
    }
}

/// `http(s)://hôte[:port]/chemin?requête` découpé (port par défaut : 80, ou 443 en `https://`).
pub fn decouper(url: &str) -> Result<(String, String), String> {
    let (reste, port_defaut) = match (url.strip_prefix("http://"), url.strip_prefix("https://")) {
        (Some(r), _) => (r, 80),
        (_, Some(r)) => (r, 443),
        _ => return Err(format!("URL non http : {url}")),
    };
    let (autorite, chemin) = match reste.find('/') {
        Some(i) => (&reste[..i], &reste[i..]),
        None => (reste, "/"),
    };
    if autorite.is_empty() {
        return Err(format!("URL sans hôte : {url}"));
    }
    let hote = if autorite.contains(':') { autorite.to_string() } else { format!("{autorite}:{port_defaut}") };
    Ok((hote, chemin.to_string()))
}

/// Ouvre la connexion TCP (bornée par `delai`) et, pour une URL `https://`, y pose la session TLS (nom vérifié = l'hôte de l'URL).
fn ouvrir(url: &str, hote: &str, delai: Duration) -> Result<Flux, String> {
    let adresses: Vec<_> = hote.to_socket_addrs().map_err(|e| format!("résolution de {hote} : {e}"))?.collect();
    if adresses.is_empty() {
        return Err(format!("{hote} : aucune adresse"));
    }
    // Toutes les adresses dans l'ordre (un nom peut rendre ::1 avant 127.0.0.1) : la première qui répond.
    let mut derniere = String::new();
    let mut ouverte = None;
    for adr in &adresses {
        match TcpStream::connect_timeout(adr, delai) {
            Ok(s) => {
                ouverte = Some(s);
                break;
            }
            Err(e) => derniere = e.to_string(),
        }
    }
    let tcp = ouverte.ok_or_else(|| format!("connexion à {hote} : {derniere}"))?;
    tcp.set_read_timeout(Some(delai)).map_err(|e| e.to_string())?;
    tcp.set_write_timeout(Some(delai)).map_err(|e| e.to_string())?;
    if url.starts_with("https://") {
        let nom = hote.rsplit_once(':').map_or(hote, |(n, _)| n).trim_matches(['[', ']']);
        tls::envelopper(tcp, nom).map_err(|e| format!("TLS vers {hote} : {e}"))
    } else {
        Ok(Flux::Clair(tcp))
    }
}

/// Autorité pour la ligne `Host` : le port par défaut du schéma est omis.
fn autorite_host(url: &str, hote: &str) -> String {
    let defaut = if url.starts_with("https://") { ":443" } else { ":80" };
    hote.strip_suffix(defaut).unwrap_or(hote).to_string()
}

/// Un flux TLS fermé sans `close_notify` après une réponse complète n'est pas une erreur (serveurs `Connection: close`) ; la troncature se voit à `analyser`.
fn fin_acceptable(e: &std::io::Error, flux: &Flux) -> bool {
    flux.est_tls() && e.kind() == std::io::ErrorKind::UnexpectedEof
}

/// Encodage pour une valeur de paramètre d'URL (RFC 3986, tout sauf les non réservés).
pub fn encoder(v: &str) -> String {
    let mut o = String::new();
    for b in v.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

fn dechunk(brut: &[u8]) -> Result<Vec<u8>, String> {
    let mut sortie = Vec::new();
    let mut i = 0;
    loop {
        let fin = brut[i..].windows(2).position(|w| w == b"\r\n").ok_or("chunk : taille sans fin de ligne")?;
        let ligne = std::str::from_utf8(&brut[i..i + fin]).map_err(|_| "chunk : taille illisible")?;
        let taille = usize::from_str_radix(ligne.split(';').next().unwrap_or("").trim(), 16).map_err(|_| "chunk : taille illisible")?;
        i += fin + 2;
        if taille == 0 {
            return Ok(sortie);
        }
        if i + taille > brut.len() {
            return Err("chunk : corps tronqué".into());
        }
        sortie.extend_from_slice(&brut[i..i + taille]);
        i += taille + 2;
    }
}

pub fn analyser(brut: &[u8]) -> Result<Rep, String> {
    let sep = brut.windows(4).position(|w| w == b"\r\n\r\n").ok_or("réponse sans fin d'en-têtes")?;
    let tete = String::from_utf8_lossy(&brut[..sep]).into_owned();
    let mut lignes = tete.split("\r\n");
    let statut = lignes.next().unwrap_or("");
    let code = statut.split(' ').nth(1).and_then(|c| c.parse::<u16>().ok()).ok_or_else(|| format!("ligne de statut illisible : {statut:?}"))?;
    let entetes: Vec<(String, String)> = lignes.filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))).collect();
    let corps_brut = &brut[sep + 4..];
    let val = |n: &str| entetes.iter().find(|(k, _)| k.eq_ignore_ascii_case(n)).map(|(_, v)| v.to_ascii_lowercase());
    let corps = if val("transfer-encoding").is_some_and(|v| v.contains("chunked")) {
        dechunk(corps_brut)?
    } else if let Some(n) = val("content-length").and_then(|v| v.parse::<usize>().ok()) {
        if corps_brut.len() < n {
            return Err("corps tronqué (Content-Length)".into());
        }
        corps_brut[..n].to_vec()
    } else {
        corps_brut.to_vec()
    };
    Ok(Rep { code, entetes, corps })
}

/// Une requête, une réponse. `delai` borne la connexion ET chaque lecture.
pub fn requete(methode: &str, url: &str, entetes: &[(String, String)], corps: Option<&[u8]>, delai: Duration) -> Result<Rep, String> {
    let (hote, chemin) = decouper(url)?;
    if entetes.iter().any(|(k, v)| k.contains(['\r', '\n']) || v.contains(['\r', '\n'])) {
        return Err("en-tête avec saut de ligne refusé".into());
    }
    let mut flux = ouvrir(url, &hote, delai)?;
    // `Host` fourni par l'appelant (U6 : l'émetteur OIDC est joint par une adresse interne mais se nomme par son adresse publique) : pas de second `Host`.
    let hote_ligne = if entetes.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) { String::new() } else if url.starts_with("https://") { format!("Host: {}\r\n", autorite_host(url, &hote)) } else { format!("Host: {hote}\r\n") };
    let mut req = format!("{methode} {chemin} HTTP/1.1\r\n{hote_ligne}Connection: close\r\n");
    for (k, v) in entetes {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(c) = corps {
        req.push_str(&format!("Content-Length: {}\r\n", c.len()));
    }
    req.push_str("\r\n");
    flux.write_all(req.as_bytes()).map_err(|e| format!("écriture : {e}"))?;
    if let Some(c) = corps {
        flux.write_all(c).map_err(|e| format!("écriture du corps : {e}"))?;
    }
    flux.flush().map_err(|e| format!("écriture : {e}"))?;
    let mut brut = Vec::new();
    if let Err(e) = (&mut flux).take(CORPS_MAX as u64 + 65_536).read_to_end(&mut brut) {
        if !fin_acceptable(&e, &flux) {
            return Err(format!("lecture : {e}"));
        }
    }
    if brut.len() > CORPS_MAX {
        return Err("réponse trop grosse".into());
    }
    analyser(&brut)
}

/// Lit UNE réponse HTTP sur une connexion qui reste ouverte (`keep-alive`) : jusqu'à la fin annoncée par `Content-Length`,
/// par le découpage `chunked` ou par la fermeture quand rien n'est annoncé.
fn lire_une_reponse(flux: &mut Flux) -> Result<Vec<u8>, String> {
    let mut brut: Vec<u8> = Vec::new();
    let mut tampon = [0u8; 16_384];
    loop {
        let n = match flux.read(&mut tampon) {
            Ok(n) => n,
            Err(e) if fin_acceptable(&e, flux) => 0,
            Err(e) => return Err(format!("lecture : {e}")),
        };
        if n == 0 {
            return Ok(brut);
        }
        brut.extend_from_slice(&tampon[..n]);
        if brut.len() > CORPS_MAX {
            return Err("réponse trop grosse".into());
        }
        let Some(sep) = brut.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
        let tete = String::from_utf8_lossy(&brut[..sep]).to_ascii_lowercase();
        let corps = brut.len() - (sep + 4);
        let code = tete.split(' ').nth(1).and_then(|c| c.parse::<u16>().ok()).unwrap_or(0);
        if code == 204 || code == 304 || (100..200).contains(&code) {
            return Ok(brut);
        }
        if tete.contains("transfer-encoding: chunked") {
            if brut.ends_with(b"0\r\n\r\n") {
                return Ok(brut);
            }
        } else if let Some(l) = tete.lines().find_map(|l| l.strip_prefix("content-length:")).and_then(|v| v.trim().parse::<usize>().ok()) {
            if corps >= l {
                return Ok(brut);
            }
        }
    }
}

/// Même requête que [`requete`], écrite comme le `fetch` de Node (undici) l'écrit : `host`, `connection: keep-alive`, les
/// en-têtes de l'appelant dans leur ordre, puis ceux que undici ajoute (`content-type` d'un corps texte, `accept`, `accept-language`,
/// `sec-fetch-mode`, `user-agent`, `accept-encoding`, `content-length`). L'oracle de l'unité 2 enregistre ces octets : un faux serveur
/// du banc les compare tels quels (écart 21 : seul le port de la ligne `host` est masqué, il change à chaque essai).
pub fn requete_undici(methode: &str, url: &str, entetes: &[(String, String)], corps: Option<&[u8]>, delai: Duration) -> Result<Rep, String> {
    let (hote, chemin) = decouper(url)?;
    if entetes.iter().any(|(k, v)| k.contains(['\r', '\n']) || v.contains(['\r', '\n'])) {
        return Err("en-tête avec saut de ligne refusé".into());
    }
    let mut flux = ouvrir(url, &hote, delai)?;
    let autorite = &autorite_host(url, &hote);
    let a = |n: &str| entetes.iter().any(|(k, _)| k.eq_ignore_ascii_case(n));
    let mut req = format!("{methode} {chemin} HTTP/1.1\r\nhost: {autorite}\r\nconnection: keep-alive\r\n");
    for (k, v) in entetes {
        req.push_str(&format!("{k}: {v}\r\n"));
    }
    if corps.is_some() && !a("content-type") {
        req.push_str("content-type: text/plain;charset=UTF-8\r\n");
    }
    if !a("accept") {
        req.push_str("accept: */*\r\n");
    }
    req.push_str("accept-language: *\r\nsec-fetch-mode: cors\r\nuser-agent: node\r\naccept-encoding: gzip, deflate\r\n");
    if let Some(c) = corps {
        req.push_str(&format!("content-length: {}\r\n", c.len()));
    } else if matches!(methode, "POST" | "PUT" | "PATCH") {
        req.push_str("content-length: 0\r\n");
    }
    req.push_str("\r\n");
    flux.write_all(req.as_bytes()).map_err(|e| format!("écriture : {e}"))?;
    if let Some(c) = corps {
        flux.write_all(c).map_err(|e| format!("écriture du corps : {e}"))?;
    }
    flux.flush().map_err(|e| format!("écriture : {e}"))?;
    analyser(&lire_une_reponse(&mut flux)?)
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    /// Faux serveur : sert les réponses brutes dans l'ordre, journalise chaque requête reçue à l'octet (en-têtes + corps).
    pub fn faux(reponses: Vec<Vec<u8>>) -> (String, Arc<Mutex<Vec<String>>>) {
        let ecoute = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        let url = format!("http://{}", ecoute.local_addr().unwrap_or_else(|e| panic!("{e}")));
        let journal = Arc::new(Mutex::new(Vec::new()));
        let j = journal.clone();
        std::thread::spawn(move || {
            for rep in reponses {
                let Ok((flux, _)) = ecoute.accept() else { return };
                let mut lecteur = BufReader::new(flux);
                let mut tete = String::new();
                let mut n = 0usize;
                loop {
                    let mut l = String::new();
                    if lecteur.read_line(&mut l).unwrap_or(0) == 0 || l == "\r\n" {
                        break;
                    }
                    if let Some(v) = l.to_ascii_lowercase().strip_prefix("content-length:") {
                        n = v.trim().parse().unwrap_or(0);
                    }
                    tete.push_str(&l);
                }
                let mut corps = vec![0u8; n];
                let _ = lecteur.read_exact(&mut corps);
                tete.push_str(&String::from_utf8_lossy(&corps));
                if let Ok(mut g) = j.lock() {
                    g.push(tete);
                }
                let _ = lecteur.get_mut().write_all(&rep);
            }
        });
        (url, journal)
    }

    pub fn http(code: u16, entetes: &str, corps: &str) -> Vec<u8> {
        format!("HTTP/1.1 {code} X\r\n{entetes}Content-Length: {}\r\n\r\n{corps}", corps.len()).into_bytes()
    }

    #[test]
    fn decoupe_et_encode() {
        assert_eq!(decouper("http://prom:9090/api/v1?q=1").unwrap_or_default(), ("prom:9090".to_string(), "/api/v1?q=1".to_string()));
        assert_eq!(decouper("http://prom").unwrap_or_default().0, "prom:80");
        assert_eq!(decouper("https://x/p").unwrap_or_default(), ("x:443".to_string(), "/p".to_string()));
        assert!(decouper("ftp://x/").is_err());
        assert_eq!(encoder("a b{c}=\"é\""), "a%20b%7Bc%7D%3D%22%C3%A9%22");
    }

    #[test]
    fn corps_content_length_chunked_et_ferme() {
        let r = analyser(b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabcXX").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.code, r.corps.as_slice()), (200, &b"abc"[..]));
        let r = analyser(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=1\r\nde\r\n0\r\n\r\n").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(r.corps, b"abcde");
        let r = analyser(b"HTTP/1.1 404 Not Found\r\nX-A: b\r\n\r\nreste").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.code, r.entete("x-a"), r.corps.as_slice()), (404, Some("b"), &b"reste"[..]));
        assert!(analyser(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nabc").is_err());
        assert!(analyser(b"n'importe quoi").is_err());
    }

    #[test]
    fn aller_retour_sur_faux_serveur() {
        let (url, j) = faux(vec![http(200, "X-Id: 7\r\n", "bonjour")]);
        let r = requete("POST", &format!("{url}/p?x=1"), &[("Accept".into(), "a/b".into())], Some(b"corps"), Duration::from_secs(5)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((r.code, r.entete("x-id"), r.texte().as_str()), (200, Some("7"), "bonjour"));
        let vu = j.lock().map(|g| g.clone()).unwrap_or_default();
        assert!(vu[0].starts_with("POST /p?x=1 HTTP/1.1\r\n") && vu[0].contains("Accept: a/b\r\n") && vu[0].ends_with("corps"), "{vu:?}");
    }

    #[test]
    fn en_tete_avec_saut_de_ligne_refuse() {
        let e = requete("GET", "http://127.0.0.1:1/", &[("A".into(), "b\r\nX: y".into())], None, Duration::from_millis(200));
        assert_eq!(e.err().as_deref(), Some("en-tête avec saut de ligne refusé"));
    }
}
