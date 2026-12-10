//! Outils d'essai TLS : un certificat AUTO-SIGNÉ fabriqué à la main (DER, signé ECDSA P-256 par `ring`) et un faux serveur HTTPS (rustls, côté serveur) qui journalise
//! chaque requête reçue à l'octet. La racine du certificat est injectée par `TLS_CA_FILE` ; `VERROU_ENV` sérialise les essais qui posent cette variable
//! (nextest isole déjà chaque essai dans son processus : le verrou protège un `cargo test` ordinaire).

use ring::rand::SystemRandom;
use ring::signature::{EcdsaKeyPair, KeyPair, ECDSA_P256_SHA256_ASN1_SIGNING};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::{ServerConfig, ServerConnection, StreamOwned};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

pub static VERROU_ENV: Mutex<()> = Mutex::new(());

pub struct Certificat {
    pub der: Vec<u8>,
    pub pkcs8: Vec<u8>,
}

fn tlv(tag: u8, c: &[u8]) -> Vec<u8> {
    let mut o = vec![tag];
    match c.len() {
        n if n < 128 => o.push(n as u8),
        n if n < 256 => o.extend([0x81, n as u8]),
        n => o.extend([0x82, (n >> 8) as u8, n as u8]),
    }
    o.extend_from_slice(c);
    o
}

fn nom(cn: &str) -> Vec<u8> {
    let attr = [tlv(0x06, &[0x55, 0x04, 0x03]), tlv(0x0c, cn.as_bytes())].concat();
    tlv(0x30, &tlv(0x31, &tlv(0x30, &attr)))
}

/// Certificat auto-signé valable de 2025 à 2049, dont les noms alternatifs sont `noms` (DNS, ou IPv4 s'ils se lisent `a.b.c.d`).
pub fn fabriquer(noms: &[&str]) -> Certificat {
    let alea = SystemRandom::new();
    let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &alea).unwrap_or_else(|e| panic!("clé : {e}"));
    let paire = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &alea).unwrap_or_else(|e| panic!("clé : {e}"));
    let alg = tlv(0x30, &tlv(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]));
    let spki = tlv(
        0x30,
        &[
            tlv(0x30, &[tlv(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01]), tlv(0x06, &[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x03, 0x01, 0x07])].concat()),
            tlv(0x03, &[&[0u8][..], paire.public_key().as_ref()].concat()),
        ]
        .concat(),
    );
    let mut sans = Vec::new();
    for n in noms {
        let ip: Vec<u8> = n.split('.').filter_map(|x| x.parse::<u8>().ok()).collect();
        if ip.len() == 4 && n.split('.').count() == 4 {
            sans.extend(tlv(0x87, &ip));
        } else {
            sans.extend(tlv(0x82, n.as_bytes()));
        }
    }
    let ext = tlv(0x30, &[tlv(0x06, &[0x55, 0x1d, 0x11]), tlv(0x04, &tlv(0x30, &sans))].concat());
    let validite = tlv(0x30, &[tlv(0x17, b"250101000000Z"), tlv(0x17, b"490101000000Z")].concat());
    let tbs = tlv(
        0x30,
        &[
            tlv(0xa0, &tlv(0x02, &[2])),
            tlv(0x02, &[1]),
            alg.clone(),
            nom("essai"),
            validite,
            nom("essai"),
            spki,
            tlv(0xa3, &tlv(0x30, &ext)),
        ]
        .concat(),
    );
    let sig = paire.sign(&alea, &tbs).unwrap_or_else(|e| panic!("signature : {e}"));
    let der = tlv(0x30, &[tbs, alg, tlv(0x03, &[&[0u8][..], sig.as_ref()].concat())].concat());
    Certificat { der, pkcs8: pkcs8.as_ref().to_vec() }
}

fn base64_std(o: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for c in o.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

impl Certificat {
    pub fn pem(&self) -> String {
        let b = base64_std(&self.der);
        let lignes: Vec<&str> = b.as_bytes().chunks(64).map(|c| std::str::from_utf8(c).unwrap_or("")).collect();
        format!("-----BEGIN CERTIFICATE-----\n{}\n-----END CERTIFICATE-----\n", lignes.join("\n"))
    }

    /// Pose `TLS_CA_FILE` sur ce certificat (fichier dans le dossier temporaire du processus). À appeler sous `VERROU_ENV`.
    pub fn faire_confiance(&self) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let chemin = std::env::temp_dir().join(format!("dzr-ca-{}-{}.pem", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        std::fs::write(&chemin, self.pem()).unwrap_or_else(|e| panic!("{e}"));
        std::env::set_var("TLS_CA_FILE", &chemin);
    }
}

/// Faux serveur HTTPS : `reponse(requete_brute)` rend les octets à renvoyer ; `ferme_proprement` : envoie `close_notify`. Rend `(port, journal)`.
pub fn serveur(cert: &Certificat, ferme_proprement: bool, reponse: impl Fn(&str) -> Vec<u8> + Send + 'static) -> (u16, Arc<Mutex<Vec<String>>>) {
    serveur_sur("127.0.0.1:0", cert, ferme_proprement, reponse)
}

/// Comme `serveur`, sur l'adresse d'écoute donnée (`0.0.0.0:0` : le banc doit être joint par un conteneur d'un autre hôte).
pub fn serveur_sur(adresse: &str, cert: &Certificat, ferme_proprement: bool, reponse: impl Fn(&str) -> Vec<u8> + Send + 'static) -> (u16, Arc<Mutex<Vec<String>>>) {
    let fournisseur = Arc::new(rustls::crypto::ring::default_provider());
    let cle = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(cert.pkcs8.clone()));
    let config = ServerConfig::builder_with_provider(fournisseur)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .unwrap_or_else(|e| panic!("{e}"))
        .with_no_client_auth()
        .with_single_cert(vec![CertificateDer::from(cert.der.clone())], cle)
        .unwrap_or_else(|e| panic!("{e}"));
    let config = Arc::new(config);
    let ecoute = TcpListener::bind(adresse).unwrap_or_else(|e| panic!("{e}"));
    let port = ecoute.local_addr().map_or(0, |a| a.port());
    let journal = Arc::new(Mutex::new(Vec::new()));
    let j = journal.clone();
    std::thread::spawn(move || {
        for tcp in ecoute.incoming().flatten() {
            let Ok(conn) = ServerConnection::new(config.clone()) else { continue };
            let mut flux = StreamOwned::new(conn, tcp);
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
            if tete_fin == 0 {
                continue; // poignée de main refusée par le client : rien à servir
            }
            let texte = String::from_utf8_lossy(&brut).into_owned();
            let rep = reponse(&texte);
            j.lock().unwrap_or_else(|p| p.into_inner()).push(texte);
            let _ = flux.write_all(&rep);
            let _ = flux.flush();
            if ferme_proprement {
                flux.conn.send_close_notify();
                let _ = flux.flush();
            }
        }
    });
    (port, journal)
}

pub fn http(code: u16, entetes: &str, corps: &str) -> Vec<u8> {
    format!("HTTP/1.1 {code} X\r\n{entetes}Content-Length: {}\r\nConnection: close\r\n\r\n{corps}", corps.len()).into_bytes()
}
