//! Oracle de l'unité 4 : les scénarios de `oracle/u4/entrees.json` ont été rejoués sur l'ANCIEN code (`/app/dist/llm/review.js` de l'image
//! `dozzle-reporting:local`, `docker run` jetable, `Date.now` figée, base de test en mémoire, `loadConfig` réel) contre le faux LiteLLM de
//! `faux.rs`, et leur sortie est `oracle/u4/attendus.json` (deux passes identiques, produit par l'ancien code, jamais écrit à la main).
//! Le port rejoue les MÊMES scénarios contre le MÊME faux serveur : il doit rendre les mêmes résultats, les mêmes journaux, envoyer les mêmes
//! octets à LiteLLM (ligne de requête, en-têtes, corps ; seul `host:` est masqué), appeler les mêmes outils de Dozzle avec les mêmes
//! arguments et laisser la même base (`findings`, `kv`). Procédure de recapture : `docs/recapture-oracle.md` § U4.

use super::faux::Faux;
use super::revue::{review_logs, Outils};
use super::{ask_result, ensure_fix, investigate, summarize_alert, Constat, Llm, Reponse};
use crate::alerts::AlertRow;
use crate::store::{open_db, Db, Val};
use serde_json::{json, Value};
use std::cell::RefCell;
use std::collections::HashMap;

/// Dozzle scripté : le texte que rend `get_container_logs` par `container_id` ; chaque appel est enregistré (`[nom, arguments]`).
struct Scripte {
    lignes: HashMap<String, Value>,
    appels: Vec<Value>,
}

impl Outils for Scripte {
    fn outil(&mut self, nom: &str, args: &str) -> Result<String, String> {
        self.appels.push(json!([nom, args]));
        let a: Value = serde_json::from_str(args).map_err(|e| e.to_string())?;
        match self.lignes.get(a["container_id"].as_str().unwrap_or("")) {
            None => Err("container not found".into()),
            Some(Value::String(s)) => Ok(s.clone()),
            Some(o) => Err(o["erreur"].as_str().unwrap_or("").to_string()),
        }
    }
}

fn en_json(v: &Val) -> Value {
    match v {
        Val::Null => Value::Null,
        Val::Int(i) => json!(i),
        Val::Real(f) => json!(f),
        Val::Text(s) => json!(s),
        Val::Blob(_) => json!("<blob>"),
    }
}

fn table(db: &Db, sql: &str) -> Value {
    Value::Array(db.requete(sql, &[]).unwrap_or_default().iter().map(|l| Value::Array(l.iter().map(en_json).collect())).collect())
}

fn alerte(a: &Value) -> AlertRow {
    let t = |k: &str| a[k].as_str().map(str::to_string);
    AlertRow {
        id: 1,
        ts: 0,
        last_ts: 0,
        instance_id: "main".into(),
        source: t("source").unwrap_or_default(),
        kind: t("kind").unwrap_or_default(),
        level: "error".into(),
        container_name: t("container_name"),
        host: None,
        fingerprint: "fp".into(),
        title: t("title"),
        summary: None,
        status: "sent".into(),
        suppressed_reason: None,
        parent_id: None,
        absorbed: 0,
        event_count: 1,
        sample: t("sample"),
        rating: 0,
    }
}

fn rep_json(r: Reponse) -> Value {
    let mut o = serde_json::Map::new();
    if let Some(a) = r.ask {
        o.insert("ask".into(), json!(a));
    }
    if let Some(m) = r.model {
        o.insert("model".into(), json!(m));
    }
    if let Some(n) = r.notice {
        o.insert("notice".into(), json!(n));
    }
    Value::Object(o)
}

/// Rejoue un scénario ; rend la même structure que le programme de capture.
fn rejouer(faux: &Faux, sc: &Value) -> Value {
    let url = faux.url();
    let regles: Vec<Value> = sc["regles"].as_array().cloned().unwrap_or_default();
    faux.scenario(&regles);
    let env_map: HashMap<String, String> = sc["env"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").replace("@faux", &url))).collect()).unwrap_or_default();
    let env = |k: &str| env_map.get(k).cloned();
    let llm = Llm::depuis(&env);
    let llm_json = llm.as_ref().map_or(Value::Null, |l| json!({"baseUrl": l.base_url.replace(&url, "@faux"), "cle": l.api_key.as_ref().map(|_| "<cle>"), "model": l.model, "summaryModel": l.summary_model, "language": l.language}));
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    for s in sc["sql"].as_array().cloned().unwrap_or_default() {
        db.exec(s.as_str().unwrap_or("")).unwrap_or_else(|e| panic!("{} : {e}", s));
    }
    let mut outils = Scripte { lignes: sc["lignes"].as_object().map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect()).unwrap_or_default(), appels: vec![] };
    let logs = RefCell::new(Vec::<String>::new());
    let log = |m: &str| logs.borrow_mut().push(m.to_string());
    let horloge = || 1000;
    let mut resultats = vec![];
    for op in sc["ops"].as_array().cloned().unwrap_or_default() {
        let Some(l) = llm.as_ref() else { panic!("scénario sans LLM") };
        let s = |k: &str| op[k].as_str().unwrap_or("").to_string();
        let r = match op["type"].as_str().unwrap_or("") {
            "review" => match review_logs(&db, l, "main", &mut outils, &log, op["now"].as_i64().unwrap_or(0)) {
                Ok((open, resolved)) => json!({"open": open, "resolved": resolved}),
                Err(m) => json!({"erreur": m}),
            },
            "summarize" => match summarize_alert(l, &alerte(&op["alerte"])) {
                Ok((title, summary)) => json!({"title": title, "summary": summary}),
                Err(m) => json!({"erreur": m}),
            },
            "ask" => rep_json(ask_result(l, &s("topic"), &s("evidence"), &s("question"), &horloge, &log)),
            "investigate" => rep_json(investigate(l, &s("topic"), &s("evidence"), &s("question"), &horloge, &log)),
            "ensureFix" => {
                let f = &op["finding"];
                json!(ensure_fix(&db, l, &Constat { id: f["id"].as_i64().unwrap_or(0), headline: f["headline"].as_str().unwrap_or(""), why: f["why"].as_str(), fix: f["fix"].as_str(), containers: f["containers"].as_str().unwrap_or("") }, &s("evidence"), &log))
            }
            autre => panic!("op inconnue {autre}"),
        };
        resultats.push(r);
    }
    json!({
        "id": sc["id"],
        "resultats": resultats,
        "journal": faux.journal(),
        "logs": logs.into_inner(),
        "outils": outils.appels,
        "etat": {"findings": table(&db, "SELECT * FROM findings ORDER BY id"), "kv": table(&db, "SELECT k,v FROM kv ORDER BY k")},
        "llm": llm_json,
    })
}

pub fn rejouer_tout() -> Vec<(String, Value, Value)> {
    crate::masque::neutraliser_pour_oracle();
    let entrees: Value = serde_json::from_str(include_str!("../../../oracle/u4/entrees.json")).unwrap_or_else(|e| panic!("entrees.json : {e}"));
    let attendus: Value = serde_json::from_str(include_str!("../../../oracle/u4/attendus.json")).unwrap_or_else(|e| panic!("attendus.json : {e}"));
    let faux = Faux::demarrer("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let (es, at) = (entrees["scenarios"].as_array().cloned().unwrap_or_default(), attendus["scenarios"].as_array().cloned().unwrap_or_default());
    assert_eq!(es.len(), at.len(), "autant d'attendus que d'entrées");
    es.iter().zip(at).map(|(e, a)| (e["id"].as_str().unwrap_or("").to_string(), rejouer(&faux, e), a)).collect()
}

#[test]
fn oracle_scenarios_identiques_a_l_ancien_code() {
    let tout = rejouer_tout();
    assert!(tout.len() >= 120, "nombre de scénarios de l'oracle : {}", tout.len());
    let mut ecarts = vec![];
    for (id, port, ancien) in &tout {
        for cle in ["resultats", "journal", "logs", "outils", "etat", "llm"] {
            if port[cle] != ancien[cle] {
                ecarts.push(format!("== {id} / {cle}\n  port   : {}\n  ancien : {}", port[cle].to_string().chars().take(900).collect::<String>(), ancien[cle].to_string().chars().take(900).collect::<String>()));
            }
        }
    }
    assert!(ecarts.is_empty(), "{} écarts sur {} scénarios :\n{}", ecarts.len(), tout.len(), ecarts.iter().take(12).cloned().collect::<Vec<_>>().join("\n"));
}
