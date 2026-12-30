//! Le binaire réel : journal d'accès (une ligne `access:` par requête, jamais `/healthz`) et arrêt propre (SIGTERM → code 0).

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

fn get(port: u16, chemin: &str) -> Option<String> {
    let mut s = TcpStream::connect(("127.0.0.1", port)).ok()?;
    s.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
    write!(s, "GET {chemin} HTTP/1.1\r\nHost: a\r\nConnection: close\r\n\r\n").ok()?;
    // la lecture peut finir en erreur (fermeture brutale du pair) APRÈS la réponse : on garde ce qui est arrivé
    let mut o = Vec::new();
    let _ = s.read_to_end(&mut o);
    if o.is_empty() {
        return None;
    }
    Some(String::from_utf8_lossy(&o).into_owned())
}

/// Un port libre au moment de la demande, choisi par le système. Il peut être repris avant que le binaire l'ouvre : `lancer` en redemande un.
fn port_libre() -> u16 {
    TcpListener::bind("0.0.0.0:0").and_then(|l| l.local_addr()).expect("port libre").port()
}

/// Lance le binaire et attend qu'il réponde. Un binaire sorti avant d'écouter (port pris) est relancé sur un autre port, cinq fois au plus.
fn lancer() -> (Child, u16) {
    for _ in 0..5 {
        let port = port_libre();
        let mut enfant = Command::new(env!("CARGO_BIN_EXE_dozzle-reporting"))
            .env_clear()
            .env("DOZZLE_URL", "http://127.0.0.1:1")
            .env("PORT", port.to_string())
            .env("WEB_DIR", concat!(env!("CARGO_MANIFEST_DIR"), "/../web"))
            .stdout(Stdio::piped())
            .spawn()
            .expect("lancement du binaire");
        let debut = Instant::now();
        while enfant.try_wait().expect("try_wait").is_none() {
            // Le code 200 est exigé : un `connect` sur un port encore fermé peut se joindre à lui-même et relire sa propre requête.
            if get(port, "/healthz").is_some_and(|r| r.starts_with("HTTP/1.1 200")) {
                return (enfant, port);
            }
            assert!(debut.elapsed() < Duration::from_secs(10), "le binaire n'écoute pas");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
    panic!("le binaire sort avant d'écouter, cinq fois de suite");
}

#[test]
fn journal_d_acces_et_arret_sur_sigterm() {
    let (mut enfant, port) = lancer();
    let r = get(port, "/inconnu?secret=1").expect("réponse du serveur");
    assert!(r.starts_with("HTTP/1.1 404"), "{r}");
    // SAFETY: `kill` (libc) avec le pid d'un enfant vivant que ce test a lancé et qu'il n'a pas encore attendu.
    let rc = unsafe { kill(i32::try_from(enfant.id()).expect("pid"), 15) };
    assert_eq!(rc, 0, "kill -TERM");
    let fin = Instant::now();
    let code = loop {
        if let Some(c) = enfant.try_wait().expect("try_wait") {
            break c;
        }
        assert!(fin.elapsed() < Duration::from_secs(2), "pas d'arrêt sous 2 s");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!(code.code(), Some(0), "arrêt propre = code 0");
    let mut sortie = String::new();
    enfant.stdout.take().expect("stdout").read_to_string(&mut sortie).expect("lecture");
    assert!(sortie.contains(" access: GET /inconnu 404 user=- ip=127.0.0.1\n"), "journal : {sortie}");
    assert!(!sortie.contains("access: GET /healthz"), "healthz ne se journalise pas : {sortie}");
    assert!(!sortie.contains("secret=1"), "jamais de query string : {sortie}");
    assert!(sortie.contains(" stopping\n"), "{sortie}");
}
