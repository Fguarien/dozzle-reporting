//! SMTP en clair, sans AUTH ni STARTTLS (port de `src/notify/smtp.ts`) : le relais du parc l'accepte des hôtes du tailnet qu'il liste.
//! Même dialogue, mêmes octets : `EHLO dozzle-reporting`, `MAIL FROM:<..>`, `RCPT TO:<..>`, `DATA`, message, `QUIT` (la casse fait
//! partie de l'oracle). Même machine à états que le TS, y compris ses défauts, repris tels quels :
//! - un code inattendu écrit `QUIT` et attend ; si la réponse à ce `QUIT` porte le code attendu à l'étape en cours, l'envoi échoue
//!   avec `smtp <code>` ; sinon un autre `QUIT` part, et ainsi de suite jusqu'au délai (`smtp timeout`) ;
//! - une connexion fermée par le serveur n'est pas détectée : l'ancien attend le délai, le port aussi.

use crate::alerts::rogne_js;
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

pub struct Message<'a> {
    pub hote: &'a str,
    pub port: u16,
    pub de: &'a str,
    pub a: &'a str,
    pub sujet: &'a str,
    pub texte: &'a str,
    pub delai_ms: u64,
}

pub fn base64(o: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::new();
    for b in o.chunks(3) {
        let n = (u32::from(b[0]) << 16) | (u32::from(*b.get(1).unwrap_or(&0)) << 8) | u32::from(*b.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= b.len() {
                s.push(char::from(T[((n >> (18 - 6 * k)) & 63) as usize]));
            } else {
                s.push('=');
            }
        }
    }
    s
}

/// `header(name, value)` : sauts de ligne → espace, `trim()` JavaScript, mot encodé base64 si autre chose que de l'ASCII imprimable.
pub fn en_tete(nom: &str, valeur: &str) -> String {
    let mut v = String::new();
    let mut dans = false;
    for c in valeur.chars() {
        if c == '\r' || c == '\n' {
            if !dans {
                v.push(' ');
            }
            dans = true;
        } else {
            v.push(c);
            dans = false;
        }
    }
    let v = rogne_js(&v);
    if v.chars().all(|c| ('\u{20}'..='\u{7e}').contains(&c)) {
        format!("{nom}: {v}")
    } else {
        format!("{nom}: =?UTF-8?B?{}?=", base64(v.as_bytes()))
    }
}

/// `new Date().toUTCString()` : « Fri, 15 Jan 2027 08:00:00 GMT ».
pub fn date_utc(ms: i64) -> String {
    const JOURS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MOIS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let jours = ms.div_euclid(86_400_000);
    let (y, m, d) = crate::horloge::civil(jours);
    let r = ms.rem_euclid(86_400_000);
    let sem = usize::try_from((jours + 4).rem_euclid(7)).unwrap_or(0);
    format!("{}, {d:02} {} {y:04} {:02}:{:02}:{:02} GMT", JOURS[sem], MOIS[usize::try_from(m - 1).unwrap_or(0)], r / 3_600_000, r / 60_000 % 60, r / 1000 % 60)
}

/// `text.replace(/\r?\n/g, "\r\n").replace(/^\./gm, "..")` : `^` (drapeau `m`) suit aussi `\r`, U+2028 et U+2029.
fn corps_du_message(texte: &str) -> String {
    let mut crlf = String::new();
    let mut prec = ' ';
    for c in texte.chars() {
        if c == '\n' && prec == '\r' {
            // `\r\n` : déjà bon, le `\r` est parti avec le caractère précédent
            crlf.push('\n');
        } else if c == '\n' {
            crlf.push_str("\r\n");
        } else {
            crlf.push(c);
        }
        prec = c;
    }
    let mut o = String::new();
    let mut debut = true;
    for c in crlf.chars() {
        if c == '.' && debut {
            o.push('.');
        }
        o.push(c);
        debut = matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}');
    }
    o
}

fn attendu(etape: u32) -> u32 {
    match etape {
        0 => 220,
        4 => 354,
        6 => 221,
        _ => 250,
    }
}

/// Envoie un message. `now_ms` fixe l'en-tête `Date:` (horloge injectée).
pub fn envoyer(m: &Message, now_ms: i64) -> Result<(), String> {
    let corps = corps_du_message(m.texte);
    let donnees = [
        en_tete("From", m.de),
        en_tete("To", m.a),
        en_tete("Subject", m.sujet),
        format!("Date: {}", date_utc(now_ms)),
        "MIME-Version: 1.0".into(),
        "Content-Type: text/plain; charset=utf-8".into(),
        "Content-Transfer-Encoding: 8bit".into(),
        String::new(),
        corps,
        ".".into(),
    ]
    .join("\r\n");
    let limite = Duration::from_millis(m.delai_ms);
    let debut = Instant::now();
    let adr = (m.hote, m.port).to_socket_addrs().map_err(|e| format!("getaddrinfo {e}"))?.next().ok_or("getaddrinfo ENOTFOUND")?;
    let mut flux = TcpStream::connect_timeout(&adr, limite).map_err(|e| if e.kind() == std::io::ErrorKind::TimedOut { "smtp timeout".to_string() } else { format!("connect {e}") })?;
    let mut tampon = String::new();
    let mut etape = 0u32;
    let mut echec: Option<String> = None;
    let mut octets = [0u8; 4096];
    loop {
        let Some(reste) = limite.checked_sub(debut.elapsed()).filter(|r| !r.is_zero()) else { return Err("smtp timeout".into()) };
        flux.set_read_timeout(Some(reste)).map_err(|e| e.to_string())?;
        let n = match flux.read(&mut octets) {
            Ok(0) => {
                // L'ancien ne traite pas la fermeture : il attend son minuteur.
                std::thread::sleep(reste);
                return Err("smtp timeout".into());
            }
            Ok(n) => n,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => return Err("smtp timeout".into()),
            Err(e) => return Err(e.to_string()),
        };
        tampon.push_str(&String::from_utf8_lossy(&octets[..n]));
        let mut lignes: Vec<String> = tampon.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l).to_string()).collect();
        // Le dernier morceau n'est pas fini ; `strip_suffix('\r')` ci-dessus ne doit pas l'avoir rogné.
        tampon = tampon.rsplit('\n').next().unwrap_or("").to_string();
        lignes.pop();
        let mut pret = false;
        let mut code = 0u32;
        for l in &lignes {
            let b = l.as_bytes();
            if b.len() >= 4 && b[..3].iter().all(u8::is_ascii_digit) && b[3] == b' ' {
                pret = true;
                code = l[..3].parse().unwrap_or(0);
            }
        }
        if !pret {
            continue;
        }
        if code != attendu(etape) {
            echec = Some(format!("smtp {code}"));
            if flux.write_all(b"QUIT\r\n").is_err() {
                return Err(echec.unwrap_or_default());
            }
            continue;
        }
        if let Some(e) = echec {
            return Err(e);
        }
        let a_ecrire: Option<String> = match etape {
            0 => Some("EHLO dozzle-reporting\r\n".into()),
            1 => Some(format!("MAIL FROM:<{}>\r\n", m.de)),
            2 => Some(format!("RCPT TO:<{}>\r\n", m.a)),
            3 => Some("DATA\r\n".into()),
            4 => Some(format!("{donnees}\r\n")),
            5 => Some("QUIT\r\n".into()),
            _ => None,
        };
        let Some(o) = a_ecrire else { return Ok(()) };
        flux.write_all(o.as_bytes()).map_err(|e| e.to_string())?;
        etape += 1;
    }
}
