//! Route du webhook Dozzle (`POST [/reporting]/hooks/dozzle/<instance>` de `src/index.ts`) : authentification par jeton porteur,
//! instance connue, corps JSON → `Alerts::ingest`, réponse 202 `{"alert":<id>,"status":"<statut>"}`.
//! Écart 23 : une seule instance Dozzle (`DOZZLE_INSTANCE_ID`, « main » par défaut) ; `DOZZLE_INSTANCES` (plusieurs) n'est pas porté.

use crate::alerts::{AlertRow, Alerts, Options};
use crate::http::{Reponse, Requete};
use crate::jsjson;
use crate::store::Db;
use std::sync::Mutex;

pub struct Etat {
    pub db: Mutex<Db>,
    /// `WEBHOOK_SECRET` ; absent ou vide = pas d'authentification (comme le TS).
    pub secret: Option<String>,
    pub instance: String,
    pub options: Options,
    /// Appelé quand une alerte PART (`onSent`) : mail et hub, hors du fil de la requête.
    pub envoi: Box<dyn Fn(&AlertRow) + Send + Sync>,
}

/// Comparaison en temps constant (`timingSafeEqual` après contrôle des longueurs).
fn egal_constant(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// `decodeURIComponent` : `%XX` en octets, le tout doit être de l'UTF-8.
pub fn decoder_composant(s: &str) -> Result<String, String> {
    let b = s.as_bytes();
    let mut o: Vec<u8> = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = b.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit)).ok_or("URI malformed")?;
            o.push(u8::from_str_radix(std::str::from_utf8(h).map_err(|_| "URI malformed")?, 16).map_err(|_| "URI malformed")?);
            i += 3;
        } else {
            o.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(o).map_err(|_| "URI malformed".to_string())
}

/// `^(?:/reporting)?/hooks/dozzle/([^/]+)$` : rend le segment (non décodé).
fn segment(chemin: &str) -> Option<&str> {
    let r = chemin.strip_prefix("/reporting").unwrap_or(chemin);
    let s = r.strip_prefix("/hooks/dozzle/")?;
    (!s.is_empty() && !s.contains('/')).then_some(s)
}

fn texte(code: u16, t: &str) -> Reponse {
    Reponse::texte(code, t)
}

/// `None` quand la requête n'est pas pour le webhook.
pub fn traiter(e: &Etat, r: &Requete, now: i64, log: &dyn Fn(&str)) -> Option<Reponse> {
    let seg = segment(&r.chemin)?;
    if r.methode != "POST" {
        return None;
    }
    if let Some(s) = e.secret.as_deref().filter(|s| !s.is_empty()) {
        let presente = r.entete("authorization").and_then(|h| h.strip_prefix("Bearer ")).unwrap_or("");
        if !egal_constant(presente.as_bytes(), s.as_bytes()) {
            return Some(texte(401, "unauthorized"));
        }
    }
    let echec = |m: String| {
        log(&format!("error POST {}: {m}", r.chemin));
        texte(500, "internal error")
    };
    let instance = match decoder_composant(seg) {
        Ok(i) => i,
        Err(m) => return Some(echec(m)),
    };
    if instance != e.instance {
        return Some(texte(404, "unknown instance"));
    }
    let n = match jsjson::lire(&String::from_utf8_lossy(&r.corps)) {
        Ok(n) => n,
        Err(m) => return Some(echec(m)),
    };
    let db = e.db.lock().unwrap_or_else(|p| p.into_inner());
    let (row, envoyee) = match Alerts::new(&db, e.options).ingest(&instance, &n, now) {
        Ok(x) => x,
        Err(m) => return Some(echec(m)),
    };
    drop(db);
    if envoyee {
        (e.envoi)(&row);
    }
    Some(Reponse { code: 202, entetes: vec![("Content-Type".into(), "application/json".into())], corps: format!("{{\"alert\":{},\"status\":\"{}\"}}", row.id, row.status).into_bytes() })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::open_db;
    use std::sync::{Arc, Mutex};

    fn etat(secret: Option<&str>, envoyees: Arc<Mutex<Vec<i64>>>) -> Etat {
        Etat {
            db: Mutex::new(open_db(":memory:").unwrap_or_else(|e| panic!("{e}"))),
            secret: secret.map(str::to_string),
            instance: "main".into(),
            options: Options::default(),
            envoi: Box::new(move |a| envoyees.lock().unwrap_or_else(|p| p.into_inner()).push(a.id)),
        }
    }

    fn post(chemin: &str, auth: Option<&str>, corps: &str) -> Requete {
        let mut entetes = vec![];
        if let Some(a) = auth {
            entetes.push(("Authorization".to_string(), a.to_string()));
        }
        Requete { methode: "POST".into(), chemin: chemin.into(), requete: String::new(), entetes, corps: corps.as_bytes().to_vec() }
    }

    const N: &str = r#"{"id":"x","type":"log","container":{"id":"c","name":"web","hostId":"h"},"log":{"message":"boom 1","timestamp":0,"level":"error"},"subscription":{"id":1,"name":"r"},"timestamp":"t"}"#;

    fn appeler(e: &Etat, r: &Requete) -> Option<(u16, String)> {
        traiter(e, r, 1_000_000, &|_| {}).map(|x| (x.code, String::from_utf8_lossy(&x.corps).into_owned()))
    }

    #[test]
    fn jeton_porteur_obligatoire_quand_un_secret_est_pose() {
        let v = Arc::new(Mutex::new(vec![]));
        let e = etat(Some("s3"), v.clone());
        assert_eq!(appeler(&e, &post("/hooks/dozzle/main", None, N)), Some((401, "unauthorized".into())));
        assert_eq!(appeler(&e, &post("/hooks/dozzle/main", Some("Bearer s4"), N)), Some((401, "unauthorized".into())));
        assert_eq!(appeler(&e, &post("/hooks/dozzle/main", Some("Bearer s3 "), N)), Some((401, "unauthorized".into())));
        assert_eq!(appeler(&e, &post("/hooks/dozzle/main", Some("Basic s3"), N)), Some((401, "unauthorized".into())));
        assert!(v.lock().unwrap_or_else(|p| p.into_inner()).is_empty());
        assert_eq!(appeler(&e, &post("/hooks/dozzle/main", Some("Bearer s3"), N)), Some((202, r#"{"alert":1,"status":"sent"}"#.into())));
        assert_eq!(*v.lock().unwrap_or_else(|p| p.into_inner()), vec![1]);
    }

    #[test]
    fn sans_secret_tout_passe_et_le_prefixe_reporting_est_accepte() {
        let v = Arc::new(Mutex::new(vec![]));
        let e = etat(None, v.clone());
        assert_eq!(appeler(&e, &post("/reporting/hooks/dozzle/main", None, N)), Some((202, r#"{"alert":1,"status":"sent"}"#.into())));
        // même problème dans la minute : fusion dans la même alerte, rien de plus à envoyer
        assert_eq!(appeler(&e, &post("/hooks/dozzle/main", None, N)), Some((202, r#"{"alert":1,"status":"sent"}"#.into())));
        assert_eq!(*v.lock().unwrap_or_else(|p| p.into_inner()), vec![1]);
    }

    #[test]
    fn instance_inconnue_corps_invalide_et_autres_chemins() {
        let e = etat(None, Arc::new(Mutex::new(vec![])));
        assert_eq!(appeler(&e, &post("/hooks/dozzle/autre", None, N)), Some((404, "unknown instance".into())));
        assert_eq!(appeler(&e, &post("/hooks/dozzle/main", None, "pas du json")), Some((500, "internal error".into())));
        assert_eq!(appeler(&e, &post("/hooks/dozzle/main", None, r#"{"type":"log"}"#)), Some((500, "internal error".into())));
        assert_eq!(appeler(&e, &post("/hooks/dozzle/%zz", None, N)), Some((500, "internal error".into())));
        assert!(appeler(&e, &post("/hooks/dozzle/", None, N)).is_none());
        assert!(appeler(&e, &post("/hooks/dozzle/a/b", None, N)).is_none());
        assert!(appeler(&e, &post("/hooks", None, N)).is_none());
        let mut get = post("/hooks/dozzle/main", None, "");
        get.methode = "GET".into();
        assert!(appeler(&e, &get).is_none());
    }

    #[test]
    fn decodage_comme_decode_uri_component() {
        assert_eq!(decoder_composant("vm%20docker%2F%C3%A9"), Ok("vm docker/é".to_string()));
        assert_eq!(decoder_composant("a+b"), Ok("a+b".to_string()));
        assert!(decoder_composant("%").is_err() && decoder_composant("%C3").is_err() && decoder_composant("%g0").is_err());
    }
}
