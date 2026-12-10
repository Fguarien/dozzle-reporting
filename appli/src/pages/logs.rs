//! Page `/logs` (`logsPage` de `ui.ts`, `parseLogsql`, `parseAccess`, et la branche `/logs` de `index.ts`) : l'index des lignes, le
//! graphique de volume (glisser pour zoomer), et, pour un conteneur nommé, la lecture en direct (`tailContainer`).
//! Les expressions régulières de l'ancien sont écrites à la main (aucune crate), sur des `char` : `\b` ASCII, `\s` de JavaScript (`espace_js`),
//! drapeau `i` limité à l'ASCII sauf `µ` (voir `mu`).

use super::journaux::Hit;
use super::texte::Lang;
use super::{gabarit, graphes, layout, url_search, Env, Page};
use crate::http::{Reponse, Requete};
use crate::mcp::outils::{lignes_conteneur, resoudre, Cont};
use crate::store::logindex::{insert_lines, query_logs, LogQuery, StoredLine};
use super::texte::{arrondi_js, ico};
use crate::alerts::tranche16;
use crate::auth::espace_js;
use crate::jsjson::{self, J};
use crate::source::dozzle::formulaire;

const METHODES: [&str; 7] = ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"];
/// Largeur d'une page de lecture en direct, comme l'ancien (`limit: 200`).
pub const LIMITE: i64 = 200;

fn mot(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `\b` à l'indice `i`.
fn frontiere(s: &[char], i: usize) -> bool {
    let g = i > 0 && mot(s[i - 1]);
    let d = i < s.len() && mot(s[i]);
    g != d
}

/// Le motif (ASCII, sans casse : drapeau `i`) commence-t-il à `i` ?
fn prefixe(s: &[char], i: usize, motif: &str) -> bool {
    let m: Vec<char> = motif.chars().collect();
    i + m.len() <= s.len() && m.iter().enumerate().all(|(k, c)| s[i + k].eq_ignore_ascii_case(c))
}

/// Longueur de `\S+` à partir de `i`.
fn non_blancs(s: &[char], i: usize) -> usize {
    s[i.min(s.len())..].iter().take_while(|c| !espace_js(**c)).count()
}

fn blancs(s: &[char], i: usize) -> usize {
    s[i.min(s.len())..].iter().take_while(|c| espace_js(**c)).count()
}

fn chiffres(s: &[char], i: usize) -> usize {
    s[i.min(s.len())..].iter().take_while(|c| c.is_ascii_digit()).count()
}

#[derive(Debug, Default, PartialEq)]
pub struct Logsql {
    pub query: Option<String>,
    pub container: Option<String>,
    pub levels: Option<Vec<String>>,
}

/// `s.replace(/\b<mot>(\S+)/gi, …)` : rend le texte restant et les valeurs captées, dans l'ordre.
fn retirer(s: &str, mot_cle: &str) -> (String, Vec<String>) {
    let c: Vec<char> = s.chars().collect();
    let (mut sortie, mut valeurs, mut i) = (String::new(), Vec::new(), 0);
    let n = mot_cle.chars().count();
    while i < c.len() {
        if frontiere(&c, i) && prefixe(&c, i, mot_cle) {
            let l = non_blancs(&c, i + n);
            if l > 0 {
                valeurs.push(c[i + n..i + n + l].iter().collect());
                i += n + l;
                continue;
            }
        }
        sortie.push(c[i]);
        i += 1;
    }
    (sortie, valeurs)
}

fn trim_js(s: &str) -> &str {
    s.trim_matches(espace_js)
}

/// `parseLogsql` : `container_name:x`, `level:a,b`, le mot `LogsQL` en tête et les `AND` sont retirés du texte cherché.
pub fn parse_logsql(brut: &str) -> Logsql {
    let (s, conteneurs) = retirer(trim_js(brut), "container_name:");
    let container = conteneurs.last().map(|n| {
        let n = n.strip_prefix(['"', '\'']).unwrap_or(n);
        n.strip_suffix(['"', '\'']).unwrap_or(n).to_string()
    });
    let (s, niveaux) = retirer(&s, "level:");
    let levels: Vec<String> = niveaux.iter().flat_map(|n| n.split(',').map(str::to_lowercase)).collect();
    // `/^\s*LogsQL\s+/i`
    let c: Vec<char> = s.chars().collect();
    let d = blancs(&c, 0);
    let debut = if prefixe(&c, d, "LogsQL") && blancs(&c, d + 6) > 0 { d + 6 + blancs(&c, d + 6) } else { 0 };
    // `/\bAND\b/gi` → « » ; `/\s+/g` → « » ; trim
    let mut sans_and = String::new();
    let mut i = debut;
    while i < c.len() {
        if frontiere(&c, i) && prefixe(&c, i, "AND") && frontiere(&c, i + 3) {
            sans_and.push(' ');
            i += 3;
        } else {
            sans_and.push(c[i]);
            i += 1;
        }
    }
    let mut plie = String::new();
    let mut dans = false;
    for ch in sans_and.chars() {
        if espace_js(ch) {
            if !dans {
                plie.push(' ');
            }
            dans = true;
        } else {
            plie.push(ch);
            dans = false;
        }
    }
    let texte = trim_js(&plie).to_string();
    Logsql { query: (!texte.is_empty()).then_some(texte), container, levels: (!levels.is_empty()).then_some(levels) }
}

#[derive(Debug, Default, PartialEq)]
pub struct Acces {
    pub method: String,
    pub path: String,
    pub status: String,
    pub duration: String,
    pub text: String,
}

/// `µ` sous le drapeau `i` de JavaScript (non Unicode) : `toUpperCase` de U+00B5, U+03BC et U+039C est U+039C.
fn mu(c: char) -> bool {
    matches!(c, '\u{b5}' | '\u{3bc}' | '\u{39c}')
}

/// Dernière valeur d'une clé (`JSON.parse` : la dernière gagne).
fn dernier<'a>(v: &'a [(String, J)], k: &str) -> Option<&'a J> {
    v.iter().rev().find(|(c, _)| c == k).map(|(_, x)| x)
}

/// `a ?? b` : `null` et absent sont tous deux « nul ».
fn ou<'a>(a: Option<&'a J>, b: Option<&'a J>) -> Option<&'a J> {
    match a {
        Some(J::Null) | None => b,
        x => x,
    }
}

/// `/"(GET|POST|…)\s+(\S+)(?:\s+HTTP\/[\d.]+)?"\s+(\d{3})/i` : (méthode, chemin, état) du premier appariement.
fn entre_guillemets(c: &[char]) -> Option<(String, String, String)> {
    for i in 0..c.len() {
        if c[i] != '"' {
            continue;
        }
        let lettres = c[i + 1..].iter().take_while(|x| x.is_ascii_alphabetic()).count();
        let m: String = c[i + 1..i + 1 + lettres].iter().collect();
        if !METHODES.iter().any(|x| x.eq_ignore_ascii_case(&m)) {
            continue;
        }
        let b = i + 1 + lettres;
        let w = blancs(c, b);
        if w == 0 {
            continue;
        }
        let a = b + w;
        let run = non_blancs(c, a);
        // `\S+` glouton, puis recul : un chemin plus court doit être suivi d'un guillemet (aucun blanc ne le sépare du reste).
        for k in (a + 1..=a + run).rev() {
            let essais: [Option<usize>; 2] = [
                // avec « \s+HTTP/[\d.]+ » : seulement quand le chemin est la suite entière de non-blancs
                (k == a + run)
                    .then(|| {
                        let w2 = blancs(c, k);
                        let h = k + w2;
                        (w2 > 0 && prefixe(c, h, "HTTP/")).then(|| {
                            let v = c[h + 5..].iter().take_while(|x| x.is_ascii_digit() || **x == '.').count();
                            (v > 0).then_some(h + 5 + v)
                        })
                    })
                    .flatten()
                    .flatten(),
                Some(k),
            ];
            for fin in essais.into_iter().flatten() {
                if c.get(fin) == Some(&'"') {
                    let w3 = blancs(c, fin + 1);
                    if w3 > 0 && chiffres(c, fin + 1 + w3) >= 3 {
                        let d = fin + 1 + w3;
                        return Some((c[i + 1..i + 1 + lettres].iter().collect(), c[a..k].iter().collect(), c[d..d + 3].iter().collect()));
                    }
                }
            }
        }
    }
    None
}

/// `/\b(GET|POST|…)\s+(\/\S*)/` (sans `i`) : (méthode, chemin).
fn nue(c: &[char]) -> Option<(String, String)> {
    for i in 0..c.len() {
        if !frontiere(c, i) {
            continue;
        }
        for m in METHODES {
            let l = m.chars().count();
            if i + l <= c.len() && c[i..i + l].iter().copied().eq(m.chars()) {
                let w = blancs(c, i + l);
                let a = i + l + w;
                if w > 0 && c.get(a) == Some(&'/') {
                    return Some((m.to_string(), c[a..a + non_blancs(c, a)].iter().collect()));
                }
            }
        }
    }
    None
}

/// `/\bstatus[=: ](\d{3})\b/i`.
fn etat(c: &[char]) -> Option<String> {
    (0..c.len()).find_map(|i| {
        (frontiere(c, i) && prefixe(c, i, "status") && matches!(c.get(i + 6), Some('=' | ':' | ' ')) && chiffres(c, i + 7) >= 3 && frontiere(c, i + 10))
            .then(|| c[i + 7..i + 10].iter().collect())
    })
}

/// `/\b(?:duration|latency|took)[=: ](\d+(?:\.\d+)?)(ms|µs|us|s)?\b/i` : le nombre et l'unité telle qu'écrite.
fn duree(c: &[char]) -> Option<String> {
    for i in 0..c.len() {
        if !frontiere(c, i) {
            continue;
        }
        let Some(l) = ["duration", "latency", "took"].iter().find(|m| prefixe(c, i, m)).map(|m| m.len()) else { continue };
        if !matches!(c.get(i + l), Some('=' | ':' | ' ')) {
            continue;
        }
        let d = i + l + 1;
        let nd = chiffres(c, d);
        for entier in (1..=nd).rev() {
            let p = d + entier;
            // partie décimale gloutonne, avec recul, puis absente
            let mut fins: Vec<usize> = Vec::new();
            if c.get(p) == Some(&'.') {
                let f = chiffres(c, p + 1);
                fins.extend((1..=f).rev().map(|k| p + 1 + k));
            }
            fins.push(p);
            for fin in fins {
                // unités dans l'ordre de l'alternative : ms, µs, us, s, puis aucune
                let unites: [Option<usize>; 5] = [
                    (c.get(fin).is_some_and(|x| x.eq_ignore_ascii_case(&'m')) && c.get(fin + 1).is_some_and(|x| x.eq_ignore_ascii_case(&'s'))).then_some(2),
                    (c.get(fin).is_some_and(|x| mu(*x)) && c.get(fin + 1).is_some_and(|x| x.eq_ignore_ascii_case(&'s'))).then_some(2),
                    (c.get(fin).is_some_and(|x| x.eq_ignore_ascii_case(&'u')) && c.get(fin + 1).is_some_and(|x| x.eq_ignore_ascii_case(&'s'))).then_some(2),
                    c.get(fin).is_some_and(|x| x.eq_ignore_ascii_case(&'s')).then_some(1),
                    Some(0),
                ];
                for u in unites.into_iter().flatten() {
                    if frontiere(c, fin + u) {
                        return Some(c[d..fin + u].iter().collect());
                    }
                }
            }
        }
    }
    None
}

/// `parseAccess` : méthode, chemin, état et durée d'une ligne qui ressemble à un journal d'accès (JSON, ou texte).
pub fn parse_access(message: &str) -> Acces {
    let mut a = Acces { text: message.to_string(), ..Acces::default() };
    if message.trim_start_matches(espace_js).starts_with('{') {
        if let Ok(J::Obj(o)) = jsjson::lire(message) {
            if let Some(J::Str(m)) = dernier(&o, "method") {
                a.method = m.clone();
            }
            let p = ou(ou(dernier(&o, "path"), dernier(&o, "url")), dernier(&o, "uri"));
            if let Some(J::Str(p)) = p {
                a.path = p.clone();
            }
            let scalaire = |v: Option<&J>| match v {
                Some(J::Null | J::Arr(_) | J::Obj(_)) | None => None,
                Some(x) => Some(x.en_chaine()),
            };
            if let Some(s) = scalaire(ou(dernier(&o, "status"), dernier(&o, "statusCode"))) {
                a.status = s;
            }
            if let Some(d) = scalaire(ou(dernier(&o, "duration"), dernier(&o, "latency"))) {
                a.duration = d;
            }
            if let Some(J::Str(m)) = dernier(&o, "message") {
                a.text = m.clone();
            } else if let Some(J::Str(m)) = dernier(&o, "msg") {
                a.text = m.clone();
            }
        }
    }
    let c: Vec<char> = message.chars().collect();
    let http = entre_guillemets(&c).map(|(m, p, s)| (m, p, Some(s))).or_else(|| nue(&c).map(|(m, p)| (m, p, None)));
    if let Some((m, p, s)) = http {
        if a.method.is_empty() {
            a.method = m.to_uppercase();
        }
        if a.path.is_empty() {
            a.path = p;
        }
        if let Some(s) = s.filter(|_| a.status.is_empty()) {
            a.status = s;
        }
    }
    if a.status.is_empty() {
        if let Some(s) = etat(&c) {
            a.status = s;
        }
    }
    if a.duration.is_empty() {
        if let Some(d) = duree(&c) {
            a.duration = d;
        }
    }
    if !a.path.is_empty() {
        a.text = a.path.clone();
    }
    a
}

pub(super) fn classe_niveau(n: &str) -> &'static str {
    match n.to_lowercase().as_str() {
        "error" | "fatal" | "err" => "err",
        "warn" | "warning" => "warn",
        "info" => "info",
        "debug" | "trace" => "debug",
        _ => "log",
    }
}

/// Ce que la page reçoit de la requête : les lignes, la fenêtre, le total et les barres du volume.
pub struct Resultat {
    pub rows: Vec<Hit>,
    pub total: i64,
    pub from: i64,
    pub to: i64,
    pub bars: Vec<Vec<i64>>,
    pub ms: i64,
}

fn heure_seconde(p: &Page, ms: i64) -> (String, String, String, String, String) {
    let (_, m, d, h, mn) = super::texte::murale(p.fz, ms);
    let s = (ms + p.fz.decalage(ms.div_euclid(1000)) * 1000).rem_euclid(60_000) / 1000;
    (m.to_string(), d.to_string(), format!("{h:02}"), format!("{mn:02}"), format!("{s:02}"))
}

/// `axisClock` : `12/5 13:00:21` en anglais ; en français (`fr-BE`) mois et jour sont sur deux chiffres : `12/05 13:00:21` (l'ordre est celui du gabarit de l'ancien, `${mois}/${jour}`, dans les deux langues).
fn horloge_axe(p: &Page, ms: i64) -> String {
    let (m, d, h, mn, s) = heure_seconde(p, ms);
    if p.lang == Lang::Fr {
        return format!("{m:0>2}/{d:0>2} {h}:{mn}:{s}");
    }
    format!("{m}/{d} {h}:{mn}:{s}")
}

/// `rowClock` : `13:00:21.042` (les millisecondes ne dépendent pas du fuseau).
fn horloge_ligne(p: &Page, ms: i64) -> String {
    let (_, _, h, mn, s) = heure_seconde(p, ms);
    format!("{h}:{mn}:{s}.{:03}", ms.unsigned_abs() % 1000)
}

/// `URLSearchParams.toString()`.
fn serialiser(v: &[(String, String)]) -> String {
    v.iter().map(|(k, x)| format!("{}={}", formulaire(k), formulaire(x))).collect::<Vec<_>>().join("&")
}

fn fixer(v: &mut Vec<(String, String)>, k: &str, x: &str) {
    match v.iter_mut().find(|(c, _)| c == k) {
        Some(e) => e.1 = x.to_string(),
        None => v.push((k.to_string(), x.to_string())),
    }
}

fn cache(nom: &str, valeur: &str) -> String {
    gabarit("logs_cache", &[("nom_html", nom), ("valeur", valeur)])
}

/// `logsPage`. Une recherche sans résultat ne passe jamais par la note « conteneur inconnu » : l'ancien ne la produisait nulle part (écart 47).
pub fn page_logs(p: &Page, r: &Resultat) -> String {
    let b = p.base();
    let noms = p.lignes(
        "SELECT name FROM (
       SELECT container_name AS name FROM log_volume
       UNION
       SELECT name FROM containers WHERE state='running'
     ) WHERE name!='' ORDER BY name COLLATE NOCASE LIMIT 2000",
        &[],
    );
    let choisi = p.q("container").unwrap_or("");
    let q_val = p.q("q").unwrap_or("");
    let de_q = p.q("from").unwrap_or("");
    let a_q = p.q("to").unwrap_or("");
    let zoome = !de_q.is_empty() || !a_q.is_empty();
    let pause = p.q("live") == Some("0");
    let tailing = !choisi.is_empty() && !zoome && !pause;
    let cache_html = format!(
        "{}{}{}{}",
        if q_val.is_empty() { String::new() } else { cache("q", q_val) },
        if de_q.is_empty() { String::new() } else { cache("from", de_q) },
        if a_q.is_empty() { String::new() } else { cache("to", a_q) },
        if pause { cache("live", "0") } else { String::new() }
    );
    let mut garde: Vec<(String, String)> = Vec::new();
    if !q_val.is_empty() {
        garde.push(("q".into(), q_val.into()));
    }
    if !choisi.is_empty() {
        garde.push(("container".into(), choisi.into()));
    }
    if !de_q.is_empty() {
        garde.push(("from".into(), de_q.into()));
    }
    if !a_q.is_empty() {
        garde.push(("to".into(), a_q.into()));
    }
    let mut vif = garde.clone();
    if tailing {
        fixer(&mut vif, "live", "0");
    } else {
        vif.retain(|(k, _)| !matches!(k.as_str(), "live" | "from" | "to"));
    }
    let options: String = noms
        .iter()
        .map(|l| {
            let n = super::txt(&l[0]);
            gabarit("logs_option", &[("nom", &n), ("choisi", if n == choisi { "selected" } else { "" })])
        })
        .collect();
    let pilule = if choisi.is_empty() {
        String::new()
    } else {
        gabarit(
            "logs_pilule",
            &[("classe", if tailing { "tail" } else { "" }), ("base_html", b), ("href_html", &serialiser(&vif)), ("ico_html", &ico(if tailing { "pause" } else { "play" }, "")), ("tailing", &p.t("tailing"))],
        )
    };
    let maxn = r.bars.iter().map(|x| x.iter().sum::<i64>()).max().unwrap_or(0).max(1);
    let barres: String = r
        .bars
        .iter()
        .enumerate()
        .map(|(bi, counts)| {
            let n: i64 = counts.iter().sum();
            let lv = ["debug", "info", "log", "warn", "err"];
            let moment = r.from as f64 + (bi as f64 * (r.to - r.from) as f64) / r.bars.len() as f64;
            let tip = graphes::tip_attr(
                vec![
                    ("h", graphes::s(&p.heure(moment as i64, false))),
                    ("v", graphes::s(&p.tv("tipLines", &[("n", graphes::grouper(p.lang, n))]))),
                    ("l", J::Arr(counts.iter().enumerate().filter(|(_, x)| **x != 0).map(|(i, x)| graphes::s(&format!("{}: {}", lv[i], graphes::grouper(p.lang, *x)))).collect())),
                ],
                None,
                None,
            );
            let h = arrondi_js(n as f64 / maxn as f64 * 72.0).max(2);
            let parts: String = counts.iter().enumerate().filter(|(_, x)| **x != 0).map(|(i, x)| gabarit("logs_part", &[("classe", lv[i]), ("n", &x.to_string())])).collect();
            gabarit("logs_barre", &[("h", &h.to_string()), ("tip_html", &tip), ("parts_html", &parts)])
        })
        .collect();
    let fin = if p.now - r.to < 120_000 { p.t("rangeNow") } else { horloge_axe(p, r.to) };
    let hist = gabarit(
        "logs_hist",
        &[
            ("volume", &p.t("volume")),
            ("total", &graphes::grouper(p.lang, r.total)),
            ("evenements", &p.t("eventsWord")),
            ("glisser", &p.t("dragToZoom")),
            ("de", &r.from.to_string()),
            ("a", &r.to.to_string()),
            ("barres_html", &barres),
            ("debut", &horloge_axe(p, r.from)),
            ("fin", &fin),
        ],
    );
    let tiret = "\u{2014}";
    let lignes: String = r
        .rows
        .iter()
        .map(|l| {
            let acc = parse_access(&l.message);
            let mut href = garde.clone();
            fixer(&mut href, "container", &l.container);
            let ou_tiret = |s: &str| if s.is_empty() { tiret.to_string() } else { s.to_string() };
            let texte = if acc.text.is_empty() { l.message.as_str() } else { acc.text.as_str() };
            gabarit(
                "logs_ligne",
                &[
                    ("ico_html", &ico("chevronRight", "")),
                    ("quand", &if l.ts != 0 { horloge_ligne(p, l.ts) } else { tiret.to_string() }),
                    ("base_html", b),
                    ("href_html", &serialiser(&href)),
                    ("conteneur", &l.container),
                    ("classe", classe_niveau(&l.level)),
                    ("niveau", &(if l.level.is_empty() { "log".to_string() } else { l.level.clone() })),
                    ("methode", &ou_tiret(&acc.method)),
                    ("texte", &tranche16(texte, 400)),
                    ("statut", &ou_tiret(&acc.status)),
                    ("duree", &ou_tiret(&acc.duration)),
                ],
            )
        })
        .collect();
    let table = gabarit(
        "logs_table",
        &[
            ("charges", &p.tv("eventsLoaded", &[("n", r.rows.len().to_string())])),
            ("en", &p.tv("loadedIn", &[("ms", r.ms.to_string())])),
            ("marque_html", &if tailing { gabarit("logs_marque", &[("tailing", &p.t("tailing"))]) } else { String::new() }),
            ("aucune_html", &if r.rows.is_empty() { gabarit("logs_paragraphe", &[("texte", &p.t("noLogMatch"))]) } else { String::new() }),
            ("quand", &p.t("when")),
            ("conteneur", &p.t("container")),
            ("niveau", &p.t("level")),
            ("methode", &p.t("method")),
            ("message", &p.t("message")),
            ("statut", &p.t("status")),
            ("duree", &p.t("duration")),
            ("lignes_html", &lignes),
            ("zoom_html", &gabarit("logs_zoom", &[])),
        ],
    );
    let corps = gabarit(
        "logs_page",
        &[
            ("ico_terminal_html", &ico("terminal", "")),
            ("logs", &p.t("logs")),
            ("intro", &p.t("logsIntro")),
            ("base_html", b),
            ("ico_boxes_html", &ico("boxes", "")),
            ("tous", &p.t("allContainers")),
            ("options_html", &options),
            ("cache_html", &cache_html),
            ("pilule_html", &pilule),
            ("ico_search_html", &ico("search", "")),
            ("logsql", &p.t("logsql")),
            ("choisi", choisi),
            ("de_html", &if de_q.is_empty() { String::new() } else { cache("from", de_q) }),
            ("a_html", &if a_q.is_empty() { String::new() } else { cache("to", a_q) }),
            ("pause_html", &if pause { cache("live", "0") } else { String::new() }),
            ("q", q_val),
            ("hist_html", &hist),
            ("note_html", ""),
            ("table_html", &table),
            ("aide_html", &if r.total == 0 { gabarit("logs_paragraphe", &[("texte", &p.t("logHint"))]) } else { String::new() }),
        ],
    );
    layout(p, "/logs", &p.t("logs"), &corps)
}

/// `Number(texte)` d'un paramètre : absent ou vide vaut 0, illisible `NaN`.
fn nombre_js(t: Option<&str>) -> f64 {
    let t = trim_js(t.unwrap_or(""));
    if t.is_empty() { 0.0 } else { t.parse::<f64>().unwrap_or(f64::NAN) }
}

/// `tailContainer` (première moitié) : le conteneur visé, lu dans la base (le verrou est relâché avant tout appel réseau).
fn cible(env: &Env, nom: &str) -> Option<Cont> {
    let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
    resoudre(&db, nom, None, None).ok()?.into_iter().next().filter(|c| c.instance == env.cfg.instance_id)
}

type Brut = Vec<(f64, String, String)>;

/// `tailContainer` (seconde moitié) : les `LIMITE` lignes les plus récentes d'un conteneur, la plus récente d'abord, et les mêmes à stocker.
/// Sans texte cherché : `logsNewest` (`POST /api/containers/logs`) ; avec : l'outil de recherche du MCP natif, relu sur un jour si la lecture courte est vide.
fn lire_direct(env: &Env, c: &Cont, q: &Logsql, maintenant: i64) -> Result<Brut, String> {
    let Some(dz) = env.dz else { return Ok(Vec::new()) };
    let mut dz = dz.lock().unwrap_or_else(|p| p.into_inner());
    let niveaux: &[String] = q.levels.as_deref().unwrap_or(&[]);
    if let Some(texte) = q.query.as_deref() {
        let un = |dz: &mut crate::source::dozzle::Dozzle, de: Option<f64>| lignes_conteneur(dz, env.fz, c, de, None, Some(texte), niveaux, LIMITE);
        let court = emballer(un(&mut dz, None)?);
        return if court.is_empty() { Ok(emballer(un(&mut dz, Some((maintenant - 86_400_000) as f64))?)) } else { Ok(court) };
    }
    Ok(emballer(dz.logs_newest(&c.host, &c.id, LIMITE, niveaux, maintenant).map_err(|e| e.message)?.into_iter().map(|(t, n, m)| (t as f64, n, m)).collect()))
}

/// `pack` : écarte les lignes sans horodatage fini et positif ou sans texte, trie la plus récente d'abord, garde `LIMITE`.
fn emballer(l: Brut) -> Brut {
    let mut v: Brut = l.into_iter().filter(|(t, _, m)| t.is_finite() && *t > 0.0 && !m.is_empty()).collect();
    v.sort_by(|a, b| b.0.total_cmp(&a.0));
    v.truncate(usize::try_from(LIMITE).unwrap_or(0));
    v
}

/// La branche `/logs` de `index.ts`.
pub fn servir_logs(env: &Env, r: &Requete, lang: Lang, user: Option<String>, secours: bool) -> Reponse {
    let q = url_search(&r.requete);
    let get = |k: &str| q.iter().find(|(c, _)| c == k).map(|(_, v)| v.as_str());
    let analyse = parse_logsql(get("q").unwrap_or(""));
    let container = get("container").filter(|c| !c.is_empty()).or(analyse.container.as_deref().filter(|c| !c.is_empty())).map(str::to_string);
    let (de, a) = (nombre_js(get("from")), nombre_js(get("to")));
    let fenetre = |x: f64| (x.is_finite() && x > 0.0).then_some(x as i64);
    let zoome = fenetre(de).is_some() || fenetre(a).is_some();
    let tailing = container.is_some() && !zoome && get("live") != Some("0");
    let horloge = || env.horloge.map_or(env.now, |h| h());
    let direct = match container.as_deref().filter(|_| !zoome) {
        Some(nom) => {
            // « Vide reste vide » : les plus récentes lignes de l'index ne remplissent pas ce tableau.
            let mut lignes: Vec<(i64, String, String)> = Vec::new();
            let mut stock: Vec<StoredLine> = Vec::new();
            let mut nom_cible = String::new();
            if let Some(c) = cible(env, nom) {
                nom_cible = c.name.clone();
                match lire_direct(env, &c, &analyse, horloge()) {
                    Ok(l) => {
                        for (t, n, m) in emballer(l) {
                            stock.push(StoredLine { instance_id: c.instance.clone(), host: c.host.clone(), container_id: c.id.clone(), container_name: c.name.clone(), ts: t as i64, level: n.clone(), message: m.clone() });
                            lignes.push((t as i64, n, m));
                        }
                    }
                    Err(e) => (env.log)(&format!("tail {nom}: {e}")),
                }
                if !stock.is_empty() {
                    let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
                    if let Err(e) = insert_lines(&db, &stock) {
                        (env.log)(&format!("tail {nom}: {e}"));
                        lignes.clear();
                    }
                }
            }
            Some((lignes, nom_cible))
        }
        None => None,
    };
    let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
    let res = query_logs(&db, &LogQuery { container: container.clone(), levels: analyse.levels.clone().unwrap_or_default(), text: analyse.query.clone(), from: fenetre(de), to: fenetre(a), now: horloge(), limit: LIMITE });
    let res = match res {
        Ok(x) => x,
        Err(e) => {
            (env.log)(&format!("error GET {}: {e}", r.chemin));
            return Reponse::texte(500, "internal error");
        }
    };
    let rows: Vec<Hit> = match direct {
        Some((l, nom)) => l.into_iter().map(|(ts, level, message)| Hit { ts, level, container: nom.clone(), message }).collect(),
        None => res.rows.into_iter().map(|l| Hit { ts: l.ts, level: l.level, container: l.container, message: l.message }).collect(),
    };
    let page = Page { db: &db, cfg: env.cfg, lang, fz: env.fz, logos: env.logos, user, secours, now: env.now, query: q.clone(), rafraichir: std::cell::Cell::new(if tailing { 5 } else { 0 }) };
    let ms = horloge() - env.now;
    super::actions::html_ok(page_logs(&page, &Resultat { rows, total: res.total, from: res.from, to: res.to, bars: res.bars, ms }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn acces(m: &str) -> (String, String, String, String, String) {
        let a = parse_access(m);
        (a.method, a.path, a.status, a.duration, a.text)
    }

    #[test]
    fn logsql_retire_les_filtres_et_les_and() {
        let l = parse_logsql("  LogsQL level:Error,WARN AND container_name:\"web-1\" timeout  and  retry ");
        assert_eq!(l, Logsql { query: Some("timeout retry".into()), container: Some("web-1".into()), levels: Some(vec!["error".into(), "warn".into()]) });
        assert_eq!(parse_logsql(""), Logsql::default());
        assert_eq!(parse_logsql("xlevel:a candy handler").query.as_deref(), Some("xlevel:a candy handler"));
        assert_eq!(parse_logsql("level: x").query.as_deref(), Some("level: x"));
        assert_eq!(parse_logsql("container_name:'").container.as_deref(), Some(""));
        assert_eq!(parse_logsql("level:,a").levels, Some(vec![String::new(), "a".into()]));
        assert_eq!(parse_logsql("LogsQLx a").query.as_deref(), Some("LogsQLx a"));
    }

    #[test]
    fn acces_json_et_texte() {
        assert_eq!(acces(r#"{"method":"GET","path":"/a","status":200,"duration":1.5,"msg":"m"}"#), ("GET".into(), "/a".into(), "200".into(), "1.5".into(), "/a".into()));
        assert_eq!(acces(r#"{"url":"/u","statusCode":"404","message":"salut"}"#), (String::new(), "/u".into(), "404".into(), String::new(), "/u".into()));
        assert_eq!(acces(r#"{"msg":"salut","status":{"a":1}}"#).4, "salut");
        assert_eq!(acces("1.2.3.4 - - \"get /index.html HTTP/1.1\" 304 12").0, "GET");
        assert_eq!(acces("\"POST /x?a=\"b\" HTTP/2.0\" 201").1, "/x?a=\"b\"");
        assert_eq!(acces("handled POST /api/v1 status=503 took 12ms").2, "503");
        assert_eq!(acces("handled POST /api/v1 status=503 took 12ms").3, "12ms");
        assert_eq!(acces("latency=0.5s").3, "0.5s");
        assert_eq!(acces("took 7\u{3bc}s").3, "7\u{3bc}s");
        assert_eq!(acces("took 5sx").3, "");
        assert_eq!(acces("status 200x").2, "");
        assert_eq!(acces("get /minuscule").0, "");
        assert_eq!(acces("pas du tout"), (String::new(), String::new(), String::new(), String::new(), "pas du tout".into()));
    }

    #[test]
    fn le_gabarit_de_zoom_n_a_pas_d_accolades_doubles() {
        assert!(!include_str!("../../../web/templates/logs_zoom.html").contains("{{"));
    }
}
