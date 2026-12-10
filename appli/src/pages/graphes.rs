//! Briques d'affichage partagées par les pages de données : infobulles (`tipAttr`), `stamp`, séparateur de milliers, sparklines SVG
//! (balisage dans `web/templates/spark_*.html`), séries des métriques (`seriesFor`).

use super::texte::{arrondi_js, murale, Lang};
use super::{gabarit, Page};
use crate::jsjson::{self, J};
use crate::mcp::fmt::to_fixed;
use crate::store::Val;

const MOIS_FR: [&str; 12] = ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
const MOIS_EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// `Number(v)` d'une colonne REAL ou INTEGER ; NULL vaut 0 (`r.v ?? 0`).
pub fn reel(v: &Val) -> f64 {
    match v {
        Val::Int(n) => *n as f64,
        Val::Real(f) => *f,
        _ => 0.0,
    }
}

pub fn s(x: &str) -> J {
    J::Str(x.to_string())
}

/// ` data-tt="…"` (+ `data-x`, `data-y`) : `tipAttr`.
pub fn tip_attr(o: Vec<(&str, J)>, cx: Option<f64>, y: Option<f64>) -> String {
    let json = jsjson::chaine(&J::Obj(o.into_iter().map(|(k, v)| (k.to_string(), v)).collect()));
    let mut r = gabarit("tip", &[("tt", &json)]);
    if let Some(x) = cx {
        r.push_str(&gabarit("tip_x", &[("x", &to_fixed(x, 1))]));
    }
    if let Some(y) = y {
        r.push_str(&gabarit("tip_y", &[("y", &to_fixed(y, 1))]));
    }
    r
}

/// `stamp` : « Dec 7, 10:12 PM » / « 7 déc., 22:12 ».
pub fn stamp(p: &Page, ms: i64) -> String {
    let (_, m, d, h, mn) = murale(p.fz, ms);
    if p.lang == Lang::Fr {
        format!("{d} {}, {h}:{mn:02}", MOIS_FR[m - 1])
    } else {
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{} {d}, {h12}:{mn:02} {}", MOIS_EN[m - 1], if h < 12 { "AM" } else { "PM" })
    }
}

/// `n.toLocaleString("fr-BE" | "en-US")` pour un entier.
pub fn grouper(lang: Lang, n: i64) -> String {
    let sep = if lang == Lang::Fr { '\u{202f}' } else { ',' };
    let brut = n.unsigned_abs().to_string();
    let mut o = String::new();
    for (i, c) in brut.chars().enumerate() {
        if i > 0 && (brut.len() - i).is_multiple_of(3) {
            o.push(sep);
        }
        o.push(c);
    }
    if n < 0 { format!("-{o}") } else { o }
}

/// Infobulle d'une sparkline : `{ from, to, fmt, name }`.
pub struct SparkTip<'a> {
    pub p: &'a Page<'a>,
    pub from: i64,
    pub to: i64,
    pub fmt: &'a dyn Fn(f64) -> String,
    pub name: String,
}

/// Sparkline SVG sans JS.
pub fn spark(values: &[f64], color: &str, w: i64, h: i64, tip: Option<&SparkTip>) -> String {
    let (ws, hs) = (w.to_string(), h.to_string());
    if values.len() < 2 {
        return gabarit("spark_vide", &[("w", &ws), ("h", &hs)]);
    }
    let n = values.len();
    let max = values.iter().fold(1e-9_f64, |a, v| a.max(*v));
    let pts: Vec<String> = values
        .iter()
        .enumerate()
        .map(|(i, v)| format!("{},{}", arrondi_js(i as f64 / (n - 1) as f64 * w as f64), arrondi_js(h as f64 - 2.0 - (v / max) * (h as f64 - 4.0))))
        .collect();
    let sw = w as f64 / (n - 1) as f64;
    let hits = match tip {
        None => String::new(),
        Some(t) => {
            let rects: String = values
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let cx = i as f64 / (n - 1) as f64 * w as f64;
                    let ts = t.from as f64 + i as f64 / (n - 1) as f64 * (t.to - t.from) as f64;
                    let ta = tip_attr(
                        vec![("h", s(&stamp(t.p, ts as i64))), ("s", J::Arr(vec![J::Obj(vec![("n".into(), s(&t.name)), ("v".into(), s(&(t.fmt)(*v))), ("c".into(), s(color))])]))],
                        Some(cx),
                        None,
                    );
                    gabarit("spark_hit", &[("x", &to_fixed((cx - sw / 2.0).max(0.0), 1)), ("larg", &to_fixed(sw, 1)), ("h", &hs), ("tip_html", &ta)])
                })
                .collect();
            gabarit("spark_hits", &[("h", &hs), ("rects_html", &rects)])
        }
    };
    gabarit("spark_svg", &[("w", &ws), ("h", &hs), ("aria_html", if tip.is_some() { "" } else { " aria-hidden=\"true\"" }), ("pts_html", &pts.join(" ")), ("color", color), ("hits_html", &hits)])
}

/// `stride` : au plus `points` valeurs, une sur `ceil(n / points)`.
pub fn stride(v: Vec<f64>, points: usize) -> Vec<f64> {
    if v.len() <= points {
        return v;
    }
    let pas = v.len().div_ceil(points);
    v.into_iter().enumerate().filter(|(i, _)| i % pas == 0).map(|(_, x)| x).collect()
}

/// `seriesFor` : moyennes horaires (`cpu_avg` ou `mem_avg`) d'un conteneur depuis `from`.
pub fn serie_pour(p: &Page, instance: &str, host: &str, nom: &str, from: i64, champ: &str, points: usize) -> Vec<f64> {
    let l = p.lignes(
        &format!("SELECT {champ} v FROM metric_roll WHERE instance_id=? AND host=? AND container_name=? AND ts>=? ORDER BY ts"),
        &[Val::Text(instance.into()), Val::Text(host.into()), Val::Text(nom.into()), Val::Int(from)],
    );
    stride(l.iter().map(|r| reel(&r[0])).collect(), points)
}

/// Un point d'un graphique : instant, valeur moyenne, pic et limite facultatifs.
pub struct Point {
    pub t: i64,
    pub a: f64,
    pub p: Option<f64>,
    pub lim: Option<f64>,
}

pub struct AlerteTip {
    pub ts: i64,
    pub title: String,
    pub host: String,
}

pub struct Graphique<'a> {
    pub w: f64,
    pub h: f64,
    pub couleur: &'a str,
    pub fmt: &'a dyn Fn(f64) -> String,
    pub marques: &'a [i64],
    pub nom_a: String,
    pub nom_p: Option<String>,
    pub nom_lim: Option<String>,
    pub alertes: &'a [AlerteTip],
}

/// `stride` sur un nombre de points fractionnaire (`hours * 4`).
pub fn stride_f<T: Clone>(v: Vec<T>, points: f64) -> Vec<T> {
    if v.len() as f64 <= points {
        return v;
    }
    let pas = (v.len() as f64 / points).ceil().max(1.0) as usize;
    v.into_iter().enumerate().filter(|(i, _)| i % pas == 0).map(|(_, x)| x).collect()
}

/// `toLocaleString("en-GB", { month: "short", day: "numeric", hour: "2-digit", minute: "2-digit", hour12: true })`.
fn etiquette_axe(p: &Page, ms: i64) -> String {
    let (_, m, d, h, mn) = murale(p.fz, ms);
    let h12 = if h % 12 == 0 { 12 } else { h % 12 };
    format!("{d} {}, {h12:02}:{mn:02} {}", MOIS_EN[m - 1], if h < 12 { "am" } else { "pm" })
}

/// `chart` + `chartHits` : graphique SVG des moyennes (et pics) avec infobulles et repères d'alertes.
pub fn graphique(p: &Page, serie: &[Point], g: &Graphique) -> String {
    use crate::jsjson::nombre as nb;
    let (ws, hs) = (nb(g.w), nb(g.h));
    if serie.len() < 2 {
        return gabarit("graphique_vide", &[("w", &ws), ("h", &hs)]);
    }
    let (pad_l, pad_r, pad_t, pad_b) = (48.0_f64, 8.0_f64, 8.0_f64, 22.0_f64);
    let (iw, ih) = (g.w - pad_l - pad_r, g.h - pad_t - pad_b);
    let max = serie.iter().fold(1e-9_f64, |a, s| a.max(s.a.max(s.p.unwrap_or(0.0))));
    let n = serie.len();
    let x = |i: usize| pad_l + (i as f64 / (n - 1) as f64) * iw;
    let y = |v: f64| pad_t + ih - (v / max) * ih;
    let avg: Vec<String> = serie.iter().enumerate().map(|(i, s)| format!("{},{}", to_fixed(x(i), 1), to_fixed(y(s.a), 1))).collect();
    let pic: Vec<String> = if serie[0].p.is_some() { serie.iter().enumerate().map(|(i, s)| format!("{},{}", to_fixed(x(i), 1), to_fixed(y(s.p.unwrap_or(0.0)), 1))).collect() } else { vec![] };
    let ticks: String = [0.0, 0.5, 1.0]
        .iter()
        .map(|f| {
            let v = max * f;
            let yy = y(v);
            gabarit("graphique_tick", &[("x1", &nb(pad_l)), ("x2", &nb(g.w - pad_r)), ("y", &nb(yy)), ("tx", &nb(pad_l - 6.0)), ("ty", &nb(yy + 3.0)), ("texte", &(g.fmt)(v))])
        })
        .collect();
    let n_lab = n.min(6);
    let labs: String = (0..n_lab)
        .map(|i| {
            let idx = arrondi_js(i as f64 / (n_lab - 1) as f64 * (n - 1) as f64) as usize;
            gabarit("graphique_lab", &[("x", &nb(x(idx))), ("y", &nb(g.h - 6.0)), ("texte", &etiquette_axe(p, serie[idx].t))])
        })
        .collect();
    let marques: String = g
        .marques
        .iter()
        .map(|mt| {
            let mut k = 0;
            for i in 1..n {
                if ((serie[i].t - mt).abs()) < ((serie[k].t - mt).abs()) {
                    k = i;
                }
            }
            if *mt < serie[0].t || *mt > serie[n - 1].t {
                return String::new();
            }
            gabarit("graphique_marque", &[("x", &to_fixed(x(k), 1)), ("y1", &nb(pad_t)), ("y2", &nb(pad_t + ih))])
        })
        .collect();
    let sw = iw / (n - 1) as f64;
    let rects: String = serie
        .iter()
        .enumerate()
        .map(|(i, pt)| {
            let lo = if i == 0 { pt.t as f64 } else { (serie[i - 1].t + pt.t) as f64 / 2.0 };
            let hi = if i == n - 1 { (pt.t + 1) as f64 } else { (pt.t + serie[i + 1].t) as f64 / 2.0 };
            let e: Vec<J> = g
                .alertes
                .iter()
                .filter(|a| a.ts as f64 >= lo && (a.ts as f64) < hi)
                .take(8)
                .map(|a| J::Obj(vec![("s".into(), s(&p.tv("tipAlert", &[("title", a.title.clone())]))), ("t".into(), s(&format!("{}{}", p.heure(a.ts, false), if a.host.is_empty() { String::new() } else { format!(" · {}", a.host) }))), ("k".into(), J::Num(0.0))]))
                .collect();
            let mut lignes = vec![J::Obj(vec![("n".into(), s(&g.nom_a)), ("v".into(), s(&(g.fmt)(pt.a))), ("c".into(), s(g.couleur))])];
            if let (Some(v), Some(nom)) = (pt.p, &g.nom_p) {
                lignes.push(J::Obj(vec![("n".into(), s(nom)), ("v".into(), s(&(g.fmt)(v))), ("c".into(), s("#d97706"))]));
            }
            if let (Some(v), Some(nom)) = (pt.lim, &g.nom_lim) {
                lignes.push(J::Obj(vec![("n".into(), s(nom)), ("v".into(), s(&(g.fmt)(v))), ("c".into(), s("var(--muted)"))]));
            }
            let x0 = (x(i) - sw / 2.0).max(x(0));
            let x1 = (x(i) + sw / 2.0).min(x(n - 1) + 1.0);
            // Ordre des clés de l'ancien : `h, s, y, e` ; `y` figure dans le JSON ET dans `data-y`.
            let ta = tip_attr(vec![("h", s(&stamp(p, pt.t))), ("s", J::Arr(lignes)), ("y", J::Num(y(pt.a))), ("e", J::Arr(e))], Some(x(i)), Some(y(pt.a)));
            gabarit("graphique_hit", &[("x", &to_fixed(x0, 1)), ("y", &nb(pad_t)), ("larg", &to_fixed((x1 - x0).max(1.0), 1)), ("h", &nb(ih)), ("tip_html", &ta)])
        })
        .collect();
    let hits = gabarit("graphique_hits", &[("pad_t", &nb(pad_t)), ("y2", &nb(pad_t + ih)), ("color", g.couleur), ("rects_html", &rects)]);
    gabarit(
        "graphique",
        &[
            ("w", &ws),
            ("h", &hs),
            ("ticks_html", &ticks),
            ("pad_l", &nb(pad_l)),
            ("base", &nb(pad_t + ih)),
            ("avg_html", &avg.join(" ")),
            ("fin", &nb(pad_l + iw)),
            ("color", g.couleur),
            ("peak_html", &if pic.is_empty() { String::new() } else { gabarit("graphique_pic", &[("pts_html", &pic.join(" "))]) }),
            ("marks_html", &marques),
            ("hits_html", &hits),
            ("labs_html", &labs),
        ],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::pages::Logos;
    use crate::store::open_db;
    use crate::tz::Fuseau;

    /// Test de SPÉCIFICATION (aucun oracle n'atteint ce cas : il faut 120 instants pour un hôte sur plus de 30 h). L'ancien borne la largeur de chaque zone de survol
    /// à 1 au moins (`Math.max(1, x1 - x0)`). Avec 120 points sur 520 de large, `sw = (520 - 56) / 119` ; la première zone vaut `sw / 2 = 1,9496…`, soit « 1.9 » (`toFixed(1)`),
    /// et une borne à 2 donnerait « 2.0 ». La dernière vaut `sw / 2 + 1 = 2,9496…`, soit « 2.9 ».
    #[test]
    fn la_largeur_d_une_zone_de_survol_n_est_bornee_qu_a_un() {
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        let cfg = Config::depuis(&|k| (k == "DOZZLE_URL").then(|| "http://d".to_string())).unwrap_or_else(|e| panic!("{e}"));
        let (fz, logos) = (Fuseau::utc(), Logos::new());
        let p = Page { db: &db, cfg: &cfg, lang: Lang::En, fz: &fz, logos: &logos, user: None, secours: false, now: 0, query: vec![], rafraichir: std::cell::Cell::new(0) };
        let serie: Vec<Point> = (0..120).map(|i| Point { t: i * 60_000, a: i as f64, p: None, lim: None }).collect();
        let f = |n: f64| n.to_string();
        let g = Graphique { w: 520.0, h: 150.0, couleur: "#000", fmt: &f, marques: &[], nom_a: "x".into(), nom_p: None, nom_lim: None, alertes: &[] };
        let svg = graphique(&p, &serie, &g);
        let largeurs: Vec<&str> = svg.split("<rect class=\"hit\"").skip(1).filter_map(|r| r.split("width=\"").nth(1)).filter_map(|r| r.split('"').next()).collect();
        assert_eq!(largeurs.len(), 120);
        assert_eq!((largeurs[0], largeurs[119]), ("1.9", "2.9"));
        assert!(largeurs[1..119].iter().all(|l| *l == "3.9"), "{:?}", &largeurs[1..4]);
    }
}
