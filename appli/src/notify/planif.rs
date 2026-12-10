//! Planificateur du service (la boucle de 60 s de `main()` dans le TS) : rapport quotidien et, NOUVEAU, résumé hebdomadaire du lundi.
//! Chaque tâche part une fois par jour local, à `REVIEW_HOUR` ; l'état (`kv digest:last`, `kv hebdo:last`) est écrit AVANT l'envoi,
//! comme le TS : un envoi qui échoue n'est pas rejoué. Aucun timer externe : la boucle appelle [`tick`] chaque minute.
//! La revue LLM (`review:last`, unité 4) se décide dans [`revue_due`], appelée AVANT [`tick`] : même ordre que le TS, et la revue part en fond.

use super::{digest, hebdo};
use crate::store::{kv_get, kv_set, Db};
use crate::tz::Fuseau;

/// La revue LLM est-elle due ? Une fois par jour local, à `REVIEW_HOUR` ; `kv review:last` est écrit AVANT le lancement, comme le TS : une
/// revue qui échoue n.est pas rejouée avant le lendemain.
pub fn revue_due(db: &Db, z: &Fuseau, review_hour: i64, now: i64) -> Result<bool, String> {
    let (heure, jour, _) = z.parties(now);
    if heure != review_hour || kv_get(db, "review:last")?.as_deref() == Some(jour.as_str()) {
        return Ok(false);
    }
    kv_set(db, "review:last", &jour)?;
    Ok(true)
}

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
