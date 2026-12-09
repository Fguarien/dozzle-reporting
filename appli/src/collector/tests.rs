use super::*;
use crate::store::open_db;

/// Tous les nombres en f64 : le TS lit un REAL entier comme `5`, le port comme `5.0`.
fn norm(v: &Value) -> Value {
    match v {
        Value::Number(n) => json!(n.as_f64()),
        Value::Array(a) => Value::Array(a.iter().map(norm).collect()),
        Value::Object(o) => Value::Object(o.iter().map(|(k, x)| (k.clone(), norm(x))).collect()),
        x => x.clone(),
    }
}

fn table(db: &Db, nom: &str, ordre: &str) -> Value {
    let cols: Vec<String> = db.requete(&format!("PRAGMA table_info({nom})"), &[]).unwrap().iter().map(|l| l[1].texte().unwrap().to_string()).collect();
    let lignes = db.requete(&format!("SELECT * FROM {nom} ORDER BY {ordre}"), &[]).unwrap();
    Value::Array(
        lignes
            .iter()
            .map(|l| {
                let mut o = Map::new();
                for (c, v) in cols.iter().zip(l) {
                    let j = match v {
                        Val::Null => Value::Null,
                        Val::Int(n) => json!(n),
                        Val::Real(x) => json!(x),
                        Val::Text(t) if c == "config_json" => serde_json::from_str(t).unwrap(),
                        Val::Text(t) => json!(t),
                        Val::Blob(_) => json!("<blob>"),
                    };
                    o.insert(c.clone(), j);
                }
                Value::Object(o)
            })
            .collect(),
    )
}

fn rejouer(sc: &Value) -> (Db, Vec<String>) {
    let db = open_db(":memory:").unwrap();
    let steps = sc["steps"].as_array().unwrap();
    let mut c = Collecteur::new("main", 30, steps[0]["now"].as_i64().unwrap());
    let mut errs = Vec::new();
    for st in steps {
        let now = st["now"].as_i64().unwrap();
        let r = match st["event"].as_str().unwrap() {
            "flush" => c.flush(&db, now, st["final"].as_bool().unwrap_or(false)),
            "maybe_flush" => c.maybe_flush(&db, now),
            ev => c.handle(&db, now, ev, &st["data"].to_string()),
        };
        if let Err(e) = r {
            errs.push(e);
        }
    }
    (db, errs)
}

/// Séquence de messages rejouée sur l'ANCIEN TS (`handle` public, horloge injectée), tables vidées en JSON, puis sur le port.
#[test]
fn collecteur_identique_a_l_ancien_ts() {
    let sc: Value = serde_json::from_str(include_str!("../../../oracle/collecteur/scenario.json")).unwrap();
    let att: Value = serde_json::from_str(include_str!("../../../oracle/collecteur/attendu.json")).unwrap();
    let (db, errs) = rejouer(&sc);
    assert_eq!(errs.len(), att["errs"].as_array().unwrap().len(), "{errs:?}");
    for (t, ordre) in [
        ("containers", "instance_id,id"),
        ("changes", "rowid"),
        ("events", "rowid"),
        ("metrics", "ts,container_id"),
        ("live_metrics", "container_id"),
        ("metric_roll", "ts,container_id"),
    ] {
        assert_eq!(norm(&table(&db, t, ordre)), norm(&att[t]), "table {t}");
    }
}

#[test]
fn liste_vide_inerte_et_json_illisible_rendu_en_erreur() {
    let db = open_db(":memory:").unwrap();
    let mut c = Collecteur::new("main", 30, 0);
    c.handle(&db, 1, "containers-changed", r#"[{"id":"a","name":"n","host":"h","image":"i","state":"running"}]"#).unwrap();
    c.handle(&db, 2, "containers-changed", "[]").unwrap();
    assert_eq!(db.requete("SELECT state FROM containers", &[]).unwrap()[0][0].texte(), Some("running"));
    assert!(c.handle(&db, 3, "container-event", "{pas du json").is_err());
}

// ---- 4317, filtre à la source par label (extension : aucun oracle TS, tests de spécification) ----

fn avec_label(v: Option<&str>) -> String {
    let labels = v.map_or(json!({}), |x| json!({ LABEL_NIVEAU: x }));
    json!([{"id": "a", "name": "n", "host": "h", "image": "i", "state": "running", "labels": labels}]).to_string()
}

fn evenements(db: &Db) -> Vec<String> {
    db.requete("SELECT name||':'||level FROM events ORDER BY rowid", &[]).unwrap().into_iter().map(|l| l[0].texte().unwrap().to_string()).collect()
}

fn jouer(niveau: Option<&str>) -> (Db, Collecteur) {
    let db = open_db(":memory:").unwrap();
    let mut c = Collecteur::new("main", 30, 0);
    c.handle(&db, 1, "containers-changed", &avec_label(niveau)).unwrap();
    for (n, code) in [("die", "0"), ("die", "1"), ("die", "137"), ("oom", "")] {
        let d = json!({"name": n, "host": "h", "actorId": "a", "actorAttributes": {"exitCode": code}});
        c.handle(&db, 2, "container-event", &d.to_string()).unwrap();
    }
    c.handle(&db, 3, "container-health", r#"{"actorId":"a","health":"unhealthy"}"#).unwrap();
    c.handle(&db, 4, "container-health", r#"{"actorId":"a","health":"healthy"}"#).unwrap();
    (db, c)
}

#[test]
fn label_absent_ou_inconnu_ne_filtre_rien() {
    for l in [None, Some("n_importe_quoi"), Some("info"), Some("debug")] {
        let (db, c) = jouer(l);
        assert_eq!(c.niveau_min("a"), 1);
        assert_eq!(evenements(&db), ["die:info", "die:error", "die:warning", "oom:error", "health_status:warning", "health_status:info"], "label {l:?}");
    }
}

#[test]
fn label_warn_ignore_les_infos() {
    let (db, c) = jouer(Some(" WARN "));
    assert_eq!(c.niveau_min("a"), 2);
    assert_eq!(evenements(&db), ["die:error", "die:warning", "oom:error", "health_status:warning"]);
    // les changements `exit`/`oom` suivent l'événement : un exit code 0 (info) ne laisse aucune ligne
    assert_eq!(db.requete("SELECT count(*) FROM changes", &[]).unwrap()[0][0].entier(), Some(3));
}

#[test]
fn label_error_ne_garde_que_les_erreurs() {
    let (db, _) = jouer(Some("error"));
    assert_eq!(evenements(&db), ["die:error", "oom:error"]);
}

#[test]
fn label_off_ignore_tout_mais_l_etat_suit() {
    let (db, c) = jouer(Some("off"));
    assert_eq!(c.niveau_min("a"), 4);
    assert!(evenements(&db).is_empty());
    assert_eq!(db.requete("SELECT count(*) FROM changes", &[]).unwrap()[0][0].entier(), Some(0));
    // le conteneur reste suivi : mort (die/destroy) = exited, sinon le fantôme 3456 reviendrait
    assert_eq!(db.requete("SELECT state FROM containers", &[]).unwrap()[0][0].texte(), Some("exited"));
}
