//! Ingestion des logs (D3), port de `logs/ingest.ts` — l'autre moitié du coût `dockerd` mesuré par 4213.
//! Le TS relisait, toutes les 2 s, une page de 500 lignes des 20 conteneurs au curseur le plus ancien (`POST /api/containers/logs`).
//! Le port lit par l'outil MCP natif `get_container_logs` de Dozzle, à cadence réduite (60 s) ; MÊME sélection (20 conteneurs `running`
//! les plus en retard, curseur plus vieux que 30 s), MÊMES curseurs, MÊME dédoublonnage (`insert_lines`), MÊME retrait sur 404 (3456).
//!
//! Mesuré le 2026-12-09 : l'outil rend les `limit` lignes les PLUS RÉCENTES de [start, end], plus une ligne de fin
//! `(showing the newest N of M entries; …)`. Le TS paginait du plus ancien au plus récent ; le port, lui, remonte : si la fenêtre est
//! tronquée il relit [début, plus ancienne ligne reçue) jusqu'à `PAGES_MAX` pages ; ce qui reste plus ancien est perdu (écart 16, à
//! mesurer à la bascule : à 60 s de cadence une page de 500 lignes suffit en régime normal). Écart 17 : lecture séquentielle (le TS : 4 en
//! parallèle), un hôte Docker n'est pas sollicité plus d'une fois à la fois. Écart 18 : une ligne sans horodatage lisible est ignorée.
//! 4317 : un conteneur étiqueté `off` n'est pas lu du tout ; `warn`/`error` ne gardent que ce rang (ni log indexé sous le niveau minimum).
//! `niveau_global` (réglage `LOGS_NIVEAU_MIN`, défaut 1 = tout, comme le TS) est le levier de D3 « warn/error seuls » : à décider à la
//! mesure de bascule, pas ici.

use super::dozzle::{Dozzle, ErrDozzle};
use crate::collector::Collecteur;
use crate::horloge::parse_iso;
use crate::store::logindex::{insert_lines, set_cursor, StoredLine};
use crate::store::{Db, Val};
use serde_json::{json, Value};

pub const PAGE: usize = 500;
pub const PAGES_MAX: usize = 3;
pub const PAR_PASSE: usize = 20;
pub const ATTENTE_CURSEUR_MS: i64 = 30_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Ligne {
    pub ts: i64,
    pub niveau: String,
    pub message: String,
}

#[derive(Debug, Default, PartialEq)]
pub struct Page {
    pub lignes: Vec<Ligne>,
    /// L'outil a signalé `showing the newest N of M` avec M > N : des lignes plus anciennes n'ont pas été rendues.
    pub tronquee: bool,
}

pub trait SourceLogs {
    /// Lignes de `[de, a]` (ms), les `limite` plus récentes, ordre chronologique.
    fn lignes(&mut self, hote: &str, id: &str, de: i64, a: i64, limite: usize) -> Result<Page, ErrDozzle>;
}

/// Rang d'un niveau Dozzle : `fatal`/`error` 3, `warn` 2, le reste 1.
pub fn rang_niveau(n: &str) -> u8 {
    match n {
        "fatal" | "error" => 3,
        "warn" | "warning" => 2,
        _ => 1,
    }
}

/// Lit le texte de `get_container_logs` : une ligne JSON par entrée, `(showing the newest N of M …)` en fin.
pub fn lire_page(texte: &str) -> Page {
    let mut p = Page::default();
    for l in texte.lines() {
        let l = l.trim_start();
        if let Some(r) = l.strip_prefix("(showing the newest ") {
            let nombres: Vec<u64> = r.split(|c: char| !c.is_ascii_digit()).filter(|x| !x.is_empty()).filter_map(|x| x.parse().ok()).collect();
            p.tronquee = matches!(nombres.as_slice(), [n, m, ..] if m > n);
            continue;
        }
        if !l.starts_with('{') {
            continue;
        }
        let Ok(j) = serde_json::from_str::<Value>(l) else { continue };
        let Some(ts) = j.get("timestamp").and_then(Value::as_str).and_then(parse_iso) else { continue };
        let message = match j.get("message") {
            Some(Value::String(s)) => s.clone(),
            Some(autre) => autre.to_string(),
            None => String::new(),
        };
        p.lignes.push(Ligne { ts, niveau: j.get("level").and_then(Value::as_str).unwrap_or("unknown").to_string(), message });
    }
    p
}

impl SourceLogs for Dozzle {
    fn lignes(&mut self, hote: &str, id: &str, de: i64, a: i64, limite: usize) -> Result<Page, ErrDozzle> {
        let iso = crate::horloge::iso;
        let t = self.outil("get_container_logs", &json!({"host": hote, "container_id": id, "start": iso(de), "end": iso(a), "limit": limite}))?;
        Ok(lire_page(&t))
    }
}

#[derive(Debug, Default)]
pub struct Bilan {
    pub ajoutees: i64,
    pub lus: usize,
    pub erreurs: Vec<String>,
}

/// Une passe. `niveau_global` : rang minimum partout (1 = tout).
pub fn passe(db: &Db, col: &Collecteur, src: &mut dyn SourceLogs, now: i64, retention_jours: i64, niveau_global: u8) -> Result<Bilan, String> {
    let dus = db.requete(
        "SELECT c.instance_id, c.id, c.host, c.name, IFNULL(k.ts, 0) AS cursor FROM containers c LEFT JOIN log_cursor k ON k.instance_id=c.instance_id AND k.container_id=c.id \
         WHERE c.state='running' AND c.instance_id=? AND IFNULL(k.ts, 0) < ? ORDER BY IFNULL(k.ts, 0) ASC LIMIT ?",
        &[Val::Text(col.instance.clone()), Val::Int(now - ATTENTE_CURSEUR_MS), Val::Int(PAR_PASSE as i64)],
    )?;
    let mut bilan = Bilan::default();
    for l in dus {
        let t = |i: usize| l[i].texte().unwrap_or("").to_string();
        let (inst, id, hote, nom, curseur) = (t(0), t(1), t(2), t(3), l[4].entier().unwrap_or(0));
        let plancher = col.niveau_min(&id).max(niveau_global);
        if plancher >= 4 {
            set_cursor(db, &inst, &id, now)?;
            continue;
        }
        let de = if curseur > 0 { curseur } else { now - retention_jours * 86_400_000 };
        let mut fin = now;
        let mut gardees: Vec<Ligne> = Vec::new();
        let mut echec = None;
        for _ in 0..PAGES_MAX {
            match src.lignes(&hote, &id, de, fin, PAGE) {
                Ok(p) => {
                    bilan.lus += p.lignes.len();
                    let plus_ancienne = p.lignes.first().map(|x| x.ts);
                    gardees.extend(p.lignes.into_iter().filter(|x| rang_niveau(&x.niveau) >= plancher));
                    match plus_ancienne {
                        Some(t) if p.tronquee && t > de => fin = t - 1,
                        _ => break,
                    }
                }
                Err(e) => {
                    echec = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = echec {
            bilan.erreurs.push(format!("[logs] {nom}: {}", e.message));
            // 404 : Dozzle ne connaît plus ce conteneur ; sans retrait il reste au plus vieux curseur et revient en tête à chaque passe (3456).
            if e.statut == 404 {
                db.requete("UPDATE containers SET state='exited' WHERE instance_id=? AND id=?", &[Val::Text(inst), Val::Text(id)])?;
            }
            continue;
        }
        let a_inserer: Vec<StoredLine> = gardees.into_iter().map(|g| StoredLine { instance_id: inst.clone(), host: hote.clone(), container_id: id.clone(), container_name: nom.clone(), ts: g.ts, level: g.niveau, message: g.message }).collect();
        bilan.ajoutees += insert_lines(db, &a_inserer)?;
        set_cursor(db, &inst, &id, if now > curseur { now } else { curseur + 1 })?;
    }
    Ok(bilan)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::open_db;
    use std::collections::HashMap;

    const T: i64 = 1_796_000_000_000;

    struct Faux {
        pages: HashMap<String, Vec<Result<Page, ErrDozzle>>>,
        appels: Vec<(String, i64, i64)>,
    }
    impl SourceLogs for Faux {
        fn lignes(&mut self, _h: &str, id: &str, de: i64, a: i64, _l: usize) -> Result<Page, ErrDozzle> {
            self.appels.push((id.to_string(), de, a));
            let v = self.pages.get_mut(id).ok_or(ErrDozzle { statut: 404, message: "container not found".into() })?;
            if v.is_empty() {
                return Ok(Page::default());
            }
            v.remove(0)
        }
    }
    fn ligne(dt: i64, n: &str, m: &str) -> Ligne {
        Ligne { ts: T + dt, niveau: n.into(), message: m.into() }
    }
    fn base(labels: &[(&str, Option<&str>)]) -> (Db, Collecteur) {
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        let mut col = Collecteur::new("main", 30, T);
        let l: Vec<Value> = labels.iter().map(|(id, lab)| json!({"id": id, "name": format!("n-{id}"), "host": "h1", "image": "i", "state": "running", "labels": lab.map_or(json!({}), |x| json!({"dozzle.reporting.niveau": x}))})).collect();
        col.handle(&db, T, "containers-changed", &Value::Array(l).to_string()).unwrap_or_else(|e| panic!("{e}"));
        (db, col)
    }
    fn nb(db: &Db) -> i64 {
        db.requete("SELECT count(*) FROM log_lines", &[]).unwrap_or_default()[0][0].entier().unwrap_or(-1)
    }

    #[test]
    fn lit_le_texte_de_l_outil_avec_sa_note_de_troncature() {
        let t = "{\"timestamp\":\"2026-12-09T22:18:12.894Z\",\"level\":\"warn\",\"stream\":\"stdout\",\"message\":\"a\"}\nbruit\n{\"timestamp\":\"pas une date\",\"level\":\"info\",\"message\":\"x\"}\n{\"timestamp\":\"2026-12-09T22:18:13.099Z\",\"level\":\"info\",\"message\":{\"k\":1}}\n(showing the newest 2 of 4959 entries; narrow the time range, or use limit or level)";
        let p = lire_page(t);
        assert_eq!(p.lignes.len(), 2);
        assert_eq!((p.lignes[0].niveau.as_str(), p.lignes[0].message.as_str(), p.lignes[1].message.as_str()), ("warn", "a", r#"{"k":1}"#));
        assert!(p.tronquee);
        assert!(!lire_page("(showing the newest 3 of 3 entries)").tronquee);
    }

    #[test]
    fn indexe_les_lignes_avance_le_curseur_et_dedoublonne() {
        let (db, col) = base(&[("a", None)]);
        let page = || Page { lignes: vec![ligne(1, "info", "un"), ligne(2, "error", "deux")], tronquee: false };
        let mut f = Faux { pages: [("a".to_string(), vec![Ok(page()), Ok(page())])].into(), appels: vec![] };
        let b = passe(&db, &col, &mut f, T + 100_000, 30, 1).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((b.ajoutees, nb(&db)), (2, 2));
        assert_eq!(db.requete("SELECT ts FROM log_cursor", &[]).unwrap_or_default()[0][0].entier(), Some(T + 100_000));
        let b = passe(&db, &col, &mut f, T + 200_000, 30, 1).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((b.ajoutees, nb(&db)), (0, 2), "mêmes lignes relues : aucun doublon");
        assert_eq!(f.appels[1].1, T + 100_000, "la 2e passe repart du curseur");
        let b = passe(&db, &col, &mut f, T + 200_001, 30, 1).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(b.lus + f.appels.len() - 2, 0, "curseur plus récent que 30 s : le conteneur attend");
    }

    #[test]
    fn premiere_lecture_remonte_a_la_retention() {
        let (db, col) = base(&[("a", None)]);
        let mut f = Faux { pages: [("a".to_string(), vec![])].into(), appels: vec![] };
        passe(&db, &col, &mut f, T, 30, 1).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(f.appels[0], ("a".to_string(), T - 30 * 86_400_000, T));
    }

    #[test]
    fn fenetre_tronquee_on_remonte_jusqu_a_la_borne_de_pages() {
        let (db, col) = base(&[("a", None)]);
        let p = |dt: i64| Ok(Page { lignes: vec![ligne(dt, "info", &format!("m{dt}"))], tronquee: true });
        let mut f = Faux { pages: [("a".to_string(), vec![p(5000), p(3000), p(1000), p(10)])].into(), appels: vec![] };
        let b = passe(&db, &col, &mut f, T + 10_000, 1, 1).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(f.appels.len(), PAGES_MAX);
        assert_eq!(f.appels[1].2, T + 5000 - 1, "la page suivante finit juste avant la plus ancienne ligne reçue");
        assert_eq!(b.ajoutees, 3);
    }

    #[test]
    fn le_label_decide_ce_qui_est_lu_et_garde() {
        let (db, col) = base(&[("w", Some("warn")), ("e", Some("error")), ("o", Some("off")), ("t", None)]);
        let mk = || Ok(Page { lignes: vec![ligne(1, "info", "i"), ligne(2, "warn", "w"), ligne(3, "error", "e"), ligne(4, "fatal", "f")], tronquee: false });
        let mut f = Faux { pages: ["w", "e", "o", "t"].iter().map(|k| (k.to_string(), vec![mk()])).collect(), appels: vec![] };
        passe(&db, &col, &mut f, T + 100_000, 1, 1).unwrap_or_else(|e| panic!("{e}"));
        let par = |c: &str| db.requete("SELECT count(*) FROM log_lines WHERE container_id=?", &[Val::Text(c.into())]).unwrap_or_default()[0][0].entier();
        assert_eq!((par("w"), par("e"), par("o"), par("t")), (Some(3), Some(2), Some(0), Some(4)));
        assert!(f.appels.iter().all(|(i, _, _)| i != "o"), "un conteneur `off` n'est jamais lu");
        assert_eq!(db.requete("SELECT count(*) FROM log_cursor WHERE container_id='o'", &[]).unwrap_or_default()[0][0].entier(), Some(1), "mais son curseur avance : il ne repasse pas en tête");
    }

    #[test]
    fn niveau_global_releve_le_plancher_de_tous() {
        let (db, col) = base(&[("a", None)]);
        let mut f = Faux { pages: [("a".to_string(), vec![Ok(Page { lignes: vec![ligne(1, "info", "i"), ligne(2, "warn", "w")], tronquee: false })])].into(), appels: vec![] };
        passe(&db, &col, &mut f, T + 100_000, 1, 2).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(nb(&db), 1);
    }

    #[test]
    fn un_404_retire_le_conteneur_et_ne_boucle_pas() {
        let (db, col) = base(&[("keep", None), ("eph", None)]);
        let mut f = Faux { pages: [("keep".to_string(), vec![])].into(), appels: vec![] };
        let b = passe(&db, &col, &mut f, T + 100_000, 1, 1).unwrap_or_else(|e| panic!("{e}"));
        let etat = |i: &str| db.requete("SELECT state FROM containers WHERE id=?", &[Val::Text(i.into())]).unwrap_or_default()[0][0].texte().map(str::to_string);
        assert_eq!((etat("eph").as_deref(), etat("keep").as_deref()), (Some("exited"), Some("running")));
        assert_eq!(b.erreurs.len(), 1);
        assert!(b.erreurs[0].starts_with("[logs] n-eph: container not found"));
        let avant = f.appels.len();
        passe(&db, &col, &mut f, T + 200_000, 1, 1).unwrap_or_else(|e| panic!("{e}"));
        assert!(f.appels[avant..].iter().all(|(i, _, _)| i != "eph"), "retiré : plus relancé");
    }

    #[test]
    fn une_autre_erreur_n_ote_pas_le_conteneur() {
        let (db, col) = base(&[("a", None)]);
        let mut f = Faux { pages: [("a".to_string(), vec![Err(ErrDozzle { statut: 500, message: "boom".into() })])].into(), appels: vec![] };
        let b = passe(&db, &col, &mut f, T + 100_000, 1, 1).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(b.erreurs, vec!["[logs] n-a: boom".to_string()]);
        assert_eq!(db.requete("SELECT state FROM containers", &[]).unwrap_or_default()[0][0].texte(), Some("running"));
    }
}
