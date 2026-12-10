//! Chaînes d'interface, icônes et formats de date de l'ancienne interface (`ui/i18n.ts`, `ui/icons.ts`, `Intl`).
//! Les chaînes et les icônes vivent dans des FICHIERS DE DONNÉES (`web/data/*.tsv`), jamais dans le code.
//! Écart 38 : FR et EN comme l'ancien serveur (parité, oracle) ; de/es/pt/zh/ru sont l'extension U7 (écart 59), sans oracle, gardées par des tests de complétude.

use crate::tz::Fuseau;
use std::collections::HashMap;
use std::sync::OnceLock;

const I18N: &str = include_str!("../../../web/data/i18n.tsv");
const ICONES: &str = include_str!("../../../web/data/icones.tsv");

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Lang {
    Fr,
    En,
    De,
    Es,
    Pt,
    Zh,
    Ru,
}

/// Les sept langues, dans l'ordre des colonnes de `i18n.tsv` (après la clé). Fr/En : parité avec l'ancien ; les cinq autres : extension U7 (écart 59).
pub const LANGUES: [Lang; 7] = [Lang::Fr, Lang::En, Lang::De, Lang::Es, Lang::Pt, Lang::Zh, Lang::Ru];

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Lang::Fr => "fr",
            Lang::En => "en",
            Lang::De => "de",
            Lang::Es => "es",
            Lang::Pt => "pt",
            Lang::Zh => "zh",
            Lang::Ru => "ru",
        }
    }

    /// La langue d'un code exact (`fr`, `en`, `de`, `es`, `pt`, `zh`, `ru`).
    pub fn depuis_code(c: &str) -> Option<Lang> {
        LANGUES.into_iter().find(|l| l.code() == c)
    }

    /// La langue dont le texte COMMENCE par un code (`pickLang` : pas d'ancrage de fin, `lang=frx` compte comme `fr`).
    fn commence_par(v: &str) -> Option<Lang> {
        LANGUES.into_iter().find(|l| v.starts_with(l.code()))
    }

    fn colonne(self) -> usize {
        LANGUES.iter().position(|l| *l == self).unwrap_or(1)
    }
}

/// `pickLang` : cookie `lang=fr|en`, puis `Accept-Language` commençant par `fr`, sinon `en`.
pub fn choisir_langue(cookie: Option<&str>, accept: Option<&str>) -> Lang {
    if let Some(c) = cookie {
        // /(?:^|;\s*)lang=(fr|en)/ : sans ancrage de fin, `lang=frx` compte comme `fr`.
        let departs = std::iter::once(0).chain(c.match_indices(';').map(|(i, _)| i + 1));
        for d in departs {
            let reste = if d == 0 { c } else { c[d..].trim_start_matches(char::is_whitespace) };
            if let Some(v) = reste.strip_prefix("lang=") {
                if let Some(l) = Lang::commence_par(v) {
                    return l;
                }
            }
        }
    }
    // Ancien : `fr`, sinon `en`. Extension (écart 59) : le premier choix de l'en-tête peut aussi être de, es, pt, zh ou ru.
    accept.and_then(|a| Lang::commence_par(&a.to_lowercase())).unwrap_or(Lang::En)
}

/// clé → les sept textes (fr, en, de, es, pt, zh, ru). Une ligne qui n'a pas huit colonnes est ignorée ; le test de complétude la fait échouer.
pub fn dico() -> &'static HashMap<&'static str, [&'static str; 7]> {
    static D: OnceLock<HashMap<&'static str, [&'static str; 7]>> = OnceLock::new();
    D.get_or_init(|| {
        I18N.lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .filter_map(|l| {
                let mut c = l.split('\t');
                let cle = c.next()?;
                let t = [c.next()?, c.next()?, c.next()?, c.next()?, c.next()?, c.next()?, c.next()?];
                if c.next().is_some() {
                    return None;
                }
                Some((cle, t))
            })
            .collect()
    })
}

/// `t(lang, clé, vars)` : remplace chaque `{nom}` (`\w+`) ; une variable absente donne le vide.
pub fn t(lang: Lang, cle: &str, vars: &[(&str, String)]) -> String {
    let Some(textes) = dico().get(cle) else { return String::new() };
    let src = textes[lang.colonne()];
    let mut sortie = String::with_capacity(src.len());
    let mut reste = src;
    while let Some(i) = reste.find('{') {
        sortie.push_str(&reste[..i]);
        let apres = &reste[i + 1..];
        let nom_len = apres.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '_').map(char::len_utf8).sum::<usize>();
        if nom_len > 0 && apres[nom_len..].starts_with('}') {
            let nom = &apres[..nom_len];
            if let Some((_, v)) = vars.iter().find(|(k, _)| *k == nom) {
                sortie.push_str(v);
            }
            reste = &apres[nom_len + 1..];
        } else {
            sortie.push('{');
            reste = apres;
        }
    }
    sortie.push_str(reste);
    sortie
}

fn icones() -> &'static HashMap<&'static str, &'static str> {
    static D: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    D.get_or_init(|| {
        ICONES
            .lines()
            .filter(|l| !l.starts_with('#') && !l.is_empty())
            .filter_map(|l| l.split_once('\t'))
            .collect()
    })
}

/// `ico(nom, classe)` : le SVG, ou le vide pour un nom inconnu.
pub fn ico(nom: &str, classe: &str) -> String {
    let Some(chemin) = icones().get(nom) else { return String::new() };
    let stroke = icones().get("@STROKE").copied().unwrap_or("");
    let cls = if classe.is_empty() { String::new() } else { format!(" {classe}") };
    crate::pages::gabarit("icone", &[("cls_html", &cls), ("stroke_html", stroke), ("chemin_html", chemin)])
}

const MOIS_FR: [&str; 12] = ["janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc."];
const MOIS_EN: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// Heure murale d'un instant dans le fuseau configuré : (année, mois 1-12, jour, heure, minute).
pub fn murale(fz: &Fuseau, ms: i64) -> (i64, usize, i64, i64, i64) {
    let (h, jour, _) = fz.parties(ms);
    let local = ms + fz.decalage(ms.div_euclid(1000)) * 1000;
    let mn = local.rem_euclid(3_600_000) / 60_000;
    let mut p = jour.split('-').map(|x| x.parse::<i64>().unwrap_or(0));
    let (a, m, d) = (p.next().unwrap_or(0), p.next().unwrap_or(1), p.next().unwrap_or(1));
    (a, m.clamp(1, 12) as usize, d, h, mn)
}

fn horloge_lang(lang: Lang, h: i64, mn: i64) -> String {
    if lang == Lang::Fr {
        format!("{h:02}:{mn:02}")
    } else {
        let h12 = if h % 12 == 0 { 12 } else { h % 12 };
        format!("{h12:02}:{mn:02} {}", if h < 12 { "AM" } else { "PM" })
    }
}

/// `toLocaleString(fr-BE|en-US, { hour:"2-digit", minute:"2-digit" [, day:"2-digit", month:"short"] })`.
pub fn fmt_heure(lang: Lang, fz: &Fuseau, ms: i64, avec_date: bool) -> String {
    let (_, m, d, h, mn) = murale(fz, ms);
    let hh = horloge_lang(lang, h, mn);
    if !avec_date {
        return hh;
    }
    if lang == Lang::Fr { format!("{d:02} {}, {hh}", MOIS_FR[m - 1]) } else { format!("{} {d:02}, {hh}", MOIS_EN[m - 1]) }
}

/// `{ month:"short", day:"numeric", [year:"numeric",] hour:"2-digit", minute:"2-digit" }`.
pub fn fmt_complet(lang: Lang, fz: &Fuseau, ms: i64, avec_annee: bool) -> String {
    let (a, m, d, h, mn) = murale(fz, ms);
    let hh = horloge_lang(lang, h, mn);
    match (lang, avec_annee) {
        (Lang::Fr, true) => format!("{d} {} {a}, {hh}", MOIS_FR[m - 1]),
        (Lang::Fr, false) => format!("{d} {}, {hh}", MOIS_FR[m - 1]),
        (_, true) => format!("{} {d}, {a}, {hh}", MOIS_EN[m - 1]),
        (_, false) => format!("{} {d}, {hh}", MOIS_EN[m - 1]),
    }
}

/// `toLocaleDateString(fr-BE|en-GB, { day:"numeric", month:"short" })`.
fn fmt_jour(lang: Lang, fz: &Fuseau, ms: i64) -> String {
    let (_, m, d, _, _) = murale(fz, ms);
    format!("{d} {}", if lang == Lang::Fr { MOIS_FR[m - 1] } else { MOIS_EN[m - 1] })
}

/// `Math.round` de JavaScript : la moitié va vers +l'infini.
pub fn arrondi_js(x: f64) -> i64 {
    (x + 0.5).floor() as i64
}

/// `Intl.RelativeTimeFormat(lang, { numeric: "auto" }).format(v, unité)` pour les valeurs que l'interface produit.
fn relatif(lang: Lang, v: i64, unite: &str) -> String {
    let fr = lang == Lang::Fr;
    let (mot_fr, mot_en) = match unite {
        "second" => ("seconde", "second"),
        "minute" => ("minute", "minute"),
        "hour" => (if fr { "heure" } else { "" }, "hour"),
        _ => ("jour", "day"),
    };
    if v == 0 {
        return match (unite, fr) {
            ("second", true) => "maintenant",
            ("second", false) => "now",
            ("minute", true) => "cette minute-ci",
            ("minute", false) => "this minute",
            ("hour", true) => "cette heure-ci",
            ("hour", false) => "this hour",
            (_, true) => "aujourd’hui",
            (_, false) => "today",
        }
        .into();
    }
    if unite == "day" {
        let special = match (v, fr) {
            (-1, true) => Some("hier"),
            (-1, false) => Some("yesterday"),
            (1, true) => Some("demain"),
            (1, false) => Some("tomorrow"),
            (-2, true) => Some("avant-hier"),
            (2, true) => Some("après-demain"),
            _ => None,
        };
        if let Some(s) = special {
            return s.into();
        }
    }
    let n = v.abs();
    let pluriel = if fr { n > 1 } else { n != 1 };
    let mot = if fr { mot_fr } else { mot_en };
    let mot = if pluriel { format!("{mot}s") } else { mot.to_string() };
    match (fr, v < 0) {
        (true, true) => format!("il y a {n} {mot}"),
        (true, false) => format!("dans {n} {mot}"),
        (false, true) => format!("{n} {mot} ago"),
        (false, false) => format!("in {n} {mot}"),
    }
}

/// `relTime` de l'ancien : relatif jusqu'à 7 jours, puis le jour (`8 déc.` / `8 Dec`).
pub fn rel_temps(lang: Lang, fz: &Fuseau, ms: i64, now: i64) -> String {
    let sec = arrondi_js((now - ms) as f64 / 1000.0);
    let a = sec.abs();
    let neg = |x: f64| -arrondi_js(x);
    if a < 60 {
        relatif(lang, -sec, "second")
    } else if a < 3600 {
        relatif(lang, neg(sec as f64 / 60.0), "minute")
    } else if a < 86_400 {
        relatif(lang, neg(sec as f64 / 3600.0), "hour")
    } else if a < 86_400 * 7 {
        relatif(lang, neg(sec as f64 / 86_400.0), "day")
    } else {
        fmt_jour(lang, fz, ms)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bruxelles() -> Fuseau {
        Fuseau::charger("Europe/Brussels", "/usr/share/zoneinfo").unwrap_or_else(|e| panic!("{e}"))
    }

    // Valeurs relevées dans Node 24 (ICU 78, CLDR 48) : `toLocaleString`, `Intl.RelativeTimeFormat`.
    #[test]
    fn heures_et_dates_comme_intl() {
        let fz = bruxelles();
        let m = 1_796_720_400_000; // 2026-12-08 09:00 UTC
        assert_eq!(fmt_heure(Lang::Fr, &fz, m, false), "10:00");
        assert_eq!(fmt_heure(Lang::En, &fz, m, false), "10:00 AM");
        assert_eq!(fmt_heure(Lang::Fr, &fz, m, true), "08 déc., 10:00");
        assert_eq!(fmt_heure(Lang::En, &fz, 1_796_763_900_000, true), "Dec 08, 10:05 PM");
        assert_eq!(fmt_heure(Lang::En, &fz, 1_782_864_000_000, true), "Jul 01, 02:00 AM");
        assert_eq!(fmt_complet(Lang::Fr, &fz, m, true), "8 déc. 2026, 10:00");
        assert_eq!(fmt_complet(Lang::En, &fz, m, true), "Dec 8, 2026, 10:00 AM");
        assert_eq!(fmt_complet(Lang::En, &fz, m, false), "Dec 8, 10:00 AM");
        assert_eq!(fmt_complet(Lang::Fr, &fz, 1_772_276_400_000, false), "28 févr., 12:00");
    }

    #[test]
    fn relatif_comme_intl() {
        let fz = bruxelles();
        let now = 1_796_720_400_000;
        let r = |l, s: i64| rel_temps(l, &fz, now - s * 1000, now);
        assert_eq!(r(Lang::En, 0), "now");
        assert_eq!(r(Lang::Fr, 0), "maintenant");
        assert_eq!(r(Lang::En, 1), "1 second ago");
        assert_eq!(r(Lang::Fr, 30), "il y a 30 secondes");
        assert_eq!(r(Lang::En, 60), "1 minute ago");
        assert_eq!(r(Lang::Fr, 7200), "il y a 2 heures");
        assert_eq!(r(Lang::En, 86_400), "yesterday");
        assert_eq!(r(Lang::Fr, 2 * 86_400), "avant-hier");
        assert_eq!(r(Lang::En, 3 * 86_400), "3 days ago");
        assert_eq!(r(Lang::En, -120), "in 2 minutes");
        assert_eq!(r(Lang::En, 8 * 86_400), "30 Nov");
    }

    #[test]
    fn langue_cookie_puis_accept_language() {
        assert_eq!(choisir_langue(Some("a=1; lang=fr"), None), Lang::Fr);
        assert_eq!(choisir_langue(Some("lang=en"), Some("fr-BE")), Lang::En);
        assert_eq!(choisir_langue(None, Some("FR-be,fr;q=0.9")), Lang::Fr);
        assert_eq!(choisir_langue(Some("xlang=fr"), None), Lang::En);
        assert_eq!(choisir_langue(None, None), Lang::En);
    }

    #[test]
    fn t_remplace_et_vide_les_variables_absentes() {
        assert_eq!(t(Lang::En, "eventsN", &[("n", "3".into())]), "3 event(s)");
        assert_eq!(t(Lang::En, "eventsN", &[]), " event(s)");
    }

    // ---- U7 (écart 59) : de, es, pt, zh, ru n'ont AUCUN oracle ; ces tests de complétude sont leur seule garantie.

    fn lignes() -> Vec<Vec<&'static str>> {
        I18N.lines().filter(|l| !l.starts_with('#') && !l.is_empty()).map(|l| l.split('\t').collect()).collect()
    }

    /// `{nom}` d'un texte, triés (les placeholders doivent être les mêmes dans chaque langue).
    fn variables(s: &str) -> Vec<String> {
        let mut v = Vec::new();
        let mut reste = s;
        while let Some(i) = reste.find('{') {
            let apres = &reste[i + 1..];
            match apres.find('}') {
                Some(j) if j > 0 && apres[..j].chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => {
                    v.push(apres[..j].to_string());
                    reste = &apres[j + 1..];
                }
                _ => reste = apres,
            }
        }
        v.sort();
        v
    }

    #[test]
    fn chaque_cle_a_sept_langues_non_vides() {
        let l = lignes();
        assert!(l.len() >= 265, "le nombre de clés ne baisse jamais : {}", l.len());
        for c in &l {
            assert_eq!(c.len(), 8, "{} : huit colonnes (clé + 7 langues), pas {}", c[0], c.len());
            for (i, t) in c.iter().enumerate() {
                assert!(!t.trim().is_empty(), "{} : colonne {i} vide", c[0]);
            }
        }
        let mut cles: Vec<&str> = l.iter().map(|c| c[0]).collect();
        cles.sort_unstable();
        let n = cles.len();
        cles.dedup();
        assert_eq!(cles.len(), n, "clés dupliquées");
        assert_eq!(dico().len(), n, "toutes les lignes sont chargées par le dictionnaire");
    }

    #[test]
    fn les_variables_sont_identiques_dans_toutes_les_langues() {
        for c in lignes() {
            let ref_fr = variables(c[1]);
            for (i, code) in ["fr", "en", "de", "es", "pt", "zh", "ru"].iter().enumerate() {
                assert_eq!(variables(c[1 + i]), ref_fr, "{} ({code}) : variables différentes du français : {:?}", c[0], c[1 + i]);
            }
        }
    }

    #[test]
    fn les_cinq_langues_ajoutees_sont_vraiment_traduites() {
        let l = lignes();
        let part = |col: usize, f: &dyn Fn(&str) -> bool| l.iter().filter(|c| f(c[col])).count() * 100 / l.len();
        // Une colonne recopiée de l'anglais ou du français ne passe pas : au moins 80 % des textes diffèrent des deux.
        for (col, code) in [(3, "de"), (4, "es"), (5, "pt"), (6, "zh"), (7, "ru")] {
            let distincts = l.iter().filter(|c| c[col] != c[2] && c[col] != c[1]).count() * 100 / l.len();
            assert!(distincts >= 80, "{code} : seulement {distincts} % des textes diffèrent de l'anglais et du français");
        }
        // Les écritures : chinois = idéogrammes, russe = cyrillique, dans la grande majorité des textes.
        let cjk = part(6, &|s| s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c)));
        let cyr = part(7, &|s| s.chars().any(|c| ('\u{0400}'..='\u{04ff}').contains(&c)));
        assert!(cjk >= 85 && cyr >= 85, "idéogrammes {cjk} %, cyrillique {cyr} %");
        // Aucune des trois langues latines ne contient de cyrillique ni d'idéogramme.
        for col in [3, 4, 5] {
            assert!(l.iter().all(|c| !c[col].chars().any(|x| ('\u{0400}'..='\u{04ff}').contains(&x) || ('\u{4e00}'..='\u{9fff}').contains(&x))), "colonne {col} : écriture inattendue");
        }
    }

    #[test]
    fn t_rend_chaque_langue_et_remplace_les_variables() {
        let n = || [("n", "3".to_string())];
        assert_eq!(t(Lang::De, "sentToday", &n()), "3 Benachrichtigung(en) heute gesendet");
        assert_eq!(t(Lang::Es, "sentToday", &n()), "3 notificación(es) enviada(s) hoy");
        assert_eq!(t(Lang::Pt, "sentToday", &n()), "3 notificação(ões) enviada(s) hoje");
        assert_eq!(t(Lang::Zh, "sentToday", &n()), "今天已发送 3 条通知");
        assert_eq!(t(Lang::Ru, "sentToday", &n()), "Сегодня отправлено уведомлений: 3");
        assert_eq!(t(Lang::Fr, "overview", &[]), "Vue d'ensemble");
        assert_eq!(t(Lang::En, "overview", &[]), "Overview");
        for l in LANGUES {
            for c in lignes() {
                let noms = variables(c[1]);
                let vars: Vec<(&str, String)> = noms.iter().map(|v| (v.as_str(), "X".to_string())).collect();
                let s = t(l, c[0], &vars);
                assert!(!s.is_empty() && !s.contains('{'), "{} ({}) : {s:?}", c[0], l.code());
            }
        }
    }

    #[test]
    fn langue_cinq_nouvelles_cookie_et_accept_language() {
        assert_eq!(choisir_langue(Some("lang=de"), Some("fr")), Lang::De);
        assert_eq!(choisir_langue(Some("a=1; lang=zh"), None), Lang::Zh);
        assert_eq!(choisir_langue(Some("lang=xx; lang=ru"), None), Lang::Ru);
        assert_eq!(choisir_langue(None, Some("pt-BR,pt;q=0.9,en;q=0.8")), Lang::Pt);
        assert_eq!(choisir_langue(None, Some("ES-es")), Lang::Es);
        assert_eq!(choisir_langue(None, Some("ja-JP")), Lang::En);
        for l in LANGUES {
            assert_eq!(Lang::depuis_code(l.code()), Some(l));
        }
        assert_eq!(Lang::depuis_code("xx"), None);
    }
}
