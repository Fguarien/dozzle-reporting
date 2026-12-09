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
