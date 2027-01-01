//! Banc de l'unité 2, partie notifications : SMTP, hub, dispatcher, rapport, sourdine, heure locale (l'ancien TS exécuté à horloge
//! figée, comparé à l'octet contre des faux serveurs qui journalisent ce qu'ils reçoivent), puis les tests de SPÉCIFICATION du
//! résumé hebdomadaire (aucun oracle : extension 4317) et de son planificateur.

use super::*;
use crate::horloge::{iso, parse_iso};
use crate::jsjson::{self, J};
use crate::source::dozzle::{Auth, Dozzle};
use crate::store::{open_db, Val};
use crate::tz::Fuseau;
use crate::u2_oracle::{attendus, entier, entrees, liste, semer, texte};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const T_FIX: i64 = 1_800_000_000_000;
const ZONEINFO: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/zoneinfo");

fn attendu(cle: &str) -> Vec<Value> {
    attendus()[cle].as_array().cloned().unwrap_or_else(|| panic!("attendu {cle} absent"))
}

fn dedans(v: &Arc<Mutex<Vec<u8>>>) -> String {
    String::from_utf8_lossy(&v.lock().unwrap_or_else(|e| e.into_inner())).into_owned()
}

// ---- faux SMTP : même machine que celle du programme d'oracle (prog.mjs), journal des octets reçus

struct FauxSmtp {
    port: u16,
    journal: Arc<Mutex<Vec<u8>>>,
}

fn faux_smtp(script: &J) -> FauxSmtp {
    let ecoute = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = ecoute.local_addr().map(|a| a.port()).unwrap_or(0);
    let journal = Arc::new(Mutex::new(Vec::new()));
    let j = journal.clone();
    let banniere: Option<String> = match script.get("banner") {
        None => Some("220 fake ESMTP".into()),
        Some(J::Null) => None,
        Some(b) => Some(b.en_chaine()),
    };
    let rep = |k: &str, d: &str| script.get("replies").and_then(|r| r.get(k)).map_or(d.to_string(), J::en_chaine);
    let (ehlo, mail, rcpt, data, fin) = (rep("ehlo", "250 fake"), rep("mail", "250 ok"), rep("rcpt", "250 ok"), rep("data", "354 go"), rep("end", "250 queued"));
    let quit: Option<String> = match script.get("quit") {
        None => Some(rep("quit", "221 bye")),
        Some(J::Null) => None,
        Some(q) => Some(q.en_chaine()),
    };
    std::thread::spawn(move || {
        let Ok((mut flux, _)) = ecoute.accept() else { return };
        if let Some(b) = &banniere {
            let _ = flux.write_all(format!("{b}\r\n").as_bytes());
        }
        let mut acc: Vec<u8> = vec![];
        let mut donnees = false;
        let mut quits = 0;
        let mut tampon = [0u8; 4096];
        loop {
            let n = match flux.read(&mut tampon) {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            j.lock().unwrap_or_else(|e| e.into_inner()).extend_from_slice(&tampon[..n]);
            acc.extend_from_slice(&tampon[..n]);
            loop {
                if donnees {
                    let Some(i) = acc.windows(5).position(|w| w == b"\r\n.\r\n") else { break };
                    acc.drain(..i + 5);
                    donnees = false;
                    let _ = flux.write_all(format!("{fin}\r\n").as_bytes());
                    continue;
                }
                let Some(i) = acc.windows(2).position(|w| w == b"\r\n") else { break };
                let ligne: String = acc[..i].iter().map(|b| char::from(*b)).collect();
                acc.drain(..i + 2);
                let verbe = ligne.split([' ', ':']).next().unwrap_or("").to_uppercase();
                let r: Option<String> = match verbe.as_str() {
                    "EHLO" => Some(ehlo.clone()),
                    "MAIL" => Some(mail.clone()),
                    "RCPT" => Some(rcpt.clone()),
                    "DATA" => {
                        donnees = true;
                        Some(data.clone())
                    }
                    "QUIT" => {
                        quits += 1;
                        if quits == 1 { quit.clone() } else { None }
                    }
                    _ => Some("500 what".into()),
                };
                if let Some(r) = r {
                    let _ = flux.write_all(format!("{r}\r\n").as_bytes());
                }
            }
        }
    });
    FauxSmtp { port, journal }
}

// ---- faux HTTP brut : journalise chaque requête reçue à l'octet, réponse choisie par une fonction

struct FauxHttp {
    port: u16,
    requetes: Arc<Mutex<Vec<String>>>,
}

fn faux_http(reponse: impl Fn(&str) -> (u16, String) + Send + 'static) -> FauxHttp {
    let ecoute = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = ecoute.local_addr().map(|a| a.port()).unwrap_or(0);
    let requetes = Arc::new(Mutex::new(Vec::new()));
    let r = requetes.clone();
    std::thread::spawn(move || {
        for flux in ecoute.incoming().flatten() {
            servir(flux, &reponse, &r);
        }
    });
    FauxHttp { port, requetes }
}

fn servir(mut flux: TcpStream, reponse: &dyn Fn(&str) -> (u16, String), requetes: &Arc<Mutex<Vec<String>>>) {
    let mut acc: Vec<u8> = vec![];
    let mut tampon = [0u8; 8192];
    loop {
        while let Some(h) = acc.windows(4).position(|w| w == b"\r\n\r\n") {
            let tete = String::from_utf8_lossy(&acc[..h]).into_owned();
            let longueur = tete.to_ascii_lowercase().lines().find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
            if acc.len() < h + 4 + longueur {
                break;
            }
            let brut: Vec<u8> = acc.drain(..h + 4 + longueur).collect();
            let texte = String::from_utf8_lossy(&brut).into_owned();
            requetes.lock().unwrap_or_else(|e| e.into_inner()).push(texte);
            let (code, corps) = reponse(tete.lines().next().unwrap_or(""));
            let _ = flux.write_all(format!("HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: keep-alive\r\n\r\n{corps}", corps.len()).as_bytes());
        }
        match flux.read(&mut tampon) {
            Ok(0) | Err(_) => return,
            Ok(n) => acc.extend_from_slice(&tampon[..n]),
        }
    }
}

// ---- SMTP

#[test]
fn smtp_comme_l_ancien() {
    let e = entrees();
    let cas = liste(&e, "smtp");
    let att = attendu("smtp");
    assert_eq!(cas.len(), att.len());
    assert!(cas.len() >= 20);
    for (c, a) in cas.iter().zip(&att) {
        let id = texte(c, "id");
        let script = c.get("script").unwrap_or(&J::Null);
        let f = faux_smtp(script);
        let o = c.get("opts").unwrap_or(&J::Null);
        let refuse = script.get("refuse").is_some();
        let m = smtp::Message { hote: "127.0.0.1", port: if refuse { 1 } else { f.port }, de: texte(o, "from"), a: texte(o, "to"), sujet: texte(o, "subject"), texte: texte(o, "text"), delai_ms: entier(c, "timeoutMs") as u64 };
        let r = smtp::envoyer(&m, T_FIX);
        std::thread::sleep(Duration::from_millis(50));
        match a["error"].as_str() {
            None => assert!(r.is_ok(), "{id} : {r:?}"),
            // Écart 20 : le texte d'une erreur de connexion est celui du système, pas celui de Node.
            Some(msg) if msg.starts_with("connect ") => assert!(r.is_err(), "{id}"),
            Some(msg) => assert_eq!(r, Err(msg.to_string()), "{id}"),
        }
        assert_eq!(Value::String(dedans(&f.journal)), a["journal"], "{id} : octets reçus par le faux SMTP");
    }
}

#[test]
fn base64_date_et_en_tetes() {
    assert_eq!(smtp::base64(b""), "");
    assert_eq!(smtp::base64(b"f"), "Zg==");
    assert_eq!(smtp::base64(b"fo"), "Zm8=");
    assert_eq!(smtp::base64(b"foo"), "Zm9v");
    assert_eq!(smtp::base64("é".as_bytes()), "w6k=");
    assert_eq!(smtp::date_utc(T_FIX), "Fri, 15 Jan 2027 08:00:00 GMT");
    assert_eq!(smtp::date_utc(0), "Thu, 01 Jan 1970 00:00:00 GMT");
    assert_eq!(smtp::en_tete("S", "a\r\n\n b "), "S: a  b");
}

// ---- hub (notify) : mail puis hub, sourdine globale, journaux

fn masque(s: &str, port: u16, nom: &str) -> String {
    s.replace(&format!("127.0.0.1:{port}"), nom)
}

#[test]
fn notify_comme_l_ancien() {
    crate::masque::neutraliser_pour_oracle();
    let e = entrees();
    let cas = liste(&e, "notify");
    let att = attendu("notify");
    assert_eq!(cas.len(), att.len());
    assert!(cas.len() >= 19);
    for (c, a) in cas.iter().zip(&att) {
        let id = texte(c, "id");
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        if let Some(J::Num(m)) = c.get("muteUntil") {
            mute::set_mute_until(&db, *m as i64).unwrap_or_else(|e| panic!("{e}"));
        }
        let smtp_script = c.get("smtpScript").cloned().unwrap_or(J::Obj(vec![]));
        let sm = matches!(c.get("smtp"), Some(J::Bool(true))).then(|| faux_smtp(&smtp_script));
        let statut = c.get("hubStatus").map_or(200, |s| match s { J::Num(n) => *n as u16, _ => 200 });
        let hub = faux_http(move |_| (statut, String::new()));
        let mut env: Vec<(String, String)> = vec![];
        if let Some(J::Obj(champs)) = c.get("env") {
            for (k, v) in champs {
                env.push((k.clone(), v.en_chaine().replace("HUB", &format!("http://127.0.0.1:{}", hub.port))));
            }
        }
        if let Some(s) = &sm {
            env.push(("SMTP_HOST".into(), "127.0.0.1".into()));
            env.push(("SMTP_PORT".into(), s.port.to_string()));
            env.push(("SMTP_FROM".into(), "dozzle@sta.lan".into()));
        }
        if let Some(m) = c.get("notifyEmail") {
            env.push(("NOTIFY_EMAIL".into(), m.en_chaine()));
        }
        let canaux = Canaux::depuis_env(&|k| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())).unwrap_or_else(|e| panic!("{e}"));
        let logs = std::cell::RefCell::new(Vec::<String>::new());
        notifier(&db, &canaux, texte(c, "title"), texte(c, "body"), T_FIX, &|m| logs.borrow_mut().push(format!("{} {m}\n", iso(T_FIX))));
        std::thread::sleep(Duration::from_millis(50));
        let obtenu = json!({
            "id": id,
            "smtp": sm.as_ref().map(|s| dedans(&s.journal)),
            "hub": hub.requetes.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|r| masque(r, hub.port, "<HUB>")).collect::<Vec<_>>(),
            "logs": logs.borrow().iter().map(|l| masque(l, hub.port, "<HUB>")).collect::<Vec<_>>(),
        });
        assert_eq!(obtenu, *a, "cas {id}");
    }
}

// ---- dispatcher

#[test]
fn dispatcher_comme_l_ancien() {
    let e = entrees();
    let cas = liste(&e, "dispatcher");
    let att = attendu("dispatcher");
    assert_eq!(cas.len(), att.len());
    for (c, a) in cas.iter().zip(&att) {
        let id = texte(c, "id");
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        let instance = texte(c, "instance");
        if let Some(J::Str(cache)) = c.get("cache") {
            crate::store::kv_set(&db, &format!("dispatcher:{instance}"), cache).unwrap_or_else(|e| panic!("{e}"));
        }
        let code = |k: &str| match c.get(k) {
            Some(J::Num(n)) => *n as u16,
            _ => 200,
        };
        let (liste_txt, cree_txt) = (jsjson::chaine(c.get("list").unwrap_or(&J::Null)), jsjson::chaine(c.get("created").unwrap_or(&J::Null)));
        let (st_liste, st_cree, st_maj) = (code("listStatus"), code("createStatus"), code("updateStatus"));
        let dz_srv = faux_http(move |l| {
            if l.starts_with("GET") {
                (st_liste, liste_txt.clone())
            } else if l.starts_with("POST") {
                (st_cree, cree_txt.clone())
            } else {
                (st_maj, "{}".into())
            }
        });
        let mut dz = Dozzle::new(&format!("http://127.0.0.1:{}", dz_srv.port), Auth::Aucune, None, Duration::from_secs(10));
        dz.undici = true;
        let secret = c.get("secret").and_then(J::as_str);
        let logs = std::cell::RefCell::new(Vec::<String>::new());
        let r = dispatcher::ensure(&db, secret, &mut dz, instance, texte(c, "webhook"), &|m| logs.borrow_mut().push(m.to_string()));
        let resultat = match r {
            Ok(n) => json!(n),
            Err(m) => json!({"error": m}),
        };
        let obtenu = json!({
            "id": id, "result": resultat,
            "kv": crate::store::kv_get(&db, &format!("dispatcher:{instance}")).unwrap_or(None),
            "journal": dz_srv.requetes.lock().unwrap_or_else(|e| e.into_inner()).iter().map(|r| masque(r, dz_srv.port, "<DOZZLE>")).collect::<Vec<_>>(),
            "logs": logs.borrow().clone(),
        });
        assert_eq!(obtenu, *a, "cas {id}");
    }
}

// ---- les 3 tests de test/dispatcher.test.ts (ticket 3460)

fn dispatcher_ts(liste_dz: &str) -> (Vec<String>, Result<i64, String>, Option<String>) {
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    let l = liste_dz.to_string();
    let srv = faux_http(move |ligne| if ligne.starts_with("GET") { (200, l.clone()) } else if ligne.starts_with("POST") { (200, r#"{"id":9,"name":"dozzle-reporting","type":"webhook"}"#.into()) } else { (200, "{}".into()) });
    let mut dz = Dozzle::new(&format!("http://127.0.0.1:{}", srv.port), Auth::Aucune, None, Duration::from_secs(10));
    dz.undici = true;
    let r = dispatcher::ensure(&db, Some("s3"), &mut dz, "main", "http://10.234.1.43:8295", &|_| {});
    let appels = srv.requetes.lock().unwrap_or_else(|e| e.into_inner()).iter().filter(|q| !q.starts_with("GET")).map(|q| masque(q, srv.port, "<D>")).collect();
    (appels, r, crate::store::kv_get(&db, "dispatcher:main").unwrap_or(None))
}

#[test]
fn ts_realigne_un_dispatcher_dont_l_url_n_existe_que_sur_vm_docker_en_gardant_le_porteur() {
    let (appels, r, kv) = dispatcher_ts(r#"[{"id":2,"name":"dozzle-reporting","type":"webhook","url":"http://dozzle-reporting:8095/hooks/dozzle/main"}]"#);
    assert_eq!(r, Ok(2));
    assert_eq!(appels.len(), 1);
    assert!(appels[0].starts_with("PUT /api/notifications/dispatchers/2 "));
    assert!(appels[0].ends_with(r#"{"name":"dozzle-reporting","type":"webhook","url":"http://10.234.1.43:8295/hooks/dozzle/main","headers":{"Authorization":"Bearer s3"}}"#));
    assert_eq!(kv.as_deref(), Some("2"));
}

#[test]
fn ts_laisse_un_dispatcher_aligne_tranquille() {
    let (appels, r, _) = dispatcher_ts(r#"[{"id":2,"name":"dozzle-reporting","type":"webhook","url":"http://10.234.1.43:8295/hooks/dozzle/main"}]"#);
    assert_eq!(r, Ok(2));
    assert!(appels.is_empty());
}

#[test]
fn ts_en_cree_un_quand_aucun_n_existe() {
    let (appels, r, _) = dispatcher_ts(r#"[{"id":1,"name":"alerts-hub","type":"webhook","url":"http://10.234.1.121:8099/alerts-notify"}]"#);
    assert_eq!(r, Ok(9));
    assert_eq!(appels.len(), 1);
    assert!(appels[0].starts_with("POST /api/notifications/dispatchers "));
}

// ---- rapport quotidien, sourdine, heure locale

#[test]
fn rapport_quotidien_comme_l_ancien() {
    let e = entrees();
    let cas = liste(&e, "digest");
    let att = attendu("digest");
    assert_eq!(cas.len(), att.len());
    for (c, a) in cas.iter().zip(&att) {
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        semer(&db, liste(c, "rows"));
        let r = digest::digest_text(&db, texte(c, "lang"), entier(c, "now")).unwrap_or_else(|e| panic!("{e}"));
        let obtenu = json!({"id": texte(c, "id"), "digest": r.map(|(s, t)| json!({"subject": s, "text": t}))});
        assert_eq!(obtenu, *a, "cas {}", texte(c, "id"));
    }
}

fn zone(nom: &str) -> Fuseau {
    Fuseau::charger(nom, ZONEINFO).unwrap_or_else(|e| panic!("{nom} : {e}"))
}

#[test]
fn echeances_de_sourdine_comme_l_ancien() {
    let e = entrees();
    let cas = liste(&e, "mute");
    let att = attendu("mute");
    assert_eq!(cas.len(), att.len());
    assert!(cas.len() > 200);
    for (c, a) in cas.iter().zip(&att) {
        let z = zone(texte(c, "tz"));
        let obtenu = match mute::mute_deadline(texte(c, "which"), entier(c, "now"), &z) {
            Ok(n) => json!(n),
            Err(m) => json!({"error": m}),
        };
        assert_eq!(obtenu, *a, "{} {} {}", texte(c, "tz"), texte(c, "which"), entier(c, "now"));
    }
}

#[test]
fn heure_locale_comme_intl() {
    let e = entrees();
    let cas = liste(&e, "horloge");
    let att = attendu("horloge");
    assert_eq!(cas.len(), att.len());
    for (c, a) in cas.iter().zip(&att) {
        let (h, jour, dow) = zone(texte(c, "tz")).parties(entier(c, "now"));
        let noms = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        assert_eq!(json!({"h": h, "day": jour, "dow": noms[dow as usize]}), *a, "{} {}", texte(c, "tz"), entier(c, "now"));
    }
}

#[test]
fn sourdine_globale_lit_et_ecrit_kv() {
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(mute::mute_until(&db), Ok(0.0));
    mute::set_mute_until(&db, 5000).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((mute::is_muted(&db, 4999), mute::is_muted(&db, 5000)), (Ok(true), Ok(false)));
    mute::clear_mute(&db).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(mute::is_muted(&db, 0), Ok(false));
    for (v, n) in [("12abc", 0.0), (" 42 ", 42.0), ("1e3", 1000.0), ("inf", 0.0), ("NaN", 0.0), ("", 0.0), ("-5", -5.0)] {
        crate::store::kv_set(&db, "mute_until", v).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(mute::mute_until(&db), Ok(n), "{v:?}");
    }
}

#[test]
fn canaux_depuis_l_environnement() {
    let env = |p: &'static [(&'static str, &'static str)]| move |k: &str| p.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
    let c = Canaux::depuis_env(&env(&[("SMTP_HOST", "100.64.0.3"), ("SMTP_FROM", "d@x"), ("NOTIFY_EMAIL", "f@x"), ("NOTIFY_URL", "http://h/x"), ("NOTIFY_FORMAT", "json")])).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(c.smtp, Some(("100.64.0.3".into(), 587, "d@x".into())));
    assert_eq!(c.destinataire.as_deref(), Some("f@x"));
    assert!(c.hub.as_ref().is_some_and(|h| h.json && h.canal == "general" && h.jeton.is_none()));
    let vide = Canaux::depuis_env(&env(&[("SMTP_HOST", "h")])).unwrap_or_else(|e| panic!("{e}"));
    assert!(vide.smtp.is_none() && vide.hub.is_none());
    assert!(Canaux::depuis_env(&env(&[("SMTP_HOST", "h"), ("SMTP_FROM", "f"), ("SMTP_PORT", "x")])).is_err());
}

// ---- résumé hebdomadaire : tests de SPÉCIFICATION (aucun oracle TS)

const NOW: i64 = T_FIX;
const H1: i64 = 3_600_000;

struct Al {
    ts: i64,
    last: i64,
    level: &'static str,
    conteneur: &'static str,
    motif: &'static str,
    status: &'static str,
    ev: i64,
    titre: &'static str,
}

fn al(ts: i64, last: i64, level: &'static str, conteneur: &'static str, motif: &'static str, ev: i64) -> Al {
    Al { ts, last, level, conteneur, motif, status: "sent", ev, titre: "t" }
}

fn semer_alertes(db: &Db, v: &[Al]) {
    for (i, a) in v.iter().enumerate() {
        db.requete(
            "INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,container_name,fingerprint,title,status,event_count) VALUES(?,?,?,?,?,?,?,?,?,?,?)",
            &[Val::Int(a.ts), Val::Int(a.last), Val::Text(format!("i{i}")), Val::Text("r".into()), Val::Text("log".into()), Val::Text(a.level.into()), Val::Text(a.conteneur.into()), Val::Text(format!("i{i}|{i}|h{i}|{}|log|{}", a.conteneur, a.motif)), Val::Text(a.titre.into()), Val::Text(a.status.into()), Val::Int(a.ev)],
        )
        .unwrap_or_else(|e| panic!("{e}"));
    }
}

fn principal(v: &[Al]) -> Option<hebdo::Probleme> {
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    semer_alertes(&db, v);
    hebdo::probleme_principal(&db, NOW).unwrap_or_else(|e| panic!("{e}"))
}

#[test]
fn hebdo_rien_a_dire_rien_a_envoyer() {
    assert!(principal(&[]).is_none());
    // trop vieux, ou en sourdine : hors du résumé
    assert!(principal(&[al(NOW - 7 * 86_400_000 - 1, NOW, "error", "web", "x", 9)]).is_none());
    let mut m = al(NOW - H1, NOW, "error", "web", "x", 9);
    m.status = "muted";
    assert!(principal(&[m]).is_none());
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(hebdo::hebdo_text(&db, "fr", NOW), Ok(None));
}

#[test]
fn hebdo_le_plus_pesant_gagne_gravite_fois_duree_fois_occurrences() {
    let p = principal(&[
        // web : error, 2 lignes, de NOW-48 h à NOW-24 h → 24 h, 5 occurrences → 3 × 24 × 5 = 360
        al(NOW - 48 * H1, NOW - 47 * H1, "error", "web", "boom <n>", 2),
        al(NOW - 25 * H1, NOW - 24 * H1, "error", "web", "boom <n>", 3),
        // db : warning, très bavard mais court (1 h minimum) → 2 × 1 × 100 = 200
        al(NOW - 2 * H1, NOW - H1, "warning", "db", "slow <n>", 100),
        // api : error, une seule notification mais en cours depuis 143 h → 3 × 143 × 1 = 429
        al(NOW - 144 * H1, NOW - H1, "error", "api", "down", 1),
    ]);
    let p = p.unwrap_or_else(|| panic!("aucun problème"));
    assert_eq!((p.conteneur.as_str(), p.gravite, p.occurrences, p.alertes), ("api", 3, 1, 1));
    assert!((p.score - 429.0).abs() < 1e-9, "{}", p.score);
}

#[test]
fn hebdo_les_occurrences_sont_une_somme_pas_un_nombre_de_lignes() {
    let p = principal(&[al(NOW - 3 * H1, NOW - 2 * H1, "warning", "web", "x", 40), al(NOW - 2 * H1, NOW - H1, "warning", "web", "x", 2)]).unwrap_or_else(|| panic!("aucun"));
    assert_eq!((p.occurrences, p.alertes), (42, 2));
    // durée : de NOW-3 h à NOW-1 h = 2 h ; gravité 2 → 2 × 2 × 42
    assert!((p.score - 168.0).abs() < 1e-9, "{}", p.score);
}

#[test]
fn hebdo_une_duree_sous_une_heure_compte_pour_une_heure() {
    let p = principal(&[al(NOW - 600_000, NOW - 600_000, "error", "web", "x", 4)]).unwrap_or_else(|| panic!("aucun"));
    assert!((p.score - 12.0).abs() < 1e-9, "{}", p.score);
}

#[test]
fn hebdo_egalite_gravite_puis_occurrences_puis_cle() {
    // même score 6 : error (3 × 1 × 2) contre warning (2 × 1 × 3) → la gravité l'emporte
    let p = principal(&[al(NOW - H1, NOW - H1, "warning", "aaa", "x", 3), al(NOW - H1, NOW - H1, "error", "zzz", "x", 2)]).unwrap_or_else(|| panic!("aucun"));
    assert_eq!(p.conteneur, "zzz");
    // tout égal sauf le nom : l'ordre alphabétique, quel que soit l'ordre d'insertion
    for ordre in [["b", "a"], ["a", "b"]] {
        let v: Vec<Al> = ordre.iter().map(|c| al(NOW - H1, NOW - H1, "error", c, "x", 2)).collect();
        assert_eq!(principal(&v).map(|p| p.conteneur), Some("a".to_string()));
    }
}

#[test]
fn hebdo_statuts_et_fenetre() {
    let mut a = al(NOW - H1, NOW - H1, "error", "web", "x", 1);
    a.status = "suppressed";
    let mut b = al(NOW - H1, NOW - H1, "error", "web", "x", 1);
    b.status = "resolved";
    let mut c = al(NOW - H1, NOW - H1, "error", "web", "x", 1000);
    c.status = "muted";
    let bord = al(NOW - 7 * 86_400_000, NOW - H1, "error", "web", "x", 1);
    let p = principal(&[a, b, c, bord]).unwrap_or_else(|| panic!("aucun"));
    // muted exclue (1000) ; les trois autres comptent, dont celle pile à 7 jours
    assert_eq!((p.occurrences, p.alertes, p.etat.as_str()), (3, 3, "resolved"));
}

#[test]
fn hebdo_un_probleme_est_conteneur_type_motif_pas_instance_ni_hote() {
    let p = principal(&[al(NOW - 3 * H1, NOW - 2 * H1, "error", "web", "boom <n>", 1), al(NOW - 2 * H1, NOW - H1, "error", "web", "boom <n>", 1), al(NOW - 2 * H1, NOW - H1, "error", "web", "autre motif", 1)]).unwrap_or_else(|| panic!("aucun"));
    assert_eq!((p.motif.as_str(), p.alertes), ("boom <n>", 2));
}

#[test]
fn hebdo_texte_fr_et_en() {
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    let mut a = al(NOW - 48 * H1, NOW - 24 * H1, "error", "web", "boom <n>", 5);
    a.titre = "web: boom 42";
    semer_alertes(&db, &[a]);
    let (s, t) = hebdo::hebdo_text(&db, "fr", NOW).unwrap_or(None).unwrap_or_else(|| panic!("rien"));
    assert_eq!(s, "Dozzle — résumé hebdomadaire");
    assert_eq!(
        t,
        format!("Résumé hebdomadaire Dozzle\n\nProblème principal de la semaine :\n- web: boom 42\nConteneur : web · type : log · gravité : error\nPremière alerte : {} · dernière activité : {}\nOccurrences : 5 · durée : 24.0 h · score : 360\nÉtat : non résolu", iso(NOW - 48 * H1), iso(NOW - 24 * H1))
    );
    let (s, t) = hebdo::hebdo_text(&db, "en", NOW).unwrap_or(None).unwrap_or_else(|| panic!("rien"));
    assert_eq!(s, "Dozzle — weekly summary");
    assert!(t.starts_with("Dozzle weekly summary\n\nMain problem of the week:\n- web: boom 42\nContainer: web · type: log · severity: error\n"));
    assert!(t.ends_with("Occurrences: 5 · duration: 24.0 h · score: 360\nState: not resolved"));
}

// ---- planificateur : une fois par jour local à REVIEW_HOUR, le résumé le lundi seulement

fn quand(s: &str) -> i64 {
    parse_iso(s).unwrap_or_else(|| panic!("date {s}"))
}

#[test]
fn planif_rapport_chaque_jour_resume_le_lundi_une_seule_fois() {
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    let z = zone("Europe/Brussels");
    // lundi 2026-12-07 : une alerte envoyée à 10:00 locale ; 21:00 locale = 20:00 UTC
    let mut a = al(quand("2026-12-07T09:00:00Z"), quand("2026-12-07T09:00:00Z"), "error", "web", "x", 3);
    a.titre = "web: x";
    semer_alertes(&db, &[a]);
    let tick = |t: &str| planif::tick(&db, &z, 21, "fr", quand(t)).unwrap_or_else(|e| panic!("{e}"));
    assert!(tick("2026-12-07T19:59:59Z").is_empty(), "20:59 locale : trop tôt");
    let lundi = tick("2026-12-07T20:00:00Z");
    assert_eq!(lundi.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["Dozzle — rapport quotidien", "Dozzle — résumé hebdomadaire"]);
    assert!(tick("2026-12-07T20:00:30Z").is_empty(), "déjà parti aujourd'hui");
    assert!(tick("2026-12-07T21:00:00Z").is_empty(), "22:00 locale : plus l'heure");
    // mardi : une alerte dans les dernières 24 h → rapport ; jamais de résumé un mardi
    let mut b = al(quand("2026-12-08T08:00:00Z"), quand("2026-12-08T08:00:00Z"), "error", "web", "y", 1);
    b.titre = "web: y";
    semer_alertes(&db, &[b]);
    let mardi = tick("2026-12-08T20:00:00Z");
    assert_eq!(mardi.iter().map(|m| m.0.as_str()).collect::<Vec<_>>(), ["Dozzle — rapport quotidien"]);
    // le lundi suivant, le résumé repart ; l'état kv est celui du jour local
    let suivant = tick("2026-12-14T20:00:00Z");
    assert!(suivant.iter().any(|m| m.0 == "Dozzle — résumé hebdomadaire"));
    assert_eq!(crate::store::kv_get(&db, "hebdo:last").unwrap_or(None).as_deref(), Some("2026-12-14"));
    assert_eq!(crate::store::kv_get(&db, "digest:last").unwrap_or(None).as_deref(), Some("2026-12-14"));
}

#[test]
fn planif_sans_rien_a_dire_marque_quand_meme_le_jour() {
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    let z = zone("UTC");
    assert!(planif::tick(&db, &z, 21, "en", quand("2026-12-07T21:00:00Z")).unwrap_or_else(|e| panic!("{e}")).is_empty());
    assert_eq!(crate::store::kv_get(&db, "hebdo:last").unwrap_or(None).as_deref(), Some("2026-12-07"));
    assert_eq!(crate::store::kv_get(&db, "digest:last").unwrap_or(None).as_deref(), Some("2026-12-07"));
}

#[test]
fn le_hub_ne_recoit_que_des_extraits_masques() {
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    let hub = faux_http(move |_| (200, String::new()));
    let canaux = Canaux { hub: Some(crate::notify::hub::Hub { url: format!("http://127.0.0.1:{}/", hub.port), jeton: None, json: true, canal: "general".into() }), ..Canaux::default() };
    notifier(&db, &canaux, "api : login de jeanne@exemple.test", "user=marcel.fictif depuis 192.0.2.77", T_FIX, &|_| {});
    std::thread::sleep(Duration::from_millis(50));
    let recu = hub.requetes.lock().unwrap_or_else(|e| e.into_inner()).join("\n");
    assert!(recu.contains("COURRIEL-1") && recu.contains("UTILISATEUR-1") && recu.contains("IP-1"), "{recu}");
    for interdit in ["jeanne@", "marcel.fictif", "192.0.2.77"] {
        assert!(!recu.contains(interdit), "{interdit} : {recu}");
    }
}
