//! Planificateur du service (la boucle de 60 s de `main()` dans le TS) : rapport quotidien et, NOUVEAU, résumé hebdomadaire du lundi.
//! Chaque tâche part une fois par jour local, à `REVIEW_HOUR` ; l'état (`kv digest:last`, `kv hebdo:last`) est écrit AVANT l'envoi,
//! comme le TS : un envoi qui échoue n'est pas rejoué. Aucun timer externe : la boucle appelle [`tick`] chaque minute.
//! La revue LLM (`review:last`) est l'unité 4 ; elle se branchera ici, avant le rapport, dans le même ordre que le TS.

use super::{digest, hebdo};
use crate::store::{kv_get, kv_set, Db};
use crate::tz::Fuseau;

/// Ce qu'il faut envoyer maintenant : (sujet, texte), dans l'ordre.
pub fn tick(db: &Db, z: &Fuseau, review_hour: i64, lang: &str, now: i64) -> Result<Vec<(String, String)>, String> {
    let (heure, jour, semaine) = z.parties(now);
    let mut a_envoyer = vec![];
    if heure != review_hour {
        return Ok(a_envoyer);
    }
    if kv_get(db, "digest:last")?.as_deref() != Some(jour.as_str()) {
        kv_set(db, "digest:last", &jour)?;
        if let Some(d) = digest::digest_text(db, lang, now)? {
            a_envoyer.push(d);
        }
    }
    // Lundi = 1 (0 = dimanche).
    if semaine == 1 && kv_get(db, "hebdo:last")?.as_deref() != Some(jour.as_str()) {
        kv_set(db, "hebdo:last", &jour)?;
        if let Some(h) = hebdo::hebdo_text(db, lang, now)? {
            a_envoyer.push(h);
        }
    }
    Ok(a_envoyer)
}
