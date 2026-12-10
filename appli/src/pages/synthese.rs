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
