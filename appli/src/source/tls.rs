//! Pile TLS du client (écarts 35 et 53) : `rustls` 0.23 avec le fournisseur `ring`, racines de confiance EMBARQUÉES (`webpki-roots`), plus, si `TLS_CA_FILE` pointe
//! un fichier PEM, les autorités de ce fichier (autorité interne du parc ; sert aussi aux tests, qui injectent la racine d'un certificat auto-signé).
//! Aucune vérification n'est jamais désactivée : un certificat inconnu, expiré ou au mauvais nom fait échouer la connexion.

use rustls::pki_types::{CertificateDer, ServerName};
use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use rustls_pki_types::pem::PemObject;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;

pub enum Flux {
    Clair(TcpStream),
    Tls(Box<StreamOwned<ClientConnection, TcpStream>>),
}

impl Read for Flux {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Flux::Clair(s) => s.read(b),
            Flux::Tls(s) => s.read(b),
        }
    }
}

impl Write for Flux {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        match self {
            Flux::Clair(s) => s.write(b),
            Flux::Tls(s) => s.write(b),
        }
    }
    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Flux::Clair(s) => s.flush(),
            Flux::Tls(s) => s.flush(),
        }
    }
}

impl Flux {
    pub fn est_tls(&self) -> bool {
        matches!(self, Flux::Tls(_))
    }
}

pub fn config() -> Result<Arc<ClientConfig>, String> {
    let mut racines = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    if let Some(chemin) = std::env::var_os("TLS_CA_FILE").filter(|c| !c.is_empty()) {
        let pem = std::fs::read(&chemin).map_err(|e| format!("TLS_CA_FILE illisible : {e}"))?;
        let mut posees = 0;
        for c in CertificateDer::pem_slice_iter(&pem) {
            let c = c.map_err(|e| format!("TLS_CA_FILE : PEM invalide : {e}"))?;
            racines.add(c).map_err(|e| format!("TLS_CA_FILE : certificat refusé : {e}"))?;
            posees += 1;
        }
        if posees == 0 {
            return Err("TLS_CA_FILE : aucun certificat".into());
        }
    }
    let fournisseur = Arc::new(rustls::crypto::ring::default_provider());
    let c = ClientConfig::builder_with_provider(fournisseur)
        .with_protocol_versions(&[&rustls::version::TLS13, &rustls::version::TLS12])
        .map_err(|e| format!("TLS : {e}"))?
        .with_root_certificates(racines)
        .with_no_client_auth();
    Ok(Arc::new(c))
}

/// Enveloppe `tcp` d'une session TLS vers `hote` (sans port : nom pour SNI et pour la vérification du certificat).
pub fn envelopper(tcp: TcpStream, hote: &str) -> Result<Flux, String> {
    let nom = ServerName::try_from(hote.to_string()).map_err(|e| format!("nom de serveur invalide {hote} : {e}"))?;
    let conn = ClientConnection::new(config()?, nom).map_err(|e| format!("TLS : {e}"))?;
    Ok(Flux::Tls(Box::new(StreamOwned::new(conn, tcp))))
}

#[cfg(test)]
mod tests {
    use super::super::client;
    use super::super::tls_essai::{fabriquer, http, serveur, VERROU_ENV};
    use std::time::Duration;

    const D: Duration = Duration::from_secs(5);

    fn sous_verrou() -> std::sync::MutexGuard<'static, ()> {
        let g = VERROU_ENV.lock().unwrap_or_else(|p| p.into_inner());
        std::env::remove_var("TLS_CA_FILE");
        g
    }

    #[test]
    fn requete_https_racine_injectee_octets_exacts() {
        let _g = sous_verrou();
        let cert = fabriquer(&["127.0.0.1", "localhost"]);
        cert.faire_confiance();
        let (port, journal) = serveur(&cert, true, |_| http(200, "Content-Type: application/json\r\n", "{\"ok\":1}"));
        for hote in ["127.0.0.1", "localhost"] {
            let r = client::requete("POST", &format!("https://{hote}:{port}/a/b?c=1"), &[("accept".into(), "application/json".into())], Some(b"x=1"), D).unwrap_or_else(|e| panic!("{e}"));
            assert_eq!((r.code, r.texte().as_str()), (200, "{\"ok\":1}"));
        }
        let j = journal.lock().unwrap_or_else(|p| p.into_inner()).clone();
        assert_eq!(j[0], format!("POST /a/b?c=1 HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\nConnection: close\r\naccept: application/json\r\nContent-Length: 3\r\n\r\nx=1"));
        assert!(j[1].contains(&format!("Host: localhost:{port}\r\n")));
    }

    #[test]
    fn racine_inconnue_refusee() {
        let _g = sous_verrou();
        let cert = fabriquer(&["127.0.0.1"]);
        let (port, journal) = serveur(&cert, true, |_| http(200, "", "secret"));
        let e = client::requete("GET", &format!("https://127.0.0.1:{port}/"), &[], None, D).err().unwrap_or_default();
        assert!(e.contains("TLS") || e.contains("lecture") || e.contains("écriture"), "{e}");
        assert!(journal.lock().unwrap_or_else(|p| p.into_inner()).is_empty(), "aucune requête ne doit partir vers un serveur non reconnu");
    }

    #[test]
    fn mauvais_nom_refuse_meme_avec_racine_de_confiance() {
        let _g = sous_verrou();
        let cert = fabriquer(&["autre.test"]);
        cert.faire_confiance();
        let (port, journal) = serveur(&cert, true, |_| http(200, "", "secret"));
        assert!(client::requete("GET", &format!("https://127.0.0.1:{port}/"), &[], None, D).is_err());
        assert!(journal.lock().unwrap_or_else(|p| p.into_inner()).is_empty());
    }

    #[test]
    fn requete_undici_https_avec_et_sans_close_notify() {
        let _g = sous_verrou();
        let cert = fabriquer(&["127.0.0.1"]);
        cert.faire_confiance();
        for propre in [true, false] {
            let (port, journal) = serveur(&cert, propre, |_| http(200, "", "bonjour"));
            let r = client::requete_undici("POST", &format!("https://127.0.0.1:{port}/v1/chat"), &[("Content-Type".into(), "application/json".into())], Some(b"{}"), D).unwrap_or_else(|e| panic!("propre={propre} : {e}"));
            assert_eq!((r.code, r.texte().as_str()), (200, "bonjour"));
            let j = journal.lock().unwrap_or_else(|p| p.into_inner()).clone();
            assert!(j[0].starts_with(&format!("POST /v1/chat HTTP/1.1\r\nhost: 127.0.0.1:{port}\r\nconnection: keep-alive\r\n")), "{}", j[0]);
        }
    }

    #[test]
    fn corps_tronque_sans_close_notify_est_une_erreur() {
        let _g = sous_verrou();
        let cert = fabriquer(&["127.0.0.1"]);
        cert.faire_confiance();
        let (port, _) = serveur(&cert, false, |_| b"HTTP/1.1 200 OK\r\nContent-Length: 50\r\nConnection: close\r\n\r\ncourt".to_vec());
        let e = client::requete("GET", &format!("https://127.0.0.1:{port}/"), &[], None, D).err().unwrap_or_default();
        assert!(e.contains("tronqué"), "{e}");
    }

    #[test]
    fn fichier_ca_invalide_est_une_erreur() {
        let _g = sous_verrou();
        let chemin = std::env::temp_dir().join(format!("dzr-ca-vide-{}.pem", std::process::id()));
        std::fs::write(&chemin, "pas un pem\n").unwrap_or_else(|e| panic!("{e}"));
        std::env::set_var("TLS_CA_FILE", &chemin);
        assert!(super::config().err().is_some_and(|e| e.contains("TLS_CA_FILE")));
        std::env::remove_var("TLS_CA_FILE");
        assert!(super::config().is_ok());
        assert!(webpki_roots::TLS_SERVER_ROOTS.len() > 100, "racines embarquées");
    }
}
