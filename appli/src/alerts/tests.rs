//! Banc de l'unité 2, partie alertes : l'ancien TS exécuté à horloge figée (`oracle/u2/`), puis les 8 tests TS repris un à un.

use super::*;
use crate::store::open_db;
use crate::u2_oracle::{attendus, en_objet, entier, entrees, liste, semer, texte};

use serde_json::{json, Value};

fn attendu(cle: &str) -> Vec<Value> {
    attendus()[cle].as_array().cloned().unwrap_or_else(|| panic!("attendu {cle} absent"))
}

#[test]
fn log_pattern_comme_l_ancien() {
    let e = entrees();
    let entrees = liste(&e, "pattern");
    let attendus = attendu("pattern");
    assert_eq!(entrees.len(), attendus.len());
    assert!(entrees.len() >= 30, "oracle trop petit : {}", entrees.len());
    for (i, (n, a)) in entrees.iter().zip(&attendus).enumerate() {
        let s = n.as_str().unwrap_or_else(|| panic!("entrée {i}"));
        assert_eq!(Value::String(log_pattern(s)), *a, "cas {i} : {s:?}");
    }
}

#[test]
fn describe_comme_l_ancien() {
    let e = entrees();
    let entrees = liste(&e, "describe");
    let attendus = attendu("describe");
    assert_eq!(entrees.len(), attendus.len());
    for (i, (n, a)) in entrees.iter().zip(&attendus).enumerate() {
        let obtenu = match describe(n) {
            Ok(d) => json!({"kind": d.kind, "level": d.level, "pattern": d.pattern, "title": d.title, "sample": d.sample}),
            Err(_) => json!({"throws": true}),
        };
        assert_eq!(obtenu, *a, "cas {i}");
    }
}

fn table(db: &Db, sql: &str, cols: &[&str]) -> Vec<Value> {
    db.requete(sql, &[]).unwrap_or_else(|e| panic!("{e}")).iter().map(|l| en_objet(cols, l)).collect()
}

fn options(o: &J) -> Options {
    let mut r = Options::default();
    let get = |k: &str| match o.get(k) {
        Some(J::Num(n)) => Some(*n as i64),
        _ => None,
    };
    r.batch_ms = get("batchMs").unwrap_or(r.batch_ms);
    r.incident_ms = get("incidentMs").unwrap_or(r.incident_ms);
    r.max_per_hour = get("maxPerHour").unwrap_or(r.max_per_hour);
    r
}

/// Rejoue un scénario et rend (résultat de chaque pas, ids envoyés, table alerts, table mute_rules).
fn jouer(sc: &J) -> Value {
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    semer(&db, liste(sc, "seed"));
    let alerts = Alerts::new(&db, options(sc.get("opts").unwrap_or(&J::Null)));
    let mut envoyees: Vec<i64> = vec![];
    let mut pas: Vec<Value> = vec![];
    for st in liste(sc, "steps") {
        let t = entier(st, "t");
        let r = match texte(st, "op") {
            "ingest" => {
                let (row, envoyee) = alerts.ingest(texte(st, "instance"), st.get("n").unwrap_or(&J::Null), t).unwrap_or_else(|e| panic!("{e}"));
                if envoyee {
                    envoyees.push(row.id);
                }
                row.en_json()
            }
            "mute" => match alerts.mute(entier(st, "id"), t).unwrap_or_else(|e| panic!("{e}")) {
                Some((kind, cn, patterns)) => json!({"kind": kind, "container_name": cn, "patterns": patterns}),
                None => Value::Null,
            },
            "rate" => json!(alerts.rate(entier(st, "id"), entier(st, "rating")).unwrap_or_else(|e| panic!("{e}"))),
            "resolve" => json!(alerts.resolve(entier(st, "id")).unwrap_or_else(|e| panic!("{e}"))),
            "get" => alerts.get(entier(st, "id")).unwrap_or_else(|e| panic!("{e}")).map_or(Value::Null, |r| r.en_json()),
            autre => panic!("op {autre}"),
        };
        pas.push(r);
    }
    json!({
        "id": texte(sc, "id"), "steps": pas, "sent": envoyees,
        "alerts": table(&db, &format!("SELECT {COLS} FROM alerts ORDER BY id"), &COLS.split(',').collect::<Vec<_>>()),
        "mute_rules": table(&db, "SELECT id,created,alert_id,container_name,kind,patterns,active FROM mute_rules ORDER BY id", &["id", "created", "alert_id", "container_name", "kind", "patterns", "active"]),
    })
}

#[test]
fn triage_comme_l_ancien() {
    let e = entrees();
    let scs = liste(&e, "triage");
    let attendus = attendu("triage");
    assert_eq!(scs.len(), attendus.len());
    assert!(scs.len() >= 24);
    for (sc, a) in scs.iter().zip(&attendus) {
        let obtenu = jouer(sc);
        assert_eq!(obtenu, *a, "scénario {}", texte(sc, "id"));
    }
}

/// Garde-fou du banc : l'oracle contient bien chaque issue du triage (sinon un scénario qui change de sens passerait inaperçu).
#[test]
fn l_oracle_atteint_chaque_issue() {
    let tout = attendu("triage");
    let statuts: std::collections::BTreeSet<String> = tout.iter().flat_map(|s| s["alerts"].as_array().cloned().unwrap_or_default()).filter_map(|a| a["status"].as_str().map(str::to_string)).collect();
    assert_eq!(statuts.into_iter().collect::<Vec<_>>(), ["muted", "resolved", "sent", "suppressed"]);
    let raisons: std::collections::BTreeSet<String> = tout.iter().flat_map(|s| s["alerts"].as_array().cloned().unwrap_or_default()).filter_map(|a| a["suppressed_reason"].as_str().map(str::to_string)).collect();
    assert!(raisons.contains("held back") && raisons.contains("rolled into prior incident"));
    assert!(tout.iter().any(|s| s["alerts"].as_array().is_some_and(|a| a.iter().any(|x| x["event_count"].as_i64().unwrap_or(0) >= 3))));
}

// ---- les 8 tests de test/alerts.test.ts, repris un à un

fn log_n(msg: &str, conteneur: &str, sub: i64) -> J {
    jsjson::lire(&json!({
        "id": "x", "type": "log",
        "container": {"id": "c1", "name": conteneur, "hostId": "h1", "hostName": "host1"},
        "log": {"message": msg, "timestamp": 0, "level": "fatal"},
        "subscription": {"id": sub, "name": "Fatal log line", "logExpression": "level == \"fatal\""},
        "timestamp": "2026-12-09T10:00:00.000Z",
    }).to_string()).unwrap_or_else(|e| panic!("{e}"))
}

fn ln(m: &str) -> J {
    log_n(m, "api", 8)
}

fn ouvrir() -> Db {
    open_db(":memory:").unwrap_or_else(|e| panic!("{e}"))
}

const T0: i64 = 1_000_000;

#[test]
fn ts_normalise_nombres_ids_ips_et_heures() {
    assert_eq!(log_pattern("conn 10.0.0.5:5432 failed after 3 tries id=4f9c2a1b3c4d5e6f at 2026-11-16T09:48:20.434Z"), "conn <ip> failed after <n> tries id=<hex> at <time>");
}

#[test]
fn ts_fusionne_les_repetitions_dans_la_fenetre_de_lot() {
    let db = ouvrir();
    let al = Alerts::new(&db, Options::default());
    let (a, env_a) = al.ingest("main", &ln("role root does not exist 1"), T0).unwrap_or_else(|e| panic!("{e}"));
    let (b, env_b) = al.ingest("main", &ln("role root does not exist 2"), T0 + 10_000).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((b.id, b.event_count), (a.id, 2));
    assert!(env_a && !env_b);
}

#[test]
fn ts_absorbe_un_lot_ulterieur_dans_l_incident_envoye() {
    let db = ouvrir();
    let al = Alerts::new(&db, Options::default());
    let (a, _) = al.ingest("main", &ln("disk full"), T0).unwrap_or_else(|e| panic!("{e}"));
    let (b, env) = al.ingest("main", &ln("disk full"), T0 + 5 * 60_000).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!((b.status.as_str(), b.suppressed_reason.as_deref()), ("suppressed", Some("rolled into prior incident")));
    assert_eq!(al.get(a.id).unwrap_or_else(|e| panic!("{e}")).map(|r| r.absorbed), Some(1));
    assert!(!env);
}

#[test]
fn ts_renvoie_une_fois_la_fenetre_d_incident_passee() {
    let db = ouvrir();
    let al = Alerts::new(&db, Options::default());
    al.ingest("main", &ln("disk full"), T0).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(al.ingest("main", &ln("disk full"), T0 + 7 * 3_600_000).unwrap_or_else(|e| panic!("{e}")).0.status, "sent");
}

#[test]
fn ts_retient_un_conteneur_bruyant() {
    let db = ouvrir();
    let al = Alerts::new(&db, Options::default());
    let mut t = T0;
    for c in "abcdef".chars() {
        al.ingest("main", &ln(&format!("distinct problem {c}")), t).unwrap_or_else(|e| panic!("{e}"));
        t += 61_000;
    }
    assert_eq!(al.ingest("main", &ln("yet another problem"), t).unwrap_or_else(|e| panic!("{e}")).0.suppressed_reason.as_deref(), Some("held back"));
}

#[test]
fn ts_resolu_retire_l_incident_donc_un_lot_ulterieur_est_neuf() {
    let db = ouvrir();
    let al = Alerts::new(&db, Options::default());
    let (a, _) = al.ingest("main", &ln("permission denied on ./x.py"), T0).unwrap_or_else(|e| panic!("{e}"));
    assert!(al.resolve(a.id).unwrap_or_else(|e| panic!("{e}")));
    assert_eq!(al.get(a.id).unwrap_or_else(|e| panic!("{e}")).map(|r| r.status), Some("resolved".to_string()));
    let (b, _) = al.ingest("main", &ln("permission denied on ./x.py"), T0 + 61_000).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(b.status, "sent");
    assert_ne!(b.id, a.id);
}

#[test]
fn ts_sourdine_par_motif_puis_levee() {
    let db = ouvrir();
    let al = Alerts::new(&db, Options::default());
    let h7 = 7 * 3_600_000;
    let (a, _) = al.ingest("main", &ln("timeout talking to redis"), T0).unwrap_or_else(|e| panic!("{e}"));
    al.mute(a.id, T0).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(al.ingest("main", &ln("timeout talking to redis"), T0 + h7).unwrap_or_else(|e| panic!("{e}")).0.status, "muted");
    assert_eq!(al.ingest("main", &ln("something else entirely"), T0 + h7).unwrap_or_else(|e| panic!("{e}")).0.status, "sent");
    db.requete("UPDATE mute_rules SET active=0 WHERE alert_id=?", &[Val::Int(a.id)]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(al.ingest("main", &ln("timeout talking to redis"), T0 + 2 * h7).unwrap_or_else(|e| panic!("{e}")).0.status, "sent");
}

#[test]
fn ts_pouce_bas_elargit_la_fenetre_d_incident_x4() {
    let db = ouvrir();
    let al = Alerts::new(&db, Options { batch_ms: 60_000, incident_ms: 3_600_000, max_per_hour: 99 });
    let t = 1_000_000_000_000;
    let n = || jsjson::lire(&json!({"id":"x","type":"log","container":{"id":"c","name":"web","hostId":"h"},"log":{"message":"boom 1","timestamp":t,"level":"error"},"subscription":{"id":1,"name":"r"},"timestamp":"t"}).to_string()).unwrap_or_else(|e| panic!("{e}"));
    let (premiere, _) = al.ingest("main", &n(), t).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(premiere.status, "sent");
    assert!(al.rate(premiere.id, -1).unwrap_or_else(|e| panic!("{e}")));
    // 2 h plus tard : hors de la fenêtre d'1 h, dans celle de 4 h → absorbée, pas renvoyée
    assert_eq!(al.ingest("main", &n(), t + 2 * 3_600_000).unwrap_or_else(|e| panic!("{e}")).0.status, "suppressed");
    assert!(!al.rate(premiere.id, 5).unwrap_or_else(|e| panic!("{e}")));
}

#[test]
fn notification_invalide_est_une_erreur_pas_une_alerte() {
    let db = ouvrir();
    let al = Alerts::new(&db, Options::default());
    for n in ["null", "[]", r#"{"type":"log"}"#, r#"{"type":"log","container":{"name":"a"}}"#] {
        let j = jsjson::lire(n).unwrap_or(J::Null);
        assert!(al.ingest("main", &j, T0).is_err(), "{n}");
    }
    assert_eq!(db.requete("SELECT count(*) FROM alerts", &[]).ok().and_then(|r| r[0][0].entier()), Some(0));
}
