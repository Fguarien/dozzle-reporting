//! Actions POST de l'interface (`index.ts`, branche `req.method === "POST"`) : alertes (`fix`, `mute`, `rate_*`, `ask`, `investigate`) et `/ask`.

use super::texte::Lang;
use super::{alertes, journaux, Env, Page};
use crate::alerts::{rogne_js, tranche16, AlertRow, Alerts};
use crate::http::{Reponse, Requete};
use crate::jsjson::{self, J};
use crate::llm;
use crate::store::{kv_set, Val};

pub fn voir_autre(vers: &str) -> Reponse {
    Reponse { code: 303, entetes: vec![("Location".into(), vers.into()), ("Cache-Control".into(), "no-store".into())], corps: vec![] }
}

/// `GET /lang?l=<code>` (écart 47, étendu par l'écart 59 à de/es/pt/zh/ru) : pose le cookie `lang` lu par le serveur (`pickLang`) et renvoie, en 303, là où l'on était. L'ancien posait ce cookie par
/// un script de page (`cycleLang`) ; ici le bouton est un simple lien, sans JavaScript. Retour : le chemin (et la requête) du `Referer` s'il vient du même
/// hôte que la requête, sinon la page d'accueil de l'interface. Un code autre que fr, en, de, es, pt, zh, ru est une erreur 400, sans cookie.
pub fn changer_langue(base: &str, r: &Requete) -> Reponse {
    let Some(l) = super::url_search(&r.requete).into_iter().find(|(k, _)| k == "l").map(|(_, v)| v).and_then(|v| super::texte::Lang::depuis_code(&v)).map(|l| l.code().to_string()) else {
        return Reponse::texte(400, "bad request");
    };
    let hote = r.entete("host").unwrap_or("");
    let retour = r
        .entete("referer")
        .and_then(|u| u.split_once("://"))
        .and_then(|(_, reste)| reste.split_once('/'))
        .filter(|(h, _)| !hote.is_empty() && *h == hote)
        .map(|(_, chemin)| format!("/{chemin}"))
        // Même règle que le retour de connexion (`prochain`) : sous `BASE_PATH`, sans `//`, barre inverse ni caractère de contrôle.
        .filter(|c| crate::auth::prochain(Some(c), base) == *c)
        .unwrap_or_else(|| if base.is_empty() { "/".to_string() } else { base.to_string() });
    let mut rep = voir_autre(&retour);
    rep.entetes.push(("Set-Cookie".into(), format!("lang={l}; Path=/; Max-Age=31536000; SameSite=Lax")));
    rep
}

pub fn html_ok(html: String) -> Reponse {
    Reponse {
        code: 200,
        entetes: vec![
            ("Content-Type".into(), "text/html; charset=utf-8".into()),
            ("Cache-Control".into(), "no-store".into()),
            ("X-Frame-Options".into(), "DENY".into()),
            ("Referrer-Policy".into(), "same-origin".into()),
        ],
        corps: html.into_bytes(),
    }
}

/// `^/alerts/(\d+)$`
fn id_alerte(sub: &str) -> Option<i64> {
    let n = sub.strip_prefix("/alerts/")?;
    (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())).then(|| n.parse::<f64>().map_or(i64::MAX, |f| f as i64))
}

pub(super) fn exige_llm(lang: Lang) -> String {
    if lang == Lang::Fr { "Demander exige LLM_BASE_URL.".into() } else { "Ask needs LLM_BASE_URL.".into() }
}

/// Journaux d'erreurs des deux dernières heures d'un conteneur (`fetchLogs` du TS : 80 lignes error/warn/fatal, lues chez Dozzle).
/// Le verrou de la base est relâché avant l'appel réseau. Conteneur inconnu, Dozzle muet ou injoignable : le vide.
fn journaux_alerte(env: &Env, conteneur: &str, now: i64) -> String {
    let Some(dz) = env.dz else { return String::new() };
    let niveaux = ["error".to_string(), "warn".to_string(), "fatal".to_string()];
    let o = journaux::Demande { query: None, container: Some(conteneur), levels: &niveaux, after: "2h", limit: 80, now };
    let (cibles, _, from, to) = {
        let db = env.etat.db.lock().unwrap_or_else(|p| p.into_inner());
        journaux::cibles(&db, env.fz, &o)
    };
    journaux::texte_pour_modele(&journaux::lire(dz, env.fz, &env.cfg.instance_id, &cibles, &o, from, to))
}

fn evenements_autour(db: &crate::store::Db, a: &AlertRow) -> String {
    let fin = if a.last_ts != 0 { a.last_ts } else { a.ts } + 10 * 60_000;
    let l = db
        .requete("SELECT ts,name,detail FROM events WHERE container_name=? AND ts BETWEEN ? AND ? ORDER BY ts DESC LIMIT 15", &[Val::Text(a.container_name.clone().unwrap_or_default()), Val::Int(a.ts - 15 * 60_000), Val::Int(fin)])
        .unwrap_or_default();
    l.iter().map(|r| format!("{} {} {}", crate::horloge::iso(super::ent(&r[0])), super::txt(&r[1]), tranche16(&super::txt(&r[2]), 180))).collect::<Vec<_>>().join("\n")
}

fn js_nul(o: &Option<String>) -> String {
    o.clone().unwrap_or_else(|| "null".into())
}

pub fn poster(env: &Env, lang: Lang, user: Option<String>, secours: bool, sub: &str, form: &[(String, String)]) -> Reponse {
    let action = form.iter().find(|(k, _)| k == "action").map_or("", |(_, v)| v.as_str());
    let question = form.iter().find(|(k, _)| k == "q").map_or("", |(_, v)| v.as_str());
    let base = env.cfg.base_path.as_str();
    let now = env.now;
    let horloge = move || now;
    let verrou = || env.etat.db.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(id) = id_alerte(sub) {
        let ici = format!("{base}/alerts/{id}");
        match action {
            "fix" => {
                let db = verrou();
                let _ = Alerts::new(&db, env.etat.options).resolve(id);
                return voir_autre(&ici);
            }
            "mute" => {
                let db = verrou();
                let _ = Alerts::new(&db, env.etat.options).mute(id, now);
                return voir_autre(&ici);
            }
            "rate_up" | "rate_down" => {
                let db = verrou();
                let veut = if action == "rate_up" { 1 } else { -1 };
                let al = Alerts::new(&db, env.etat.options);
                let actuel = al.get(id).ok().flatten().map(|a| a.rating);
                let _ = al.rate(id, if actuel == Some(veut) { 0 } else { veut });
                return voir_autre(&ici);
            }
            "ask" => {
                let (a, evs) = {
                    let db = verrou();
                    let a = Alerts::new(&db, env.etat.options).get(id).ok().flatten();
                    let evs = a.as_ref().map(|a| evenements_autour(&db, a)).unwrap_or_default();
                    (a, evs)
                };
                let logs = a.as_ref().and_then(|a| a.container_name.as_deref().filter(|c| !c.is_empty()).map(|c| journaux_alerte(env, c, now))).unwrap_or_default();
                let extra = match (&a, &env.cfg.llm) {
                    (None, _) => llm::Reponse::default(),
                    (Some(_), None) => llm::Reponse { notice: Some(exige_llm(lang)), ..Default::default() },
                    (Some(a), Some(l)) => {
                        let sujet = format!("Alert #{id} {}\nContainer: {}\nKind: {} · {} · {}", js_nul(&a.title), js_nul(&a.container_name), a.kind, a.source, a.status);
                        let preuve = format!(
                            "Sample:\n{}\n\nSummary:\n{}\n\nLogs (2h):\n{}\n\nEvents:\n{}",
                            a.sample.as_deref().unwrap_or(""),
                            a.summary.as_deref().unwrap_or(""),
                            if logs.is_empty() { "(none)" } else { &logs },
                            if evs.is_empty() { "(none)" } else { &evs }
                        );
                        llm::investigate(l, &sujet, &preuve, question, &horloge, env.log)
                    }
                };
                let db = verrou();
                return html_ok(alertes::page_detail(&page_de(env, &db, lang, user.clone(), secours), id, extra.ask.as_deref(), extra.notice.as_deref()));
            }
            "investigate" => {
                let (a, evs) = {
                    let db = verrou();
                    let a = Alerts::new(&db, env.etat.options).get(id).ok().flatten();
                    let evs = a.as_ref().map(|a| evenements_autour(&db, a)).unwrap_or_default();
                    (a, evs)
                };
                let logs = a.as_ref().and_then(|a| a.container_name.as_deref().filter(|c| !c.is_empty()).map(|c| journaux_alerte(env, c, now))).unwrap_or_default();
                let Some(a) = a else { return voir_autre(&ici) };
                let cle = format!("alert:invest:{id}");
                let ecrire = |j: J| {
                    let db = verrou();
                    let _ = kv_set(&db, &cle, &jsjson::chaine(&j));
                };
                let Some(l) = &env.cfg.llm else {
                    ecrire(J::Obj(vec![("error".into(), J::Str("no-llm".into())), ("at".into(), J::Num(now as f64)), ("checked".into(), J::Arr(vec![]))]));
                    return voir_autre(&ici);
                };
                let sujet = format!("Root cause of alert #{id} {}\nContainer: {}", a.title.as_deref().unwrap_or(""), js_nul(&a.container_name));
                let preuve = format!(
                    "Sample:\n{}\n\nSummary:\n{}\n\nLogs (2h):\n{}\n\nEvents:\n{}",
                    a.sample.as_deref().unwrap_or(""),
                    a.summary.as_deref().unwrap_or(""),
                    if logs.is_empty() { "(none)" } else { &logs },
                    if evs.is_empty() { "(none)" } else { &evs }
                );
                let verifie = J::Arr(vec![J::Str("logs".into()), J::Str("events".into())]);
                let res = llm::ask_about(l, &sujet, &preuve, "What is the root cause, and what should change? If the evidence is not enough, say the root cause is still unclear and name the missing piece.").and_then(|texte| {
                    if rogne_js(&texte).is_empty() {
                        Err(if lang == Lang::Fr { "Le modèle n'a rien rendu.".to_string() } else { "The model returned nothing.".to_string() })
                    } else {
                        Ok(texte)
                    }
                });
                ecrire(match res {
                    Ok(t) => J::Obj(vec![("text".into(), J::Str(t)), ("at".into(), J::Num(now as f64)), ("checked".into(), verifie)]),
                    Err(e) => J::Obj(vec![("error".into(), J::Str(tranche16(&e, 240))), ("at".into(), J::Num(now as f64)), ("checked".into(), verifie)]),
                });
                return voir_autre(&ici);
            }
            _ => {}
        }
    }
    if sub == "/integrations" {
        if let Some(rep) = super::integrations::poster(env, action, form) {
            return rep;
        }
    }
    if let Some(rep) = super::trouvailles::poster(env, lang, user.clone(), secours, sub, action, question) {
        return rep;
    }
    if action == "ask" {
        if let Some(cible) = super::synthese::cible_metrique(sub) {
            let Some((instance, hote, nom)) = cible else {
                (env.log)(&format!("error POST {sub}: URI malformed"));
                return Reponse::texte(500, "internal error");
            };
            let preuve = {
                let db = verrou();
                let l = db
                    .requete("SELECT avg(cpu_avg) cpu, max(cpu_max) cpuPk, avg(mem_avg) mem FROM metrics WHERE instance_id=? AND host=? AND container_name=? AND ts>=?", &[Val::Text(instance.clone()), Val::Text(hote.clone()), Val::Text(nom.clone()), Val::Int(now - 3_600_000)])
                    .unwrap_or_default();
                let nombre = |v: Option<&Val>| match v {
                    Some(Val::Int(n)) => J::Num(*n as f64),
                    Some(Val::Real(f)) => J::Num(*f),
                    _ => J::Null,
                };
                let r = l.first();
                jsjson::chaine(&J::Obj(vec![("cpu".into(), nombre(r.map(|x| &x[0]))), ("cpuPk".into(), nombre(r.map(|x| &x[1]))), ("mem".into(), nombre(r.map(|x| &x[2])))]))
            };
            let extra = match &env.cfg.llm {
                None => llm::Reponse { notice: Some(exige_llm(lang)), ..Default::default() },
                Some(l) => llm::ask_result(l, &format!("Container {nom} on {hote}"), &preuve, question, &horloge, env.log),
            };
            let db = verrou();
            return html_ok(super::synthese::page_detail_metrique(&page_de(env, &db, lang, user.clone(), secours), &instance, &hote, &nom, extra.ask.as_deref(), extra.notice.as_deref()));
        }
    }
    if sub == "/ask" && action == "ask" {
        let preuve = {
            let db = verrou();
            let al: Vec<String> = db
                .requete("SELECT title, container_name, status FROM alerts WHERE ts>=? AND status='sent' ORDER BY ts DESC LIMIT 12", &[Val::Int(now - 24 * 3_600_000)])
                .unwrap_or_default()
                .iter()
                .map(|r| format!("- {}: {}", opt_nul(&r[1]), opt_nul(&r[0])))
                .collect();
            let fi: Vec<String> = db
                .requete("SELECT headline, severity FROM findings WHERE status IN ('open','ongoing') AND ignored=0 ORDER BY updated DESC LIMIT 8", &[])
                .unwrap_or_default()
                .iter()
                .map(|r| format!("- {} {}", opt_nul(&r[1]), opt_nul(&r[0])))
                .collect();
            format!("Alerts:\n{}\n\nFindings:\n{}", al.join("\n"), fi.join("\n"))
        };
        let extra = match &env.cfg.llm {
            None => llm::Reponse { notice: Some(exige_llm(lang)), ..Default::default() },
            Some(l) => llm::ask_result(l, "Fleet overview (last 24h alerts + open findings)", &preuve, question, &horloge, env.log),
        };
        let db = verrou();
        return html_ok(alertes::page_ask(&page_de(env, &db, lang, user.clone(), secours), extra.ask.as_deref(), extra.notice.as_deref()));
    }
    Reponse::texte(405, "method not allowed")
}

fn page_de<'a>(env: &'a Env, db: &'a crate::store::Db, lang: Lang, user: Option<String>, secours: bool) -> Page<'a> {
    Page { db, cfg: env.cfg, lang, fz: env.fz, logos: env.logos, user, secours, now: env.now, query: vec![], rafraichir: std::cell::Cell::new(0) }
}

pub(super) fn opt_nul(v: &Val) -> String {
    match v {
        Val::Null => "null".into(),
        o => super::txt(o),
    }
}
