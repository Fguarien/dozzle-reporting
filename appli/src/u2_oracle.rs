//! Aides de test de l'unité 2 : lecture de l'oracle (`oracle/u2/`), semis de lignes, comparaison.
//! L'ENTRÉE est lue avec `jsjson` (ordre des clés conservé, comme le TS la lisait) ; l'ATTENDU avec `serde_json`.

use crate::jsjson::{self, J};
use crate::store::{Db, Val};

pub fn entrees() -> J {
    jsjson::lire(include_str!("../../oracle/u2/entrees.json")).unwrap_or_else(|e| panic!("entrees.json : {e}"))
}

pub fn attendus() -> serde_json::Value {
    serde_json::from_str(include_str!("../../oracle/u2/attendus.json")).unwrap_or_else(|e| panic!("attendus.json : {e}"))
}

pub fn liste<'a>(j: &'a J, k: &str) -> &'a [J] {
    match j.get(k) {
        Some(J::Arr(a)) => a,
        _ => panic!("clé {k} absente ou pas un tableau"),
    }
}

pub fn texte<'a>(j: &'a J, k: &str) -> &'a str {
    j.get(k).and_then(J::as_str).unwrap_or_else(|| panic!("clé {k} absente ou pas une chaîne"))
}

pub fn entier(j: &J, k: &str) -> i64 {
    match j.get(k) {
        Some(J::Num(n)) => *n as i64,
        _ => panic!("clé {k} absente ou pas un nombre"),
    }
}

/// Valeur JSON d'entrée → valeur SQL.
pub fn val(j: &J) -> Val {
    match j {
        J::Null => Val::Null,
        J::Num(n) => Val::Int(*n as i64),
        J::Str(s) => Val::Text(s.clone()),
        J::Bool(b) => Val::Int(i64::from(*b)),
        _ => panic!("valeur de graine non scalaire"),
    }
}

/// Insère les lignes `{table, row}` d'un scénario.
pub fn semer(db: &Db, lignes: &[J]) {
    for l in lignes {
        let J::Obj(champs) = l.get("row").unwrap_or_else(|| panic!("graine sans row")) else { panic!("row n'est pas un objet") };
        let cols: Vec<&str> = champs.iter().map(|(k, _)| k.as_str()).collect();
        let vals: Vec<Val> = champs.iter().map(|(_, v)| val(v)).collect();
        let sql = format!("INSERT INTO {}({}) VALUES({})", texte(l, "table"), cols.join(","), vec!["?"; cols.len()].join(","));
        db.requete(&sql, &vals).unwrap_or_else(|e| panic!("graine : {e}"));
    }
}

/// Ligne SQL → objet JSON (colonnes données), pour comparer aux `SELECT *` de l'oracle.
pub fn en_objet(cols: &[&str], l: &[Val]) -> serde_json::Value {
    let mut m = serde_json::Map::new();
    for (c, v) in cols.iter().zip(l) {
        m.insert((*c).to_string(), match v {
            Val::Null => serde_json::Value::Null,
            Val::Int(n) => (*n).into(),
            Val::Real(f) => serde_json::json!(f),
            Val::Text(s) => s.clone().into(),
            Val::Blob(_) => serde_json::Value::Null,
        });
    }
    serde_json::Value::Object(m)
}

pub fn de_j(j: &J) -> serde_json::Value {
    serde_json::from_str(&jsjson::chaine(j)).unwrap_or_else(|e| panic!("{e}"))
}
