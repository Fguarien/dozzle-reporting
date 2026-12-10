//! Interface web (`src/web/ui.ts` + routage de `src/index.ts`) : pages rendues côté serveur à partir de gabarits en FICHIERS
//! (`web/templates/*.html`, règle 13), chaînes et icônes en fichiers de données (`web/data/*.tsv`). Aucun CSS ni JS dans le code.
//! U5a : routage, en-têtes, redirections, `/ask`, les trois onglets `/alerts*`, le détail d'une alerte et ses actions POST.

mod actions;
mod alertes;
pub mod texte;

use crate::config::Config;
use crate::http::{Reponse, Requete};
use crate::store::{Db, Val};
use crate::tz::Fuseau;
use crate::ui::{echapper, rendre};
use std::collections::HashMap;
use std::sync::OnceLock;
use texte::{ico, t, Lang};

// Registre des gabarits : un fichier réel par nom, embarqué à la compilation (`web/templates/<nom>.html`).
const GABARITS: &[(&str, &str)] = &[
    ("action_barre", include_str!("../../../web/templates/action_barre.html")),
    ("action_bouton", include_str!("../../../web/templates/action_bouton.html")),
    ("alerte_absente", include_str!("../../../web/templates/alerte_absente.html")),
    ("alerte_absorbe", include_str!("../../../web/templates/alerte_absorbe.html")),
    ("alerte_detail", include_str!("../../../web/templates/alerte_detail.html")),
    ("alerte_ligne", include_str!("../../../web/templates/alerte_ligne.html")),
    ("alerte_pourquoi", include_str!("../../../web/templates/alerte_pourquoi.html")),
    ("alertes_graphe", include_str!("../../../web/templates/alertes_graphe.html")),
    ("alertes_page", include_str!("../../../web/templates/alertes_page.html")),
    ("alertes_vide", include_str!("../../../web/templates/alertes_vide.html")),
    ("app_img", include_str!("../../../web/templates/app_img.html")),
    ("app_ini", include_str!("../../../web/templates/app_ini.html")),
    ("apps", include_str!("../../../web/templates/apps.html")),
    ("apres_sep", include_str!("../../../web/templates/apres_sep.html")),
    ("askbox_form", include_str!("../../../web/templates/askbox_form.html")),
    ("askbox", include_str!("../../../web/templates/askbox.html")),
    ("askbox_notice", include_str!("../../../web/templates/askbox_notice.html")),
    ("askbox_reponse", include_str!("../../../web/templates/askbox_reponse.html")),
    ("askbox_sans_llm", include_str!("../../../web/templates/askbox_sans_llm.html")),
    ("ask_page", include_str!("../../../web/templates/ask_page.html")),
    ("avatar", include_str!("../../../web/templates/avatar.html")),
    ("barre_alertes", include_str!("../../../web/templates/barre_alertes.html")),
    ("barre_evenements", include_str!("../../../web/templates/barre_evenements.html")),
    ("evcard", include_str!("../../../web/templates/evcard.html")),
    ("evcard_ligne", include_str!("../../../web/templates/evcard_ligne.html")),
    ("evenement_ligne", include_str!("../../../web/templates/evenement_ligne.html")),
    ("evenements_hist", include_str!("../../../web/templates/evenements_hist.html")),
    ("evenements", include_str!("../../../web/templates/evenements.html")),
    ("evenements_vide", include_str!("../../../web/templates/evenements_vide.html")),
    ("evrow", include_str!("../../../web/templates/evrow.html")),
    ("evrow_lien", include_str!("../../../web/templates/evrow_lien.html")),
    ("icone", include_str!("../../../web/templates/icone.html")),
    ("invest_form", include_str!("../../../web/templates/invest_form.html")),
    ("invest_quand", include_str!("../../../web/templates/invest_quand.html")),
    ("layout", include_str!("../../../web/templates/layout.html")),
    ("li", include_str!("../../../web/templates/li.html")),
    ("nav_item", include_str!("../../../web/templates/nav_item.html")),
    ("nav_sous_bloc", include_str!("../../../web/templates/nav_sous_bloc.html")),
    ("nav_sub", include_str!("../../../web/templates/nav_sub.html")),
    ("onglet", include_str!("../../../web/templates/onglet.html")),
    ("pager", include_str!("../../../web/templates/pager.html")),
    ("pager_page", include_str!("../../../web/templates/pager_page.html")),
    ("paragraphe", include_str!("../../../web/templates/paragraphe.html")),
    ("secours", include_str!("../../../web/templates/secours.html")),
    ("shell", include_str!("../../../web/templates/shell.html")),
    ("sourdine_ligne", include_str!("../../../web/templates/sourdine_ligne.html")),
    ("sourdines_table", include_str!("../../../web/templates/sourdines_table.html")),
    ("sourdines_vide", include_str!("../../../web/templates/sourdines_vide.html")),
    ("tip", include_str!("../../../web/templates/tip.html")),
];

/// Rend le gabarit `nom` : valeurs échappées, sauf les clés en `_html`. Un seul `\n` final (fin de fichier) est retiré.
pub fn gabarit(nom: &str, vars: &[(&str, &str)]) -> String {
    let Some((_, src)) = GABARITS.iter().find(|(n, _)| *n == nom) else { return String::new() };
    rendre(src.strip_suffix('\n').unwrap_or(src), vars)
}

/// `encodeURIComponent`.
pub fn encoder_composant(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            o.push(b as char);
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

/// `new URLSearchParams(texte)` : `+` est une espace, `%XX` décodé (UTF-8 avec remplacement), clés répétées conservées dans l'ordre.
pub fn url_search(texte: &str) -> Vec<(String, String)> {
    fn decoder(s: &str) -> String {
        let b = s.as_bytes();
        let mut o = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            match b[i] {
                b'+' => o.push(b' '),
                b'%' if b.get(i + 1..i + 3).is_some_and(|h| h.iter().all(u8::is_ascii_hexdigit)) => {
                    o.push(u8::from_str_radix(std::str::from_utf8(&b[i + 1..i + 3]).unwrap_or("0"), 16).unwrap_or(0));
                    i += 2;
                }
                c => o.push(c),
            }
            i += 1;
        }
        String::from_utf8_lossy(&o).into_owned()
    }
    texte
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (decoder(k), decoder(v))
        })
        .collect()
}

/// `windowMs` : `15m`, `6h`, `7d` en millisecondes ; tout autre texte est `None`.
pub fn fenetre_ms(w: &str) -> Option<i64> {
    let u = w.chars().last()?;
    let n: i64 = w[..w.len() - 1].parse().ok().filter(|_| w[..w.len() - 1].bytes().all(|b| b.is_ascii_digit()))?;
    if n <= 0 || n > 366 {
        return None;
    }
    Some(n * match u { 'm' => 60_000, 'h' => 3_600_000, 'd' => 86_400_000, _ => return None })
}

/// Contexte d'une page (`PageCtx` de l'ancien).
pub struct Page<'a> {
    pub db: &'a Db,
    pub cfg: &'a Config,
    pub lang: Lang,
    pub fz: &'a Fuseau,
    pub user: Option<String>,
    pub secours: bool,
    pub now: i64,
    pub query: Vec<(String, String)>,
}

impl Page<'_> {
    pub fn q(&self, k: &str) -> Option<&str> {
        self.query.iter().find(|(c, _)| c == k).map(|(_, v)| v.as_str())
    }
    pub fn base(&self) -> &str {
        &self.cfg.base_path
    }
    /// `t(lang, clé)` brut.
    pub fn t(&self, k: &str) -> String {
        t(self.lang, k, &[])
    }
    pub fn tv(&self, k: &str, vars: &[(&str, String)]) -> String {
        t(self.lang, k, vars)
    }
    /// `L(clé)` : traduit ET échappe.
    pub fn l(&self, k: &str) -> String {
        echapper(&self.t(k))
    }
    pub fn lv(&self, k: &str, vars: &[(&str, String)]) -> String {
        echapper(&self.tv(k, vars))
    }
    pub fn lignes(&self, sql: &str, p: &[Val]) -> Vec<Vec<Val>> {
        self.db.requete(sql, p).unwrap_or_default()
    }
    pub fn compte(&self, sql: &str, p: &[Val]) -> i64 {
        self.lignes(sql, p).first().and_then(|l| l.first()).and_then(Val::entier).unwrap_or(0)
    }
    pub fn heure(&self, ms: i64, avec_date: bool) -> String {
        texte::fmt_heure(self.lang, self.fz, ms, avec_date)
    }
    pub fn relatif(&self, ms: i64) -> String {
        texte::rel_temps(self.lang, self.fz, ms, self.now)
    }
    pub fn hotes(&self) -> HashMap<String, String> {
        self.lignes("SELECT id, name FROM hosts", &[]).iter().map(|l| (txt(&l[0]), txt(&l[1]))).collect()
    }
}

pub fn txt(v: &Val) -> String {
    match v {
        Val::Text(s) => s.clone(),
        Val::Int(n) => n.to_string(),
        Val::Real(f) => crate::jsjson::nombre(*f),
        _ => String::new(),
    }
}
pub fn ent(v: &Val) -> i64 {
    match v {
        Val::Int(n) => *n,
        Val::Real(f) => *f as i64,
        _ => 0,
    }
}

// ───────────────────────── logos ─────────────────────────
static LOGOS: OnceLock<HashMap<String, String>> = OnceLock::new();

/// `loadLogos` : `<assets>/app-tiles/*.png` puis `<assets>/stack-logos/*.png` (le second l'emporte). Un dossier absent = aucun logo.
pub fn charger_logos(dir: &str) -> usize {
    let mut m = HashMap::new();
    for sous in ["app-tiles", "stack-logos"] {
        if let Ok(rd) = std::fs::read_dir(format!("{dir}/{sous}")) {
            let mut noms: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
            noms.sort();
            for f in noms.iter().filter(|f| f.ends_with(".png")) {
                m.insert(f[..f.len() - 4].to_lowercase(), format!("{dir}/{sous}/{f}"));
            }
        }
    }
    let n = m.len();
    let _ = LOGOS.set(m);
    n
}

fn logo_fichier(cle: &str) -> Option<&'static String> {
    LOGOS.get().and_then(|m| m.get(cle))
}

/// `logoKey` : le nom exact, puis le plus long préfixe en tirets qui est un logo connu, puis le nom de l'image.
pub fn cle_logo(db: &Db, nom: &str) -> Option<String> {
    let l = LOGOS.get()?;
    let mut n = nom.to_lowercase();
    if let Some(i) = n.rfind(['-', '_']) {
        if i + 1 < n.len() && n[i + 1..].bytes().all(|b| b.is_ascii_digit()) {
            n.truncate(i);
        }
    }
    let parts: Vec<&str> = n.split(['-', '_', '.']).filter(|p| !p.is_empty()).collect();
    let mut cands = vec![n.clone()];
    for k in (1..parts.len()).rev() {
        cands.push(parts[..k].join("-"));
    }
    let img = db.requete("SELECT image FROM containers WHERE name=? LIMIT 1", &[Val::Text(nom.into())]).ok().and_then(|r| r.first().map(|l| txt(&l[0]))).filter(|s| !s.is_empty());
    if let Some(i) = img {
        let sans = i.split('@').next().unwrap_or("");
        cands.push(sans.split(':').next().unwrap_or("").rsplit('/').next().unwrap_or("").to_string());
    }
    cands.into_iter().find(|k| !k.is_empty() && l.contains_key(k))
}

pub fn initiales(nom: &str) -> String {
    let p: Vec<&str> = nom.trim().split(|c: char| c.is_whitespace() || "@._-".contains(c)).filter(|s| !s.is_empty()).collect();
    let a = p.first().and_then(|s| s.chars().next()).unwrap_or('?');
    let b = p.get(1).and_then(|s| s.chars().next());
    format!("{}{}", a, b.map(String::from).unwrap_or_default()).to_uppercase()
}

fn app_icone(p: &Page, nom: &str) -> String {
    match cle_logo(p.db, nom) {
        Some(k) => gabarit("app_img", &[("base_html", p.base()), ("key", &k), ("name", nom)]),
        None => gabarit("app_ini", &[("name", nom), ("ini", &initiales(nom))]),
    }
}

/// Jusqu'à trois icônes pour une liste de noms de conteneurs.
pub fn app_icones(p: &Page, noms: &[&str]) -> String {
    let mut uniq: Vec<&str> = Vec::new();
    for n in noms.iter().filter(|n| !n.is_empty()) {
        if !uniq.contains(n) {
            uniq.push(n);
        }
    }
    if uniq.is_empty() {
        return String::new();
    }
    let liste: String = uniq.iter().take(3).map(|n| app_icone(p, n)).collect();
    gabarit("apps", &[("liste_html", &liste)])
}

// ───────────────────────── socle de page ─────────────────────────
pub fn layout(p: &Page, actif: &str, titre: &str, corps: &str) -> String {
    let b = p.base();
    let on = |h: &str| if actif == h || (!h.is_empty() && actif.starts_with(h)) { "on" } else { "" };
    let f_tab = p.q("tab").unwrap_or("open").to_string();
    let f_span = p.q("w").and_then(fenetre_ms);
    let f_w = match (f_span, p.q("w")) {
        (Some(_), Some(w)) => format!("&w={}", encoder_composant(w)),
        _ => String::new(),
    };
    let findings_ouvert = actif == "/findings" || actif.starts_with("/findings/");
    let alertes_ouvert = actif.starts_with("/alerts");
    let integ_ouvert = actif == "/integrations";
    let chevron = ico("chevronRight", "ch");
    let item = |href: &str, cle: &str, icone: &str, extra: &str| {
        gabarit("nav_item", &[("on", on(href)), ("base_html", b), ("href_html", href), ("icone_html", &ico(icone, "")), ("label", &p.t(cle)), ("extra_html", extra)])
    };
    let sous = |href: &str, cle: &str, n: Option<i64>, actif: bool| {
        gabarit("nav_sub", &[("on", if actif { "on" } else { "" }), ("base_html", b), ("href_html", href), ("label", &p.t(cle)), ("n", &n.map(|n| format!(" {n}")).unwrap_or_default())])
    };
    let compte = |w: &str| {
        let (cond, args) = match f_span {
            Some(s) => (format!("{w} AND updated>=?"), vec![Val::Int(p.now - s)]),
            None => (w.to_string(), vec![]),
        };
        p.compte(&format!("SELECT count(*) n FROM findings WHERE {cond}"), &args)
    };
    let sub_findings = if findings_ouvert {
        let n_open = compte("status IN ('open','ongoing') AND ignored=0");
        let n_all = compte("1=1");
        let n_res = compte("status='resolved'");
        let n_ign = compte("ignored=1");
        let liens = [
            sous(&format!("/findings?tab=open{f_w}"), "needsAttention", Some(n_open), f_tab == "open"),
            sous(&format!("/findings?tab=all{f_w}"), "all", Some(n_all), f_tab == "all"),
            sous(&format!("/findings?tab=resolved{f_w}"), "resolved", Some(n_res), f_tab == "resolved"),
            sous(&format!("/findings?tab=ignored{f_w}"), "ignored", Some(n_ign), f_tab == "ignored"),
        ]
        .concat();
        gabarit("nav_sous_bloc", &[("liens_html", &liens)])
    } else {
        String::new()
    };
    let sub_alerts = if alertes_ouvert {
        let liens = [sous("/alerts", "alerts", None, actif == "/alerts"), sous("/alerts/events", "events", None, actif == "/alerts/events"), sous("/alerts/muted", "muted", None, actif == "/alerts/muted")].concat();
        gabarit("nav_sous_bloc", &[("liens_html", &liens)])
    } else {
        String::new()
    };
    let tab = p.q("tab");
    let sub_integ = if integ_ouvert {
        let liens = [
            sous("/integrations", "notifications", None, tab.unwrap_or("notifications") == "notifications"),
            sous("/integrations?tab=chat", "chat", None, tab == Some("chat")),
            sous("/integrations?tab=mcp", "mcp", None, tab == Some("mcp")),
        ]
        .concat();
        gabarit("nav_sous_bloc", &[("liens_html", &liens)])
    } else {
        String::new()
    };
    let inst = p.cfg.instance_nom.as_str();
    let avatar = p.user.as_deref().map(|u| gabarit("avatar", &[("base_html", b), ("user", u), ("sign_out", &p.t("signOut")), ("initiales", &initiales(u))])).unwrap_or_default();
    let secours = if p.secours { gabarit("secours", &[]) } else { String::new() };
    let shell = gabarit(
        "shell",
        &[
            ("logo_html", &ico("cloud", "logo")),
            ("brand", &p.t("brand")),
            ("self_hosted", &p.t("selfHosted")),
            ("server_html", &ico("server", "")),
            ("inst_label", inst),
            ("chevron_down_html", &ico("chevronDown", "")),
            ("boxes_html", &ico("boxes", "")),
            ("viewer", &p.t("viewer")),
            ("nav_overview_html", &item("", "overview", "house", "")),
            ("nav_findings_html", &item("/findings", "findings", "bell", &chevron)),
            ("sub_findings_html", &sub_findings),
            ("nav_updates_html", &item("/updates", "updates", "refresh", "")),
            ("nav_alerts_html", &item("/alerts", "alerts", "bell", &chevron)),
            ("sub_alerts_html", &sub_alerts),
            ("nav_logs_html", &item("/logs", "logs", "terminal", "")),
            ("nav_metrics_html", &item("/metrics", "metrics", "chart", "")),
            ("nav_instances_html", &item("/instances", "instances", "server", &chevron)),
            ("nav_integrations_html", &item("/integrations", "integrations", "puzzle", &chevron)),
            ("sub_integ_html", &sub_integ),
            ("base_html", b),
            ("search_html", &ico("search", "")),
            ("search_ask", &p.t("searchAsk")),
            ("q", p.q("q").unwrap_or("")),
            ("kbd_html", &ico("kbd", "")),
            ("notifications", &p.t("notifications")),
            ("bell_html", &ico("bell", "")),
            ("cloud_html", &ico("cloud", "")),
            ("viewer_settings", &p.t("viewerSettings")),
            ("cog_html", &ico("cog", "")),
            ("ask_about", &p.t("askAbout")),
            ("sparkles_html", &ico("sparkles", "")),
            ("lang_autre", if p.lang == Lang::Fr { "English" } else { "Français" }),
            ("lang_maj", &p.lang.code().to_uppercase()),
            ("theme", &p.t("theme")),
            ("sun_html", &ico("sun", "")),
            ("avatar_html", &avatar),
            ("secours_html", &secours),
            ("corps_html", corps),
        ],
    );
    gabarit(
        "layout",
        &[("lang", p.lang.code()), ("titre", &format!("{titre}")), ("base", b), ("dict_html", "{\"fr\":{},\"en\":{}}"), ("umami_site", ""), ("shell_html", &shell)],
    )
}

// ───────────────────────── routage ─────────────────────────

/// Ce dont le routage a besoin (`cfg`, état partagé, fuseau, horloge, journal) et le mode d'authentification de l'interface.
pub struct Env<'a> {
    pub cfg: &'a Config,
    pub etat: &'a crate::webhook::Etat,
    pub fz: &'a Fuseau,
    pub now: i64,
    pub log: &'a dyn Fn(&str),
    /// `UI_AUTH=none`.
    pub sans_auth: bool,
    /// `TRUST_USER_HEADER` (nom d'en-tête, déjà en minuscules).
    pub en_tete_confiance: Option<String>,
}

/// `None` quand le chemin n'est pas dans l'interface (l'appelant rend 404).
pub fn servir(env: &Env, r: &Requete) -> Option<Reponse> {
    let base = env.cfg.base_path.as_str();
    let chemin = r.chemin.as_str();
    let dans_ui = chemin == base || chemin.starts_with(&format!("{base}/")) || (base.is_empty() && !chemin.starts_with("/hooks"));
    if !dans_ui {
        return None;
    }
    let reste = &chemin[base.len()..];
    let sub = reste.strip_suffix('/').unwrap_or(reste);
    // Authentification : OIDC arrive avec U6 (écart 39) ; ici l'en-tête d'un proxy de confiance, ou `UI_AUTH=none`.
    let user = if let Some(h) = &env.en_tete_confiance {
        match r.entete(h) {
            Some(u) if !u.is_empty() => Some(u.to_string()),
            _ => return Some(Reponse::texte(401, "unauthorized")),
        }
    } else if !env.sans_auth {
        return Some(Reponse::texte(403, "UI disabled: set OIDC_ISSUER (recommended), TRUST_USER_HEADER, or UI_AUTH=none."));
    } else {
        None
    };
    let lang = texte::choisir_langue(r.entete("cookie"), r.entete("accept-language"));
    if r.methode == "POST" {
        if r.corps.len() > 32_000 {
            (env.log)(&format!("error POST {chemin}: body too large"));
            return Some(Reponse::texte(500, "internal error"));
        }
        let form = url_search(&String::from_utf8_lossy(&r.corps));
        return Some(actions::poster(env, lang, user, false, sub, &form));
    }
    if r.methode != "GET" {
        return Some(Reponse::texte(405, "method not allowed"));
    }
    if let Some(cle) = sub.strip_prefix("/logo/") {
        let valide = !cle.is_empty() && cle.len() <= 80 && cle.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b));
        return Some(match valide.then(|| logo_fichier(cle)).flatten().and_then(|f| std::fs::read(f).ok()) {
            Some(corps) => Reponse {
                code: 200,
                entetes: vec![("Content-Type".into(), "image/png".into()), ("Cache-Control".into(), "private, max-age=86400".into()), ("X-Content-Type-Options".into(), "nosniff".into())],
                corps,
            },
            None => Reponse::texte(404, "not found"),
        });
    }
    if sub == "/integrations/chat" {
        return Some(actions::voir_autre(&format!("{base}/integrations?tab=chat")));
    }
    if sub == "/settings" || sub == "/link" || sub.starts_with("/integrations/") {
        return Some(actions::voir_autre(&format!("{base}/integrations")));
    }
    let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
    let page = Page { db: &db, cfg: env.cfg, lang, fz: env.fz, user, secours: false, now: env.now, query: url_search(&r.requete) };
    let html = match sub {
        "/alerts" => Some(alertes::page_alertes(&page, "alerts")),
        "/alerts/events" => Some(alertes::page_alertes(&page, "events")),
        "/alerts/muted" => Some(alertes::page_alertes(&page, "muted")),
        "/ask" => Some(alertes::page_ask(&page, None, None)),
        s => {
            let id = s.strip_prefix("/alerts/").filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            id.map(|n| alertes::page_detail(&page, n.parse::<f64>().map_or(i64::MAX, |f| f as i64), None, None))
        }
    };
    html.map(actions::html_ok)
}
