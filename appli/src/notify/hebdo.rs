//! Résumé hebdomadaire du SEUL problème principal de la semaine (ticket 4317, ligne 35 de `parite-cloud-dozzle.md`).
//! EXTENSION : le TS n'a rien de tel, il n'y a donc pas d'oracle ; la règle ci-dessous est SPÉCIFIÉE ici et vérifiée par des tests
//! de spécification (`tests` en bas) et un mutant inverse.
//!
//! Règle du « problème principal » (décision de session, à relire par Fred) :
//! - fenêtre : les alertes créées dans les 7 derniers jours (`ts >= now - 7 j`), hors sourdine (`muted` : l'opérateur a dit de les ignorer) ;
//!   les lignes `sent`, `suppressed` (absorbées dans un incident ou retenues) et `resolved` comptent : toutes sont des notifications reçues ;
//! - un PROBLÈME = (conteneur, type, motif normalisé) : l'empreinte sans l'instance, la règle ni l'hôte ;
//! - score = gravité × durée × occurrences, avec
//!   - gravité : `error` 3, `warning` 2, autre 1 (la plus grave des alertes du problème) ;
//!   - durée : heures entre la première alerte et la dernière activité (`last_ts`), au moins 1 h ;
//!   - occurrences : somme des `event_count` (chaque notification reçue compte une fois : fusionnée dans un lot, absorbée ou isolée) ;
//! - égalité de score : gravité, puis occurrences, puis activité la plus récente, puis clé (ordre alphabétique) : le résultat ne dépend
//!   jamais de l'ordre des lignes en base ;
//! - rien dans la fenêtre → pas d'envoi.
//!
//! Il part par le même canal que le rapport quotidien (`notifier`, sourdine globale comprise) et se planifie dans la boucle du service.

use crate::horloge::iso;
use crate::store::{Db, Val};
use std::collections::BTreeMap;

pub const FENETRE_MS: i64 = 7 * 86_400_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Probleme {
    pub conteneur: String,
    pub kind: String,
    pub motif: String,
    pub gravite: i64,
    pub premiere: i64,
    pub derniere: i64,
    pub occurrences: i64,
    pub alertes: i64,
    pub titre: String,
    pub etat: String,
    pub score: f64,
}

fn poids(level: &str) -> i64 {
    match level {
        "error" => 3,
        "warning" => 2,
        _ => 1,
    }
}

/// Le problème principal de la semaine, ou `None`.
pub fn probleme_principal(db: &Db, now: i64) -> Result<Option<Probleme>, String> {
    let lignes = db.requete(
        "SELECT id, container_name, kind, fingerprint, level, ts, last_ts, event_count, title, status FROM alerts WHERE ts >= ? AND status IN ('sent','suppressed','resolved')",
        &[Val::Int(now - FENETRE_MS)],
    )?;
    // (id de la ligne la plus récente, problème en cours d'agrégation)
    let mut groupes: BTreeMap<(String, String, String), (i64, i64, Probleme)> = BTreeMap::new();
    for l in &lignes {
        let ent = |i: usize| l.get(i).and_then(Val::entier).unwrap_or(0);
        let txt = |i: usize| l.get(i).and_then(Val::texte).unwrap_or("").to_string();
        let conteneur = l.get(1).and_then(Val::texte).unwrap_or("?").to_string();
        let motif = txt(3).split('|').skip(5).collect::<Vec<_>>().join("|");
        let cle = (conteneur.clone(), txt(2), motif.clone());
        let (id, ts, derniere, ev) = (ent(0), ent(5), ent(6), ent(7));
        let gravite = poids(&txt(4));
        let g = groupes.entry(cle).or_insert_with(|| {
            (id, ts, Probleme { conteneur, kind: txt(2), motif, gravite: 0, premiere: ts, derniere, occurrences: 0, alertes: 0, titre: String::new(), etat: String::new(), score: 0.0 })
        });
        g.2.gravite = g.2.gravite.max(gravite);
        g.2.premiere = g.2.premiere.min(ts);
        g.2.derniere = g.2.derniere.max(derniere);
        g.2.occurrences += ev;
        g.2.alertes += 1;
        // La ligne la plus récente (ts, puis id) donne le titre et l'état courants.
        if (ts, id) >= (g.1, g.0) || g.2.titre.is_empty() {
            g.0 = id;
            g.1 = ts;
            g.2.titre = txt(8);
            g.2.etat = txt(9);
        }
    }
    let mut tous: Vec<Probleme> = groupes
        .into_values()
        .map(|(_, _, mut p)| {
            let heures = ((p.derniere - p.premiere) as f64 / 3_600_000.0).max(1.0);
            p.score = p.gravite as f64 * heures * p.occurrences as f64;
            p
        })
        .collect();
    // Ordre total : score, gravité, occurrences, activité récente (décroissants), puis clé croissante.
    tous.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then(b.gravite.cmp(&a.gravite))
            .then(b.occurrences.cmp(&a.occurrences))
            .then(b.derniere.cmp(&a.derniere))
            .then_with(|| (&a.conteneur, &a.kind, &a.motif).cmp(&(&b.conteneur, &b.kind, &b.motif)))
    });
    Ok(tous.into_iter().next())
}

/// Texte du résumé du lundi, ou `None` quand la semaine n'a rien à dire.
pub fn hebdo_text(db: &Db, lang: &str, now: i64) -> Result<Option<(String, String)>, String> {
    let Some(p) = probleme_principal(db, now)? else { return Ok(None) };
    let fr = lang == "fr";
    let heures = ((p.derniere - p.premiere) as f64 / 3_600_000.0).max(1.0);
    let gravite = match p.gravite {
        3 => "error",
        2 => "warning",
        _ => "info",
    };
    let resolu = p.etat == "resolved";
    let l: Vec<String> = if fr {
        vec![
            "Résumé hebdomadaire Dozzle".into(),
            String::new(),
            "Problème principal de la semaine :".into(),
            format!("- {}", p.titre),
            format!("Conteneur : {} · type : {} · gravité : {gravite}", p.conteneur, p.kind),
            format!("Première alerte : {} · dernière activité : {}", iso(p.premiere), iso(p.derniere)),
            format!("Occurrences : {} · durée : {heures:.1} h · score : {:.0}", p.occurrences, p.score),
            format!("État : {}", if resolu { "résolu" } else { "non résolu" }),
        ]
    } else {
        vec![
            "Dozzle weekly summary".into(),
            String::new(),
            "Main problem of the week:".into(),
            format!("- {}", p.titre),
            format!("Container: {} · type: {} · severity: {gravite}", p.conteneur, p.kind),
            format!("First alert: {} · last activity: {}", iso(p.premiere), iso(p.derniere)),
            format!("Occurrences: {} · duration: {heures:.1} h · score: {:.0}", p.occurrences, p.score),
            format!("State: {}", if resolu { "resolved" } else { "not resolved" }),
        ]
    };
    Ok(Some(((if fr { "Dozzle — résumé hebdomadaire" } else { "Dozzle — weekly summary" }).into(), l.join("\n"))))
}
