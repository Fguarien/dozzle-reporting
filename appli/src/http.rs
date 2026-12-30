//! Serveur HTTP/1.1 minimal écrit à la main (aucune crate : précédent `alerts-hub/src/serveur.rs`).
//! Un fil par connexion, `Content-Length` seul pour le corps, `Connection: close`.
//! Phase 1 : analyse de requête et écriture de réponse, testées ; routage dans `main.rs`.
//!
//! Bornes (ticket 6195), toutes avant authentification : `CONNEXIONS_MAX` fils au plus, `ECHEANCE_LECTURE` pour la requête ENTIÈRE et `ECHEANCE_ECRITURE`
//! pour la réponse entière (un délai par appel repartait à zéro à chaque octet reçu), tête bornée, corps alloué au fil de la lecture. Le temps du
//! traitement n'est compté dans aucune des deux : un appel MCP ou LLM long n'est pas coupé. Aucune réponse n'est un flux.

use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const CORPS_MAX: usize = 2_000_000;
pub const CONNEXIONS_MAX: usize = 128;
pub const ECHEANCE_LECTURE: Duration = Duration::from_secs(30);
pub const ECHEANCE_ECRITURE: Duration = Duration::from_secs(60);
pub const LIGNE_MAX: usize = 16 * 1024;
pub const ENTETES_MAX: usize = 100;
pub const TETE_MAX: usize = 64 * 1024;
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

/// Une ligne de la tête, comptée dans `reste` ; `None` en fin de flux.
fn lire_ligne<R: BufRead>(lecteur: &mut R, reste: &mut usize) -> Result<Option<String>, String> {
    let mut v = Vec::new();
    let n = lecteur.by_ref().take(LIGNE_MAX as u64 + 1).read_until(b'\n', &mut v).map_err(|e| e.to_string())?;
    if n > LIGNE_MAX {
        return Err("ligne trop longue".into());
    }
    *reste = reste.checked_sub(n).ok_or("en-têtes trop longs")?;
    if n == 0 {
        return Ok(None);
    }
    String::from_utf8(v).map(Some).map_err(|e| e.to_string())
}

pub fn lire_requete<R: Read>(flux: R) -> Result<Requete, String> {
    let mut lecteur = BufReader::new(flux);
    let mut reste = TETE_MAX;
    let ligne = lire_ligne(&mut lecteur, &mut reste)?.unwrap_or_default();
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
    let mut lignes = 0;
    while let Some(l) = lire_ligne(&mut lecteur, &mut reste)? {
        let l = l.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            break;
        }
        lignes += 1;
        if lignes > ENTETES_MAX {
            return Err("trop d'en-têtes".into());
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
    // Rien n'est réservé sur la foi de `Content-Length` : le tampon grandit avec ce qui arrive.
    let mut corps = Vec::new();
    lecteur.take(longueur as u64).read_to_end(&mut corps).map_err(|e| e.to_string())?;
    if corps.len() < longueur {
        return Err("corps tronqué".into());
    }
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

/// Prise dont chaque lecture et chaque écriture n'a que le temps restant avant `limite`.
struct Avant<'a> {
    flux: &'a TcpStream,
    limite: Instant,
}

impl Avant<'_> {
    fn nouvelle(flux: &TcpStream, delai: Duration) -> Avant<'_> {
        Avant { flux, limite: Instant::now() + delai }
    }
    /// Jamais nul : le système refuse un délai de prise nul.
    fn reste(&self) -> std::io::Result<Duration> {
        let r = self.limite.saturating_duration_since(Instant::now());
        if r.is_zero() {
            return Err(std::io::Error::new(ErrorKind::TimedOut, "délai total dépassé"));
        }
        Ok(r)
    }
}

impl Read for Avant<'_> {
    fn read(&mut self, tampon: &mut [u8]) -> std::io::Result<usize> {
        self.flux.set_read_timeout(Some(self.reste()?))?;
        self.flux.read(tampon)
    }
}

impl Write for Avant<'_> {
    fn write(&mut self, octets: &[u8]) -> std::io::Result<usize> {
        self.flux.set_write_timeout(Some(self.reste()?))?;
        self.flux.write(octets)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.flux.flush()
    }
}

/// Une place occupée ; rendue à la fin du fil, même s'il panique.
struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Un fil par connexion, `max` au plus ; au-delà : 503 sans lire la requête.
pub fn ecouter(ecoute: TcpListener, max: usize, f: impl Fn(TcpStream) + Send + Sync + 'static) {
    let occupees = Arc::new(AtomicUsize::new(0));
    let f = Arc::new(f);
    for flux in ecoute.incoming().flatten() {
        let deja = occupees.fetch_add(1, Ordering::AcqRel);
        let place = Place(occupees.clone());
        if deja >= max {
            let _ = ecrire_reponse(Avant::nouvelle(&flux, Duration::from_secs(1)), &Reponse::texte(503, "too many connections"));
            continue;
        }
        let f = f.clone();
        let lance = std::thread::Builder::new().spawn(move || {
            let _place = place;
            f(flux);
        });
        if let Err(e) = lance {
            eprintln!("connexion refusée, fil impossible : {e}");
        }
    }
}

pub fn servir(flux: TcpStream, traiter: &dyn Fn(&Requete) -> Reponse) {
    servir_sous(flux, traiter, ECHEANCE_LECTURE, ECHEANCE_ECRITURE);
}

fn servir_sous(flux: TcpStream, traiter: &dyn Fn(&Requete) -> Reponse, lecture: Duration, ecriture: Duration) {
    let reponse = match lire_requete(Avant::nouvelle(&flux, lecture)) {
        Ok(r) => traiter(&r),
        Err(e) => Reponse::texte(400, &e),
    };
    // La réponse part en un seul tampon : un appel système par ligne referait le calcul du délai pour rien.
    let mut sortie = Vec::new();
    if ecrire_reponse(&mut sortie, &reponse).is_ok() {
        let _ = Avant::nouvelle(&flux, ecriture).write_all(&sortie);
    }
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

    /// Note le plus grand tampon qu'on lui demande de remplir.
    struct Guette<'a>(&'a [u8], usize);

    impl Read for Guette<'_> {
        fn read(&mut self, tampon: &mut [u8]) -> std::io::Result<usize> {
            self.1 = self.1.max(tampon.len());
            self.0.read(tampon)
        }
    }

    #[test]
    fn corps_alloue_au_fil_de_la_lecture() {
        let brut = format!("POST / HTTP/1.1\r\nContent-Length: {CORPS_MAX}\r\n\r\nquelques octets");
        let mut g = Guette(brut.as_bytes(), 0);
        assert_eq!(lire_requete(&mut g).err().as_deref(), Some("corps tronqué"));
        assert!(g.1 < 128 * 1024, "tampon de {} octets réservé avant réception", g.1);
    }

    #[test]
    fn ligne_entetes_et_tete_bornes() {
        let refus = |brut: String| lire_requete(brut.as_bytes()).err();
        let longue = "a".repeat(LIGNE_MAX);
        assert_eq!(refus(format!("GET /{longue} HTTP/1.1\r\n\r\n")).as_deref(), Some("ligne trop longue"));
        assert_eq!(refus(format!("GET / HTTP/1.1\r\nX: {longue}\r\n\r\n")).as_deref(), Some("ligne trop longue"));
        assert_eq!(refus(format!("GET / HTTP/1.1\r\n{}\r\n", "X: 1\r\n".repeat(ENTETES_MAX + 1))).as_deref(), Some("trop d'en-têtes"));
        assert_eq!(refus(format!("GET / HTTP/1.1\r\n{}\r\n", "sans deux-points\r\n".repeat(ENTETES_MAX + 1))).as_deref(), Some("trop d'en-têtes"));
        let grosse = format!("X: {}\r\n", "a".repeat(10_000));
        assert_eq!(refus(format!("GET / HTTP/1.1\r\n{}\r\n", grosse.repeat(7))).as_deref(), Some("en-têtes trop longs"));
        // Juste dans les bornes : un gros cookie et le nombre maximal d'en-têtes passent.
        assert_eq!(refus(format!("GET / HTTP/1.1\r\nCookie: {}\r\n{}\r\n", "c".repeat(12_000), "X: 1\r\n".repeat(ENTETES_MAX - 1))), None);
    }

    /// Une connexion locale : (le client, la prise côté serveur).
    fn paire() -> (TcpStream, TcpStream) {
        let e = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        let c = TcpStream::connect(e.local_addr().unwrap_or_else(|e| panic!("{e}"))).unwrap_or_else(|e| panic!("{e}"));
        let s = e.accept().unwrap_or_else(|e| panic!("{e}")).0;
        (c, s)
    }

    fn lire_tout(mut c: &TcpStream) -> String {
        let _ = c.set_read_timeout(Some(Duration::from_secs(10)));
        let mut o = Vec::new();
        let _ = c.read_to_end(&mut o);
        String::from_utf8_lossy(&o).into_owned()
    }

    #[test]
    fn echeance_sur_la_requete_entiere() {
        let (mut client, serveur) = paire();
        // Un octet toutes les 100 ms pendant 4 s : chaque lecture aboutit, la requête ne finit pas.
        let goutte = std::thread::spawn(move || {
            for _ in 0..40 {
                if client.write_all(b"a").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        let t = Instant::now();
        servir_sous(serveur, &|_| Reponse::texte(200, "ok"), Duration::from_millis(600), Duration::from_secs(5));
        assert!(t.elapsed() < Duration::from_millis(2500), "tenue {:?}", t.elapsed());
        let _ = goutte.join();
    }

    #[test]
    fn un_traitement_long_n_est_pas_coupe() {
        let (mut client, serveur) = paire();
        client.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap_or_else(|e| panic!("{e}"));
        let long = |_: &Requete| {
            std::thread::sleep(Duration::from_millis(900));
            Reponse::texte(200, "fini")
        };
        servir_sous(serveur, &long, Duration::from_millis(300), Duration::from_millis(300));
        assert!(lire_tout(&client).ends_with("fini"));
    }

    #[test]
    fn echeance_sur_l_ecriture() {
        let (mut client, serveur) = paire();
        client.write_all(b"GET / HTTP/1.1\r\n\r\n").unwrap_or_else(|e| panic!("{e}"));
        let (fini, attente) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let gros = |_: &Requete| Reponse { code: 200, entetes: vec![], corps: vec![0; 64 * 1024 * 1024] };
            servir_sous(serveur, &gros, Duration::from_secs(5), Duration::from_millis(500));
            let _ = fini.send(());
        });
        // Le client ne lit jamais.
        assert!(attente.recv_timeout(Duration::from_secs(10)).is_ok(), "le fil reste pris par un client qui ne lit pas");
        drop(client);
    }

    #[test]
    fn plafond_de_connexions_et_places_rendues() {
        let ecoute = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        let adresse = ecoute.local_addr().unwrap_or_else(|e| panic!("{e}"));
        // Chaque connexion dit ce qu'on lui demande : tenir jusqu'à la fermeture, paniquer, ou répondre.
        std::thread::spawn(move || {
            ecouter(ecoute, 2, |mut f| {
                let mut ordre = [0u8; 1];
                let _ = f.read_exact(&mut ordre);
                match &ordre {
                    b"t" => {
                        let _ = f.write_all(b"pris");
                        let _ = f.read(&mut ordre);
                    }
                    b"p" => panic!("panique voulue par l'essai"),
                    _ => {
                        let _ = f.write_all(b"servi");
                    }
                }
            });
        });
        let demander = |ordre: &[u8]| {
            let mut c = TcpStream::connect(adresse).unwrap_or_else(|e| panic!("{e}"));
            let _ = c.write_all(ordre);
            c
        };
        let tenir = || {
            let mut c = demander(b"t");
            let mut mot = [0u8; 4];
            c.read_exact(&mut mot).unwrap_or_else(|e| panic!("{e}"));
            c
        };
        let tenues = [tenir(), tenir()];
        // Refusée sans que sa requête soit lue : rien n'est envoyé, pour ne pas provoquer de fermeture brutale.
        let refusee = TcpStream::connect(adresse).unwrap_or_else(|e| panic!("{e}"));
        assert!(lire_tout(&refusee).starts_with("HTTP/1.1 503 "));
        drop(tenues);
        let servie = || {
            let debut = Instant::now();
            while lire_tout(&demander(b"s")) != "servi" {
                assert!(debut.elapsed() < Duration::from_secs(5), "place jamais rendue");
                std::thread::sleep(Duration::from_millis(20));
            }
        };
        servie();
        // Deux fils qui paniquent rendent aussi leur place.
        for _ in 0..2 {
            let _ = lire_tout(&demander(b"p"));
        }
        servie();
        let _apres = [tenir(), tenir()];
    }
}
