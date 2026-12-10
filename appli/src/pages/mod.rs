//! Interface web (`src/web/ui.ts` + routage de `src/index.ts`) : pages rendues côté serveur à partir de gabarits en FICHIERS
//! (`web/templates/*.html`, règle 13), chaînes et icônes en fichiers de données (`web/data/*.tsv`). Aucun CSS ni JS dans le code.
//! U5a : routage, en-têtes, redirections, `/ask`, les trois onglets `/alerts*`, le détail d'une alerte et ses actions POST.

mod actions;
mod alertes;
pub mod extensions;
pub mod journaux;
mod logs;
mod trouvailles;
mod graphes;
mod integrations;
mod synthese;
#[cfg(test)]
mod oracle;
pub mod texte;

use crate::config::Config;
use crate::http::{Reponse, Requete};
use crate::store::{Db, Val};
use crate::tz::Fuseau;
use crate::ui::{echapper, rendre};
use std::collections::HashMap;
use texte::{ico, t, Lang};

// Registre des gabarits : un fichier réel par nom, embarqué à la compilation (`web/templates/<nom>.html`).
const GABARITS: &[(&str, &str)] = &[
    ("a_corriger_vide", include_str!("../../../web/templates/a_corriger_vide.html")),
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
    ("arrive_ligne", include_str!("../../../web/templates/arrive_ligne.html")),
    ("arrive_plus", include_str!("../../../web/templates/arrive_plus.html")),
    ("arrive_vide", include_str!("../../../web/templates/arrive_vide.html")),
    ("ask_page", include_str!("../../../web/templates/ask_page.html")),
    ("askbox", include_str!("../../../web/templates/askbox.html")),
    ("askbox_form", include_str!("../../../web/templates/askbox_form.html")),
    ("askbox_notice", include_str!("../../../web/templates/askbox_notice.html")),
    ("askbox_reponse", include_str!("../../../web/templates/askbox_reponse.html")),
    ("askbox_sans_llm", include_str!("../../../web/templates/askbox_sans_llm.html")),
    ("auth_secours", include_str!("../../../web/templates/auth_secours.html")),
    ("auth_secours_erreur", include_str!("../../../web/templates/auth_secours_erreur.html")),
    ("avatar", include_str!("../../../web/templates/avatar.html")),
    ("badge_nouveau", include_str!("../../../web/templates/badge_nouveau.html")),
    ("barre_alertes", include_str!("../../../web/templates/barre_alertes.html")),
    ("barre_evenements", include_str!("../../../web/templates/barre_evenements.html")),
    ("detail_chip_alertes", include_str!("../../../web/templates/detail_chip_alertes.html")),
    ("detail_evenement", include_str!("../../../web/templates/detail_evenement.html")),
    ("detail_evstrip", include_str!("../../../web/templates/detail_evstrip.html")),
    ("detail_marque", include_str!("../../../web/templates/detail_marque.html")),
    ("detail_metrique", include_str!("../../../web/templates/detail_metrique.html")),
    ("detail_tire", include_str!("../../../web/templates/detail_tire.html")),
    ("evcard", include_str!("../../../web/templates/evcard.html")),
    ("evcard_ligne", include_str!("../../../web/templates/evcard_ligne.html")),
    ("evenement_ligne", include_str!("../../../web/templates/evenement_ligne.html")),
    ("evenements", include_str!("../../../web/templates/evenements.html")),
    ("evenements_hist", include_str!("../../../web/templates/evenements_hist.html")),
    ("evenements_vide", include_str!("../../../web/templates/evenements_vide.html")),
    ("evrow", include_str!("../../../web/templates/evrow.html")),
    ("evrow_lien", include_str!("../../../web/templates/evrow_lien.html")),
    ("graphe_barre", include_str!("../../../web/templates/graphe_barre.html")),
    ("graphe_fenetre", include_str!("../../../web/templates/graphe_fenetre.html")),
    ("graphe_hit", include_str!("../../../web/templates/graphe_hit.html")),
    ("graphe_jour", include_str!("../../../web/templates/graphe_jour.html")),
    ("graphe_legende", include_str!("../../../web/templates/graphe_legende.html")),
    ("graphe_pin", include_str!("../../../web/templates/graphe_pin.html")),
    ("graphe_tick", include_str!("../../../web/templates/graphe_tick.html")),
    ("graphique", include_str!("../../../web/templates/graphique.html")),
    ("graphique_hit", include_str!("../../../web/templates/graphique_hit.html")),
    ("graphique_hits", include_str!("../../../web/templates/graphique_hits.html")),
    ("graphique_lab", include_str!("../../../web/templates/graphique_lab.html")),
    ("graphique_marque", include_str!("../../../web/templates/graphique_marque.html")),
    ("graphique_pic", include_str!("../../../web/templates/graphique_pic.html")),
    ("graphique_tick", include_str!("../../../web/templates/graphique_tick.html")),
    ("graphique_vide", include_str!("../../../web/templates/graphique_vide.html")),
    ("hote_inconnu", include_str!("../../../web/templates/hote_inconnu.html")),
    ("hote_retour", include_str!("../../../web/templates/hote_retour.html")),
    ("icone", include_str!("../../../web/templates/icone.html")),
    ("instance_carte", include_str!("../../../web/templates/instance_carte.html")),
    ("instance_hote", include_str!("../../../web/templates/instance_hote.html")),
    ("instances_page", include_str!("../../../web/templates/instances_page.html")),
    ("integ_appel_aucun", include_str!("../../../web/templates/integ_appel_aucun.html")),
    ("integ_appel_ligne", include_str!("../../../web/templates/integ_appel_ligne.html")),
    ("integ_chat_carte", include_str!("../../../web/templates/integ_chat_carte.html")),
    ("integ_chat_sans", include_str!("../../../web/templates/integ_chat_sans.html")),
    ("integ_chat_via", include_str!("../../../web/templates/integ_chat_via.html")),
    ("integ_jeton_aucun", include_str!("../../../web/templates/integ_jeton_aucun.html")),
    ("integ_jeton_erreur", include_str!("../../../web/templates/integ_jeton_erreur.html")),
    ("integ_jeton_frais", include_str!("../../../web/templates/integ_jeton_frais.html")),
    ("integ_jeton_ligne", include_str!("../../../web/templates/integ_jeton_ligne.html")),
    ("integ_litellm", include_str!("../../../web/templates/integ_litellm.html")),
    ("integ_mcp", include_str!("../../../web/templates/integ_mcp.html")),
    ("integ_mute_actif", include_str!("../../../web/templates/integ_mute_actif.html")),
    ("integ_mute_choix", include_str!("../../../web/templates/integ_mute_choix.html")),
    ("integ_notif", include_str!("../../../web/templates/integ_notif.html")),
    ("integ_outil", include_str!("../../../web/templates/integ_outil.html")),
    ("integ_outil_famille", include_str!("../../../web/templates/integ_outil_famille.html")),
    ("integ_outil_live", include_str!("../../../web/templates/integ_outil_live.html")),
    ("integ_outil_params", include_str!("../../../web/templates/integ_outil_params.html")),
    ("integ_outil_sans", include_str!("../../../web/templates/integ_outil_sans.html")),
    ("integ_outils", include_str!("../../../web/templates/integ_outils.html")),
    ("integ_page", include_str!("../../../web/templates/integ_page.html")),
    ("integ_param", include_str!("../../../web/templates/integ_param.html")),
    ("invest_form", include_str!("../../../web/templates/invest_form.html")),
    ("invest_quand", include_str!("../../../web/templates/invest_quand.html")),
    ("layout", include_str!("../../../web/templates/layout.html")),
    ("li", include_str!("../../../web/templates/li.html")),
    ("logs_barre", include_str!("../../../web/templates/logs_barre.html")),
    ("logs_cache", include_str!("../../../web/templates/logs_cache.html")),
    ("logs_hist", include_str!("../../../web/templates/logs_hist.html")),
    ("logs_ligne", include_str!("../../../web/templates/logs_ligne.html")),
    ("logs_marque", include_str!("../../../web/templates/logs_marque.html")),
    ("logs_option", include_str!("../../../web/templates/logs_option.html")),
    ("logs_page", include_str!("../../../web/templates/logs_page.html")),
    ("logs_paragraphe", include_str!("../../../web/templates/logs_paragraphe.html")),
    ("logs_part", include_str!("../../../web/templates/logs_part.html")),
    ("logs_pilule", include_str!("../../../web/templates/logs_pilule.html")),
    ("logs_table", include_str!("../../../web/templates/logs_table.html")),
    ("logs_zoom", include_str!("../../../web/templates/logs_zoom.html")),
    ("metrique_arret", include_str!("../../../web/templates/metrique_arret.html")),
    ("metrique_carte", include_str!("../../../web/templates/metrique_carte.html")),
    ("metriques_hote", include_str!("../../../web/templates/metriques_hote.html")),
    ("metriques_page", include_str!("../../../web/templates/metriques_page.html")),
    ("metriques_vide", include_str!("../../../web/templates/metriques_vide.html")),
    ("nav_item", include_str!("../../../web/templates/nav_item.html")),
    ("nav_sous_bloc", include_str!("../../../web/templates/nav_sous_bloc.html")),
    ("nav_sub", include_str!("../../../web/templates/nav_sub.html")),
    ("onglet", include_str!("../../../web/templates/onglet.html")),
    ("option", include_str!("../../../web/templates/option.html")),
    ("option_sel_avant", include_str!("../../../web/templates/option_sel_avant.html")),
    ("pager", include_str!("../../../web/templates/pager.html")),
    ("pager_page", include_str!("../../../web/templates/pager_page.html")),
    ("paragraphe", include_str!("../../../web/templates/paragraphe.html")),
    ("refresh_meta", include_str!("../../../web/templates/refresh_meta.html")),
    ("secours", include_str!("../../../web/templates/secours.html")),
    ("shell", include_str!("../../../web/templates/shell.html")),
    ("sourdine_ligne", include_str!("../../../web/templates/sourdine_ligne.html")),
    ("sourdines_table", include_str!("../../../web/templates/sourdines_table.html")),
    ("sourdines_vide", include_str!("../../../web/templates/sourdines_vide.html")),
    ("spark_hit", include_str!("../../../web/templates/spark_hit.html")),
    ("spark_hits", include_str!("../../../web/templates/spark_hits.html")),
    ("spark_svg", include_str!("../../../web/templates/spark_svg.html")),
    ("spark_vide", include_str!("../../../web/templates/spark_vide.html")),
    ("tip", include_str!("../../../web/templates/tip.html")),
    ("tip_x", include_str!("../../../web/templates/tip_x.html")),
    ("tip_y", include_str!("../../../web/templates/tip_y.html")),
    ("top_ligne", include_str!("../../../web/templates/top_ligne.html")),
    ("trouvaille_dernier", include_str!("../../../web/templates/trouvaille_dernier.html")),
    ("trouvaille_fix", include_str!("../../../web/templates/trouvaille_fix.html")),
    ("trouvaille_ligne", include_str!("../../../web/templates/trouvaille_ligne.html")),
    ("trouvaille_why", include_str!("../../../web/templates/trouvaille_why.html")),
    ("trouvailles_detail", include_str!("../../../web/templates/trouvailles_detail.html")),
    ("trouvailles_groupe", include_str!("../../../web/templates/trouvailles_groupe.html")),
    ("trouvailles_hote", include_str!("../../../web/templates/trouvailles_hote.html")),
    ("trouvailles_ignorees_vide", include_str!("../../../web/templates/trouvailles_ignorees_vide.html")),
    ("ext_preuve", include_str!("../../../web/templates/ext_preuve.svg")),
    ("ext_page", include_str!("../../../web/templates/ext_page.html")),
    ("ext_section", include_str!("../../../web/templates/ext_section.html")),
    ("ext_ligne", include_str!("../../../web/templates/ext_ligne.html")),
    ("trouvailles_inconnue", include_str!("../../../web/templates/trouvailles_inconnue.html")),
    ("trouvailles_ligne_groupe", include_str!("../../../web/templates/trouvailles_ligne_groupe.html")),
    ("trouvailles_ligne_preuve", include_str!("../../../web/templates/trouvailles_ligne_preuve.html")),
    ("trouvailles_onglet", include_str!("../../../web/templates/trouvailles_onglet.html")),
    ("trouvailles_page", include_str!("../../../web/templates/trouvailles_page.html")),
    ("trouvailles_pilule", include_str!("../../../web/templates/trouvailles_pilule.html")),
    ("trouvailles_pourquoi", include_str!("../../../web/templates/trouvailles_pourquoi.html")),
    ("trouvailles_preuves", include_str!("../../../web/templates/trouvailles_preuves.html")),
    ("trouvailles_repose", include_str!("../../../web/templates/trouvailles_repose.html")),
    ("trouvailles_rien", include_str!("../../../web/templates/trouvailles_rien.html")),
    ("trouvailles_verif", include_str!("../../../web/templates/trouvailles_verif.html")),
    ("trouvailles_vif", include_str!("../../../web/templates/trouvailles_vif.html")),
    ("updates_ligne", include_str!("../../../web/templates/updates_ligne.html")),
    ("updates_page", include_str!("../../../web/templates/updates_page.html")),
    ("updates_table", include_str!("../../../web/templates/updates_table.html")),
    ("updates_vide", include_str!("../../../web/templates/updates_vide.html")),
    ("vue_ensemble", include_str!("../../../web/templates/vue_ensemble.html")),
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

/// `decodeURIComponent` ; `None` quand la séquence est mal formée (l'ancien lève, la requête finit en 500).
pub fn decoder_uri(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut o = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = b.get(i + 1..i + 3).filter(|h| h.iter().all(u8::is_ascii_hexdigit))?;
            o.push(u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok()?);
            i += 3;
        } else {
            o.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(o).ok()
}

fn erreur_interne(env: &Env, chemin: &str) -> Reponse {
    (env.log)(&format!("error GET {chemin}: URI malformed"));
    Reponse::texte(500, "internal error")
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
    pub logos: &'a Logos,
    pub user: Option<String>,
    pub secours: bool,
    pub now: i64,
    pub query: Vec<(String, String)>,
    /// `refreshSec` : rechargement automatique de la page (0 = aucun).
    pub rafraichir: std::cell::Cell<i64>,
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
pub type Logos = HashMap<String, String>;

/// `loadLogos` : `<assets>/app-tiles/*.png` puis `<assets>/stack-logos/*.png` (le second l'emporte). Un dossier absent = aucun logo.
pub fn charger_logos(dir: &str) -> Logos {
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
    m
}

/// `logoKey` : le nom exact, puis le plus long préfixe en tirets qui est un logo connu, puis le nom de l'image.
pub fn cle_logo(l: &Logos, db: &Db, nom: &str) -> Option<String> {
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
    match cle_logo(p.logos, p.db, nom) {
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
/// Écart 64 : bloc de menu vers les pages `/ext/*` (U7c), posé seulement quand `EXT_MENU=1` ; vide sinon (le gabarit de l'ancien reste identique à l'octet).
fn menu_ext(p: &Page, actif: &str) -> String {
    if !p.cfg.ext_menu {
        return String::new();
    }
    let fr = p.lang == Lang::Fr;
    let lib = |f: &'static str, e: &'static str| if fr { f } else { e };
    let mut s = String::from("<hr>");
    for (href, icone, f, e) in [
        ("/ext/ongoing", "bell", "Toujours en cours", "Still ongoing"),
        ("/ext/changes", "refresh", "Qu'est-ce qui a changé", "What changed"),
        ("/ext/containers", "boxes", "État des conteneurs", "Container status"),
        ("/ext/recurrence", "chart", "Récurrence", "Recurrence"),
        ("/ext/baseline", "terminal", "Référence", "Baseline"),
    ] {
        let on = if actif.starts_with(href) { "on" } else { "" };
        s.push_str(&gabarit("nav_item", &[("on", on), ("base_html", p.base()), ("href_html", href), ("icone_html", &ico(icone, "")), ("label", lib(f, e)), ("extra_html", "")]));
    }
    s
}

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
            ("sub_integ_html", &format!("{sub_integ}{}", menu_ext(p, actif))),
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
            ("lang_autre", if p.lang == Lang::En { "Français" } else { "English" }),
            ("lang_vers", if p.lang == Lang::En { "fr" } else { "en" }),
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
        &[("lang", p.lang.code()), ("titre", titre), ("base", b), ("dict_html", "{\"fr\":{},\"en\":{}}"), ("umami_site", ""), ("shell_html", &shell), ("refresh_html", &(if p.rafraichir.get() > 0 { gabarit("refresh_meta", &[("n", &p.rafraichir.get().clamp(5, 60).to_string())]) } else { String::new() }))],
    )
}

// ───────────────────────── routage ─────────────────────────

/// Ce dont le routage a besoin (`cfg`, état partagé, fuseau, horloge, journal) et le mode d'authentification de l'interface.
pub struct Env<'a> {
    pub cfg: &'a Config,
    pub etat: &'a crate::webhook::Etat,
    pub fz: &'a Fuseau,
    pub logos: &'a Logos,
    pub now: i64,
    /// Horloge courante (ms) ; `None` : `now` (tests, oracle : l'ancien tournait sous une horloge figée, `ms` y vaut 0).
    pub horloge: Option<&'a dyn Fn() -> i64>,
    pub log: &'a dyn Fn(&str),
    /// Client Dozzle (lecture des journaux en direct) ; `None` : aucune lecture.
    pub dz: Option<&'a std::sync::Mutex<crate::source::dozzle::Dozzle>>,
    /// Le serveur MCP (outils appelés par les pages, `callTool` de l'ancien) ; `None` : aucun.
    pub mcp: Option<&'a crate::mcp::Mcp>,
    /// `UI_AUTH=none`.
    pub sans_auth: bool,
    /// `TRUST_USER_HEADER` (nom d'en-tête, déjà en minuscules).
    pub en_tete_confiance: Option<String>,
    /// La porte OIDC (U6) quand `OIDC_ISSUER` est posée : elle passe avant les deux réglages ci-dessus.
    pub porte: Option<&'a crate::auth::Porte>,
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
    // Authentification de l'interface : OIDC (porte, écart 39 fermé en U6), sinon l'en-tête d'un proxy de confiance, sinon `UI_AUTH=none`.
    // L'acteur (`actor` de l'ancien) alimente le `user=` du journal d'accès.
    let mut secours = false;
    let user = if let Some(porte) = env.porte {
        if sub.starts_with("/auth/") {
            let rep = porte.traiter(r, sub, env.now, env.log).unwrap_or_else(|| Ok(Reponse::texte(404, "not found")));
            return Some(rep.unwrap_or_else(|e| {
                (env.log)(&format!("error {} {chemin}: {e}", r.methode));
                Reponse::texte(500, "internal error")
            }));
        }
        let Some(u) = porte.utilisateur(r, env.now) else {
            let retour = if r.requete.is_empty() { chemin.to_string() } else { format!("{chemin}?{}", r.requete) };
            let mut rep = actions::voir_autre(&format!("{base}/auth/login?next={}", encoder_composant(&retour)));
            rep.code = 302;
            return Some(rep);
        };
        secours = u.secours;
        crate::auth::poser_acteur(Some(u.nom.clone()));
        Some(u.nom)
    } else if let Some(h) = &env.en_tete_confiance {
        match r.entete(h) {
            Some(u) if !u.is_empty() => {
                crate::auth::poser_acteur(Some(u.to_string()));
                Some(u.to_string())
            }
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
        return Some(actions::poster(env, lang, user, secours, sub, &form));
    }
    if r.methode != "GET" {
        return Some(Reponse::texte(405, "method not allowed"));
    }
    if let Some(id) = trouvailles::est_detail(sub) {
        return Some(trouvailles::servir_detail(env, r, lang, user, secours, id));
    }
    if sub == "/lang" {
        return Some(actions::changer_langue(base, r));
    }
    if let Some(cle) = sub.strip_prefix("/logo/") {
        let valide = !cle.is_empty() && cle.len() <= 80 && cle.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"._-".contains(&b));
        return Some(match valide.then(|| env.logos.get(cle)).flatten().and_then(|f| std::fs::read(f).ok()) {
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
    if sub == "/logs" {
        return Some(logs::servir_logs(env, r, lang, user, secours));
    }
    if sub.starts_with("/ext/proof/") {
        return extensions::preuve(env, sub, &r.requete);
    }
    // `/instances` lit la version de Dozzle AVANT de prendre la base (appel réseau).
    let version = if sub == "/instances" { synthese::version_dozzle(env.dz, env.now) } else { None };
    let db = env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
    let page = Page { db: &db, cfg: env.cfg, lang, fz: env.fz, logos: env.logos, user, secours, now: env.now, query: url_search(&r.requete), rafraichir: std::cell::Cell::new(0) };
    let html = match sub {
        "/alerts" => Some(alertes::page_alertes(&page, "alerts")),
        "/alerts/events" => Some(alertes::page_alertes(&page, "events")),
        "/alerts/muted" => Some(alertes::page_alertes(&page, "muted")),
        "/ask" => Some(alertes::page_ask(&page, None, None)),
        "" => Some(synthese::page_vue_ensemble(&page)),
        "/metrics" => Some(synthese::page_metriques(&page)),
        s if s.strip_prefix("/metrics/host/").is_some_and(|h| !h.is_empty() && !h.contains('/')) => match decoder_uri(&s["/metrics/host/".len()..]) {
            Some(h) => Some(synthese::page_hote(&page, &h)),
            None => return Some(erreur_interne(env, chemin)),
        },
        s if synthese::cible_metrique(s).is_some() => match synthese::cible_metrique(s) {
            Some(Some((i, h, n))) => Some(synthese::page_detail_metrique(&page, &i, &h, &n, None, None)),
            _ => return Some(erreur_interne(env, chemin)),
        },
        "/findings" => Some(trouvailles::page_trouvailles(&page)),
        "/integrations" => Some(integrations::page(&page)),
        "/instances" => Some(synthese::page_instances(&page, version.as_deref())),
        "/updates" => Some(synthese::page_updates(&page)),
        "/ext/ongoing" => Some(extensions::page_en_cours(&page)),
        "/ext/changes" => Some(extensions::page_changements(&page)),
        "/ext/containers" => Some(extensions::page_conteneurs(&page)),
        "/ext/recurrence" => Some(extensions::page_recurrence(&page)),
        "/ext/baseline" => Some(extensions::page_reference(&page)),
        s => {
            let id = s.strip_prefix("/alerts/").filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            id.map(|n| alertes::page_detail(&page, n.parse::<f64>().map_or(i64::MAX, |f| f as i64), None, None))
        }
    };
    html.map(actions::html_ok)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::alerts::Options;
    use crate::store::open_db;
    use std::sync::Mutex;

    fn etat() -> crate::webhook::Etat {
        crate::webhook::Etat { db: Mutex::new(open_db(":memory:").unwrap_or_else(|e| panic!("{e}"))), secret: None, instance: "main".into(), options: Options::default(), envoi: Box::new(|_| {}) }
    }
    fn cfg() -> Config {
        Config::depuis(&|k| (k == "DOZZLE_URL").then(|| "http://d".to_string())).unwrap_or_else(|e| panic!("{e}"))
    }
    fn get(chemin: &str, requete: &str) -> Requete {
        Requete { methode: "GET".into(), chemin: chemin.into(), requete: requete.into(), entetes: vec![], corps: vec![] }
    }
    fn en_tete<'a>(r: &'a Reponse, nom: &str) -> Option<&'a str> {
        r.entetes.iter().find(|(k, _)| k.eq_ignore_ascii_case(nom)).map(|(_, v)| v.as_str())
    }
    fn corps(r: &Reponse) -> String {
        String::from_utf8_lossy(&r.corps).to_string()
    }

    #[test]
    fn parametres_de_formulaire_comme_urlsearchparams() {
        assert_eq!(url_search("a=1&b=%C3%A9+x&a=2&c&=v"), vec![("a".into(), "1".into()), ("b".into(), "é x".into()), ("a".into(), "2".into()), ("c".into(), "".into()), ("".into(), "v".into())]);
        assert_eq!(url_search("x=%zz%4"), vec![("x".into(), "%zz%4".into())]);
    }

    #[test]
    fn fenetres_et_initiales() {
        assert_eq!(fenetre_ms("15m"), Some(900_000));
        assert_eq!(fenetre_ms("7d"), Some(604_800_000));
        for mauvais in ["", "m", "0d", "367d", "5x", "1.5h", "-1h", "+3h", " 3h"] {
            assert_eq!(fenetre_ms(mauvais), None, "{mauvais:?}");
        }
        assert_eq!((initiales("web-1").as_str(), initiales("a").as_str(), initiales("").as_str(), initiales("ünï_x").as_str()), ("W1", "A", "?", "ÜX"));
    }

    #[test]
    fn l_interface_exige_une_authentification_declaree() {
        let (c, e) = (cfg(), etat());
        let fz = Fuseau::utc();
        let logos = Logos::new();
        let env = |sans_auth, en_tete: Option<&str>| Env { cfg: &c, etat: &e, fz: &fz, logos: &logos, now: 0, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth, porte: None, en_tete_confiance: en_tete.map(String::from) };
        let r = get("/reporting/alerts", "");
        assert_eq!(servir(&env(false, None), &r).map(|x| x.code), Some(403));
        assert_eq!(servir(&env(false, Some("x-user")), &r).map(|x| x.code), Some(401));
        let mut avec = get("/reporting/alerts", "");
        avec.entetes.push(("X-User".into(), "fred".into()));
        let ok = servir(&env(false, Some("x-user")), &avec).unwrap_or_else(|| panic!("hors interface"));
        assert!(ok.code == 200 && corps(&ok).contains(r#"class="avatar""#) && corps(&ok).contains(">F</a>"));
        assert_eq!(servir(&env(true, None), &r).map(|x| x.code), Some(200));
    }

    #[test]
    fn un_corps_de_formulaire_trop_gros_rend_500() {
        let (c, e) = (cfg(), etat());
        let fz = Fuseau::utc();
        let env = Env { cfg: &c, etat: &e, fz: &fz, logos: &Logos::new(), now: 0, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth: true, porte: None, en_tete_confiance: None };
        let mut r = get("/reporting/alerts/1", "");
        r.methode = "POST".into();
        r.corps = vec![b'a'; 32_001];
        assert_eq!(servir(&env, &r).map(|x| (x.code, corps(&x))), Some((500, "internal error".to_string())));
        r.corps = vec![b'a'; 32_000];
        assert_eq!(servir(&env, &r).map(|x| x.code), Some(405));
    }

    // Lignes d'événements : l'oracle de l'unité 5a n'en sème pas (faux Dozzle sans flux) ; ce test ne vaut QUE ce qu'il affirme — la lecture du code de l'ancien.
    /// La branche « hors ligne » de `/instances` (Dozzle muet) : l'oracle ne l'atteint pas, le faux Dozzle répond toujours.
    #[test]
    fn instances_hors_ligne_quand_dozzle_ne_repond_pas() {
        let (c, e) = (cfg(), etat());
        let fz = Fuseau::utc();
        let logos = Logos::new();
        let env = Env { cfg: &c, etat: &e, fz: &fz, logos: &logos, now: 500_000, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth: true, porte: None, en_tete_confiance: None };
        let page = servir(&env, &get("/reporting/instances", "")).map(|x| corps(&x)).unwrap_or_default();
        assert!(page.contains("chip err\">Offline</span>"), "{page}");
        assert!(!page.contains("chip ok"));
    }

    #[test]
    fn l_onglet_evenements_rend_les_lignes_de_la_base() {
        let (c, e) = (cfg(), etat());
        let fz = Fuseau::utc();
        {
            let db = e.db.lock().unwrap_or_else(|p| p.into_inner());
            for (ts, nom, niveau, detail) in [(100_000, "die", "error", r#"{"exitCode":"137"}"#), (200_000, "kill", "warning", "pas du json"), (300_000, "start", "info", "{}"), (400_000, "oom", "error", "null")] {
                db.exec(&format!("INSERT INTO events(ts,instance_id,host,container_name,name,level,detail) VALUES({ts},'main','h1','db-1','{nom}','{niveau}','{detail}')")).unwrap_or_else(|x| panic!("{x}"));
            }
        }
        let env = Env { cfg: &c, etat: &e, fz: &fz, logos: &Logos::new(), now: 500_000, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth: true, porte: None, en_tete_confiance: None };
        let page = corps(&servir(&env, &get("/reporting/alerts/events", "")).unwrap_or_else(|| panic!("hors interface")));
        assert!(page.contains("Container event: die (exit code 137)"), "{page}");
        assert!(page.contains("Container event: kill pas du json") && page.contains("Container event: oom null"));
        assert!(!page.contains("Container event: start"), "le bruit `start` est masqué sans raw=1");
        let brut = corps(&servir(&env, &get("/reporting/alerts/events", "raw=1&lv=error")).unwrap_or_else(|| panic!("hors interface")));
        assert!(brut.contains("Container event: die") && !brut.contains("Container event: kill"));
    }

    #[test]
    fn les_logos_sont_servis_depuis_le_dossier_d_actifs() {
        let d = std::env::temp_dir().join(format!("dzr-logos-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("stack-logos")).unwrap_or_else(|e| panic!("{e}"));
        std::fs::write(d.join("stack-logos/Web.png"), b"PNG").unwrap_or_else(|e| panic!("{e}"));
        let logos = charger_logos(&d.to_string_lossy());
        assert_eq!(logos.len(), 1);
        let (c, e) = (cfg(), etat());
        let fz = Fuseau::utc();
        let env = Env { cfg: &c, etat: &e, fz: &fz, logos: &logos, now: 0, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth: true, porte: None, en_tete_confiance: None };
        let r = servir(&env, &get("/reporting/logo/web", "")).unwrap_or_else(|| panic!("hors interface"));
        assert_eq!((r.code, r.corps.as_slice()), (200, &b"PNG"[..]));
        assert!(r.entetes.iter().any(|(k, v)| k == "Cache-Control" && v == "private, max-age=86400"));
        assert_eq!(servir(&env, &get("/reporting/logo/autre", "")).map(|x| x.code), Some(404));
        let db = e.db.lock().unwrap_or_else(|p| p.into_inner());
        assert_eq!(cle_logo(&logos, &db, "web-3").as_deref(), Some("web"), "préfixe en tirets, suffixe numérique ôté");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn le_bouton_de_langue_pose_le_cookie_et_revient_la_ou_l_on_etait() {
        let (c, e) = (cfg(), etat());
        let fz = Fuseau::utc();
        let logos = Logos::new();
        let env = Env { cfg: &c, etat: &e, fz: &fz, logos: &logos, now: 0, horloge: None, log: &|_| {}, dz: None, mcp: None, sans_auth: true, porte: None, en_tete_confiance: None };
        let mut r = get("/reporting/lang", "l=en");
        r.entetes = vec![("Host".into(), "rapport.exemple".into()), ("Referer".into(), "https://rapport.exemple/reporting/logs?container=web-1&q=a%20b".into())];
        let rep = servir(&env, &r).unwrap_or_else(|| panic!("route absente"));
        assert_eq!(rep.code, 303);
        assert_eq!(en_tete(&rep, "location"), Some("/reporting/logs?container=web-1&q=a%20b"));
        assert_eq!(en_tete(&rep, "set-cookie"), Some("lang=en; Path=/; Max-Age=31536000; SameSite=Lax"));
        // un autre hôte, une valeur inconnue, une redirection protocolaire : ni cookie ni retour hors du site
        r.entetes = vec![("Host".into(), "rapport.exemple".into()), ("Referer".into(), "https://autre.exemple/x".into())];
        assert_eq!(servir(&env, &r).and_then(|x| en_tete(&x, "location").map(String::from)).as_deref(), Some("/reporting"));
        r.entetes = vec![("Host".into(), "rapport.exemple".into()), ("Referer".into(), "https://rapport.exemple//evil.example/".into())];
        assert_eq!(servir(&env, &r).and_then(|x| en_tete(&x, "location").map(String::from)).as_deref(), Some("/reporting"));
        let mauvais = servir(&env, &get("/reporting/lang", "l=xx")).unwrap_or_else(|| panic!("route absente"));
        assert_eq!((mauvais.code, en_tete(&mauvais, "set-cookie")), (400, None));
        // U7 (écart 59) : les cinq langues ajoutées sont acceptées, avec leur cookie
        for c in ["de", "es", "pt", "zh", "ru"] {
            let ok = servir(&env, &get("/reporting/lang", &format!("l={c}"))).unwrap_or_else(|| panic!("route absente"));
            assert_eq!((ok.code, en_tete(&ok, "set-cookie")), (303, Some(format!("lang={c}; Path=/; Max-Age=31536000; SameSite=Lax").as_str())));
        }
        let mut r = get("/reporting/alerts", "");
        r.entetes = vec![("Cookie".into(), "lang=fr".into())];
        let page = servir(&env, &r).map(|x| corps(&x)).unwrap_or_default();
        assert!(page.contains("<a class=\"iconbtn\" href=\"/reporting/lang?l=en\" title=\"English\">FR</a>"));
    }
}
