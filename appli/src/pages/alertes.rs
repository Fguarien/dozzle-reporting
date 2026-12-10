//! Pages des alertes : liste (`alertsPage`), détail (`alertDetail`), zone « Demander » (`askBox`), page `/ask`.

use super::{app_icones, encoder_composant, gabarit, layout, txt, ent, Page};
use crate::alerts::{tranche16, AlertRow};
use crate::jsjson::{self, J};
use crate::store::{kv_get, Val};
use crate::ui::echapper;

const H: i64 = 3_600_000;

fn num(n: i64) -> String {
    n.to_string()
}

fn s(x: &str) -> J {
    J::Str(x.to_string())
}

/// `data-tt="…"` : l'infobulle, `esc(JSON.stringify(x))`.
fn tip(o: Vec<(&str, J)>) -> String {
    let json = jsjson::chaine(&J::Obj(o.into_iter().map(|(k, v)| (k.to_string(), v)).collect()));
    gabarit("tip", &[("tt", &json)])
}

fn hauteur(n: i64, max: i64, plancher: i64) -> i64 {
    super::texte::arrondi_js(n as f64 / max as f64 * 64.0).max(plancher)
}

/// `Number(texte)` de JavaScript pour un paramètre de page (`p`) : vide = 0, blanc rogné, hexadécimal, `Infinity`.
pub(super) fn nombre_js(t: &str) -> f64 {
    let t = crate::alerts::rogne_js(t);
    if t.is_empty() {
        return 0.0;
    }
    for (pre, base) in [("0x", 16), ("0X", 16), ("0o", 8), ("0O", 8), ("0b", 2), ("0B", 2)] {
        if let Some(r) = t.strip_prefix(pre) {
            return u64::from_str_radix(r, base).map_or(f64::NAN, |v| v as f64);
        }
    }
    match t {
        "Infinity" | "+Infinity" => f64::INFINITY,
        "-Infinity" => f64::NEG_INFINITY,
        _ if t.bytes().any(|b| b.is_ascii_alphabetic() && b != b'e' && b != b'E') || t.ends_with(['e', 'E']) => f64::NAN,
        _ => t.parse::<f64>().unwrap_or(f64::NAN),
    }
}

/// Début du mois (UTC) de l'instant `now`, en ms.
fn debut_de_mois_utc(now: i64) -> i64 {
    let jour = crate::horloge::iso(now);
    let (a, m): (i64, i64) = (jour[0..4].parse().unwrap_or(1970), jour[5..7].parse().unwrap_or(1));
    crate::horloge::jours_depuis_civil(a, m, 1) * 86_400_000
}

fn lignes_alertes(p: &Page, sql: &str, args: &[Val]) -> Vec<AlertRow> {
    p.lignes(sql, args).iter().filter_map(|l| AlertRow::depuis(l).ok()).collect()
}

pub fn page_alertes(p: &Page, onglet: &str) -> String {
    let b = p.base();
    let hn = p.hotes();
    let corps = match onglet {
        "alerts" => onglet_alertes(p, b),
        "events" => onglet_evenements(p, b, &hn),
        _ => onglet_sourdines(p),
    };
    let tabs: String = ["alerts", "events", "muted"]
        .iter()
        .map(|k| {
            let suffixe = if *k == "alerts" { String::new() } else { format!("/{k}") };
            gabarit("onglet", &[("on", if onglet == *k { "on" } else { "" }), ("base_html", b), ("suffix", &suffixe), ("label", &p.t(k))])
        })
        .collect();
    let page = gabarit("alertes_page", &[("bell_html", &super::texte::ico("bell", "")), ("alerts", &p.t("alerts")), ("alerts_intro", &p.t("alertsIntro")), ("tabs_html", &tabs), ("body_html", &corps)]);
    layout(p, if onglet == "alerts" { "/alerts" } else if onglet == "events" { "/alerts/events" } else { "/alerts/muted" }, &p.t("alerts"), &page)
}

fn onglet_alertes(p: &Page, b: &str) -> String {
    let rows = lignes_alertes(p, "SELECT * FROM alerts WHERE ts>=? AND status!='resolved' ORDER BY ts DESC LIMIT 200", &[Val::Int(p.now - 14 * 24 * H)]);
    let large = p.q("w") == Some("7d");
    let nb: i64 = if large { 168 } else { 24 };
    let w_from = p.now - nb * H;
    let mb: Vec<(i64, i64)> = p
        .lignes("SELECT CAST((ts - ?) / 3600000 AS INTEGER) b, sum(event_count) n FROM alerts WHERE ts>=? GROUP BY b", &[Val::Int(w_from), Val::Int(w_from)])
        .iter()
        .map(|l| (ent(&l[0]), ent(&l[1])))
        .collect();
    let total: i64 = mb.iter().map(|x| x.1).sum();
    let max = mb.iter().map(|x| x.1).max().unwrap_or(1).max(1);
    let barres: String = (0..nb)
        .map(|i| {
            let n = mb.iter().find(|x| x.0 == i).map_or(0, |x| x.1);
            let t0 = w_from + i * H;
            let e: Vec<J> = rows
                .iter()
                .filter(|a| a.ts >= t0 && a.ts < t0 + H)
                .take(8)
                .map(|a| {
                    let quand = format!("{}{}", p.heure(a.ts, false), a.host.as_deref().filter(|h| !h.is_empty()).map(|h| format!(" · {h}")).unwrap_or_default());
                    J::Obj(vec![("s".into(), J::Str(p.tv("tipAlert", &[("title", a.title.clone().unwrap_or_default())]))), ("t".into(), J::Str(quand)), ("k".into(), J::Num(0.0))])
                })
                .collect();
            let tt = tip(vec![("h", J::Str(p.heure(t0, large))), ("v", J::Str(p.tv("tipMatches", &[("n", num(n))]))), ("e", J::Arr(e))]);
            gabarit("barre_alertes", &[("h", &num(if n > 0 { hauteur(n, max, 4) } else { 2 })), ("tip_html", &tt)])
        })
        .collect();
    let graphe = gabarit("alertes_graphe", &[("rules_matched", &p.t("rulesMatched")), ("matches_n", &p.tv("matchesN", &[("n", num(total))])), ("base_html", b), ("barres_html", &barres)]);
    if rows.is_empty() {
        return graphe + &gabarit("alertes_vide", &[("no_alerts", &p.t("noAlerts"))]);
    }
    let chevron = super::texte::ico("chevronRight", "ch");
    let liste: String = rows
        .iter()
        .map(|a| {
            let sev = if a.status == "sent" { if a.level == "error" { "high" } else { "medium" } } else { "ok" };
            let statut = match a.status.as_str() {
                "sent" => p.t("alertSent"),
                "muted" => p.t("muted"),
                _ => format!("{} · {}", p.t("suppressed"), a.suppressed_reason.as_deref().unwrap_or("null")),
            };
            let nom = a.container_name.as_deref().unwrap_or("");
            let icones = if a.container_name.as_deref().is_some_and(|n| !n.is_empty()) { app_icones(p, &[nom]) } else { String::new() };
            let pourquoi = a.summary.as_deref().filter(|x| !x.is_empty()).map(|x| gabarit("alerte_pourquoi", &[("summary", x)])).unwrap_or_default();
            let absorbe = if a.absorbed != 0 { gabarit("alerte_absorbe", &[("n", &num(a.absorbed)), ("label", &p.t("absorbed"))]) } else { String::new() };
            gabarit(
                "alerte_ligne",
                &[
                    ("base_html", b),
                    ("id", &num(a.id)),
                    ("sev", sev),
                    ("icons_html", &icones),
                    ("title", a.title.as_deref().unwrap_or("")),
                    ("pourquoi_html", &pourquoi),
                    ("statut", &statut),
                    ("container", nom),
                    ("events_n", &p.tv("eventsN", &[("n", num(a.event_count))])),
                    ("absorbe_html", &absorbe),
                    ("rel_html", &p.relatif(a.ts)),
                    ("chevron_html", &chevron),
                ],
            )
        })
        .collect();
    graphe + &liste
}

fn onglet_evenements(p: &Page, b: &str, hn: &std::collections::HashMap<String, String>) -> String {
    let brut = p.q("raw") == Some("1");
    let lv = p.q("lv").unwrap_or("all").to_string();
    let from = p.now - 24 * H;
    let bruit = if brut { "" } else { " AND name NOT IN ('start','destroy')" };
    let sql_lv = match lv.as_str() {
        "error" => " AND level='error'",
        "warn" => " AND level IN ('warning','warn')",
        "info" => " AND level='info'",
        _ => "",
    };
    let q = crate::alerts::rogne_js(p.q("q").unwrap_or("")).to_string();
    let sql_q = if q.is_empty() { "" } else { " AND (name LIKE ? OR container_name LIKE ? OR coalesce(detail,'') LIKE ?)" };
    let mut args = vec![Val::Int(from)];
    if !q.is_empty() {
        args.extend((0..3).map(|_| Val::Text(format!("%{q}%"))));
    }
    let tous = p.lignes(&format!("SELECT ts,name,level,container_name,host,detail FROM events WHERE ts>=?{bruit}{sql_lv}{sql_q} ORDER BY ts DESC LIMIT 500"), &args);
    let par_page = 10.0_f64;
    let n_tous = tous.len() as f64;
    let pages = (n_tous / par_page).ceil().max(1.0);
    let pn = nombre_js(p.q("p").unwrap_or("1"));
    let pn = if pn.is_nan() || pn == 0.0 { 1.0 } else { pn };
    let pg = pages.min(1.0_f64.max(pn));
    let debut = ((pg - 1.0) * par_page).trunc().max(0.0) as usize;
    let fin = ((pg * par_page).trunc().max(0.0) as usize).min(tous.len());
    let rows = if debut < fin { &tous[debut..fin] } else { &tous[0..0] };
    let mois_n = p.compte("SELECT count(*) n FROM alerts WHERE ts>=?", &[Val::Int(debut_de_mois_utc(p.now))]);
    let raw_q = if brut { "&raw=1" } else { "" };
    let pq = |n: i64| format!("{b}/alerts/events?lv={}{raw_q}{}&p={n}", echapper(&lv), if q.is_empty() { String::new() } else { format!("&q={}", encoder_composant(&q)) });
    let plage_a = if tous.is_empty() { "0".to_string() } else { jsjson::nombre((pg - 1.0) * par_page + 1.0) };
    let plage_b = jsjson::nombre((pg * par_page).min(n_tous));
    let liens: String = (1..=(pages.min(5.0) as i64))
        .map(|i| gabarit("pager_page", &[("on", if i as f64 == pg { "on" } else { "" }), ("href_html", &pq(i)), ("n", &num(i))]))
        .collect();
    let pager = gabarit("pager", &[("range", &p.tv("rangeOf", &[("a", plage_a), ("b", plage_b), ("n", num(tous.len() as i64))])), ("pages_html", &liens)]);
    let buckets: Vec<[i64; 4]> = p
        .lignes("SELECT CAST((ts - ?) / 3600000 AS INTEGER) b, sum(level='error') e, sum(level IN ('warning','warn')) w, count(*) n FROM events WHERE ts>=? GROUP BY b ORDER BY b", &[Val::Int(from), Val::Int(from)])
        .iter()
        .map(|l| [ent(&l[0]), ent(&l[1]), ent(&l[2]), ent(&l[3])])
        .collect();
    let max_n = buckets.iter().map(|x| x[3]).max().unwrap_or(1).max(1);
    let barres: String = (0..24)
        .map(|i| {
            let bk = buckets.iter().find(|x| x[0] == i);
            let (n, e, w) = bk.map_or((0, 0, 0), |x| (x[3], x[1], x[2]));
            let cls = if e > 0 { "err" } else if w > 0 { "warn" } else { "" };
            let tt = tip(vec![
                ("h", J::Str(p.heure(from + i * H, false))),
                ("v", J::Str(p.tv("tipEvN", &[("n", num(n))]))),
                ("l", J::Arr(vec![J::Str(p.tv("tipErrs", &[("n", num(e))])), J::Str(p.tv("tipWarns", &[("n", num(w))]))])),
            ]);
            gabarit("barre_evenements", &[("cls", cls), ("h", &num(hauteur(n, max_n, 4))), ("tip_html", &tt)])
        })
        .collect();
    let hist = gabarit("evenements_hist", &[("events24h", &p.t("events24h")), ("barres_html", &barres)]);
    let compte = |extra: &str| p.compte(&format!("SELECT count(*) n FROM events WHERE ts>=?{bruit}{extra}"), &[Val::Int(from)]);
    let (n_all, n_err, n_warn, n_info) = (compte(""), compte(" AND level='error'"), compte(" AND level IN ('warning','warn')"), compte(" AND level='info'"));
    let on = |k: &str| if lv == k { "on" } else { "" };
    let ligne = |l: &Vec<Val>| {
        let (ts, nom, niveau, cont, hote, detail) = (ent(&l[0]), txt(&l[1]), txt(&l[2]), txt(&l[3]), &l[4], &l[5]);
        let sev = if niveau == "error" { "high" } else if niveau == "warning" || niveau == "warn" { "medium" } else { "info" };
        let hote_txt = match hote {
            Val::Text(h) => hn.get(h).cloned().unwrap_or_else(|| h.clone()),
            _ => String::new(),
        };
        gabarit("evenement_ligne", &[("sev", sev), ("human", &humain(&nom, detail)), ("container", &cont), ("host", &hote_txt), ("rel_html", &p.relatif(ts))])
    };
    let liste: String = rows.iter().map(ligne).collect();
    let liste = if liste.is_empty() { gabarit("evenements_vide", &[]) } else { liste };
    let raw_input = if brut { r#"<input type="hidden" name="raw" value="1">"# } else { "" };
    gabarit(
        "evenements",
        &[
            ("base_html", b),
            ("search_notifs", &p.t("searchNotifs")),
            ("q", &q),
            ("lv", &lv),
            ("raw_input_html", raw_input),
            ("alerts_month", &p.tv("alertsMonth", &[("n", num(mois_n))])),
            ("on_all", on("all")),
            ("on_error", on("error")),
            ("on_warn", on("warn")),
            ("on_info", on("info")),
            ("raw_q_html", raw_q),
            ("all", &p.t("all")),
            ("n_all", &num(n_all)),
            ("filter_error", &p.t("filterError")),
            ("n_error", &num(n_err)),
            ("filter_warn", &p.t("filterWarn")),
            ("n_warn", &num(n_warn)),
            ("filter_info", &p.t("filterInfo")),
            ("n_info", &num(n_info)),
            ("events24h", &p.t("events24h")),
            ("hide_noise", &if brut { String::new() } else { p.t("hideNoise") }),
            ("raw_bascule_html", if brut { "" } else { "&raw=1" }),
            ("raw_label", &p.t(if brut { "hideRaw" } else { "showRaw" })),
            ("hist_html", &hist),
            ("rows_html", &liste),
            ("pager_html", &pager),
        ],
    )
}

/// `human(e)` : « Container event: <nom> (exit code N) », ou le début du détail s'il n'est pas du JSON exploitable.
fn humain(nom: &str, detail: &Val) -> String {
    let brut = match detail {
        Val::Text(d) => d.as_str(),
        _ => "{}",
    };
    let secours = || if brut.is_empty() || matches!(detail, Val::Null) { String::new() } else { format!(" {}", tranche16(brut, 80)) };
    let extra = match jsjson::lire(brut) {
        Ok(J::Null) | Err(_) => secours(),
        Ok(j) => match j.get("exitCode") {
            Some(J::Null) | None => String::new(),
            Some(c) => format!(" (exit code {})", c.en_chaine()),
        },
    };
    format!("Container event: {nom}{extra}")
}

fn onglet_sourdines(p: &Page) -> String {
    let rows = p.lignes("SELECT alert_id, kind, container_name, patterns FROM mute_rules WHERE active=1 ORDER BY created DESC", &[]);
    if rows.is_empty() {
        return gabarit("sourdines_vide", &[("titre", &p.t("nothingMutedT")), ("texte", &p.t("nothingMutedD"))]);
    }
    let l: String = rows
        .iter()
        .map(|r| {
            let cont = match &r[2] {
                Val::Text(c) => c.clone(),
                _ => "*".to_string(),
            };
            gabarit("sourdine_ligne", &[("alert_id", &num(ent(&r[0]))), ("kind", &txt(&r[1])), ("container", &cont), ("patterns", &txt(&r[3]))])
        })
        .collect();
    gabarit("sourdines_table", &[("lignes_html", &l)])
}

// ───────────────────────── détail ─────────────────────────

/// `parseSample` : (nom, attributs) d'un échantillon d'alerte.
fn analyser_echantillon(sample: &str) -> (String, Vec<(String, String)>) {
    if sample.is_empty() {
        return (String::new(), vec![]);
    }
    if let Ok(j) = jsjson::lire(sample) {
        if let Some(J::Str(nom)) = j.get("name") {
            let source = match j.get("attributes") {
                Some(a @ (J::Obj(_) | J::Arr(_))) => a.clone(),
                _ => j.clone(),
            };
            let entrees: Vec<(String, J)> = match source {
                J::Obj(v) => v,
                J::Arr(v) => v.into_iter().enumerate().map(|(i, x)| (i.to_string(), x)).collect(),
                _ => vec![],
            };
            let mut out: Vec<(String, String)> = Vec::new();
            for (k, v) in entrees {
                if ["name", "attributes", "actorId", "timestamp"].contains(&k.as_str()) || matches!(v, J::Null | J::Arr(_) | J::Obj(_)) {
                    continue;
                }
                out.retain(|(c, _)| *c != k);
                out.push((k, v.en_chaine()));
            }
            if let Some(J::Str(a)) = j.get("actorId") {
                out.retain(|(c, _)| c != "actorId");
                out.push(("actorId".into(), a.clone()));
            }
            return (nom.clone(), out);
        }
        if let Some(J::Num(_)) = j.get("cpu") {
            let g = |k: &str| jsjson::chaine_ou_vide(j.get(k));
            return ("metric".into(), vec![("cpu".into(), g("cpu")), ("memory".into(), g("memory")), ("memoryUsage".into(), g("memoryUsage"))]);
        }
    }
    ("log".into(), vec![("message".into(), tranche16(sample, 400))])
}

fn attr<'a>(v: &'a [(String, String)], k: &str) -> Option<&'a str> {
    v.iter().find(|(c, _)| c == k).map(|(_, x)| x.as_str())
}

fn texte_preuve(a: &AlertRow) -> String {
    let sample = a.sample.clone().unwrap_or_default();
    if a.kind == "metric" {
        let (_, at) = analyser_echantillon(&sample);
        if let Some(cpu) = attr(&at, "cpu").filter(|c| !c.is_empty()) {
            return format!("cpu {cpu}% · memory {}%", attr(&at, "memory").unwrap_or(""));
        }
    }
    if a.kind == "event" {
        let (nom, at) = analyser_echantillon(&sample);
        let code = attr(&at, "exitCode").map(|c| format!(" (exit code {c})")).unwrap_or_default();
        return format!("{}{code}", if nom.is_empty() { a.kind.as_str() } else { nom.as_str() });
    }
    if sample.is_empty() { a.summary.clone().unwrap_or_default() } else { sample }
}

pub fn barre_actions(p: &Page, url: &str, fix: bool, mute: bool, ask: bool, ignore: bool, note: Option<i64>) -> String {
    let bouton = |action: &str, label: &str, icone: &str, cls: &str| {
        gabarit("action_bouton", &[("url_html", url), ("action", action), ("cls", cls), ("icone_html", &super::texte::ico(icone, "")), ("label", &p.t(label))])
    };
    let mut o = String::new();
    if fix {
        o += &bouton("fix", "markFixed", "check", "");
    }
    if ask {
        o += &bouton("ask", "askAbout", "sparkles", "ask");
    }
    if mute {
        o += &bouton("mute", "muteThese", "bellOff", "");
    }
    if ignore {
        o += &bouton("ignore", "ignore", "filter", "");
    }
    if let Some(n) = note {
        o += &bouton("rate_up", "rateUp", "thumbsUp", if n == 1 { "on" } else { "" });
        o += &bouton("rate_down", "rateDown", "thumbsDown", if n == -1 { "on" } else { "" });
    }
    gabarit("action_barre", &[("boutons_html", &o)])
}

pub fn boite_demander(p: &Page, url: &str, reponse: Option<&str>, avis: Option<&str>) -> String {
    let notice = avis.filter(|x| !x.is_empty()).map(|x| gabarit("askbox_notice", &[("texte", x)])).unwrap_or_default();
    let rep = reponse.filter(|x| !x.is_empty()).map(|x| gabarit("askbox_reponse", &[("titre", &p.t("askAbout")), ("texte", x)])).unwrap_or_default();
    let form = if p.cfg.llm.is_some() {
        gabarit("askbox_form", &[("url_html", url), ("placeholder", &p.t("askPlaceholder")), ("sparkles_html", &super::texte::ico("sparkles", "")), ("send", &p.t("askSend"))])
    } else {
        gabarit("askbox_sans_llm", &[("texte", &p.t("askNeedLlm"))])
    };
    gabarit("askbox", &[("notice_html", &notice), ("reponse_html", &rep), ("form_html", &form)])
}

pub fn page_ask(p: &Page, reponse: Option<&str>, avis: Option<&str>) -> String {
    let boite = boite_demander(p, &format!("{}/ask", p.base()), reponse, avis);
    layout(p, "", &p.t("askAbout"), &gabarit("ask_page", &[("sparkles_html", &super::texte::ico("sparkles", "")), ("ask_about", &p.t("askAbout")), ("askbox_html", &boite)]))
}

/// Résultat d'une investigation, lu dans `kv` (`alert:invest:<id>`).
#[derive(Default)]
struct Enquete {
    texte: Option<String>,
    erreur: Option<String>,
    a: Option<f64>,
    verifie: Vec<String>,
}

fn enquete(p: &Page, id: i64) -> Option<Enquete> {
    let brut = kv_get(p.db, &format!("alert:invest:{id}")).ok().flatten().filter(|x| !x.is_empty())?;
    let j = jsjson::lire(&brut).ok()?;
    if !matches!(j, J::Obj(_) | J::Arr(_)) {
        return None;
    }
    let texte = j.get("text").and_then(|x| x.as_str()).map(str::to_string);
    let erreur = j.get("error").and_then(|x| x.as_str()).map(str::to_string);
    let a = if let Some(J::Num(n)) = j.get("at") { Some(*n) } else { None };
    let verifie = if let Some(J::Arr(v)) = j.get("checked") { v.iter().filter_map(|x| x.as_str().map(str::to_string)).collect() } else { vec![] };
    Some(Enquete { texte, erreur, a, verifie })
}

pub fn page_detail(p: &Page, id: i64, reponse: Option<&str>, avis: Option<&str>) -> String {
    let b = p.base();
    let chevron = super::texte::ico("chevronRight", "");
    let Some(a) = lignes_alertes(p, "SELECT * FROM alerts WHERE id=?", &[Val::Int(id)]).into_iter().next() else {
        let corps = gabarit("alerte_absente", &[("base_html", b), ("chevron_html", &chevron), ("back", &p.t("backToAlerts")), ("id", &num(id))]);
        return layout(p, "/alerts", &p.t("alerts"), &corps);
    };
    let nom = a.container_name.clone().unwrap_or_default();
    let cont = p.lignes("SELECT instance_id, host, name FROM containers WHERE name=? ORDER BY (state='running') DESC, last_seen DESC LIMIT 1", &[Val::Text(nom.clone())]).into_iter().next();
    let metriques = match &cont {
        Some(c) => format!("{b}/metrics/{}/{}/{}", encoder_composant(&txt(&c[0])), encoder_composant(&txt(&c[1])), encoder_composant(&txt(&c[2]))),
        None => format!("{b}/metrics"),
    };
    let logs_href = format!("{b}/logs?container={}&after=1h", encoder_composant(&nom));
    let ligne = tranche16(&texte_preuve(&a), 500);
    let inv = enquete(p, id);
    let mut verifs: Vec<String> = if ligne.is_empty() { vec![] } else { vec![ligne.clone()] };
    if inv.as_ref().is_some_and(|i| i.verifie.iter().any(|x| x == "logs")) {
        verifs.push(p.t("checkedLogs"));
    }
    if inv.as_ref().is_some_and(|i| i.verifie.iter().any(|x| x == "events")) {
        verifs.push(p.t("checkedEvents"));
    }
    let quand = super::texte::fmt_complet(p.lang, p.fz, a.ts, true);
    let ev_lignes = p.lignes("SELECT ts, level, message FROM log_lines WHERE container_name=? AND ts<=? ORDER BY ts DESC LIMIT 10", &[Val::Text(nom.clone()), Val::Int(a.ts + 5000)]);
    let hote_label = cont.as_ref().map(|c| {
        let h = txt(&c[1]);
        p.hotes().get(&h).cloned().unwrap_or(h)
    });
    let avant = p.lignes("SELECT ts, name, detail FROM events WHERE container_name=? AND ts BETWEEN ? AND ? AND name NOT IN ('start') ORDER BY ts", &[Val::Text(nom.clone()), Val::Int(a.ts - 5 * 60_000), Val::Int(a.ts + 60_000)]);
    let apres = p.lignes("SELECT id, ts, title FROM alerts WHERE fingerprint=? AND ts>? ORDER BY ts LIMIT 20", &[Val::Text(a.fingerprint.clone()), Val::Int(a.ts)]);
    let sev_cle = if a.level == "error" { "sevCritical" } else if a.level == "warn" || a.level == "warning" { "sevWarning" } else { "sevInfo" };
    let rangee = |ms: i64, texte: &str, href: Option<&str>| {
        let contenu = match href {
            Some(h) => gabarit("evrow_lien", &[("href_html", h), ("texte", texte)]),
            None => echapper(texte),
        };
        gabarit("evrow", &[("when_html", &p.heure(ms, true)), ("contenu_html", &contenu)])
    };
    let carte = if ev_lignes.is_empty() {
        String::new()
    } else {
        let l: String = ev_lignes
            .iter()
            .map(|r| {
                let niveau = txt(&r[1]);
                gabarit("evcard_ligne", &[("when_html", &p.heure(ent(&r[0]), true)), ("level", &niveau), ("msg", &tranche16(&txt(&r[2]), 400))])
            })
            .collect();
        gabarit("evcard", &[("chart_html", &super::texte::ico("chart", "")), ("evidence", &p.t("evidence")), ("container", &nom), ("host", hote_label.as_deref().unwrap_or("")), ("logs_href_html", &logs_href), ("view_in_logs", &p.t("viewInLogs")), ("lignes_html", &l)])
    };
    let fait = inv.as_ref().and_then(|i| i.texte.as_deref()).is_some_and(|t| !t.is_empty());
    let erreur = inv.as_ref().and_then(|i| i.erreur.clone()).filter(|e| !e.is_empty());
    let corps_cause = if fait {
        echapper(inv.as_ref().and_then(|i| i.texte.as_deref()).unwrap_or(""))
    } else if erreur.as_deref() == Some("no-llm") {
        p.l("askNeedLlm")
    } else if let Some(e) = &erreur {
        echapper(e)
    } else {
        p.l("rootUnclearBody")
    };
    let enquete_le = inv.as_ref().and_then(|i| i.a).filter(|x| *x != 0.0).map(|ms| {
        let quand = super::texte::fmt_complet(p.lang, p.fz, ms as i64, false);
        gabarit("invest_quand", &[("texte_html", &p.lv("investigatedAt", &[("when", quand)]))])
    });
    let form_enquete = if fait { String::new() } else { gabarit("invest_form", &[("base_html", b), ("id", &num(id)), ("search_html", &super::texte::ico("search", "")), ("run", &p.t("runInvestigation"))]) };
    let etat = match a.status.as_str() {
        "resolved" => format!(" · {}", p.l("markedFixed")),
        "muted" => format!(" · {}", p.l("muted")),
        _ => String::new(),
    };
    let resume = if let Some(x) = a.summary.as_deref().filter(|x| !x.is_empty()) {
        gabarit("paragraphe", &[("texte", x)])
    } else if !ligne.is_empty() && a.kind == "log" {
        gabarit("paragraphe", &[("texte", &ligne)])
    } else {
        String::new()
    };
    let url = format!("{b}/alerts/{id}");
    let avant_h: String = avant.iter().map(|e| rangee(ent(&e[0]), &format!("Container event: {}", txt(&e[1])), None)).collect();
    let apres_h = if apres.is_empty() {
        String::new()
    } else {
        gabarit("apres_sep", &[("texte", &p.tv("addedAfter", &[("n", num(apres.len() as i64))]))])
            + &apres.iter().map(|x| rangee(ent(&x[1]), &txt(&x[2]), Some(&format!("{b}/alerts/{}", ent(&x[0]))))).collect::<String>()
    };
    let checks: String = verifs.iter().map(|x| gabarit("li", &[("x", x)])).collect();
    let corps = gabarit(
        "alerte_detail",
        &[
            ("base_html", b),
            ("chevron_html", &chevron),
            ("back", &p.t("backToAlerts")),
            ("title", a.title.as_deref().unwrap_or("")),
            ("actions_html", &barre_actions(p, &url, a.status != "resolved", true, true, false, Some(a.rating))),
            ("chip", if a.level == "error" { "err" } else { "q" }),
            ("sev", &p.t(sev_cle)),
            ("container", &nom),
            ("when", &quand),
            ("etat_html", &etat),
            ("askbox_html", &boite_demander(p, &url, reponse, avis)),
            ("resume_html", &resume),
            ("search_html", &super::texte::ico("search", "")),
            ("cause_titre", &p.t(if fait { "investigation" } else { "rootUnclear" })),
            ("cause_corps_html", &corps_cause),
            ("investigue_html", &enquete_le.unwrap_or_default()),
            ("investigue_form_html", &form_enquete),
            ("evcard_html", &carte),
            ("what_checked", &p.tv("whatChecked", &[("n", num(verifs.len() as i64))])),
            ("checks_html", &checks),
            ("events", &p.t("events")),
            ("event_count", &num(if a.event_count != 0 { a.event_count } else { 1 })),
            ("avant_html", &avant_h),
            ("ligne_html", &rangee(a.ts, if ligne.is_empty() { "—" } else { &ligne }, Some(&logs_href))),
            ("apres_html", &apres_h),
            ("metrics_href_html", &metriques),
            ("view_metrics", &p.t("viewMetrics")),
        ],
    );
    layout(p, "/alerts", a.title.as_deref().unwrap_or(&p.t("alerts")), &corps)
}
