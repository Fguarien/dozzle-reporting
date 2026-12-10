//! Pages des constats : la liste `/findings` (`findings`), le détail `/findings/<id>` (`findingDetail`, `findingGroups`, `findingEvidence`, `findingContext`,
//! `parseLogText`) et les actions POST (`fix`, `ignore`, `rate_up`, `rate_down`, `ask`).

use super::actions::{html_ok, voir_autre};
use super::synthese::{jour_court, ligne_trouvaille, nom_instance, noms_json, trouvaille_de, COLS_TROUVAILLE};
use super::texte::{ico, Lang};
use super::{encoder_composant, fenetre_ms, gabarit, graphes, layout, txt, Env, Page};
use crate::auth::espace_js;
use crate::http::Reponse;
use crate::mcp::zod::Args;
use crate::jsjson::J;
use crate::llm::{self, Constat};
use crate::store::{Db, Val};
use crate::ui::echapper;

const FH: i64 = 3_600_000;
const COLS_LIGNE: &str = "ts, level, container_name AS container, coalesce(host,'') AS host, message";

pub struct Ligne {
    pub ts: i64,
    pub level: String,
    pub container: String,
    pub host: String,
    pub message: String,
}

/// Une ligne lue dans le texte de `search_logs` : l'horodatage reste du texte.
pub struct LigneTexte {
    pub ts: String,
    pub level: String,
    pub message: String,
}

pub struct Groupe {
    pub level: &'static str,
    pub container: String,
    pub host: String,
    pub count: i64,
    pub rows: Vec<Ligne>,
    pub autres_hotes: i64,
}

fn ligne_de(l: &[Val]) -> Ligne {
    Ligne { ts: super::ent(&l[0]), level: txt(&l[1]), container: txt(&l[2]), host: txt(&l[3]), message: txt(&l[4]) }
}

fn t(s: &str) -> Val {
    Val::Text(s.to_string())
}

/// `findingGroups` : par conteneur (6 au plus) et par niveau (`error`, `warn`) : le nombre sur 24 h, les 5 dernières lignes, les autres hôtes sur 30 jours.
pub fn groupes(db: &Db, noms: &[String], now: i64) -> Vec<Groupe> {
    let mut sortie = Vec::new();
    for conteneur in noms.iter().take(6) {
        for niveau in ["error", "warn"] {
            let n = db.requete("SELECT count(*) n FROM log_lines WHERE container_name=? AND level=? AND ts>=?", &[t(conteneur), t(niveau), Val::Int(now - 24 * FH)]).unwrap_or_default().first().map_or(0, |l| super::ent(&l[0]));
            if n == 0 {
                continue;
            }
            let rows: Vec<Ligne> = db
                .requete(&format!("SELECT {COLS_LIGNE} FROM log_lines WHERE container_name=? AND level=? AND ts>=? ORDER BY ts DESC LIMIT 5"), &[t(conteneur), t(niveau), Val::Int(now - 24 * FH)])
                .unwrap_or_default()
                .iter()
                .map(|l| ligne_de(l))
                .collect();
            let host = rows.first().map(|r| r.host.clone()).unwrap_or_default();
            let autres = db
                .requete("SELECT count(DISTINCT host) n FROM log_lines WHERE container_name=? AND level=? AND ts>=? AND host<>? AND host<>''", &[t(conteneur), t(niveau), Val::Int(now - 30 * 24 * FH), t(&host)])
                .unwrap_or_default()
                .first()
                .map_or(0, |l| super::ent(&l[0]));
            sortie.push(Groupe { level: if niveau == "error" { "error" } else { "warn" }, container: conteneur.clone(), host, count: n, rows, autres_hotes: autres });
        }
    }
    sortie
}

/// `findingEvidence` : les plus anciennes lignes warn/error autour de la première apparition.
pub fn preuves(db: &Db, noms: &[String], cree: i64) -> Vec<Ligne> {
    if noms.is_empty() {
        return vec![];
    }
    let n: Vec<&String> = noms.iter().take(6).collect();
    let mut args: Vec<Val> = n.iter().map(|x| t(x)).collect();
    args.push(Val::Int(cree - 24 * FH));
    db.requete(&format!("SELECT {COLS_LIGNE} FROM log_lines WHERE container_name IN ({}) AND level IN ('error','warn') AND ts>=? ORDER BY ts ASC LIMIT 10", vec!["?"; n.len()].join(",")), &args).unwrap_or_default().iter().map(|l| ligne_de(l)).collect()
}

/// `findingContext` : le texte donné au modèle (dernières lignes, alertes liées et événements sur 24 h).
pub fn contexte(db: &Db, why: Option<&str>, fix: Option<&str>, noms: &[String], now: i64) -> String {
    let iso = crate::horloge::iso;
    let lignes: Vec<String> = groupes(db, noms, now).iter().flat_map(|g| g.rows.iter().map(move |r| format!("{} {} {}@{}: {}", iso(r.ts), g.level, r.container, r.host, crate::alerts::tranche16(&r.message, 400)))).collect();
    let q = vec!["?"; noms.len()].join(",");
    let mut args: Vec<Val> = noms.iter().map(|x| t(x)).collect();
    args.push(Val::Int(now - 24 * FH));
    let alertes: Vec<String> = if noms.is_empty() {
        vec![]
    } else {
        db.requete(&format!("SELECT ts, title, container_name, coalesce(host,'') host FROM alerts WHERE container_name IN ({q}) AND ts>=? AND status='sent' ORDER BY ts DESC LIMIT 8"), &args)
            .unwrap_or_default()
            .iter()
            .map(|a| format!("{} {}@{} {}", iso(super::ent(&a[0])), super::actions::opt_nul(&a[2]), txt(&a[3]), super::actions::opt_nul(&a[1])))
            .collect()
    };
    let evenements: Vec<String> = if noms.is_empty() {
        vec![]
    } else {
        db.requete(&format!("SELECT ts, name, container_name, detail FROM events WHERE container_name IN ({q}) AND ts>=? AND name<>'start' ORDER BY ts DESC LIMIT 10"), &args)
            .unwrap_or_default()
            .iter()
            .map(|e| format!("{} {} {} {}", iso(super::ent(&e[0])), super::actions::opt_nul(&e[2]), txt(&e[1]), crate::alerts::tranche16(&if matches!(e[3], Val::Null) { String::new() } else { txt(&e[3]) }, 120)))
            .collect()
    };
    let ou_aucun = |v: &[String]| if v.is_empty() { "(none)".to_string() } else { v.join("\n") };
    [
        format!("Why: {}\nSuggested fix: {}", why.unwrap_or(""), fix.unwrap_or("")),
        format!("Log lines:\n{}", ou_aucun(&lignes)),
        format!("Related alerts (24h):\n{}", ou_aucun(&alertes)),
        format!("Events (24h):\n{}", ou_aucun(&evenements)),
    ]
    .join("\n\n")
}

/// `parseLogText` : les lignes de `search_logs` (`AAAA-MM-JJ hh:mm:ss niveau conteneur message`) ; une ligne autre garde son texte seul.
pub fn lire_texte_journal(texte: &str) -> Vec<LigneTexte> {
    let mut out = Vec::new();
    for l in texte.split('\n') {
        if l.trim_matches(espace_js).is_empty() || l.starts_with('(') {
            continue;
        }
        let c: Vec<char> = l.chars().collect();
        let chiffres = |a: usize, n: usize| c.len() >= a + n && c[a..a + n].iter().all(char::is_ascii_digit);
        let motif = chiffres(0, 4) && c.get(4) == Some(&'-') && chiffres(5, 2) && c.get(7) == Some(&'-') && chiffres(8, 2) && matches!(c.get(10), Some(' ' | 'T')) && chiffres(11, 2) && c.get(13) == Some(&':') && chiffres(14, 2) && c.get(16) == Some(&':') && chiffres(17, 2);
        let champs = || {
            let mut i = 19;
            let mut prendre = |blancs_requis: bool| -> Option<String> {
                let b = c[i.min(c.len())..].iter().take_while(|x| espace_js(**x)).count();
                if b == 0 && blancs_requis {
                    return None;
                }
                i += b;
                let n = c[i.min(c.len())..].iter().take_while(|x| !espace_js(**x)).count();
                let m: String = c[i..i + n].iter().collect();
                i += n;
                Some(m)
            };
            let niveau = prendre(true).filter(|m| !m.is_empty())?;
            let conteneur = prendre(true).filter(|m| !m.is_empty())?;
            let b = c[i.min(c.len())..].iter().take_while(|x| espace_js(**x)).count();
            let reste: String = c[(i + b).min(c.len())..].iter().collect();
            (b > 0 && !reste.contains(['\r', '\u{2028}', '\u{2029}'])).then_some((niveau, conteneur, reste))
        };
        match motif.then(champs).flatten() {
            Some((niveau, _conteneur, message)) => out.push(LigneTexte { ts: c[..19].iter().collect(), level: niveau, message }),
            None => out.push(LigneTexte { ts: String::new(), level: String::new(), message: l.to_string() }),
        }
    }
    out
}

const FENETRES: [&str; 9] = ["15m", "30m", "45m", "1h", "6h", "12h", "24h", "7d", "30d"];

/// `findings` : quatre onglets (à traiter, tous, résolus, ignorés), une fenêtre de temps sur `updated`, 200 lignes au plus.
pub fn page_trouvailles(p: &Page) -> String {
    let onglet = p.q("tab").unwrap_or("open");
    let fen = p.q("w").filter(|w| fenetre_ms(w).is_some()).unwrap_or("all");
    let span = if fen == "all" { None } else { fenetre_ms(fen) };
    let temps = if span.is_some() { " AND updated>=?" } else { "" };
    let args: Vec<Val> = span.map(|s| Val::Int(p.now - s)).into_iter().collect();
    let ou = match onglet {
        "all" => "1=1",
        "resolved" => "status='resolved'",
        "ignored" => "ignored=1",
        _ => "status IN ('open','ongoing') AND ignored=0",
    };
    let lignes = p.lignes(&format!("SELECT {COLS_TROUVAILLE} FROM findings WHERE {ou}{temps} ORDER BY (status='resolved'), updated DESC LIMIT 200"), &args);
    let compte = |w: &str| p.compte(&format!("SELECT count(*) n FROM findings WHERE {w}{temps}"), &args);
    let href = |k: &str, w: &str| format!("{}/findings?tab={k}{}", p.base(), if w == "all" { String::new() } else { format!("&w={}", encoder_composant(w)) });
    let quand = format!("{:0>2}:00", p.cfg.review_hour);
    let onglets = [
        ("open", "needsAttention", "bell", compte("status IN ('open','ongoing') AND ignored=0")),
        ("all", "all", "list", compte("1=1")),
        ("resolved", "resolved", "bell", compte("status='resolved'")),
        ("ignored", "ignored", "filter", compte("ignored=1")),
    ];
    let pilules: String = std::iter::once("all")
        .chain(FENETRES)
        .map(|w| gabarit("trouvailles_pilule", &[("on", if fen == w { "on" } else { "" }), ("href_html", &href(onglet, w)), ("label", &if w == "all" { p.t("windowAll") } else { w.to_string() })]))
        .collect();
    let tabs: String = onglets
        .iter()
        .map(|(k, l, i, n)| gabarit("trouvailles_onglet", &[("on", if onglet == *k { "on" } else { "" }), ("href_html", &href(k, fen)), ("ico_html", &ico(i, "")), ("label", &p.t(l)), ("n", &n.to_string())]))
        .collect();
    let contenu = if !lignes.is_empty() {
        lignes.iter().map(|l| ligne_trouvaille(p, &trouvaille_de(l), false)).collect()
    } else if onglet == "ignored" {
        gabarit("trouvailles_ignorees_vide", &[("titre", &p.t("nothingIgnoredT")), ("detail", &p.t("nothingIgnoredD"))])
    } else {
        gabarit("trouvailles_rien", &[("texte", &p.t("nothingToFix"))])
    };
    let corps = gabarit(
        "trouvailles_page",
        &[
            ("ico_html", &ico("bell", "")),
            ("findings", &p.t("findings")),
            ("intro", &p.t("findingsIntro")),
            ("droite", &if p.cfg.llm.is_some() { p.tv("nextReview", &[("when", quand)]) } else { p.t("noLlm") }),
            ("pilules_html", &pilules),
            ("onglets_html", &tabs),
            ("contenu_html", &contenu),
        ],
    );
    layout(p, "/findings", &p.t("findings"), &corps)
}

fn bouton(p: &Page, url: &str, action: &str, label: &str, icone: &str, cls: &str) -> String {
    gabarit("action_bouton", &[("url_html", url), ("action", action), ("cls", cls), ("icone_html", &ico(icone, "")), ("label", &p.t(label))])
}

/// `findingDetail` : `logs` est le texte de `search_logs`, lu seulement quand l'index n'a aucune ligne du constat.
pub fn page_detail(p: &Page, id: i64, logs: Option<&str>, ask: Option<&str>, avis: Option<&str>) -> String {
    let lignes = p.lignes("SELECT id, created, last_seen, resolved_at, instance_id, severity, status, containers, headline, why, fix, reopened, rating, ignored FROM findings WHERE id=?", &[Val::Int(id)]);
    let Some(l) = lignes.first() else {
        return layout(p, "/findings", &p.t("findings"), &gabarit("trouvailles_inconnue", &[("id", &id.to_string())]));
    };
    let f = trouvaille_de(&l[..12]);
    let noms = noms_json(&f.containers);
    let sev = if matches!(l[5], Val::Null) { "medium".to_string() } else { f.severity.clone() };
    let b = p.base();
    let groupes = groupes(p.db, &noms, p.now);
    let preuves = preuves(p.db, &noms, f.created);
    let texte = logs.filter(|x| !x.is_empty() && groupes.is_empty()).map(lire_texte_journal).unwrap_or_default();
    let il_y_a = |ts: i64| if p.now - ts < 60_000 { p.t("agoNow") } else { p.relatif(ts) };
    let nm = noms.join(", ");
    let fix_texte = match f.fix.as_deref() {
        Some(x) if !x.trim_matches(espace_js).is_empty() => x.to_string(),
        _ => p.tv("fixFallback", &[("names", if nm.is_empty() { "-".to_string() } else { nm.clone() })]),
    };
    let premier = noms.first().filter(|n| !n.is_empty());
    let logs_href = format!("{b}/logs{}", premier.map(|n| format!("?container={}", encoder_composant(n))).unwrap_or_default());
    let hote = premier.and_then(|n| p.lignes("SELECT host FROM containers WHERE instance_id=? AND name=? LIMIT 1", &[t(&f.instance_id), t(n)]).first().map(|r| txt(&r[0]))).unwrap_or_default();
    let metriques_href = match premier {
        Some(n) if !hote.is_empty() => format!("{b}/metrics/{}/{}/{}", encoder_composant(&f.instance_id), encoder_composant(&hote), encoder_composant(n)),
        _ => format!("{b}/metrics"),
    };
    let ligne_groupe = |r: &Ligne| gabarit("trouvailles_ligne_groupe", &[("quand", &p.heure(r.ts, true)), ("il_y_a", &il_y_a(r.ts)), ("message", &crate::alerts::tranche16(&r.message, 700))]);
    let groupes_html: String = groupes
        .iter()
        .map(|g| {
            gabarit(
                "trouvailles_groupe",
                &[
                    ("classe", if g.level == "error" { "err" } else { "warn" }),
                    ("niveau", &g.level.to_uppercase()),
                    ("conteneur", &g.container),
                    ("n", &graphes::grouper(p.lang, g.count)),
                    ("lignes_n", p.lv("linesN", &[("n", String::new())]).trim_end_matches(espace_js)),
                    ("base_html", b),
                    ("conteneur_uri_html", &encoder_composant(&g.container)),
                    ("niveau_min_html", g.level),
                    ("voir_journaux", &p.t("viewLogs")),
                    ("prevalence_html", &if g.autres_hotes == 0 { p.l("prevNone") } else { p.lv("prevSome", &[("n", g.autres_hotes.to_string())]) }),
                    ("lignes_html", &g.rows.iter().map(&ligne_groupe).collect::<String>()),
                ],
            )
        })
        .collect();
    let vif: String = if texte.is_empty() {
        String::new()
    } else {
        let debut = texte.len().saturating_sub(40);
        let l: String = texte[debut..]
            .iter()
            .map(|r| gabarit("trouvailles_ligne_preuve", &[("quand", &r.ts), ("classe", super::logs::classe_niveau(&r.level)), ("niveau", &r.level), ("message", &crate::alerts::tranche16(&r.message, 500))]))
            .collect();
        gabarit("trouvailles_vif", &[("lignes_html", &l)])
    };
    let sans_ligne = if groupes_html.is_empty() && vif.is_empty() { format!("<p class=\"muted\">{}</p>", p.l("noLines")) } else { String::new() };
    let preuves_html = match preuves.first() {
        None => String::new(),
        Some(p0) => {
            let lignes: String = preuves
                .iter()
                .map(|r| gabarit("trouvailles_ligne_preuve", &[("quand", &p.heure(r.ts, true)), ("classe", if r.level == "error" { "err" } else { "warn" }), ("niveau", &r.level), ("message", &crate::alerts::tranche16(&r.message, 500))]))
                .collect();
            let evenement = gabarit(
                "trouvailles_preuves",
                &[
                    ("conteneur", &p0.container),
                    ("hote_html", &if p0.host.is_empty() { String::new() } else { gabarit("trouvailles_hote", &[("hote", &p0.host)]) }),
                    ("logs_href_html", &logs_href),
                    ("voir_journaux", &p.t("viewLogs")),
                    ("lignes_html", &lignes),
                ],
            );
            gabarit("trouvailles_repose", &[("titre", &p.t("reviewRests")), ("contenu_html", &evenement)])
        }
    };
    let total: i64 = groupes.iter().map(|g| g.count).sum();
    let alertes_n = if noms.is_empty() {
        0
    } else {
        let mut a: Vec<Val> = noms.iter().map(|x| t(x)).collect();
        a.push(Val::Int(p.now - 24 * FH));
        p.compte(&format!("SELECT count(*) n FROM alerts WHERE container_name IN ({}) AND ts>=? AND status='sent'", vec!["?"; noms.len()].join(",")), &a)
    };
    let verifs = [p.lv("chkLogs", &[("names", echapper(&nm)), ("n", total.to_string())]), p.l("chkPrev"), p.lv("chkAlerts", &[("n", alertes_n.to_string())]), p.l("chkFix")];
    let url = format!("{b}/findings/{id}");
    let note = super::ent(&l[12]);
    let ignore = super::ent(&l[13]) != 0;
    let corps = gabarit(
        "trouvailles_detail",
        &[
            ("base_html", b),
            ("ico_chevron_html", &ico("chevronRight", "")),
            ("findings", &p.t("findings")),
            ("ico_bell_html", &ico("bell", "")),
            ("headline", &f.headline),
            ("chip", if sev == "high" || sev == "critical" { "err" } else if sev == "low" { "info" } else { "warn" }),
            ("sev", &sev),
            ("premiere", &p.tv("firstSeen", &[("when", jour_court(p, f.created))])),
            ("noms", &nm),
            ("instance", &nom_instance(p, &f.instance_id)),
            ("why_html", &f.why.as_deref().filter(|w| !w.is_empty()).map(|w| gabarit("trouvailles_pourquoi", &[("texte", w)])).unwrap_or_default()),
            ("ico_wrench_html", &ico("wrench", "")),
            ("fix_titre", &p.t("fixTitle")),
            ("fix", &fix_texte),
            ("askbox_html", &super::alertes::boite_demander(p, &url, ask, avis)),
            ("ce_que_montrent", &p.t("whatLogsShow")),
            ("groupes_html", &format!("{groupes_html}{vif}{sans_ligne}")),
            ("preuves_html", &preuves_html),
            ("verifie", &p.tv("whatChecked", &[("n", verifs.len().to_string())])),
            ("verifs_html", &verifs.iter().map(|x| gabarit("trouvailles_verif", &[("texte_html", x)])).collect::<String>()),
            ("ask_html", &bouton(p, &url, "ask", "askAbout", "sparkles", "ask")),
            ("logs_href_html", &logs_href),
            ("ico_search_html", &ico("search", "")),
            ("voir_journaux", &p.t("viewLogs")),
            ("metriques_href_html", &metriques_href),
            ("ico_chart_html", &ico("chart", "")),
            ("voir_metriques", &p.t("viewMetrics")),
            ("fixer_html", &if f.status != "resolved" { bouton(p, &url, "fix", "markFixed", "check", "") } else { String::new() }),
            ("ignorer_html", &if !ignore { bouton(p, &url, "ignore", "ignore", "filter", "") } else { String::new() }),
            ("utile", &p.t("wasUseful")),
            ("haut_html", &bouton(p, &url, "rate_up", "rateUp", "thumbsUp", if note == 1 { "on" } else { "" })),
            ("bas_html", &bouton(p, &url, "rate_down", "rateDown", "thumbsDown", if note == -1 { "on" } else { "" })),
        ],
    );
    layout(p, "/findings", &f.headline, &corps)
}

fn id_de(s: &str) -> Option<i64> {
    s.strip_prefix("/findings/").filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).map(|n| n.parse::<f64>().map_or(i64::MAX, |f| f as i64))
}

pub fn est_detail(sub: &str) -> Option<i64> {
    id_de(sub)
}

/// `GET /findings/<id>` : les journaux en direct quand l'index n'en a pas (`search_logs`), puis le correctif généré une fois s'il manque (`ensureFix`), puis la page.
pub fn servir_detail(env: &Env, r: &crate::http::Requete, lang: Lang, user: Option<String>, secours: bool, id: i64) -> Reponse {
    let (noms, ligne, groupes_vides) = {
        let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
        let l = db.requete("SELECT id, headline, why, fix, containers FROM findings WHERE id=?", &[Val::Int(id)]).unwrap_or_default().into_iter().next();
        let noms = l.as_ref().map(|l| noms_json(&txt(&l[4]))).unwrap_or_default();
        let vides = groupes(&db, &noms, env.now).is_empty();
        (noms, l, vides)
    };
    let mut logs = String::new();
    if ligne.is_some() && groupes_vides {
        if let Some(m) = env.mcp {
            let morceaux: Vec<String> = noms
                .iter()
                .take(4)
                .filter_map(|n| {
                    let brut = J::Obj(vec![("container_name".into(), J::Str(n.clone())), ("after".into(), J::Str("24h".into())), ("limit".into(), J::Num(40.0)), ("level".into(), J::Arr(["error", "warn", "fatal"].iter().map(|x| J::Str((*x).into())).collect()))]);
                    let outil = m.outils.iter().find(|o| o.nom == "search_logs")?;
                    let a = Args(crate::mcp::zod::valider(&outil.params, &brut).ok()?);
                    let rep = crate::mcp::outils::Appel { m, etat: env.etat, now: env.now }.executer("search_logs", &a);
                    (!rep.erreur).then_some(rep.texte)
                })
                .collect();
            logs = morceaux.join("\n");
        }
    }
    if let (Some(l), Some(llm)) = (&ligne, &env.cfg.llm) {
        let fix = if matches!(l[3], Val::Null) { None } else { Some(txt(&l[3])) };
        if fix.as_deref().is_none_or(|f| f.trim_matches(espace_js).is_empty()) {
            let (why, evidence) = {
                let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
                let why = if matches!(l[2], Val::Null) { None } else { Some(txt(&l[2])) };
                let ev = contexte(&db, why.as_deref(), fix.as_deref(), &noms, env.horloge.map_or(env.now, |h| h()));
                (why, ev)
            };
            let tete = txt(&l[1]);
            let cont = txt(&l[4]);
            let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
            llm::ensure_fix(&db, llm, &Constat { id, headline: &tete, why: why.as_deref(), fix: fix.as_deref(), containers: &cont }, &evidence, env.log);
        }
    }
    let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
    let page = Page { db: &db, cfg: env.cfg, lang, fz: env.fz, logos: env.logos, user, secours, now: env.now, query: super::url_search(&r.requete), rafraichir: std::cell::Cell::new(0) };
    html_ok(page_detail(&page, id, Some(&logs), None, None))
}

/// Les actions POST de `/findings/<id>` ; `None` quand `sub` n'est pas un constat (ou l'action inconnue : l'appelant continue comme l'ancien).
pub fn poster(env: &Env, lang: Lang, user: Option<String>, secours: bool, sub: &str, action: &str, question: &str) -> Option<Reponse> {
    let id = id_de(sub)?;
    let ici = format!("{}/findings/{id}", env.cfg.base_path);
    let verrou = || env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
    match action {
        "fix" => {
            let _ = verrou().requete("UPDATE findings SET status='resolved', resolved_at=? WHERE id=?", &[Val::Int(env.now), Val::Int(id)]);
            Some(voir_autre(&ici))
        }
        "ignore" => {
            let _ = verrou().requete("UPDATE findings SET ignored=1 WHERE id=?", &[Val::Int(id)]);
            Some(voir_autre(&ici))
        }
        "rate_up" | "rate_down" => {
            let veut = if action == "rate_up" { 1 } else { -1 };
            let db = verrou();
            let actuel = db.requete("SELECT rating FROM findings WHERE id=?", &[Val::Int(id)]).unwrap_or_default().first().map_or(0, |l| super::ent(&l[0]));
            let _ = db.requete("UPDATE findings SET rating=? WHERE id=?", &[Val::Int(if actuel == veut { 0 } else { veut }), Val::Int(id)]);
            Some(voir_autre(&ici))
        }
        "ask" => {
            let (ligne, sujet_preuve) = {
                let db = verrou();
                let l = db.requete("SELECT headline, severity, containers, why, fix FROM findings WHERE id=?", &[Val::Int(id)]).unwrap_or_default().into_iter().next();
                let sp = l.as_ref().map(|l| {
                    let noms = noms_json(&txt(&l[2]));
                    let opt = |v: &Val| if matches!(v, Val::Null) { None } else { Some(txt(v)) };
                    (format!("Finding #{id} {}\nSeverity: {}\nContainers: {}", txt(&l[0]), txt(&l[1]), noms.join(", ")), contexte(&db, opt(&l[3]).as_deref(), opt(&l[4]).as_deref(), &noms, env.now))
                });
                (l, sp)
            };
            let extra = match (&ligne, &env.cfg.llm) {
                (None, _) => llm::Reponse::default(),
                (Some(_), None) => llm::Reponse { notice: Some(super::actions::exige_llm(lang)), ..Default::default() },
                (Some(_), Some(l)) => {
                    let (sujet, preuve) = sujet_preuve.unwrap_or_default();
                    let now = env.now;
                    llm::investigate(l, &sujet, &preuve, question, &move || now, env.log)
                }
            };
            let db = verrou();
            let page = Page { db: &db, cfg: env.cfg, lang, fz: env.fz, logos: env.logos, user, secours, now: env.now, query: vec![], rafraichir: std::cell::Cell::new(0) };
            Some(html_ok(page_detail(&page, id, None, extra.ask.as_deref(), extra.notice.as_deref())))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Db {
        crate::store::open_db(":memory:").unwrap_or_else(|e| panic!("{e}"))
    }

    fn ligne(db: &Db, ts: i64, hote: &str, nom: &str) {
        db.requete("INSERT INTO log_lines(ts,instance_id,host,container_id,container_name,level,message) VALUES(?, 'i', ?, ?, ?, 'error', 'm')", &[Val::Int(ts), t(hote), t(nom), t(nom)]).unwrap_or_else(|e| panic!("{e}"));
    }

    #[test]
    fn les_groupes_se_limitent_a_six_conteneurs() {
        let db = base();
        let noms: Vec<String> = (1..=7).map(|i| format!("c{i}")).collect();
        for n in &noms {
            ligne(&db, 1_000_000, "h1", n);
        }
        assert_eq!(groupes(&db, &noms, 1_000_000).len(), 6);
        assert_eq!(preuves(&db, &noms, 1_000_000).len(), 6);
    }

    #[test]
    fn les_autres_hotes_se_comptent_sur_trente_jours_exactement() {
        let db = base();
        let now = 40 * 24 * FH;
        ligne(&db, now - FH, "h1", "web");
        ligne(&db, now - 30 * 24 * FH, "h2", "web");
        ligne(&db, now - 30 * 24 * FH - 1, "h3", "web");
        let g = groupes(&db, &["web".to_string()], now);
        assert_eq!(g.len(), 1);
        assert_eq!(g[0].autres_hotes, 1, "h2 est pile à la borne (inclus), h3 une milliseconde avant (exclu)");
    }
}
