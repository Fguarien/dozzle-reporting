//! Pages à données du collecteur : `/updates` (`updates`), `/` (`overview`), puis les métriques (`metrics`, `metrics/host`, `metrics/<conteneur>`).

use super::{app_icones, gabarit, layout, txt, ent, Page};
use super::texte::ico;
use crate::store::Val;

fn ou_vide(v: &Val) -> String {
    match v {
        Val::Null => String::new(),
        v => txt(v),
    }
}

/// `/updates` : changements d'image ou de configuration des 30 derniers jours (300 au plus).
pub fn page_updates(p: &Page) -> String {
    let hn = p.hotes();
    let rows = p.lignes(
        "SELECT ts, host, container_name, kind, origin, before, after, detail FROM changes WHERE kind IN ('image','config','update-request') AND ts>=? ORDER BY ts DESC LIMIT 300",
        &[Val::Int(p.now - 30 * 24 * 3_600_000)],
    );
    let contenu = if rows.is_empty() {
        gabarit("updates_vide", &[("texte", &p.t("noUpdates"))])
    } else {
        let lignes: String = rows
            .iter()
            .map(|r| {
                let nom = txt(&r[2]);
                let host = txt(&r[1]);
                let dozzle = txt(&r[4]) == "dozzle";
                let apres = if matches!(r[6], Val::Null) { ou_vide(&r[7]) } else { txt(&r[6]) };
                gabarit(
                    "updates_ligne",
                    &[
                        ("quand", &p.heure(ent(&r[0]), true)),
                        ("icones_html", &app_icones(p, &[nom.as_str()])),
                        ("conteneur", &nom),
                        ("hote", hn.get(&host).map_or(host.as_str(), String::as_str)),
                        ("classe", if dozzle { "" } else { "q" }),
                        ("kind", &txt(&r[3])),
                        ("origine", if dozzle { "Dozzle" } else { "outside" }),
                        ("avant", &ou_vide(&r[5])),
                        ("apres", &apres),
                    ],
                )
            })
            .collect();
        gabarit("updates_table", &[("when", &p.t("when")), ("container", &p.t("container")), ("lignes_html", &lignes)])
    };
    let corps = gabarit("updates_page", &[("ico_html", &ico("refresh", "")), ("updates", &p.t("updates")), ("intro", &p.t("updatesIntro")), ("contenu_html", &contenu)]);
    layout(p, "/updates", &p.t("updates"), &corps)
}

// ───────────────────────── vue d'ensemble (`/`) ─────────────────────────

use super::graphes::{grouper, reel, s as js_s, serie_pour, spark, tip_attr, SparkTip};
use super::texte::{arrondi_js, murale, Lang};
use crate::alerts::tranche16;
use crate::jsjson::{self, J};
use crate::mcp::fmt::{fmt_bytes, pct, to_fixed};
use std::collections::HashMap;

const H: i64 = 3_600_000;
/// Une mesure plus vieille n'est pas « maintenant » : les stats ne rafraîchissent pas `last_seen`.
const FRAIS_MS: i64 = 180_000;

/// `parseNames` : tableau JSON de noms, sinon rien.
pub fn noms_json(brut: &str) -> Vec<String> {
    match jsjson::lire(brut) {
        Ok(J::Arr(v)) => v.iter().map(J::en_chaine).collect(),
        _ => vec![],
    }
}

/// `instanceName` : le nom de l'instance configurée, sinon l'identifiant.
fn nom_instance(p: &Page, id: &str) -> String {
    if id == p.cfg.instance_id { p.cfg.instance_nom.clone() } else { id.to_string() }
}

/// « Dec 7 » / « 7 déc. » : `toLocaleDateString(fr-BE | en-US, { month: "short", day: "numeric" })`.
fn jour_court(p: &Page, ms: i64) -> String {
    let (_, m, d, _, _) = murale(p.fz, ms);
    const FR: [&str; 12] = ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
    const EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    if p.lang == Lang::Fr { format!("{d} {}", FR[m - 1]) } else { format!("{} {d}", EN[m - 1]) }
}

/// Longueur JavaScript (unités UTF-16).
fn long16(t: &str) -> usize {
    t.chars().map(char::len_utf16).sum()
}

/// Une trouvaille, telle que les pages la lisent (`SELECT *` de l'ancien).
pub struct Trouvaille {
    pub id: i64,
    pub created: i64,
    pub last_seen: i64,
    pub resolved_at: Option<i64>,
    pub instance_id: String,
    pub severity: String,
    pub status: String,
    pub containers: String,
    pub headline: String,
    pub why: Option<String>,
    pub fix: Option<String>,
    pub reopened: i64,
}

pub const COLS_TROUVAILLE: &str = "id, created, last_seen, resolved_at, instance_id, severity, status, containers, headline, why, fix, reopened";

pub fn trouvaille_de(l: &[Val]) -> Trouvaille {
    let opt = |v: &Val| if matches!(v, Val::Null) { None } else { Some(txt(v)) };
    Trouvaille {
        id: ent(&l[0]),
        created: ent(&l[1]),
        last_seen: ent(&l[2]),
        resolved_at: if matches!(l[3], Val::Null) { None } else { Some(ent(&l[3])) },
        instance_id: txt(&l[4]),
        severity: txt(&l[5]),
        status: txt(&l[6]),
        containers: txt(&l[7]),
        headline: txt(&l[8]),
        why: opt(&l[9]),
        fix: opt(&l[10]),
        reopened: ent(&l[11]),
    }
}

/// `findingRow`.
pub fn ligne_trouvaille(p: &Page, f: &Trouvaille, compact: bool) -> String {
    let noms = noms_json(&f.containers);
    let fin = f.resolved_at.unwrap_or(p.now);
    let jours = ((fin - f.created) as f64 / 864e5).floor().max(0.0) as i64;
    let resolue = f.status == "resolved";
    let frais = p.now - f.created < 36 * H;
    let why = f.why.clone().unwrap_or_default();
    let why_court = if long16(&why) > 280 { format!("{}…", tranche16(&why, 277)) } else { why.clone() };
    let vu = if resolue {
        p.t("resolved")
    } else if jours == 0 {
        p.tv("firstSeen", &[("when", jour_court(p, f.created))])
    } else {
        p.tv("stillHappening", &[("n", jours.to_string())])
    };
    let refs: Vec<&str> = noms.iter().map(String::as_str).collect();
    let badge = |cle: &str| gabarit("badge_nouveau", &[("texte", &p.t(cle))]);
    let dernier = if !resolue && f.last_seen != 0 { gabarit("trouvaille_dernier", &[("texte", &p.tv("lastSeen", &[("when", p.relatif(f.last_seen))]))]) } else { String::new() };
    gabarit(
        "trouvaille_ligne",
        &[
            ("base_html", p.base()),
            ("id", &f.id.to_string()),
            ("sev", &f.severity),
            ("icones_html", &app_icones(p, &refs)),
            ("headline", &f.headline),
            ("nouveau_html", &if frais && !resolue { badge("newError") } else { String::new() }),
            ("revenu_html", &if f.reopened > 0 && !resolue { badge("cameBack") } else { String::new() }),
            ("why_html", &if compact || why_court.is_empty() { String::new() } else { gabarit("trouvaille_why", &[("texte", &why_court)]) }),
            ("fix_html", &f.fix.as_deref().filter(|x| !x.is_empty()).map(|x| gabarit("trouvaille_fix", &[("label", &p.t("fix")), ("texte", x)])).unwrap_or_default()),
            ("seen", &vu),
            ("dernier_html", &dernier),
            ("names", &noms.join(", ")),
            ("inst", &nom_instance(p, &f.instance_id)),
            ("chevron_html", &ico("chevronRight", "ch")),
        ],
    )
}

struct Vive {
    instance: String,
    host: String,
    name: String,
    cpu: f64,
    cpu_pk: f64,
    mem: f64,
    pct: f64,
}

/// `liveRows(…, onlyRunning = true)` : une ligne par conteneur, CPU et mémoire additionnés, pics au maximum.
fn lignes_vives(p: &Page) -> Vec<Vive> {
    let l = p.lignes(
        "SELECT l.instance_id, l.host, l.container_name name, l.cpu, l.cpu_max cpu_pk, l.mem, l.mem_pct pct
         FROM live_metrics l
         JOIN containers c ON c.instance_id=l.instance_id AND c.id=l.container_id AND c.state='running'
         WHERE l.ts>=?",
        &[Val::Int(p.now - FRAIS_MS)],
    );
    let mut sortie: Vec<Vive> = Vec::new();
    for r in &l {
        let v = Vive { instance: txt(&r[0]), host: txt(&r[1]), name: txt(&r[2]), cpu: reel(&r[3]), cpu_pk: reel(&r[4]), mem: reel(&r[5]), pct: reel(&r[6]) };
        match sortie.iter_mut().find(|e| e.instance == v.instance && e.host == v.host && e.name == v.name) {
            Some(e) => {
                e.cpu += v.cpu;
                e.mem += v.mem;
                e.cpu_pk = e.cpu_pk.max(v.cpu_pk);
                e.pct = e.pct.max(v.pct);
            }
            None => sortie.push(v),
        }
    }
    sortie
}

/// `nowStats` : CPU (somme des conteneurs, peut dépasser 100) et mémoire de ceux qui ont mesuré dans les 3 dernières minutes.
fn maintenant_stats(p: &Page) -> (f64, f64, usize) {
    let l = lignes_vives(p);
    (l.iter().fold(0.0, |a, r| a + r.cpu), l.iter().fold(0.0, |a, r| a + r.mem), l.len())
}

struct Epingle {
    voie: usize,
    i: usize,
    n: usize,
    label: String,
    href: String,
}

fn graphe_du_jour(p: &Page) -> String {
    let b = p.base();
    let w = p.q("w").filter(|k| ["6h", "24h", "7d"].contains(k)).unwrap_or("24h");
    let (ms, n): (i64, usize) = match w {
        "6h" => (6 * H, 24),
        "7d" => (7 * 86_400_000, 84),
        _ => (24 * H, 96),
    };
    let from = p.now - ms;
    let bs = ms as f64 / n as f64;
    let idx = |ts: i64| -> usize { (((ts - from) as f64 / bs).floor().max(0.0) as usize).min(n - 1) };
    let mut barres = vec![0i64; n];
    for r in p.lignes("SELECT bucket, sum(n) v FROM log_volume WHERE bucket>=? AND level='error' GROUP BY bucket", &[Val::Int(from.div_euclid(900_000) * 900_000)]) {
        if ent(&r[0]) + 900_000 > from {
            barres[idx(ent(&r[0]))] += ent(&r[1]);
        }
    }
    let total: i64 = barres.iter().sum();
    let max = barres.iter().copied().max().unwrap_or(0).max(1);
    let mut epingles: Vec<Epingle> = Vec::new();
    let mut evs: HashMap<usize, Vec<(i64, i64, String, String)>> = HashMap::new();
    let horloge = |ts: i64| {
        let (_, _, _, h, mn) = murale(p.fz, ts);
        format!("{h:02}:{mn:02}")
    };
    let mut ajouter = |voie: usize, ts: i64, label: String, href: String, quoi: String, host: &str| {
        let i = idx(ts);
        let quand = format!("{}{}", p.heure(ts, false), if host.is_empty() { String::new() } else { format!(" · {host}") });
        evs.entry(i).or_default().push((ts, voie as i64, quoi, quand));
        match epingles.iter_mut().find(|e| e.voie == voie && e.i == i) {
            Some(e) => {
                e.n += 1;
                e.label = format!("{}\n{label}", e.label);
            }
            None => epingles.push(Epingle { voie, i, n: 1, label, href }),
        }
    };
    for a in p.lignes("SELECT id, ts, title, coalesce(host,'') host FROM alerts WHERE ts>=? AND status='sent' ORDER BY ts LIMIT 400", &[Val::Int(from)]) {
        let (ts, titre) = (ent(&a[1]), txt(&a[2]));
        ajouter(0, ts, format!("{} {titre}", horloge(ts)), format!("{b}/alerts/{}", ent(&a[0])), p.tv("tipAlert", &[("title", titre.clone())]), &txt(&a[3]));
    }
    for e in p.lignes("SELECT ts, container_name, name, detail, coalesce(host,'') host FROM events WHERE ts>=? AND (name='oom' OR (name='die' AND level='error')) ORDER BY ts LIMIT 600", &[Val::Int(from)]) {
        let (ts, nom) = (ent(&e[0]), txt(&e[1]));
        ajouter(1, ts, format!("{} {nom} · {}", horloge(ts), txt(&e[2])), format!("{b}/alerts/events?lv=error"), p.tv("tipExit", &[("name", nom.clone())]), &txt(&e[4]));
    }
    for u in p.lignes("SELECT ts, container_name, kind, coalesce(host,'') host FROM changes WHERE ts>=? AND kind IN ('image','config','update-request') ORDER BY ts LIMIT 400", &[Val::Int(from)]) {
        let (ts, nom, kind) = (ent(&u[0]), txt(&u[1]), txt(&u[2]));
        ajouter(2, ts, format!("{} {nom} · {kind}", horloge(ts)), format!("{b}/updates"), p.tv("tipUpdate", &[("name", format!("{nom} ({kind})"))]), &txt(&u[3]));
    }
    for f in p.lignes("SELECT id, resolved_at ts, headline FROM findings WHERE resolved_at>=? ORDER BY resolved_at LIMIT 100", &[Val::Int(from)]) {
        let (ts, titre) = (ent(&f[1]), txt(&f[2]));
        ajouter(3, ts, format!("{} {titre}", horloge(ts)), format!("{b}/findings/{}", ent(&f[0])), p.tv("tipResolved", &[("name", titre.clone())]), "");
    }
    let (largeur, gauche, droite, voie_h, voies, haut) = (960.0_f64, 38.0_f64, 6.0_f64, 13.0_f64, 4.0_f64, 4.0_f64);
    let haut_barres = haut + voies * voie_h + 8.0;
    let barres_h = 84.0_f64;
    let h2 = haut_barres + barres_h + 18.0;
    let cw = largeur - gauche - droite;
    let bw = cw / n as f64;
    let couleurs = ["var(--err)", "var(--warn)", "var(--info)", "var(--ok)"];
    let nb = jsjson::nombre;
    let tick = |ts: i64| {
        let (_, m, d, h, _) = murale(p.fz, ts);
        if ms > 86_400_000 { if p.lang == Lang::Fr { format!("{d:02}/{m:02}") } else { format!("{d}/{m}") } } else { format!("{h:02}:00") }
    };
    let ticks: String = (0..5)
        .map(|k| {
            let ts = from as f64 + ms as f64 * k as f64 / 4.0;
            gabarit(
                "graphe_tick",
                &[("x", &to_fixed(gauche + cw * k as f64 / 4.0, 1)), ("y", &nb(h2 - 3.0)), ("ancre", if k == 0 { "start" } else if k == 4 { "end" } else { "middle" }), ("texte", &tick(ts as i64))],
            )
        })
        .collect();
    let rects: String = barres
        .iter()
        .enumerate()
        .filter(|(_, v)| **v != 0)
        .map(|(i, v)| {
            let h = arrondi_js(*v as f64 / max as f64 * barres_h).max(2);
            let ts = from as f64 + i as f64 * bs;
            gabarit(
                "graphe_barre",
                &[
                    ("x", &to_fixed(gauche + i as f64 * bw + 0.5, 1)),
                    ("y", &nb(haut_barres + barres_h - h as f64)),
                    ("larg", &to_fixed((bw - 1.0).max(1.0), 1)),
                    ("h", &h.to_string()),
                    ("titre_html", &format!("{} · {v} {}", horloge(ts as i64), p.t("errLines"))),
                ],
            )
        })
        .collect();
    let tip_de = |i: usize| -> String {
        let v = barres[i];
        let mut e = evs.get(&i).cloned().unwrap_or_default();
        e.sort_by_key(|x| x.0);
        let e: Vec<J> = e.iter().take(12).map(|x| J::Obj(vec![("s".into(), js_s(&x.2)), ("t".into(), js_s(&x.3)), ("k".into(), J::Num(x.1 as f64))])).collect();
        tip_attr(
            vec![
                ("h", js_s(&p.heure((from as f64 + i as f64 * bs) as i64, false))),
                ("v", js_s(&p.tv(if v == 1 { "tipErr1" } else { "tipErrN" }, &[("n", grouper(p.lang, v))]))),
                ("e", J::Arr(e)),
            ],
            Some(gauche + (i as f64 + 0.5) * bw),
            None,
        )
    };
    let hits: String = (0..n)
        .map(|i| gabarit("graphe_hit", &[("x", &to_fixed(gauche + i as f64 * bw, 1)), ("haut", &nb(haut)), ("larg", &to_fixed(bw, 2)), ("h", &nb(haut_barres + barres_h - haut)), ("tip_html", &tip_de(i))]))
        .collect();
    let pins: String = epingles
        .iter()
        .map(|e| {
            let cx = gauche + (e.i as f64 + 0.5) * bw;
            let cy = haut + e.voie as f64 * voie_h + voie_h / 2.0;
            let lignes: Vec<&str> = e.label.split('\n').collect();
            let plus = if e.n > 8 { format!("\n+{}", e.n - 8) } else { String::new() };
            gabarit(
                "graphe_pin",
                &[
                    ("href", &e.href),
                    ("cx", &to_fixed(cx, 1)),
                    ("cy", &nb(cy)),
                    ("r", if e.n > 1 { "5.5" } else { "4.5" }),
                    ("couleur", couleurs[e.voie]),
                    ("tip_html", &tip_de(e.i)),
                    ("titre", &lignes.iter().take(8).copied().collect::<Vec<_>>().join("\n")),
                    ("plus", &plus),
                ],
            )
        })
        .collect();
    let noms = ["alertSent", "pinExit", "pinUpdate", "resolved"];
    let legende: String = (0..4)
        .map(|l| {
            let c: usize = epingles.iter().filter(|e| e.voie == l).map(|e| e.n).sum();
            gabarit("graphe_legende", &[("couleur", couleurs[l]), ("nom", &p.t(noms[l])), ("n", &c.to_string())])
        })
        .collect();
    let fenetres: String = ["6h", "24h", "7d"].iter().map(|k| gabarit("graphe_fenetre", &[("classe", if *k == w { "on" } else { "" }), ("base_html", b), ("k", k)])).collect();
    gabarit(
        "graphe_jour",
        &[
            ("total", &grouper(p.lang, total)),
            ("err_lignes", &p.t("errLines")),
            ("err_graphe", &p.t("errChart")),
            ("fenetre", &p.t("chartWin")),
            ("fenetres_html", &fenetres),
            ("legende_html", &legende),
            ("W", &nb(largeur)),
            ("H2", &nb(h2)),
            ("left", &nb(gauche)),
            ("droite", &nb(largeur - droite)),
            ("base_barres", &nb(haut_barres + barres_h)),
            ("haut_barres", &nb(haut_barres)),
            ("axe_x", &nb(gauche - 4.0)),
            ("max_y", &nb(haut_barres + 8.0)),
            ("max", &grouper(Lang::En, max)),
            ("rects_html", &rects),
            ("haut", &nb(haut)),
            ("hits_html", &hits),
            ("pins_html", &pins),
            ("ticks_html", &ticks),
        ],
    )
}

/// `overview`.
pub fn page_vue_ensemble(p: &Page) -> String {
    let b = p.base();
    let depuis = p.now - 24 * H;
    let arrive = p.lignes(
        "SELECT ts, 'alert' k, title, status, container_name, id FROM alerts WHERE ts>=? AND status='sent'
         UNION ALL SELECT resolved_at ts, 'resolved' k, headline title, 'resolved' status, containers container_name, id FROM findings WHERE resolved_at>=?
         ORDER BY ts DESC LIMIT 10",
        &[Val::Int(depuis), Val::Int(depuis)],
    );
    let ouvertes = p.lignes(&format!("SELECT {COLS_TROUVAILLE} FROM findings WHERE status IN ('open','ongoing') AND ignored=0 ORDER BY updated DESC LIMIT 5"), &[]);
    let n_arrive = p.compte("SELECT count(*) n FROM alerts WHERE ts>=? AND status='sent'", &[Val::Int(depuis)]);
    let sem = p.lignes("SELECT sum(status='sent') s, sum(status<>'sent') q FROM alerts WHERE ts>=?", &[Val::Int(p.now - 7 * 24 * H)]);
    let (envoyees, gardees) = (sem.first().map_or(0, |l| ent(&l[0])), sem.first().map_or(0, |l| ent(&l[1])));
    let (cpu, mem, nb_vives) = maintenant_stats(p);
    let instance_nom = nom_instance(p, &p.cfg.instance_id);
    let lignes_arrive: String = arrive
        .iter()
        .map(|h| {
            let resolue = txt(&h[1]) == "resolved";
            let conteneur = match &h[4] {
                Val::Null => None,
                v => Some(txt(v)),
            };
            let noms: Vec<String> = if resolue { noms_json(conteneur.as_deref().unwrap_or("")) } else { conteneur.clone().into_iter().collect() };
            let noms: Vec<&str> = noms.iter().map(String::as_str).filter(|n| !n.is_empty()).collect();
            let icones = if noms.is_empty() { ico("bell", "bell") } else { app_icones(p, &noms) };
            let href = format!("{b}/{}/{}", if resolue { "findings" } else { "alerts" }, ent(&h[5]));
            gabarit(
                "arrive_ligne",
                &[
                    ("href_html", &href),
                    ("quand", &p.heure(ent(&h[0]), false)),
                    ("icones_html", &icones),
                    ("label", &p.t(if resolue { "resolved" } else { "alertSent" })),
                    ("title", &txt(&h[2])),
                    ("conteneur", conteneur.as_deref().unwrap_or("")),
                    ("instance", &instance_nom),
                    ("chevron_html", &ico("chevronRight", "ch")),
                ],
            )
        })
        .collect();
    let top = |col: &str, couleur: &str, formater: &dyn Fn(f64) -> String, cle: &str| -> String {
        let l = p.lignes(
            &format!(
                "SELECT l.instance_id, l.host, l.container_name name, l.{col} v
                 FROM live_metrics l JOIN containers c ON c.instance_id=l.instance_id AND c.id=l.container_id AND c.state='running'
                 WHERE l.ts>=? ORDER BY v DESC LIMIT 5"
            ),
            &[Val::Int(p.now - FRAIS_MS)],
        );
        l.iter()
            .map(|r| {
                let nom = txt(&r[2]);
                let serie = serie_pour(p, &txt(&r[0]), &txt(&r[1]), &nom, p.now - 24 * H, if col == "cpu" { "cpu_avg" } else { "mem_avg" }, 30);
                let t = SparkTip { p, from: p.now - 24 * H, to: p.now, fmt: formater, name: p.t(cle) };
                gabarit("top_ligne", &[("icones_html", &app_icones(p, &[nom.as_str()])), ("nom", &nom), ("spark_html", &spark(&serie, couleur, 88, 22, Some(&t))), ("valeur", &formater(reel(&r[3])))])
            })
            .collect()
    };
    let f_cpu = |v: f64| pct(Some(v));
    let f_mem = |v: f64| fmt_bytes(Some(v));
    let sur_n = p.tv("acrossN", &[("n", nb_vives.to_string())]);
    let part_gardee = if envoyees + gardees > 0 { arrondi_js(100.0 * gardees as f64 / (envoyees + gardees) as f64) } else { 0 };
    let corps = gabarit(
        "vue_ensemble",
        &[
            ("ico_html", &ico("bell", "")),
            ("semaine", &p.tv("weekLine", &[("sent", envoyees.to_string()), ("quiet", gardees.to_string()), ("pct", part_gardee.to_string())])),
            ("base_html", b),
            ("voir", &p.t("viewAlerts")),
            ("graphe_html", &graphe_du_jour(p)),
            ("quoi", &p.t("whatHappened")),
            ("dernieres", &p.t("last24h")),
            ("arrive_html", &if lignes_arrive.is_empty() { gabarit("arrive_vide", &[]) } else { lignes_arrive }),
            ("plus_html", &if n_arrive > 0 { gabarit("arrive_plus", &[("base_html", b), ("texte", &p.tv("showAll", &[("n", n_arrive.to_string())]))]) } else { String::new() }),
            ("a_corriger", &p.t("worthFixing")),
            ("ouvertes_html", &if ouvertes.is_empty() { gabarit("a_corriger_vide", &[("texte", &p.t("nothingToFix"))]) } else { ouvertes.iter().map(|l| ligne_trouvaille(p, &trouvaille_de(l), false)).collect::<String>() }),
            ("ressources", &p.t("resources24h")),
            ("toutes", &p.t("allMetrics")),
            ("ico_cpu_html", &ico("cpu", "")),
            ("cpu", &p.t("cpu")),
            ("cpu_val", &pct(Some(cpu))),
            ("sur_n", &sur_n),
            ("top_cpu_html", &top("cpu", "var(--cpu)", &f_cpu, "cpu")),
            ("ico_mem_html", &ico("memory", "")),
            ("memoire", &p.t("memory")),
            ("mem_val", &fmt_bytes(Some(mem))),
            ("top_mem_html", &top("mem", "var(--mem)", &f_mem, "memory")),
        ],
    );
    layout(p, "", &p.t("overview"), &corps)
}

// ───────────────────────── métriques (`/metrics`) ─────────────────────────

use super::alertes::nombre_js;
use super::encoder_composant;
use super::graphes::stride;

/// `URLSearchParams.toString()` : espace en `+`, tout sauf `*-._` et les alphanumériques en `%XX`.
fn forme_encoder(t: &str) -> String {
    let mut o = String::new();
    for b in t.bytes() {
        if b.is_ascii_alphanumeric() || b"*-._".contains(&b) {
            o.push(b as char);
        } else if b == b' ' {
            o.push('+');
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// `p.set(k, v)` puis `p.toString()` : la première valeur de `k` est remplacée, les autres retirées, sinon ajoutée à la fin.
fn avec_parametre(query: &[(String, String)], k: &str, v: &str) -> String {
    let mut sortie: Vec<(String, String)> = Vec::new();
    let mut pose = false;
    for (c, x) in query {
        if c == k {
            if !pose {
                sortie.push((c.clone(), v.to_string()));
                pose = true;
            }
        } else {
            sortie.push((c.clone(), x.clone()));
        }
    }
    if !pose {
        sortie.push((k.to_string(), v.to_string()));
    }
    sortie.iter().map(|(c, x)| format!("{}={}", forme_encoder(c), forme_encoder(x))).collect::<Vec<_>>().join("&")
}

pub struct InfoHote {
    pub name: String,
    pub typ: String,
    pub agent: String,
    pub mem: f64,
    pub ncpu: f64,
}

/// `hostInfo`.
fn info_hote(p: &Page, instance: &str, id: &str) -> InfoHote {
    let r = p.lignes("SELECT name, json FROM hosts WHERE instance_id=? AND id=?", &[Val::Text(instance.into()), Val::Text(id.into())]);
    let (nom, json) = r.first().map_or((String::new(), String::new()), |l| (txt(&l[0]), txt(&l[1])));
    let j = jsjson::lire(if json.is_empty() { "{}" } else { &json }).unwrap_or(J::Obj(vec![]));
    let nombre = |k: &str| match j.get(k) {
        Some(J::Num(n)) => *n,
        Some(J::Str(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    };
    let chaine = |k: &str| j.get(k).map(J::en_chaine).unwrap_or_default();
    InfoHote { name: if nom.is_empty() { id.to_string() } else { nom }, typ: chaine("type"), agent: chaine("agentVersion"), mem: nombre("memTotal"), ncpu: nombre("nCPU") }
}

/// `hostUtil` : somme des CPU des conteneurs rapportée au nombre de cœurs (0 cœur : la somme brute).
fn util_hote(p: &Page, instance: &str, host: &str, somme: f64) -> f64 {
    let n = info_hote(p, instance, host).ncpu;
    if n > 0.0 { somme / n } else { somme }
}

/// `hostMemTotal`.
fn memoire_hotes(p: &Page) -> f64 {
    p.lignes("SELECT json FROM hosts", &[]).iter().fold(0.0, |a, l| {
        a + match jsjson::lire(&txt(&l[0])).ok().as_ref().and_then(|j| j.get("memTotal")) {
            Some(J::Num(n)) => *n,
            Some(J::Str(s)) => s.trim().parse().unwrap_or(0.0),
            _ => 0.0,
        }
    })
}

/// `liveRows(…, false)` : la dernière heure agrégée connue de chaque conteneur (arrêtés compris).
fn lignes_dernieres(p: &Page) -> Vec<Vive> {
    let l = p.lignes(
        "SELECT r.instance_id, r.host, r.container_name name, r.cpu_avg cpu, r.cpu_max cpu_pk, r.mem_avg mem, r.mem_pct_avg pct
         FROM metric_roll r
         JOIN (SELECT instance_id, container_id, max(ts) ts FROM metric_roll GROUP BY instance_id, container_id) x
           ON x.instance_id=r.instance_id AND x.container_id=r.container_id AND x.ts=r.ts",
        &[],
    );
    let mut sortie: Vec<Vive> = Vec::new();
    for r in &l {
        let v = Vive { instance: txt(&r[0]), host: txt(&r[1]), name: txt(&r[2]), cpu: reel(&r[3]), cpu_pk: reel(&r[4]), mem: reel(&r[5]), pct: reel(&r[6]) };
        match sortie.iter_mut().find(|e| e.instance == v.instance && e.host == v.host && e.name == v.name) {
            Some(e) => {
                e.cpu += v.cpu;
                e.mem += v.mem;
                e.cpu_pk = e.cpu_pk.max(v.cpu_pk);
                e.pct = e.pct.max(v.pct);
            }
            None => sortie.push(v),
        }
    }
    sortie
}

type Serie = (Vec<f64>, Vec<f64>);

/// `seriesAll` : moyennes horaires CPU et mémoire de tous les conteneurs depuis `from`, 48 points au plus.
fn series_toutes(p: &Page, from: i64) -> Vec<(String, Serie)> {
    let l = p.lignes("SELECT instance_id i, host h, container_name n, cpu_avg c, mem_avg m FROM metric_roll WHERE ts>=? ORDER BY i, h, n, ts", &[Val::Int(from)]);
    let mut m: Vec<(String, Serie)> = Vec::new();
    for r in &l {
        let k = format!("{}|{}|{}", txt(&r[0]), txt(&r[1]), txt(&r[2]));
        let e = match m.iter().position(|(c, _)| *c == k) {
            Some(i) => &mut m[i].1,
            None => {
                m.push((k, (vec![], vec![])));
                let n = m.len() - 1;
                &mut m[n].1
            }
        };
        e.0.push(reel(&r[3]));
        e.1.push(reel(&r[4]));
    }
    m.into_iter().map(|(k, (c, mm))| (k, (stride(c, 48), stride(mm, 48)))).collect()
}

fn carte_metrique(p: &Page, r: &Vive, heures: f64, pic_cpu: f64, serie: &Serie, arrete: bool) -> String {
    let (de, vers) = (p.now - (heures * H as f64) as i64, p.now);
    let f_cpu = |v: f64| pct(Some(v));
    let f_mem = |v: f64| fmt_bytes(Some(v));
    let t_cpu = SparkTip { p, from: de, to: vers, fmt: &f_cpu, name: p.t("cpu") };
    let t_mem = SparkTip { p, from: de, to: vers, fmt: &f_mem, name: p.t("memory") };
    gabarit(
        "metrique_carte",
        &[
            ("base_html", p.base()),
            ("i_html", &encoder_composant(&r.instance)),
            ("h_html", &encoder_composant(&r.host)),
            ("n_html", &encoder_composant(&r.name)),
            ("heures_html", &jsjson::nombre(heures)),
            ("icones_html", &app_icones(p, &[r.name.as_str()])),
            ("nom", &r.name),
            ("stopped_html", &if arrete { gabarit("metrique_arret", &[("texte", &p.t("stoppedChip"))]) } else { String::new() }),
            ("ico_expand_html", &ico("expand", "")),
            ("ico_cpu_html", &ico("cpu", "")),
            ("cpu", &p.t("cpu")),
            ("cpu_v", &pct(Some(r.cpu))),
            ("peak", &p.t("peak")),
            ("pk", &pct(Some(pic_cpu))),
            ("spark_cpu_html", &spark(&serie.0, "var(--cpu)", 220, 36, Some(&t_cpu))),
            ("ico_mem_html", &ico("memory", "")),
            ("memory", &p.t("memory")),
            ("mem_v", &fmt_bytes(Some(r.mem))),
            ("pct", &pct(Some(r.pct))),
            ("of_limit", &p.t("ofLimit")),
            ("spark_mem_html", &spark(&serie.1, "var(--mem)", 220, 36, Some(&t_mem))),
        ],
    )
}

fn option(v: &str, choisi: bool, label_html: &str) -> String {
    gabarit("option", &[("v", v), ("sel", if choisi { "selected" } else { "" }), ("label_html", label_html)])
}

/// `metricsPage`.
pub fn page_metriques(p: &Page) -> String {
    let b = p.base();
    let tri_mem = p.q("sort") == Some("memory");
    let h = nombre_js(p.q("h").unwrap_or("24"));
    // Écart 42 : `h` non numérique (NaN dans l'ancien, qui n'affiche alors plus aucune série) vaut 24.
    let heures = if h.is_nan() { 24.0 } else { h.clamp(1.0, 720.0) };
    let depuis = p.now - (heures * H as f64) as i64;
    let hn = p.hotes();
    let filtre = crate::alerts::rogne_js(p.q("q").unwrap_or("")).to_lowercase();
    let en_cours = p.q("state") != Some("all");
    let hote_f = p.q("host").unwrap_or("");
    let courant = lignes_vives(p);
    let courant_cles: Vec<String> = courant.iter().map(|r| format!("{}|{}|{}", r.instance, r.host, r.name)).collect();
    let source = if en_cours { lignes_vives(p) } else { lignes_dernieres(p) };
    let mut listees: Vec<Vive> = source.into_iter().filter(|r| (hote_f.is_empty() || r.host == hote_f) && (filtre.is_empty() || r.name.to_lowercase().contains(&filtre))).collect();
    let pics: Vec<(String, f64)> = p
        .lignes("SELECT instance_id, host, container_name, max(cpu_max) cpu, max(mem_max) mem FROM metric_roll WHERE ts>=? GROUP BY instance_id, host, container_name", &[Val::Int(depuis)])
        .iter()
        .map(|l| (format!("{}|{}|{}", txt(&l[0]), txt(&l[1]), txt(&l[2])), reel(&l[3])))
        .collect();
    listees.sort_by(|a, z| if tri_mem { z.mem.partial_cmp(&a.mem) } else { z.cpu.partial_cmp(&a.cpu) }.unwrap_or(std::cmp::Ordering::Equal));
    let series = series_toutes(p, depuis);
    let serie_de = |r: &Vive| series.iter().find(|(k, _)| *k == format!("{}|{}|{}", r.instance, r.host, r.name)).map(|(_, s)| s.clone()).unwrap_or_default();
    let (cpu_total, mem_total, nb) = maintenant_stats(p);
    let _ = cpu_total;
    let ram_hotes = memoire_hotes(p);
    let mut util = 0.0;
    let mut vus: Vec<&str> = Vec::new();
    for r in &courant {
        if vus.contains(&r.host.as_str()) {
            continue;
        }
        vus.push(&r.host);
        let somme = courant.iter().filter(|x| x.host == r.host).fold(0.0, |a, x| a + x.cpu);
        util += util_hote(p, &r.instance, &r.host, somme);
    }
    let mut par_hote: Vec<(String, Vec<&Vive>)> = Vec::new();
    for r in &listees {
        match par_hote.iter_mut().find(|(h, _)| *h == r.host) {
            Some((_, v)) => v.push(r),
            None => par_hote.push((r.host.clone(), vec![r])),
        }
    }
    let (de, vers) = (p.now - (heures * H as f64) as i64, p.now);
    let f_cpu = |v: f64| pct(Some(v));
    let f_mem = |v: f64| fmt_bytes(Some(v));
    let cartes: String = par_hote
        .iter()
        .map(|(hote, rs)| {
            let cpu = rs.iter().fold(0.0, |a, r| a + r.cpu);
            let mem = rs.iter().fold(0.0, |a, r| a + r.mem);
            let hi = info_hote(p, &rs[0].instance, hote);
            let util_ici = util_hote(p, &rs[0].instance, hote, cpu);
            let mut hote_cpu: Vec<f64> = Vec::new();
            let mut hote_mem: Vec<f64> = Vec::new();
            for r in rs {
                let s = serie_de(r);
                let echelle = if hi.ncpu > 0.0 { hi.ncpu } else { 1.0 };
                hote_cpu = s.0.iter().enumerate().map(|(i, v)| hote_cpu.get(i).copied().unwrap_or(0.0) + v / echelle).collect();
                hote_mem = s.1.iter().enumerate().map(|(i, v)| hote_mem.get(i).copied().unwrap_or(0.0) + v).collect();
            }
            let t_cpu = SparkTip { p, from: de, to: vers, fmt: &f_cpu, name: p.t("cpu") };
            let t_mem = SparkTip { p, from: de, to: vers, fmt: &f_mem, name: p.t("memory") };
            let nom = if !hi.name.is_empty() { hi.name.clone() } else { hn.get(hote).cloned().filter(|n| !n.is_empty()).unwrap_or_else(|| hote.clone()) };
            let cartes: String = rs
                .iter()
                .map(|r| {
                    let cle = format!("{}|{}|{}", r.instance, r.host, r.name);
                    let pic = r.cpu_pk.max(pics.iter().find(|(k, _)| *k == cle).map_or(0.0, |(_, v)| *v));
                    carte_metrique(p, r, heures, pic, &serie_de(r), !courant_cles.contains(&cle))
                })
                .collect();
            gabarit(
                "metriques_hote",
                &[
                    ("ico_server_html", &ico("server", "")),
                    ("base_html", b),
                    ("hid_html", &encoder_composant(hote)),
                    ("h_html", &jsjson::nombre(heures)),
                    ("nom", &nom),
                    ("n", &rs.len().to_string()),
                    ("containers", &p.t("containers")),
                    ("ico_cpu_html", &ico("cpu", "")),
                    ("util", &pct(Some(util_ici))),
                    ("spark_cpu_html", &spark(&hote_cpu, "var(--cpu)", 72, 18, Some(&t_cpu))),
                    ("ico_mem_html", &ico("memory", "")),
                    ("mem", &fmt_bytes(Some(mem))),
                    ("limite", &if hi.mem != 0.0 { format!(" / {}", fmt_bytes(Some(hi.mem))) } else { String::new() }),
                    ("spark_mem_html", &spark(&hote_mem, "var(--mem)", 72, 18, Some(&t_mem))),
                    ("cartes_html", &cartes),
                ],
            )
        })
        .collect();
    let qs = |k: &str, v: &str| format!("{b}/metrics?{}", avec_parametre(&p.query, k, v));
    let sel_h = |v: f64| heures == v;
    let opts_h = [option("1", sel_h(1.0), "1h"), option("6", sel_h(6.0), "6h"), option("24", sel_h(24.0), "24h"), option("168", sel_h(168.0), "7d")].concat();
    let opts_state = [option("running", en_cours, &p.l("running")), option("all", !en_cours, &p.l("all"))].concat();
    let tri = p.t("sortBy");
    let opts_sort = [option("cpu", !tri_mem, &format!("{tri} CPU")), option("memory", tri_mem, &format!("{tri} {}", p.t("memory")))].concat();
    let vide = if cartes.is_empty() && en_cours && filtre.is_empty() && hote_f.is_empty() {
        gabarit("metriques_vide", &[("titre", &p.t("allStopped")), ("href_html", &qs("state", "all")), ("label", &p.t("showStopped"))])
    } else {
        String::new()
    };
    let corps = gabarit(
        "metriques_page",
        &[
            ("ico_html", &ico("chart", "")),
            ("metrics", &p.t("metrics")),
            ("intro", &p.t("metricsIntro")),
            ("base_html", b),
            ("filtre", &p.t("filterContainers")),
            ("q", p.q("q").unwrap_or("")),
            ("opts_h_html", &opts_h),
            ("opts_state_html", &opts_state),
            ("opts_sort_html", &opts_sort),
            ("ico_cpu_html", &ico("cpu", "")),
            ("cpu_now", &p.t("cpuNow")),
            ("util", &pct(Some(util))),
            ("ico_mem_html", &ico("memory", "")),
            ("memory", &p.t("memory")),
            ("mem_v", &if ram_hotes != 0.0 { p.tv("ofTotal", &[("used", fmt_bytes(Some(mem_total))), ("total", fmt_bytes(Some(ram_hotes)))]) } else { fmt_bytes(Some(mem_total)) }),
            ("ico_boxes_html", &ico("boxes", "")),
            ("containers", &p.t("containers")),
            ("n", &nb.to_string()),
            ("ico_server_html", &ico("server", "")),
            ("hosts", &p.t("hosts")),
            ("nh", &vus.len().to_string()),
            ("hint", &p.t("cpuNowHint")),
            ("of_n", &p.tv("ofN", &[("shown", listees.len().to_string()), ("total", courant.len().max(listees.len()).to_string())])),
            ("bascule_html", &qs("state", if en_cours { "all" } else { "running" })),
            ("bascule_label", &p.t(if en_cours { "all" } else { "running" })),
            ("cartes_html", &if cartes.is_empty() { vide } else { cartes }),
        ],
    );
    layout(p, "/metrics", &p.t("metrics"), &corps)
}

// ───────────────────────── page d'un hôte et détail d'un conteneur ─────────────────────────

use super::decoder_uri;
use super::graphes::{graphique, stride_f, AlerteTip, Graphique, Point};

/// `/metrics/<instance>/<hôte>/<conteneur>` : `None` si le chemin n'a pas cette forme, `Some(None)` si un segment est mal encodé.
pub fn cible_metrique(sub: &str) -> Option<Option<(String, String, String)>> {
    let reste = sub.strip_prefix("/metrics/")?;
    let segments: Vec<&str> = reste.split('/').collect();
    if segments.len() != 3 || segments.iter().any(|s| s.is_empty()) {
        return None;
    }
    let d: Vec<Option<String>> = segments.iter().map(|s| decoder_uri(s)).collect();
    Some(match (&d[0], &d[1], &d[2]) {
        (Some(a), Some(b), Some(c)) => Some((a.clone(), b.clone(), c.clone())),
        _ => None,
    })
}

/// `verLabel` : « v11.3.4 » sans doubler le `v`.
fn etiquette_version(v: &str) -> String {
    let s = v.trim().trim_start_matches(['v', 'V']);
    if s.is_empty() { "?".into() } else { format!("v{s}") }
}

fn heures_demandees(p: &Page) -> f64 {
    let h = nombre_js(p.q("h").unwrap_or("24"));
    // Écart 42 : `h` non numérique (NaN dans l'ancien) vaut 24.
    if h.is_nan() { 24.0 } else { h.clamp(1.0, 720.0) }
}

fn options_heures(heures: f64, valeur_avant: bool) -> String {
    [1.0, 6.0, 24.0, 168.0]
        .iter()
        .map(|x| {
            let label = if *x == 168.0 { "7d".to_string() } else { format!("{}h", jsjson::nombre(*x)) };
            if valeur_avant { option(&jsjson::nombre(*x), heures == *x, &label) } else { gabarit("option_sel_avant", &[("sel", if heures == *x { "selected" } else { "" }), ("v", &jsjson::nombre(*x)), ("label_html", &label)]) }
        })
        .collect()
}

fn entier_nul(v: &Val) -> bool {
    matches!(v, Val::Null)
}

/// `hostPage`.
pub fn page_hote(p: &Page, hote: &str) -> String {
    let b = p.base();
    let Some(ligne) = p.lignes("SELECT instance_id, name, json FROM hosts WHERE id=? LIMIT 1", &[Val::Text(hote.into())]).into_iter().next() else {
        let corps = gabarit("hote_inconnu", &[("base_html", b), ("ico_html", &ico("chevronRight", "")), ("label", &p.t("backHost")), ("texte", &p.t("hostUnknown"))]);
        return layout(p, "/metrics", &p.t("hostUnknown"), &corps);
    };
    let inst = txt(&ligne[0]);
    let heures = heures_demandees(p);
    let depuis = p.now - (heures * H as f64) as i64;
    let hi = info_hote(p, &inst, hote);
    let j = jsjson::lire(&txt(&ligne[2])).unwrap_or(J::Obj(vec![]));
    let num = |k: &str| match j.get(k) {
        Some(J::Num(n)) => *n,
        Some(J::Str(s)) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    };
    let type_hote = jsjson::lire(&txt(&ligne[2])).ok().and_then(|j| j.get("type").map(J::en_chaine)).unwrap_or_default();
    let agent = jsjson::lire(&txt(&ligne[2])).ok().and_then(|j| j.get("agentVersion").map(J::en_chaine)).unwrap_or_default();
    let docker = j.get("dockerVersion").filter(|v| v.truthy()).map(J::en_chaine);
    let (d_tot, d_libre) = (num("diskTotal"), num("diskFree"));
    let d_utilise = if d_tot > 0.0 { d_tot - d_libre } else { 0.0 };
    let vives: Vec<Vive> = lignes_vives(p).into_iter().filter(|r| r.instance == inst && r.host == hote).collect();
    let dernieres: Vec<Vive> = lignes_dernieres(p).into_iter().filter(|r| r.instance == inst && r.host == hote).collect();
    let connus = p.lignes("SELECT name, max(state) state FROM containers WHERE instance_id=? AND host=? GROUP BY name", &[Val::Text(inst.clone()), Val::Text(hote.into())]);
    let tous: Vec<(Vive, String)> = connus
        .iter()
        .map(|k| {
            let nom = txt(&k[0]);
            let etat = txt(&k[1]);
            let v = vives.iter().rev().find(|r| r.name == nom).or_else(|| if etat == "running" { dernieres.iter().rev().find(|r| r.name == nom) } else { None });
            (Vive { instance: inst.clone(), host: hote.to_string(), name: nom, cpu: v.map_or(0.0, |v| v.cpu), cpu_pk: v.map_or(0.0, |v| v.cpu_pk), mem: v.map_or(0.0, |v| v.mem), pct: v.map_or(0.0, |v| v.pct) }, etat)
        })
        .collect();
    let en_marche: Vec<&(Vive, String)> = tous.iter().filter(|(_, e)| e == "running").collect();
    let cpu_somme = en_marche.iter().fold(0.0, |a, (r, _)| a + r.cpu);
    let mem_somme = en_marche.iter().fold(0.0, |a, (r, _)| a + r.mem);
    let util = util_hote(p, &inst, hote, cpu_somme);
    let ncpu = if hi.ncpu > 0.0 { hi.ncpu } else { 1.0 };
    let roule = p.lignes(
        "SELECT ts t, sum(cpu_avg) cpu, sum(cpu_max) cpuPk, sum(mem_avg) mem, sum(mem_max) memPk, sum(net_rx) rx, sum(net_tx) tx, sum(disk_r) dr, sum(disk_w) dw
         FROM metric_roll WHERE instance_id=? AND host=? AND ts>=? GROUP BY ts ORDER BY ts",
        &[Val::Text(inst.clone()), Val::Text(hote.into()), Val::Int(depuis)],
    );
    let s: Vec<Vec<Val>> = stride_f(roule, (heures * 4.0).min(120.0));
    let nom_hote = hi.name.clone();
    let alertes: Vec<AlerteTip> = p
        .lignes("SELECT ts, title FROM alerts WHERE instance_id=? AND host=? AND ts>=? AND status='sent' ORDER BY ts LIMIT 400", &[Val::Text(inst.clone()), Val::Text(hote.into()), Val::Int(depuis)])
        .iter()
        .map(|l| AlerteTip { ts: ent(&l[0]), title: txt(&l[1]), host: nom_hote.clone() })
        .collect();
    let f_pct = |n: f64| format!("{}%", arrondi_js(n));
    let f_bytes = |n: f64| fmt_bytes(Some(n));
    let f_debit = |n: f64| format!("{}/s", fmt_bytes(Some(n)));
    let pt = |a: &dyn Fn(&[Val]) -> f64, pic: &dyn Fn(&[Val]) -> Option<f64>, lim: &dyn Fn(&[Val]) -> Option<f64>| -> Vec<Point> { s.iter().map(|l| Point { t: ent(&l[0]), a: a(l), p: pic(l), lim: lim(l) }).collect() };
    let g = |serie: Vec<Point>, couleur: &str, fmt: &dyn Fn(f64) -> String, nom_a: &str, nom_p: &str, lim: bool| {
        graphique(p, &serie, &Graphique { w: 520.0, h: 150.0, couleur, fmt, marques: &[], nom_a: nom_a.into(), nom_p: Some(nom_p.into()), nom_lim: lim.then(|| "limit".to_string()), alertes: &alertes })
    };
    let g_cpu = g(pt(&|l| reel(&l[1]) / ncpu, &|l| Some(reel(&l[2]) / ncpu), &|_| None), "var(--cpu)", &f_pct, &p.t("avg"), &p.t("peak"), false);
    let g_mem = g(pt(&|l| reel(&l[3]), &|l| Some(reel(&l[4])), &|_| (hi.mem != 0.0).then_some(hi.mem)), "var(--mem)", &f_bytes, &p.t("avg"), &p.t("peak"), true);
    let g_net = g(pt(&|l| reel(&l[5]), &|l| Some(reel(&l[6])), &|_| None), "var(--cpu)", &f_debit, "rx", "tx", false);
    let g_disk = g(pt(&|l| reel(&l[7]), &|l| Some(reel(&l[8])), &|_| None), "var(--mem)", &f_debit, "read", "write", false);
    let series = series_toutes(p, depuis);
    let serie_de = |r: &Vive| series.iter().find(|(k, _)| *k == format!("{}|{}|{}", r.instance, r.host, r.name)).map(|(_, s)| s.clone()).unwrap_or_default();
    let mut tries: Vec<&(Vive, String)> = tous.iter().collect();
    tries.sort_by(|a, z| z.0.cpu.partial_cmp(&a.0.cpu).unwrap_or(std::cmp::Ordering::Equal));
    let cartes: String = tries.iter().map(|(r, e)| carte_metrique(p, r, heures, r.cpu_pk, &serie_de(r), e != "running")).collect();
    let docker_txt = docker.map(|v| format!(" · {}", p.tv("dockerVer", &[("v", crate::ui::echapper(&v))]))).unwrap_or_default();
    let corps = gabarit(
        "hote_retour",
        &[
            ("base_html", b),
            ("h", &jsjson::nombre(heures)),
            ("ico_html", &ico("chevronRight", "")),
            ("label", &p.t("backHost")),
            ("ico_server_html", &ico("server", "")),
            ("nom", &nom_hote),
            ("opts_html", &options_heures(heures, true)),
            ("type", &type_hote),
            ("coeurs", &if hi.ncpu != 0.0 { format!(" · {}", p.tv("hostCores", &[("n", jsjson::nombre(hi.ncpu))])) } else { String::new() }),
            ("docker", &docker_txt),
            ("agent", &if agent.is_empty() { String::new() } else { format!(" · agent {}", etiquette_version(&agent)) }),
            ("disque", &if d_tot != 0.0 { format!(" · {} {}", p.t("diskUsed"), p.tv("ofTotal", &[("used", fmt_bytes(Some(d_utilise))), ("total", fmt_bytes(Some(d_tot)))])) } else { String::new() }),
            ("ico_cpu_html", &ico("cpu", "")),
            ("cpu_now", &p.t("cpuNow")),
            ("util", &pct(Some(util))),
            ("ico_mem_html", &ico("memory", "")),
            ("memory", &p.t("memory")),
            ("mem_v", &if hi.mem != 0.0 { p.tv("ofTotal", &[("used", fmt_bytes(Some(mem_somme))), ("total", fmt_bytes(Some(hi.mem)))]) } else { fmt_bytes(Some(mem_somme)) }),
            ("ico_boxes_html", &ico("boxes", "")),
            ("containers", &p.t("containers")),
            ("n_run", &en_marche.len().to_string()),
            ("n_all", &tous.len().to_string()),
            ("hint", &p.t("hostTotalsHint")),
            ("cpu_note", &p.t("cpuNote")),
            ("cpu", &p.t("cpu")),
            ("avg", &p.t("avg")),
            ("peak", &p.t("peak")),
            ("g_cpu_html", &g_cpu),
            ("g_mem_html", &g_mem),
            ("network", &p.t("network")),
            ("g_net_html", &g_net),
            ("disk", &p.t("disk")),
            ("g_disk_html", &g_disk),
            ("sur_hote", &p.t("containersOnHost")),
            ("cartes_html", &cartes),
        ],
    );
    let _ = entier_nul;
    layout(p, "/metrics", &if nom_hote.is_empty() { hote.to_string() } else { nom_hote.clone() }, &corps)
}

/// `metricDetail`.
pub fn page_detail_metrique(p: &Page, instance: &str, hote: &str, nom: &str, ask: Option<&str>, avis: Option<&str>) -> String {
    let b = p.base();
    let heures = heures_demandees(p);
    let depuis = p.now - (heures * H as f64) as i64;
    let pts = (heures * 4.0).min(120.0);
    let rows = p.lignes(
        "SELECT ts t, cpu_avg cpu, cpu_max cpuPk, mem_avg mem, mem_max memPk, mem_pct_avg pct, net_rx rx, net_tx tx, disk_r dr, disk_w dw
         FROM metric_roll WHERE instance_id=? AND host=? AND container_name=? AND ts>=? ORDER BY ts",
        &[Val::Text(instance.into()), Val::Text(hote.into()), Val::Text(nom.into()), Val::Int(depuis)],
    );
    let s = stride_f(rows, pts);
    let vive = p.lignes(
        "SELECT coalesce(sum(cpu),0) cpu, coalesce(sum(mem),0) mem, max(mem_pct) pct, count(*) n FROM live_metrics WHERE instance_id=? AND host=? AND container_name=? AND ts>=?",
        &[Val::Text(instance.into()), Val::Text(hote.into()), Val::Text(nom.into()), Val::Int(p.now - FRAIS_MS)],
    );
    let v = &vive[0];
    let (v_cpu, v_mem, n_vives) = (reel(&v[0]), reel(&v[1]), ent(&v[3]));
    let dernier: Option<(f64, f64, f64)> = if n_vives > 0 { Some((v_cpu, v_mem, reel(&v[2]))) } else { s.last().map(|l| (reel(&l[1]), reel(&l[3]), reel(&l[5]))) };
    let cpu_pic = s.iter().fold(0.0_f64, |a, l| a.max(reel(&l[2]))).max(v_cpu);
    let mem_pic = s.iter().fold(0.0_f64, |a, l| a.max(reel(&l[4]))).max(v_mem);
    let ev = p.lignes("SELECT ts,name,level,detail FROM events WHERE instance_id=? AND host=? AND container_name=? AND ts>=? AND name NOT IN ('start') ORDER BY ts DESC LIMIT 50", &[Val::Text(instance.into()), Val::Text(hote.into()), Val::Text(nom.into()), Val::Int(depuis)]);
    let hi = info_hote(p, instance, hote);
    let alertes = p.lignes("SELECT id, ts, title FROM alerts WHERE instance_id=? AND host=? AND container_name=? AND ts>=? ORDER BY ts", &[Val::Text(instance.into()), Val::Text(hote.into()), Val::Text(nom.into()), Val::Int(depuis)]);
    let marques: Vec<i64> = alertes.iter().map(|a| ent(&a[1])).collect();
    let en_direct = p.q("live") == Some("1");
    if en_direct {
        p.rafraichir.set(10);
    }
    let ici = format!("{b}/metrics/{}/{}/{}", encoder_composant(instance), encoder_composant(hote), encoder_composant(nom));
    let h_txt = jsjson::nombre(heures);
    let etendue = ((p.now - depuis) as f64).max(1.0);
    let marques_html: String = alertes
        .iter()
        .map(|a| gabarit("detail_marque", &[("titre", &txt(&a[2])), ("base_html", b), ("id", &ent(&a[0]).to_string()), ("gauche", &to_fixed((ent(&a[1]) - depuis) as f64 / etendue * 100.0, 2))]))
        .collect();
    let puce = if alertes.is_empty() { String::new() } else { gabarit("detail_chip_alertes", &[("label", &p.t("metricAlert")), ("n", &alertes.len().to_string())]) };
    let evstrip = gabarit("detail_evstrip", &[("events", &p.t("events")), ("hint", &p.t("eventsHint")), ("chip_html", &puce), ("marques_html", &marques_html)]);
    let tire = alertes.last().map(|a| gabarit("detail_tire", &[("texte", &p.tv("alertFired", &[("when", p.heure(ent(&a[1]), true))]))])).unwrap_or_default();
    let alertes_tip: Vec<AlerteTip> = alertes.iter().map(|a| AlerteTip { ts: ent(&a[1]), title: txt(&a[2]), host: hote.to_string() }).collect();
    let f_pct = |n: f64| format!("{}%", arrondi_js(n));
    let f_bytes = |n: f64| fmt_bytes(Some(n));
    let f_debit = |n: f64| format!("{}/s", fmt_bytes(Some(n)));
    let pt = |a: &dyn Fn(&[Val]) -> f64, pic: &dyn Fn(&[Val]) -> Option<f64>, lim: &dyn Fn(&[Val]) -> Option<f64>| -> Vec<Point> { s.iter().map(|l| Point { t: ent(&l[0]), a: a(l), p: pic(l), lim: lim(l) }).collect() };
    let g = |serie: Vec<Point>, couleur: &str, h: f64, fmt: &dyn Fn(f64) -> String, nom_a: &str, nom_p: &str, lim: bool| {
        graphique(p, &serie, &Graphique { w: 720.0, h, couleur, fmt, marques: &marques, nom_a: nom_a.into(), nom_p: Some(nom_p.into()), nom_lim: lim.then(|| "limit".to_string()), alertes: &alertes_tip })
    };
    let g_cpu = g(pt(&|l| reel(&l[1]), &|l| Some(reel(&l[2])), &|_| None), "var(--cpu)", 180.0, &f_pct, &p.t("avg"), &p.t("peak"), false);
    let g_mem = g(pt(&|l| reel(&l[3]), &|l| Some(reel(&l[4])), &|l| (reel(&l[5]) > 0.0).then(|| reel(&l[3]) / reel(&l[5]) * 100.0)), "var(--mem)", 180.0, &f_bytes, &p.t("avg"), &p.t("peak"), true);
    let g_net = g(pt(&|l| reel(&l[6]), &|l| Some(reel(&l[7])), &|_| None), "var(--cpu)", 140.0, &f_debit, "rx", "tx", false);
    let g_disk = g(pt(&|l| reel(&l[8]), &|l| Some(reel(&l[9])), &|_| None), "var(--mem)", 140.0, &f_debit, "read", "write", false);
    let evenements: String = if ev.is_empty() {
        gabarit("arrive_vide", &[])
    } else {
        ev.iter().map(|e| gabarit("detail_evenement", &[("quand", &p.heure(ent(&e[0]), true)), ("classe", if txt(&e[2]) == "error" { "err" } else { "q" }), ("nom", &txt(&e[1]))])).collect()
    };
    let url_action = format!("{ici}?h={h_txt}");
    let nom_hote = if hi.name.is_empty() { p.hotes().get(hote).cloned().unwrap_or_else(|| hote.to_string()) } else { hi.name.clone() };
    let corps = gabarit(
        "detail_metrique",
        &[
            ("base_html", b),
            ("h", &h_txt),
            ("ico_html", &ico("chevronRight", "")),
            ("retour", &p.t("backMetrics")),
            ("ico_chart_html", &ico("chart", "")),
            ("nom", nom),
            ("barre_html", &super::alertes::barre_actions(p, &url_action, false, false, true, false, None)),
            ("ici_html", &ici),
            ("live_q_html", if en_direct { "" } else { "&live=1" }),
            ("ico_clock_html", &ico("clock", "")),
            ("live_label", &p.t(if en_direct { "liveOn" } else { "goLive" })),
            ("opts_html", &options_heures(heures, false)),
            ("ask_html", &super::alertes::boite_demander(p, &url_action, ask, avis)),
            ("icones_html", &app_icones(p, &[nom])),
            ("hid_html", &encoder_composant(hote)),
            ("hote", &nom_hote),
            ("tire_html", &tire),
            ("ico_cpu_html", &ico("cpu", "")),
            ("cpu_now", &p.t("cpuNow")),
            ("cpu_v", &pct(dernier.map(|d| d.0))),
            ("cpu_peak", &p.t("cpuPeak")),
            ("cpu_pk", &pct(Some(cpu_pic))),
            ("ico_mem_html", &ico("memory", "")),
            ("memory", &p.t("memory")),
            ("mem_v", &fmt_bytes(dernier.map(|d| d.1))),
            ("pct", &pct(dernier.map(|d| d.2))),
            ("of_limit", &p.t("ofLimit")),
            ("mem_peak", &p.t("memPeak")),
            ("mem_pk", &fmt_bytes(Some(mem_pic))),
            ("evstrip_html", &evstrip),
            ("avg", &p.t("avg")),
            ("peak", &p.t("peak")),
            ("cpu", &p.t("cpu")),
            ("cpu_note", &p.t("cpuNote")),
            ("g_cpu_html", &g_cpu),
            ("g_mem_html", &g_mem),
            ("network", &p.t("network")),
            ("g_net_html", &g_net),
            ("disk", &p.t("disk")),
            ("g_disk_html", &g_disk),
            ("events", &p.t("events")),
            ("evenements_html", &evenements),
        ],
    );
    layout(p, "/metrics", nom, &corps)
}

// ───────────────────────── instances (`/instances`) ─────────────────────────

use std::sync::Mutex;

/// `instanceVersions` : la version de Dozzle, gardée 10 minutes quand elle a été lue (une lecture vide n'est pas gardée).
static VERSION_DOZZLE: Mutex<Option<(i64, String)>> = Mutex::new(None);

pub fn version_dozzle(dz: Option<&Mutex<crate::source::dozzle::Dozzle>>, now: i64) -> Option<String> {
    let dz = dz?;
    let mut cache = VERSION_DOZZLE.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((a, v)) = cache.as_ref() {
        if now - a < 600_000 {
            return Some(v.clone());
        }
    }
    let v = dz.lock().unwrap_or_else(|p| p.into_inner()).version_texte().unwrap_or_default();
    if v.is_empty() {
        return None;
    }
    *cache = Some((now, v.clone()));
    Some(v)
}

/// `aliveCount` : les conteneurs que l'hôte rapporte encore (les fantômes restent `running` jusqu'au prochain instantané complet).
fn vivants(p: &Page, instance: &str, host: &str) -> i64 {
    let frais = p.now - FRAIS_MS;
    let n = p.compte(
        "SELECT count(*) n FROM live_metrics l JOIN containers c ON c.instance_id=l.instance_id AND c.id=l.container_id AND c.state='running' WHERE l.instance_id=? AND l.host=? AND l.ts>=?",
        &[Val::Text(instance.into()), Val::Text(host.into()), Val::Int(frais)],
    );
    if p.compte("SELECT count(*) n FROM live_metrics WHERE ts>=?", &[Val::Int(frais)]) > 0 {
        return n;
    }
    p.compte("SELECT count(*) n FROM containers WHERE instance_id=? AND host=? AND state='running' AND last_seen>?", &[Val::Text(instance.into()), Val::Text(host.into()), Val::Int(p.now - 600_000)])
}

/// `instancesPage`.
pub fn page_instances(p: &Page, version: Option<&str>) -> String {
    let id = p.cfg.instance_id.as_str();
    let hotes = p.lignes("SELECT id, name FROM hosts WHERE instance_id=?", &[Val::Text(id.into())]);
    let lignes: String = hotes
        .iter()
        .map(|h| {
            let (hid, hnom) = (txt(&h[0]), txt(&h[1]));
            let hi = info_hote(p, id, &hid);
            let serveur = hi.typ == "local" || hi.typ == "server";
            let ver = if serveur { etiquette_version(version.unwrap_or("")) } else { etiquette_version(&hi.agent) };
            let nom = if !hi.name.is_empty() { hi.name.clone() } else if !hnom.is_empty() { hnom } else { hid.clone() };
            gabarit(
                "instance_hote",
                &[("ico_html", &ico("server", "")), ("nom", &nom), ("role", &p.t(if serveur { "serverRole" } else { "agent" })), ("n", &vivants(p, id, &hid).to_string()), ("containers", &p.t("containers")), ("ver", &ver)],
            )
        })
        .collect();
    let conts: i64 = hotes.iter().map(|h| vivants(p, id, &txt(&h[0]))).sum();
    let en_ligne = version.is_some();
    let carte = gabarit(
        "instance_carte",
        &[
            ("ico_server_html", &ico("server", "")),
            ("nom", &p.cfg.instance_nom),
            ("classe", if en_ligne { "ok" } else { "err" }),
            ("etat", &p.t(if en_ligne { "online" } else { "offline" })),
            ("base_html", p.base()),
            ("ico_chart_html", &ico("chart", "")),
            ("metrics", &p.t("metrics")),
            ("url", p.cfg.dozzle_url.trim_end_matches('/')),
            ("open", &p.t("open")),
            ("ico_ext_html", &ico("external", "")),
            ("n_hosts", &hotes.len().to_string()),
            ("hosts", &p.t("hosts")),
            ("conts", &conts.to_string()),
            ("containers", &p.t("containers")),
            ("hotes_html", &lignes),
            ("ico_clock_html", &ico("clock", "")),
            ("daily", &p.t("dailyReportLine")),
        ],
    );
    let corps = gabarit("instances_page", &[("ico_html", &ico("server", "")), ("instances", &p.t("instances")), ("connected", &p.tv("instancesConnected", &[("n", "1".to_string())])), ("items_html", &carte)]);
    layout(p, "/instances", &p.t("instances"), &corps)
}
