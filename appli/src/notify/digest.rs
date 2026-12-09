//! Rapport quotidien (port de `src/notify/digest.ts`). `None` quand il n'y a rien à dire : pas d'envoi.

use crate::store::{Db, Val};

fn texte(v: Option<&Val>) -> Option<String> {
    v.and_then(Val::texte).map(str::to_string)
}

pub fn digest_text(db: &Db, lang: &str, now: i64) -> Result<Option<(String, String)>, String> {
    let depuis = [Val::Int(now - 86_400_000)];
    let alertes = db.requete("SELECT title, container_name FROM alerts WHERE ts>=? AND status='sent' ORDER BY ts DESC LIMIT 20", &depuis)?;
    let constats = db.requete("SELECT headline, severity FROM findings WHERE status IN ('open','ongoing') AND ignored=0 ORDER BY updated DESC LIMIT 12", &[])?;
    let mises_a_jour = db.requete("SELECT count(DISTINCT container_name) n FROM changes WHERE kind='image' AND ts>=?", &depuis)?.first().and_then(|l| l.first()).and_then(Val::entier).unwrap_or(0);
    let revenus = db.requete("SELECT headline FROM findings WHERE reopened>0 AND status IN ('open','ongoing') AND ignored=0 AND updated>=? ORDER BY updated DESC LIMIT 5", &depuis)?;
    if alertes.is_empty() && constats.is_empty() && mises_a_jour == 0 && revenus.is_empty() {
        return Ok(None);
    }
    let fr = lang == "fr";
    let mut l: Vec<String> = vec![(if fr { "Rapport quotidien Dozzle" } else { "Dozzle daily report" }).into(), String::new()];
    if !alertes.is_empty() {
        l.push(if fr { format!("Alertes envoyées (24 h) : {}", alertes.len()) } else { format!("Alerts sent (24 h): {}", alertes.len()) });
        for a in &alertes {
            l.push(format!("- {} : {}", texte(a.get(1)).unwrap_or_else(|| "?".into()), texte(a.first()).unwrap_or_default()));
        }
        l.push(String::new());
    }
    if mises_a_jour > 0 {
        l.push(if fr { format!("Mises à jour (image) sur 24 h : {mises_a_jour} conteneur(s)") } else { format!("Image updates in 24 h: {mises_a_jour} container(s)") });
        l.push(String::new());
    }
    if !revenus.is_empty() {
        l.push((if fr { "Constats revenus après correction :" } else { "Findings that came back after a fix:" }).into());
        for f in &revenus {
            l.push(format!("- {}", texte(f.first()).unwrap_or_default()));
        }
        l.push(String::new());
    }
    if !constats.is_empty() {
        l.push((if fr { "Constats encore ouverts :" } else { "Findings still open:" }).into());
        for f in &constats {
            l.push(format!("- [{}] {}", texte(f.get(1)).unwrap_or_default(), texte(f.first()).unwrap_or_default()));
        }
    }
    Ok(Some(((if fr { "Dozzle — rapport quotidien" } else { "Dozzle — daily report" }).into(), l.join("\n"))))
}
