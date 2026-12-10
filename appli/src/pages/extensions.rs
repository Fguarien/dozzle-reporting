//! Extensions U7c (écart 62) : lignes 19, 20, 43, 44 et 45 de `parite-cloud-dozzle.md`. Spécification : `docs/extensions-u7.md`.
//! Ce sont des routes NOUVELLES (`/ext/...`) : aucune page de l'ancien ne change d'un octet (l'oracle U5 reste identique). Leur lien dans le menu se pose à la bascule (U8).
//! Les textes sont en FR et EN ; les cinq autres langues retombent sur l'anglais (écart 62).

use super::texte::Lang;
use super::{ent, gabarit, layout, txt, Page};
use crate::store::Val;
use crate::tz::Fuseau;
use std::collections::BTreeMap;

pub const JOUR: i64 = 86_400_000;

fn fe(p: &Page, fr: &str, en: &str) -> String {
    (if p.lang == Lang::Fr { fr } else { en }).to_string()
}

fn rendre(p: &Page, titre: &str, sections: Vec<(String, Vec<String>)>) -> String {
    let mut s = String::new();
    for (t, lignes) in sections {
        let l: String = if lignes.is_empty() { gabarit("ext_ligne", &[("texte", &fe(p, "Rien à signaler.", "Nothing to report."))]) } else { lignes.iter().map(|x| gabarit("ext_ligne", &[("texte", x)])).collect() };
        s.push_str(&gabarit("ext_section", &[("titre", &t), ("lignes_html", &l)]));
    }
    layout(p, "/ext", titre, &gabarit("ext_page", &[("titre", titre), ("sections_html", &s)]))
}

/// Durée lisible : jours, sinon heures, sinon minutes.
pub fn duree(ms: i64, fr: bool) -> String {
    let ms = ms.max(0);
    if ms >= JOUR {
        format!("{} {}", ms / JOUR, if fr { "j" } else { "d" })
    } else if ms >= 3_600_000 {
        format!("{} h", ms / 3_600_000)
    } else {
        format!("{} min", ms / 60_000)
    }
}

// ───────────── ligne 45 : « toujours en cours » à part, « revenu après correction » ─────────────

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Suite {
    Revenu,
    EnCours,
    Recent,
}

/// Un constat ouvert est « revenu » dès qu'il a été rouvert au moins une fois ; « en cours » s'il est ouvert depuis 24 h ou plus ; sinon récent.
pub fn classer_constat(created: i64, reopened: i64, now: i64) -> Suite {
    if reopened > 0 {
        Suite::Revenu
    } else if now - created >= JOUR {
        Suite::EnCours
    } else {
        Suite::Recent
    }
}

pub fn page_en_cours(p: &Page) -> String {
    let fr = p.lang == Lang::Fr;
    let (mut en_cours, mut revenus) = (vec![], vec![]);
    for r in p.lignes("SELECT headline, created, reopened FROM findings WHERE status IN ('open','ongoing') AND ignored=0 ORDER BY created", &[]) {
        let (titre, created, reo) = (txt(&r[0]), ent(&r[1]), ent(&r[2]));
        match classer_constat(created, reo, p.now) {
            Suite::Revenu => revenus.push(format!("{titre} · {} {reo}", fe(p, "rouvert", "reopened"))),
            Suite::EnCours => en_cours.push(format!("{titre} · {} {}", fe(p, "ouvert depuis", "open for"), duree(p.now - created, fr))),
            Suite::Recent => {}
        }
    }
    rendre(p, &fe(p, "Constats toujours en cours", "Still ongoing"), vec![(fe(p, "Toujours en cours", "Still ongoing"), en_cours), (fe(p, "Revenus après correction", "Came back after a fix"), revenus)])
}

// ───────────── ligne 44 : carte chronologique « qu'est-ce qui a changé » ─────────────

/// Entrées triées par instant, puis par texte (ordre stable et reproductible).
pub fn chronologie(mut entrees: Vec<(i64, String)>) -> Vec<(i64, String)> {
    entrees.sort();
    entrees
}

pub fn page_changements(p: &Page) -> String {
    let autour = p.q("around").and_then(|v| v.parse::<i64>().ok()).unwrap_or(p.now);
    let minutes = p.q("minutes").and_then(|v| v.parse::<i64>().ok()).filter(|m| (1..=1440).contains(m)).unwrap_or(60);
    let (a, b) = (autour - minutes * 60_000, autour);
    let mut e: Vec<(i64, String)> = vec![];
    for r in p.lignes("SELECT ts, kind, container_name, before, after, detail FROM changes WHERE ts>=? AND ts<=?", &[Val::Int(a), Val::Int(b)]) {
        let (avant, apres, detail) = (txt(&r[3]), txt(&r[4]), txt(&r[5]));
        let suite = if !avant.is_empty() || !apres.is_empty() { format!(" : {avant} → {apres}") } else if detail.is_empty() { String::new() } else { format!(" : {detail}") };
        e.push((ent(&r[0]), format!("{} · {}{suite}", txt(&r[2]), txt(&r[1]))));
    }
    for r in p.lignes("SELECT ts, name, container_name, level FROM events WHERE ts>=? AND ts<=?", &[Val::Int(a), Val::Int(b)]) {
        e.push((ent(&r[0]), format!("{} · {} ({})", txt(&r[2]), txt(&r[1]), txt(&r[3]))));
    }
    let lignes: Vec<String> = chronologie(e).into_iter().map(|(ts, t)| format!("{} · {t}", p.heure(ts, true))).collect();
    rendre(p, &fe(p, "Qu'est-ce qui a changé", "What changed"), vec![(format!("{} {minutes} min", fe(p, "Fenêtre :", "Window:")), lignes)])
}

// ───────────── ligne 43 : pastille d'état d'un conteneur ─────────────

/// `code` : code de sortie du dernier arrêt ; `oom` : un arrêt par manque de mémoire dans les 7 jours.
pub fn badge(etat: &str, depuis: i64, now: i64, morts_7j: i64, code: Option<&str>, oom: bool, fr: bool) -> String {
    if etat == "running" {
        let mut v = vec![format!("up {}", duree(now - depuis, fr))];
        if morts_7j > 0 {
            v.push(if fr { format!("{morts_7j} redémarrage(s)") } else { format!("{morts_7j} restart(s)") });
        }
        if oom {
            v.push("OOM".into());
        }
        v.join(" · ")
    } else if oom {
        "OOM".into()
    } else {
        format!("{} ({})", if fr { "arrêté" } else { "exited" }, code.unwrap_or("?"))
    }
}

/// `exitCode` du détail JSON d'un événement `die` (valeur entre guillemets, comme l'écrit le collecteur).
pub fn code_sortie(detail: &str) -> Option<String> {
    let i = detail.find("\"exitCode\":\"")? + "\"exitCode\":\"".len();
    let r = &detail[i..];
    Some(r[..r.find('"')?].to_string()).filter(|c| !c.is_empty())
}

pub fn page_conteneurs(p: &Page) -> String {
    let fr = p.lang == Lang::Fr;
    let sept = p.now - 7 * JOUR;
    let mut lignes = vec![];
    for r in p.lignes("SELECT name, host, state, first_seen FROM containers ORDER BY name, host", &[]) {
        let nom = Val::Text(txt(&r[0]));
        let n = |sql: &str, a: &[Val]| p.compte(sql, a);
        let dernier_start = n("SELECT coalesce(max(ts),0) FROM events WHERE container_name=? AND name='start'", std::slice::from_ref(&nom));
        let depuis = if dernier_start > 0 { dernier_start } else { ent(&r[3]) };
        let morts = n("SELECT count(*) FROM events WHERE container_name=? AND name='die' AND ts>=?", &[nom.clone(), Val::Int(sept)]);
        let oom = n("SELECT count(*) FROM events WHERE container_name=? AND name='oom' AND ts>=?", &[nom.clone(), Val::Int(sept)]) > 0;
        let detail = p.lignes("SELECT detail FROM events WHERE container_name=? AND name='die' ORDER BY ts DESC LIMIT 1", &[nom]).first().map(|l| txt(&l[0])).unwrap_or_default();
        lignes.push(format!("{} ({}) · {}", txt(&r[0]), txt(&r[1]), badge(&txt(&r[2]), depuis, p.now, morts, code_sortie(&detail).as_deref(), oom, fr)));
    }
    rendre(p, &fe(p, "État des conteneurs", "Container status"), vec![(fe(p, "Conteneurs", "Containers"), lignes)])
}

// ───────────── ligne 20 : récurrence datée ─────────────

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Cadence {
    /// Tous les jours, vers cette heure locale.
    Quotidienne { heure: i64 },
    /// Chaque semaine, ce jour (0 = dimanche), vers cette heure locale.
    Hebdomadaire { jour: i64, heure: i64 },
}

/// Au moins 3 occurrences sur 3 jours locaux distincts, à moins de 2 h d'écart d'heure locale (sans passage de minuit). Même jour de semaine partout : hebdomadaire ;
/// sinon quotidienne. Autrement `None`.
pub fn cadence(ts: &[i64], fz: &Fuseau) -> Option<Cadence> {
    let parties: Vec<(i64, String, i64)> = ts.iter().map(|t| fz.parties(*t)).collect();
    let jours: std::collections::BTreeSet<&String> = parties.iter().map(|p| &p.1).collect();
    if parties.len() < 3 || jours.len() < 3 {
        return None;
    }
    let (min, max) = (parties.iter().map(|p| p.0).min()?, parties.iter().map(|p| p.0).max()?);
    if max - min > 2 {
        return None;
    }
    let heure = min;
    let jour = parties[0].2;
    Some(if parties.iter().all(|p| p.2 == jour) { Cadence::Hebdomadaire { jour, heure } } else { Cadence::Quotidienne { heure } })
}

pub fn libelle_cadence(c: Cadence, fr: bool) -> String {
    const FR: [&str; 7] = ["dimanches", "lundis", "mardis", "mercredis", "jeudis", "vendredis", "samedis"];
    const EN: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
    match c {
        Cadence::Quotidienne { heure } => if fr { format!("tous les jours vers {heure:02} h · normal") } else { format!("every day around {heure:02}:00 · normal") },
        Cadence::Hebdomadaire { jour, heure } => {
            let i = jour.rem_euclid(7) as usize;
            if fr { format!("tous les {} vers {heure:02} h · normal", FR[i]) } else { format!("every {} around {heure:02}:00 · normal", EN[i]) }
        }
    }
}

fn alertes_par_empreinte(p: &Page, depuis: i64, fin: i64) -> BTreeMap<String, (String, Vec<i64>)> {
    let mut m: BTreeMap<String, (String, Vec<i64>)> = BTreeMap::new();
    for r in p.lignes("SELECT fingerprint, title, ts FROM alerts WHERE ts>=? AND ts<? AND status='sent' ORDER BY ts", &[Val::Int(depuis), Val::Int(fin)]) {
        m.entry(txt(&r[0])).or_insert_with(|| (txt(&r[1]), vec![])).1.push(ent(&r[2]));
    }
    m
}

pub fn page_recurrence(p: &Page) -> String {
    let fr = p.lang == Lang::Fr;
    let lignes: Vec<String> = alertes_par_empreinte(p, p.now - 30 * JOUR, p.now + 1).into_values().filter_map(|(titre, ts)| cadence(&ts, p.fz).map(|c| format!("{titre} · {}", libelle_cadence(c, fr)))).collect();
    rendre(p, &fe(p, "Récurrences datées", "Dated recurrences"), vec![(fe(p, "Alertes qui reviennent à date fixe (30 jours)", "Alerts that come back on a schedule (30 days)"), lignes)])
}

// ───────────── ligne 19 : silence quand tout va bien (base de référence automatique) ─────────────

/// Une alerte est « connue » si son empreinte est sortie sur au moins 3 jours (UTC) distincts dans les 14 jours qui PRÉCÈDENT les dernières 24 h.
pub fn connue(ts: &[i64], now: i64) -> bool {
    let jours: std::collections::BTreeSet<i64> = ts.iter().filter(|t| **t >= now - 15 * JOUR && **t < now - JOUR).map(|t| t.div_euclid(JOUR)).collect();
    jours.len() >= 3
}

/// Les empreintes d'alertes sorties dans les dernières 24 h qui NE SONT PAS connues.
pub fn nouvelles(par_empreinte: &BTreeMap<String, Vec<i64>>, now: i64) -> Vec<String> {
    par_empreinte.iter().filter(|(_, ts)| ts.iter().any(|t| *t >= now - JOUR) && !connue(ts, now)).map(|(f, _)| f.clone()).collect()
}

pub fn page_reference(p: &Page) -> String {
    let m = alertes_par_empreinte(p, p.now - 15 * JOUR, p.now + 1);
    let ts: BTreeMap<String, Vec<i64>> = m.iter().map(|(f, (_, t))| (f.clone(), t.clone())).collect();
    let nouv = nouvelles(&ts, p.now);
    let titre = |f: &str| m.get(f).map(|(t, _)| t.clone()).unwrap_or_default();
    let mut connues: Vec<String> = ts.iter().filter(|(f, t)| t.iter().any(|x| *x >= p.now - JOUR) && !nouv.contains(f)).map(|(f, _)| titre(f)).collect();
    connues.sort();
    let nouvelles_l: Vec<String> = nouv.iter().map(|f| titre(f)).collect();
    rendre(p, &fe(p, "Base de référence des erreurs", "Error baseline"), vec![(fe(p, "Nouvelles (24 h)", "New (24 h)"), nouvelles_l), (fe(p, "Connues (muettes dans le rapport)", "Known (silent in the report)"), connues)])
}

// ───────────── ligne 39 : image de preuve sur l'alerte (mémoire ou CPU du conteneur, SVG) ─────────────

/// Courbe de `points` (instant, valeur) sur `[debut, fin]` : 580 × 140 px ; une ligne rouge à `plafond` (la limite) et une verticale à `marque` (l'instant de l'alerte).
/// Sans point : une courbe vide, les repères restent.
pub fn svg_preuve(points: &[(i64, f64)], debut: i64, fin: i64, marque: i64, plafond: f64, titre: &str) -> String {
    let largeur = (fin - debut).max(1) as f64;
    let x = |t: i64| 10.0 + ((t - debut) as f64 / largeur).clamp(0.0, 1.0) * 580.0;
    let y = |v: f64| 150.0 - (v / plafond.max(f64::MIN_POSITIVE)).clamp(0.0, 1.0) * 140.0;
    let pts: Vec<String> = points.iter().map(|(t, v)| format!("{:.1},{:.1}", x(*t), y(*v))).collect();
    gabarit("ext_preuve", &[("titre", titre), ("points", &pts.join(" ")), ("x_marque", &format!("{:.1}", x(marque))), ("y_limite", &format!("{:.1}", y(plafond)))])
}

/// `GET /ext/proof/<id d'alerte>?m=mem|cpu` : les 2 h qui précèdent l'alerte et les 10 min qui suivent ; `mem` : `metrics.mem_pct_avg` face à 100 % ; `cpu` : `cpu_avg` face à
/// max(100, maximum de la fenêtre). Alerte inconnue ou sans conteneur : 404.
pub fn preuve(env: &super::Env, sub: &str, requete: &str) -> Option<crate::http::Reponse> {
    let id = sub.strip_prefix("/ext/proof/").filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))?.parse::<i64>().ok()?;
    let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
    let a = db.requete("SELECT container_name, ts FROM alerts WHERE id=?", &[Val::Int(id)]).unwrap_or_default();
    let nom = a.first().map(|l| txt(&l[0])).filter(|n| !n.is_empty());
    let (Some(nom), Some(ts)) = (nom, a.first().map(|l| ent(&l[1]))) else { return Some(crate::http::Reponse::texte(404, "not found")) };
    let cpu = super::url_search(requete).iter().any(|(k, v)| k == "m" && v == "cpu");
    let (debut, fin) = (ts - 2 * 3_600_000, ts + 600_000);
    let col = if cpu { "cpu_avg" } else { "mem_pct_avg" };
    let lignes = db.requete(&format!("SELECT ts, {col} FROM metrics WHERE container_name=? AND ts>=? AND ts<=? ORDER BY ts"), &[Val::Text(nom.clone()), Val::Int(debut), Val::Int(fin)]).unwrap_or_default();
    let points: Vec<(i64, f64)> = lignes.iter().map(|l| (ent(&l[0]), super::graphes::reel(&l[1]))).collect();
    let plafond = if cpu { points.iter().map(|p| p.1).fold(100.0, f64::max) } else { 100.0 };
    let titre = format!("{nom} · {}", if cpu { "CPU %" } else { "memory %" });
    Some(crate::http::Reponse {
        code: 200,
        entetes: vec![("Content-Type".into(), "image/svg+xml".into()), ("Cache-Control".into(), "no-store".into()), ("X-Content-Type-Options".into(), "nosniff".into())],
        corps: svg_preuve(&points, debut, fin, ts, plafond, &titre).into_bytes(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alerts::Options;
    use crate::config::Config;
    use crate::http::Requete;
    use crate::store::open_db;
    use crate::tz::Fuseau;
    use crate::webhook::Etat;
    use std::sync::Mutex;

    const NOW: i64 = 1_796_724_000_000; // 2026-12-08 10:00:00 UTC (mardi)

    fn ms(iso: &str) -> i64 {
        crate::horloge::parse_iso(iso).unwrap_or_else(|| panic!("{iso}"))
    }

    fn etat() -> Etat {
        Etat { db: Mutex::new(open_db(":memory:").unwrap_or_else(|e| panic!("{e}"))), secret: None, instance: "main".into(), options: Options::default(), envoi: Box::new(|_| {}) }
    }

    fn sql(e: &Etat, requete: &str) {
        e.db.lock().unwrap_or_else(|p| p.into_inner()).exec(requete).unwrap_or_else(|x| panic!("{x} : {requete}"));
    }

    /// Le corps de la page `/reporting/ext/<nom>` servie par l'interface.
    fn page(e: &Etat, nom: &str, requete: &str) -> String {
        let cfg = Config::depuis(&|k| (k == "DOZZLE_URL").then(|| "http://d".to_string())).unwrap_or_else(|x| panic!("{x}"));
        let (fz, logos) = (Fuseau::utc(), super::super::Logos::new());
        let env = super::super::Env { cfg: &cfg, etat: e, fz: &fz, logos: &logos, now: NOW, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth: true, porte: None, en_tete_confiance: None };
        let r = Requete { methode: "GET".into(), chemin: format!("/reporting/ext/{nom}"), requete: requete.into(), entetes: vec![], corps: vec![] };
        let rep = super::super::servir(&env, &r).unwrap_or_else(|| panic!("route absente : {nom}"));
        assert_eq!(rep.code, 200, "{nom}");
        let t = String::from_utf8_lossy(&rep.corps).to_string();
        t[t.find("<body>").unwrap_or(0)..].to_string()
    }

    fn constat(e: &Etat, id: i64, created: i64, reopened: i64, titre: &str) {
        sql(e, &format!("INSERT INTO findings (id, created, updated, last_seen, instance_id, fingerprint, severity, status, containers, headline, why, reopened) VALUES ({id}, {created}, {created}, {created}, 'main', 'fp{id}', 'high', 'open', 'web', '{titre}', 'x', {reopened})"));
    }

    // ───── écart 64 : liens de menu (EXT_MENU) ─────

    fn page_cfg(e: &Etat, ext_menu: bool, chemin: &str) -> String {
        let cfg = Config::depuis(&|k| match k {
            "DOZZLE_URL" => Some("http://d".to_string()),
            "EXT_MENU" if ext_menu => Some("1".to_string()),
            _ => None,
        })
        .unwrap_or_else(|x| panic!("{x}"));
        let (fz, logos) = (Fuseau::utc(), super::super::Logos::new());
        let env = super::super::Env { cfg: &cfg, etat: e, fz: &fz, logos: &logos, now: NOW, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth: true, porte: None, en_tete_confiance: None };
        let r = Requete { methode: "GET".into(), chemin: chemin.into(), requete: String::new(), entetes: vec![], corps: vec![] };
        let rep = super::super::servir(&env, &r).unwrap_or_else(|| panic!("route absente : {chemin}"));
        assert_eq!(rep.code, 200, "{chemin}");
        String::from_utf8_lossy(&rep.corps).to_string()
    }

    #[test]
    fn le_menu_pose_les_cinq_liens_ext_seulement_quand_ext_menu_est_arme() {
        let e = etat();
        let arme = page_cfg(&e, true, "/reporting/alerts");
        for h in ["/reporting/ext/ongoing", "/reporting/ext/changes", "/reporting/ext/containers", "/reporting/ext/recurrence", "/reporting/ext/baseline"] {
            assert!(arme.contains(&format!("href=\"{h}\"")), "lien absent : {h}");
        }
        assert!(arme.contains("Toujours en cours") || arme.contains("Still ongoing"));
        let desarme = page_cfg(&e, false, "/reporting/alerts");
        assert!(!desarme.contains("/reporting/ext/"), "désarmé : aucun lien ext dans le menu");
    }

    // ───── ligne 45 ─────

    #[test]
    fn un_constat_est_revenu_en_cours_ou_recent() {
        assert_eq!(classer_constat(NOW - 5 * JOUR, 1, NOW), Suite::Revenu, "rouvert une fois : revenu, même vieux");
        assert_eq!(classer_constat(NOW - JOUR, 0, NOW), Suite::EnCours, "24 h pile : en cours");
        assert_eq!(classer_constat(NOW - JOUR + 1, 0, NOW), Suite::Recent, "1 ms de moins : récent");
        assert_eq!(classer_constat(NOW, 0, NOW), Suite::Recent);
    }

    #[test]
    fn la_page_en_cours_separe_les_listes() {
        let e = etat();
        constat(&e, 1, NOW - 3 * JOUR, 0, "VIEUX-OUVERT");
        constat(&e, 2, NOW - 2 * JOUR, 2, "REVENU-APRES-FIX");
        constat(&e, 3, NOW - 3_600_000, 0, "RECENT-JAMAIS-LISTE");
        let h = page(&e, "ongoing", "");
        let (i_cours, i_revenus) = (h.find("VIEUX-OUVERT").unwrap_or(0), h.find("REVENU-APRES-FIX").unwrap_or(0));
        assert!(i_cours > 0 && i_revenus > i_cours, "deux sections, « en cours » d'abord : {h}");
        assert!(!h.contains("RECENT-JAMAIS-LISTE"));
        assert!(h.contains("3 d") || h.contains("3 j"), "durée d'ouverture : {h}");
    }

    // ───── ligne 44 ─────

    #[test]
    fn la_chronologie_est_triee_par_instant_puis_par_texte() {
        let c = chronologie(vec![(5, "b".into()), (1, "z".into()), (5, "a".into())]);
        assert_eq!(c, vec![(1, "z".to_string()), (5, "a".to_string()), (5, "b".to_string())]);
    }

    #[test]
    fn la_carte_de_changements_borne_la_fenetre_et_ordonne() {
        let e = etat();
        let t = |m: i64| NOW - m * 60_000;
        sql(&e, &format!("INSERT INTO changes(ts,instance_id,host,container_id,container_name,kind,origin,before,after,detail) VALUES ({},'main','h','c1','web','image','x','v1','v2',NULL)", t(10)));
        sql(&e, &format!("INSERT INTO events(ts,instance_id,host,container_id,container_name,name,level,detail) VALUES ({},'main','h','c1','web','die','error',NULL)", t(30)));
        sql(&e, &format!("INSERT INTO events(ts,instance_id,host,container_id,container_name,name,level,detail) VALUES ({},'main','h','c1','web','HORS-FENETRE','info',NULL)", t(90)));
        let h = page(&e, "changes", "");
        let (i_die, i_image) = (h.find("die (error)").unwrap_or(0), h.find("v1 → v2").unwrap_or(0));
        assert!(i_die > 0 && i_image > i_die, "du plus ancien au plus récent : {h}");
        assert!(!h.contains("HORS-FENETRE"), "60 min par défaut");
        assert!(page(&e, "changes", "minutes=120").contains("HORS-FENETRE"), "la fenêtre se règle");
        let zero = page(&e, "changes", "minutes=0");
        assert!(zero.contains("die (error)") && !zero.contains("HORS-FENETRE"), "minutes hors 1..1440 : 60 par défaut");
        let autour = page(&e, "changes", &format!("around={}", t(25)));
        assert!(autour.contains("die (error)") && !autour.contains("v1 → v2") && !autour.contains("HORS-FENETRE"), "autour d'un instant : seulement ce qui précède, dans la fenêtre : {autour}");
    }

    // ───── ligne 43 ─────

    #[test]
    fn la_pastille_dit_l_etat_en_clair() {
        assert_eq!(badge("running", NOW - 3 * JOUR, NOW, 0, None, false, false), "up 3 d");
        assert_eq!(badge("running", NOW - 3 * JOUR, NOW, 3, None, false, false), "up 3 d · 3 restart(s)");
        assert_eq!(badge("running", NOW - 3 * JOUR, NOW, 3, None, false, true), "up 3 j · 3 redémarrage(s)");
        assert_eq!(badge("running", NOW - 5 * 3_600_000, NOW, 0, None, true, false), "up 5 h · OOM");
        assert_eq!(badge("running", NOW - 90_000, NOW, 0, None, false, false), "up 1 min");
        assert_eq!(badge("exited", 0, NOW, 1, Some("1"), false, false), "exited (1)");
        assert_eq!(badge("exited", 0, NOW, 1, Some("137"), false, true), "arrêté (137)");
        assert_eq!(badge("exited", 0, NOW, 1, Some("137"), true, false), "OOM");
        assert_eq!(badge("exited", 0, NOW, 0, None, false, false), "exited (?)");
        assert_eq!(code_sortie(r#"{"exitCode":"137"}"#).as_deref(), Some("137"));
        assert_eq!(code_sortie(r#"{"exitCode":""}"#), None);
        assert_eq!(code_sortie("{}"), None);
    }

    #[test]
    fn la_page_des_conteneurs_lit_les_evenements() {
        let e = etat();
        sql(&e, &format!("INSERT INTO containers(instance_id,id,host,name,state,first_seen,last_seen) VALUES ('main','c1','h1','web','running',{0},{0})", NOW - 10 * JOUR));
        sql(&e, &format!("INSERT INTO containers(instance_id,id,host,name,state,first_seen,last_seen) VALUES ('main','c2','h1','db','exited',{0},{0})", NOW - 10 * JOUR));
        for (nom, ts, ev, det) in [("web", NOW - 3 * JOUR, "start", ""), ("web", NOW - 2 * JOUR, "die", r#"{"exitCode":"1"}"#), ("web", NOW - 2 * JOUR - 5, "start", ""), ("web", NOW - 20 * JOUR, "die", "{}"), ("db", NOW - JOUR, "die", r#"{"exitCode":"2"}"#)] {
            let d = if det.is_empty() { "NULL".to_string() } else { format!("'{det}'") };
            sql(&e, &format!("INSERT INTO events(ts,instance_id,host,container_id,container_name,name,level,detail) VALUES ({ts},'main','h1','x','{nom}','{ev}','info',{d})"));
        }
        let h = page(&e, "containers", "");
        assert!(h.contains("web (h1) · up 2 d · 1 redémarrage(s)") || h.contains("web (h1) · up 2 d · 1 restart(s)"), "start le plus récent, une seule mort sur 7 jours : {h}");
        assert!(h.contains("db (h1) · exited (2)") || h.contains("db (h1) · arrêté (2)"), "{h}");
    }

    // ───── ligne 20 ─────

    #[test]
    fn la_cadence_se_detecte_et_se_nomme() {
        let z = Fuseau::utc();
        let dim = [ms("2026-11-22T03:10:00Z"), ms("2026-11-29T03:40:00Z"), ms("2026-12-06T02:50:00Z")];
        assert_eq!(cadence(&dim, &z), Some(Cadence::Hebdomadaire { jour: 0, heure: 2 }));
        let jours = [ms("2026-12-05T10:00:00Z"), ms("2026-12-06T10:30:00Z"), ms("2026-12-07T11:00:00Z")];
        assert_eq!(cadence(&jours, &z), Some(Cadence::Quotidienne { heure: 10 }));
        assert_eq!(cadence(&dim[..2], &z), None, "deux occurrences ne font pas une cadence");
        assert_eq!(cadence(&[ms("2026-12-05T10:00:00Z"), ms("2026-12-05T10:10:00Z"), ms("2026-12-05T10:20:00Z")], &z), None, "un seul jour");
        assert_eq!(cadence(&[ms("2026-12-05T01:00:00Z"), ms("2026-12-06T06:00:00Z"), ms("2026-12-07T03:00:00Z")], &z), None, "plus de 2 h d'écart");
        assert_eq!(cadence(&[ms("2026-12-05T10:00:00Z"), ms("2026-12-06T12:00:00Z"), ms("2026-12-07T11:00:00Z")], &z), Some(Cadence::Quotidienne { heure: 10 }), "2 h pile : accepté");
        assert_eq!(libelle_cadence(Cadence::Hebdomadaire { jour: 0, heure: 3 }, true), "tous les dimanches vers 03 h · normal");
        assert_eq!(libelle_cadence(Cadence::Hebdomadaire { jour: 6, heure: 3 }, false), "every Saturday around 03:00 · normal");
        assert_eq!(libelle_cadence(Cadence::Quotidienne { heure: 10 }, false), "every day around 10:00 · normal");
    }

    #[test]
    fn la_page_de_recurrence_ne_liste_que_les_alertes_datees() {
        let e = etat();
        for (i, iso) in ["2026-11-22T03:10:00Z", "2026-11-29T03:40:00Z", "2026-12-06T02:50:00Z"].iter().enumerate() {
            sql(&e, &format!("INSERT INTO alerts(id,ts,last_ts,instance_id,source,kind,level,fingerprint,title,status) VALUES ({i},{0},{0},'main','s','log','error','HEBDO','Sauvegarde lente','sent')", ms(iso)));
        }
        sql(&e, &format!("INSERT INTO alerts(id,ts,last_ts,instance_id,source,kind,level,fingerprint,title,status) VALUES (9,{0},{0},'main','s','log','error','UNE','Alerte isolee','sent')", NOW - 3_600_000));
        let h = page(&e, "recurrence", "");
        assert!(h.contains("Sauvegarde lente") && (h.contains("tous les dimanches vers 02 h") || h.contains("every Sunday around 02:00")), "{h}");
        assert!(!h.contains("Alerte isolee"));
    }

    // ───── ligne 19 ─────

    #[test]
    fn une_alerte_est_connue_apres_trois_jours_distincts_avant_les_24_dernieres_heures() {
        let j = |n: i64| NOW - n * JOUR - 3_600_000;
        assert!(connue(&[j(2), j(3), j(4)], NOW));
        assert!(!connue(&[j(2), j(3)], NOW), "deux jours");
        assert!(!connue(&[j(2), j(2) - 60_000, j(3)], NOW), "trois occurrences, deux jours");
        assert!(!connue(&[NOW - 3_600_000, NOW - 7_200_000, j(2), j(3)], NOW), "les dernières 24 h ne comptent pas dans la référence");
        assert!(!connue(&[j(2), j(3), j(16)], NOW), "au-delà de 15 jours : hors référence");
        let mut m = BTreeMap::new();
        m.insert("A".to_string(), vec![j(2), j(3), j(4), NOW - 1000]);
        m.insert("B".to_string(), vec![NOW - 1000]);
        m.insert("C".to_string(), vec![j(2)]);
        assert_eq!(nouvelles(&m, NOW), vec!["B".to_string()], "A connue, C absente des dernières 24 h");
    }

    fn alerte(e: &Etat, id: i64, ts: i64, fp: &str, titre: &str) {
        sql(e, &format!("INSERT INTO alerts(id,ts,last_ts,instance_id,source,kind,level,container_name,fingerprint,title,status) VALUES ({id},{ts},{ts},'main','s','log','error','web','{fp}','{titre}','sent')"));
    }

    #[test]
    fn la_page_de_reference_classe_nouvelles_et_connues() {
        let e = etat();
        for (i, n) in [2, 3, 4].iter().enumerate() {
            alerte(&e, i as i64 + 1, NOW - n * JOUR - 3_600_000, "A", "CONNUE-ALERTE");
        }
        alerte(&e, 10, NOW - 1000, "A", "CONNUE-ALERTE");
        alerte(&e, 11, NOW - 2000, "B", "NOUVELLE-ALERTE");
        let h = page(&e, "baseline", "");
        let (i_n, i_c) = (h.find("NOUVELLE-ALERTE").unwrap_or(0), h.find("CONNUE-ALERTE").unwrap_or(0));
        assert!(i_n > 0 && i_c > i_n, "nouvelles d'abord, puis connues : {h}");
    }

    #[test]
    fn le_rapport_ne_dit_que_les_nouveautes_quand_l_interrupteur_est_pose() {
        let e = etat();
        for (i, n) in [2, 3, 4].iter().enumerate() {
            alerte(&e, i as i64 + 1, NOW - n * JOUR - 3_600_000, "A", "CONNUE-ALERTE");
        }
        alerte(&e, 10, NOW - 1000, "A", "CONNUE-ALERTE");
        constat(&e, 20, NOW - 4 * JOUR, 0, "VIEUX-CONSTAT");
        let d = e.db.lock().unwrap_or_else(|p| p.into_inner());
        assert!(crate::notify::digest::digest_text_avec(&d, "fr", NOW, false).unwrap_or_default().is_some_and(|(_, t)| t.contains("CONNUE-ALERTE") && t.contains("VIEUX-CONSTAT")), "sans interrupteur : l'ancien");
        assert_eq!(crate::notify::digest::digest_text_avec(&d, "fr", NOW, true).unwrap_or_default(), None, "que du connu : le silence");
        drop(d);
        alerte(&e, 11, NOW - 2000, "B", "NOUVELLE-ALERTE");
        constat(&e, 21, NOW - 3_600_000, 0, "NOUVEAU-CONSTAT");
        let d = e.db.lock().unwrap_or_else(|p| p.into_inner());
        let t = crate::notify::digest::digest_text_avec(&d, "fr", NOW, true).unwrap_or_default().map(|(_, t)| t).unwrap_or_default();
        assert!(t.contains("NOUVELLE-ALERTE") && t.contains("NOUVEAU-CONSTAT"), "{t}");
        assert!(!t.contains("CONNUE-ALERTE") && !t.contains("VIEUX-CONSTAT"), "{t}");
    }

    // ───── ligne 39 ─────

    #[test]
    fn la_courbe_de_preuve_est_calculee_pas_enregistree() {
        let svg = svg_preuve(&[(0, 0.0), (50, 50.0), (100, 120.0)], 0, 100, 50, 100.0, "web · memory %");
        assert!(svg.contains(r#"points="10.0,150.0 300.0,80.0 590.0,10.0""#), "x = 10 + t/(fin-debut) × 580 ; y = 150 - v/plafond × 140, borné : {svg}");
        assert!(svg.contains(r#"x1="300.0" y1="10" x2="300.0" y2="150""#), "marque à l'instant de l'alerte : {svg}");
        assert!(svg.contains(r#"y1="10.0" x2="590" y2="10.0""#), "la limite à 100 % : {svg}");
        assert!(svg_preuve(&[], 0, 100, 50, 100.0, "t").contains(r#"points="""#), "sans point : courbe vide");
        assert!(svg_preuve(&[(0, 1.0)], 5, 5, 5, 0.0, "t").contains("<polyline"), "fenêtre nulle et plafond nul : pas de panique");
        assert!(svg_preuve(&[], 0, 1, 0, 100.0, "a<b&c").contains("a&lt;b&amp;c"), "le titre est échappé");
    }

    #[test]
    fn la_preuve_prend_la_fenetre_de_l_alerte() {
        let e = etat();
        alerte(&e, 7, NOW, "M", "Memoire haute");
        let mesure = |ts: i64, mem: f64, cpu: f64| sql(&e, &format!("INSERT INTO metrics(ts,instance_id,container_id,container_name,host,cpu_avg,cpu_max,mem_avg,mem_max,mem_pct_avg,mem_pct_max,net_rx_bps,net_tx_bps,disk_r_bps,disk_w_bps,samples) VALUES ({ts},'main','c','web','h',{cpu},{cpu},1,1,{mem},{mem},0,0,0,0,1)"));
        mesure(NOW - 3 * 3_600_000, 11.0, 1.0);
        mesure(NOW - 3_600_000, 91.0, 250.0);
        mesure(NOW + 300_000, 95.0, 2.0);
        mesure(NOW + 3_600_000, 12.0, 3.0);
        let cfg = Config::depuis(&|k| (k == "DOZZLE_URL").then(|| "http://d".to_string())).unwrap_or_else(|x| panic!("{x}"));
        let (fz, logos) = (Fuseau::utc(), super::super::Logos::new());
        let env = super::super::Env { cfg: &cfg, etat: &e, fz: &fz, logos: &logos, now: NOW, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth: true, porte: None, en_tete_confiance: None };
        let appel = |chemin: &str, requete: &str| {
            let r = Requete { methode: "GET".into(), chemin: chemin.into(), requete: requete.into(), entetes: vec![], corps: vec![] };
            super::super::servir(&env, &r).unwrap_or_else(|| panic!("route absente"))
        };
        let mem = appel("/reporting/ext/proof/7", "");
        assert_eq!(mem.code, 200);
        assert!(mem.entetes.iter().any(|(k, v)| k == "Content-Type" && v == "image/svg+xml"));
        let t = String::from_utf8_lossy(&mem.corps).to_string();
        let n_points = t.split("points=\"").nth(1).and_then(|r| r.split('"').next()).map_or(0, |p| p.split_whitespace().count());
        assert_eq!(n_points, 2, "2 h avant et 10 min après : 2 mesures sur 4 : {t}");
        assert!(t.contains(r#"points="277.7,22.6 567.7,17.0""#) && t.contains(r#"x1="545.4" y1="10" x2="545.4" y2="150""#), "{t}");
        assert!(t.contains("web · memory %"));
        let cpu = String::from_utf8_lossy(&appel("/reporting/ext/proof/7", "m=cpu").corps).to_string();
        assert!(cpu.contains("web · CPU %") && cpu.contains(r#"points="277.7,10.0 567.7,148.9""#), "plafond = max(100, 250) : la mesure de 250 % touche le haut : {cpu}");
        assert_eq!(appel("/reporting/ext/proof/999", "").code, 404);
    }
}
