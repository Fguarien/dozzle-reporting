//! Notifications (U2) : SMTP à la main, hub, sourdine globale, dispatcher Dozzle, rapport quotidien, résumé hebdomadaire.

pub mod calme;
pub mod digest;
pub mod dispatcher;
pub mod hebdo;
pub mod hub;
pub mod mute;
pub mod planif;
pub mod smtp;

#[cfg(test)]
mod tests;

use crate::alerts::tranche16;
use crate::store::Db;

/// Les canaux de sortie, lus de l'environnement au démarrage (le TS relit `process.env` à chaque envoi : écart 22, personne ne
/// modifie l'environnement d'un processus en marche).
#[derive(Debug, Clone, Default)]
pub struct Canaux {
    /// (hôte, port, expéditeur) : `SMTP_HOST`, `SMTP_PORT` (587), `SMTP_FROM`.
    pub smtp: Option<(String, u16, String)>,
    pub destinataire: Option<String>,
    pub hub: Option<hub::Hub>,
    /// `QUIET_HOURS_EMAIL`, `QUIET_HOURS_HUB` (ligne 12 de la parité Cloud, écart 63) : heures calmes par canal, en heure locale de `fuseau` (UTC à défaut).
    pub calme_mail: Option<calme::Plage>,
    pub calme_hub: Option<calme::Plage>,
    pub fuseau: Option<crate::tz::Fuseau>,
}

impl Canaux {
    pub fn depuis_env(env: &dyn Fn(&str) -> Option<String>) -> Result<Canaux, String> {
        let lire = |n: &str| env(n).filter(|v| !v.is_empty());
        let smtp = match (lire("SMTP_HOST"), lire("SMTP_FROM")) {
            (Some(h), Some(f)) => {
                let port = match lire("SMTP_PORT") {
                    None => 587,
                    Some(p) => p.parse::<u16>().map_err(|_| format!("SMTP_PORT n'est pas un port : {p:?}"))?,
                };
                Some((h, port, f))
            }
            _ => None,
        };
        let hub = lire("NOTIFY_URL").map(|url| hub::Hub { url, jeton: lire("NOTIFY_TOKEN"), json: env("NOTIFY_FORMAT").as_deref() == Some("json"), canal: env("NOTIFY_CHANNEL").unwrap_or_else(|| "general".into()) });
        let plage = |nom: &str| lire(nom).map(|v| calme::Plage::lire(&v).map_err(|e| format!("{nom} : {e}"))).transpose();
        Ok(Canaux { smtp, destinataire: lire("NOTIFY_EMAIL"), hub, calme_mail: plage("QUIET_HOURS_EMAIL")?, calme_hub: plage("QUIET_HOURS_HUB")?, fuseau: None })
    }
}

/// `notify()` du TS : une sourdine globale saute le mail ET le hub ; le mail d'abord, puis le hub. Un échec se journalise, jamais plus.
/// Le titre et le corps portent des extraits de journaux : ils sont masqués ici pour le mail ET le hub (ticket 6373), avant toute coupe. Si le
/// masquage échoue, seul un avis sans contenu part, pour que l'alerte ne se perde pas en silence.
pub fn notifier(db: &Db, c: &Canaux, titre: &str, corps: &str, now: i64, log: &dyn Fn(&str)) {
    match mute::is_muted(db, now) {
        Ok(true) => return,
        Ok(false) => {}
        Err(e) => {
            log(&format!("mute lookup failed: {e}"));
            return;
        }
    }
    let mut masque = crate::masque::Masque::default();
    let (titre, corps) = match masque.texte(titre).and_then(|t| masque.texte(corps).map(|c| (t, c))) {
        Ok(v) => v,
        Err(e) => {
            log(&format!("notify: {e}, content withheld"));
            ("Dozzle".to_string(), "contenu retiré : masquage impossible / content withheld: masking failed".to_string())
        }
    };
    let (titre, corps) = (titre.as_str(), corps.as_str());
    let minute = calme::minute_locale(c.fuseau.as_ref().unwrap_or(&crate::tz::Fuseau::utc()), now);
    let en_calme = |p: &Option<calme::Plage>| p.is_some_and(|p| p.contient(minute));
    if let (Some((hote, port, de)), Some(a), false) = (&c.smtp, &c.destinataire, en_calme(&c.calme_mail)) {
        let sujet = tranche16(titre, 200);
        let texte = tranche16(corps, 4000);
        let m = smtp::Message { hote, port: *port, de, a, sujet: &sujet, texte: &texte, delai_ms: 10_000 };
        if let Err(e) = smtp::envoyer(&m, now) {
            log(&format!("mail failed: {e}"));
        }
    }
    let Some(h) = &c.hub else { return };
    if en_calme(&c.calme_hub) {
        return;
    }
    match hub::poster(h, titre, corps) {
        Ok(code) if !(200..300).contains(&code) => log(&format!("notify answered {code}")),
        Ok(_) => {}
        Err(e) => log(&format!("notify failed: {e}")),
    }
}
