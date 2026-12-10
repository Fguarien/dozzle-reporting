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
        if i > 0 && (brut.len() - i) % 3 == 0 {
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
