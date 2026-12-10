//! Rapport quotidien (port de `src/notify/digest.ts`). `None` quand il n'y a rien à dire : pas d'envoi.

use crate::store::{Db, Val};

fn texte(v: Option<&Val>) -> Option<String> {
    v.and_then(Val::texte).map(str::to_string)
}

pub fn digest_text(db: &Db, lang: &str, now: i64) -> Result<Option<(String, String)>, String> {
    digest_text_avec(db, lang, now, false)
}

/// Empreintes d'alertes « connues » (ligne 19 de la parité Cloud, écart 62) : sorties sur au moins 3 jours distincts dans les 14 jours qui précèdent les dernières 24 h.
fn empreintes_connues(db: &Db, now: i64) -> Result<std::collections::HashSet<String>, String> {
    let mut par: std::collections::BTreeMap<String, Vec<i64>> = std::collections::BTreeMap::new();
    for r in db.requete("SELECT fingerprint, ts FROM alerts WHERE ts>=? AND ts<? AND status='sent'", &[Val::Int(now - 15 * 86_400_000), Val::Int(now - 86_400_000)])? {
        par.entry(texte(r.first()).unwrap_or_default()).or_default().push(r.get(1).and_then(Val::entier).unwrap_or(0));
    }
    Ok(par.into_iter().filter(|(_, ts)| crate::pages::extensions::connue(ts, now)).map(|(f, _)| f).collect())
}

/// `nouveau_seulement` (`DIGEST_NOUVEAU_SEULEMENT`, ligne 19) : les alertes d'une empreinte connue et les constats ouverts depuis plus de 24 h restent muets ; seules les
/// nouveautés sortent, et rien ne part quand il n'y en a pas. Sans l'interrupteur, le rapport est celui de l'ancien, octet pour octet.
pub fn digest_text_avec(db: &Db, lang: &str, now: i64, nouveau_seulement: bool) -> Result<Option<(String, String)>, String> {
    let depuis = [Val::Int(now - 86_400_000)];
    let alertes = db.requete("SELECT title, container_name, fingerprint FROM alerts WHERE ts>=? AND status='sent' ORDER BY ts DESC LIMIT 20", &depuis)?;
    let constats = db.requete("SELECT headline, severity, fix, created FROM findings WHERE status IN ('open','ongoing') AND ignored=0 ORDER BY updated DESC LIMIT 12", &[])?;
    let (alertes, constats) = if nouveau_seulement {
        let connues = empreintes_connues(db, now)?;
        (
            alertes.into_iter().filter(|a| !connues.contains(&texte(a.get(2)).unwrap_or_default())).collect::<Vec<_>>(),
            constats.into_iter().filter(|f| f.get(3).and_then(Val::entier).unwrap_or(0) >= now - 86_400_000).collect::<Vec<_>>(),
        )
    } else {
        (alertes, constats)
    };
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
            // Extension (écart 60, ligne 4 de la parité Cloud) : la ligne « comment corriger » sous chaque constat qui en porte une.
            if let Some(fix) = texte(f.get(2)).map(|s| s.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|s| !s.is_empty()) {
                l.push(format!("  {} {}", if fr { "Comment corriger :" } else { "How to fix:" }, fix.chars().take(240).collect::<String>()));
            }
        }
    }
    Ok(Some(((if fr { "Dozzle — rapport quotidien" } else { "Dozzle — daily report" }).into(), l.join("\n"))))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::open_db;

    fn semer(db: &Db, id: i64, fix: &str) {
        db.exec(&format!(
            "INSERT INTO findings (id, created, updated, last_seen, instance_id, fingerprint, severity, status, containers, headline, why, fix) VALUES ({id}, 1, {id}, 1, 'main', 'fp{id}', 'high', 'open', '[]', 'Erreur {id}', 'pourquoi', {fix})"
        ))
        .unwrap_or_else(|e| panic!("{e}"));
    }

    /// Extension (écart 60) : une ligne « comment corriger » sous le constat qui en porte une, rien pour un constat sans correctif ; blancs repliés, 240 caractères au plus.
    #[test]
    fn ligne_comment_corriger_sous_le_constat() {
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        semer(&db, 1, "'Relancer  le\nconteneur\tweb-1'");
        semer(&db, 2, "NULL");
        semer(&db, 3, "'   '");
        let long = "x".repeat(400);
        semer(&db, 4, &format!("'{long}'"));
        let (_, fr) = digest_text(&db, "fr", 10).unwrap_or_else(|e| panic!("{e}")).unwrap_or_default();
        assert!(fr.contains("- [high] Erreur 1\n  Comment corriger : Relancer le conteneur web-1"), "{fr}");
        assert!(fr.contains("- [high] Erreur 3\n- [high] Erreur 2\n- [high] Erreur 1\n"), "pas de ligne sans correctif (du plus récent au plus ancien) : {fr}");
        assert!(fr.contains(&format!("  Comment corriger : {}\n", "x".repeat(240))), "{fr}");
        assert!(!fr.contains(&"x".repeat(241)));
        let (_, en) = digest_text(&db, "en", 10).unwrap_or_else(|e| panic!("{e}")).unwrap_or_default();
        assert!(en.contains("  How to fix: Relancer le conteneur web-1"), "{en}");
    }
}
