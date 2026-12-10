//! `logfetch.ts` : lecture en direct des lignes de journal chez Dozzle pour les pages (`fetchLogs`). Rien n'est stocké ici.
//! Écart 40 FERMÉ : le contexte envoyé au modèle (`/ask`, enquête) porte les vraies lignes d'erreur des deux dernières heures.

use crate::mcp::fmt::parse_time;
use crate::mcp::outils::{cont_de, lignes_conteneur, resoudre, Cont, COLS_C};
use crate::source::dozzle::Dozzle;
use crate::store::{Db, Val};
use crate::tz::Fuseau;
use std::sync::Mutex;

/// Combien de conteneurs en marche une recherche « tous les conteneurs » peut lire.
pub const LOG_CAP: usize = 24;

pub struct Hit {
    pub ts: i64,
    pub level: String,
    pub container: String,
    pub message: String,
}

pub enum Note {
    Missing(String),
    Capped(usize, usize),
}

pub struct LogFetch {
    pub rows: Vec<Hit>,
    pub from: i64,
    pub to: i64,
    pub note: Option<Note>,
}

pub struct Demande<'a> {
    pub query: Option<&'a str>,
    pub container: Option<&'a str>,
    pub levels: &'a [String],
    pub after: &'a str,
    pub limit: i64,
    pub now: i64,
}

/// Première moitié : les cibles se lisent dans la base (le verrou est relâché avant tout appel réseau).
pub fn cibles(db: &Db, fz: &Fuseau, o: &Demande) -> (Vec<Cont>, Option<Note>, i64, i64) {
    let to = o.now;
    let from = parse_time(Some(o.after), to as f64, fz).map_or(to - 15 * 60_000, |f| f as i64);
    if let Some(c) = o.container.filter(|c| !c.is_empty()) {
        let mut t = resoudre(db, c, None, None).unwrap_or_default();
        t.truncate(12);
        let note = t.is_empty().then(|| Note::Missing(c.to_string()));
        return (t, note, from, to);
    }
    let tous: Vec<Cont> = db.requete(&format!("SELECT {COLS_C} FROM containers WHERE state='running' ORDER BY last_seen DESC"), &[] as &[Val]).unwrap_or_default().iter().map(|l| cont_de(l)).collect();
    let note = (tous.len() > LOG_CAP).then_some(Note::Capped(LOG_CAP, tous.len()));
    (tous.into_iter().take(LOG_CAP).collect(), note, from, to)
}

/// Seconde moitié : lecture chez Dozzle, un conteneur illisible n'écarte pas les autres. Tri croissant par date, les `limit` dernières.
pub fn lire(dz: &Mutex<Dozzle>, fz: &Fuseau, instance: &str, cibles: &[Cont], o: &Demande, from: i64, to: i64) -> Vec<Hit> {
    let mut dz = dz.lock().unwrap_or_else(|p| p.into_inner());
    dz.amorcer_concurrent(cibles.len().min(6));
    let mut trouves: Vec<Hit> = Vec::new();
    for c in cibles.iter().filter(|c| c.instance == instance) {
        if let Ok(l) = lignes_conteneur(&mut dz, fz, c, Some(from as f64), Some(to as f64), o.query, o.levels, o.limit) {
            trouves.extend(l.into_iter().map(|(ts, level, message)| Hit { ts: if ts.is_finite() { ts as i64 } else { 0 }, level, container: c.name.clone(), message }));
        }
    }
    trouves.sort_by_key(|h| h.ts);
    let n = trouves.len();
    trouves.drain(..n.saturating_sub(usize::try_from(o.limit).unwrap_or(0)));
    trouves
}

/// Texte joint au modèle : `<ISO> <niveau> <message>` par ligne, 8000 unités UTF-16 au plus (`/ask`, enquête de l'alerte).
pub fn texte_pour_modele(rows: &[Hit]) -> String {
    let t = rows.iter().map(|r| format!("{} {} {}", crate::horloge::iso(r.ts), r.level, r.message)).collect::<Vec<_>>().join("\n");
    crate::alerts::tranche16(&t, 8000)
}
