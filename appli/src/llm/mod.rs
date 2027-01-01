//! Client LLM compatible OpenAI et usages de l'appli (port de `src/llm/review.ts`, unité 4, ticket 4216) : `chat`, `summarizeAlert`,
//! `askAbout`/`askResult`, `investigate`, `ensureFix`. La revue quotidienne par blocs est dans [`revue`].
//!
//! Les invites sont le CONTRAT : elles sont recopiées à l'octet de l'ancien code ; l'oracle (`oracle/u4`) compare la requête reçue par un
//! faux LiteLLM (modèle, invites, en-têtes, ordre des clés), jamais un appel réel (la clé a un budget borné).

use crate::alerts::{tranche16, AlertRow};
use crate::auth::espace_js;
use crate::config::Secret;
use crate::jsjson::{self, J};
use crate::source::client;
use crate::store::{Db, Val};
use std::time::Duration;

#[cfg(test)]
pub mod faux;
mod classe;
pub mod revue;
mod v8;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod oracle;

/// `Config["llm"]` : présent seulement quand `LLM_BASE_URL` est posée.
#[derive(Debug, Clone, PartialEq)]
pub struct Llm {
    pub base_url: String,
    pub api_key: Option<Secret>,
    pub model: String,
    pub summary_model: String,
    pub language: String,
    /// `LLM_TIMEOUT_MS` (300 000), lue au démarrage (écart 29).
    pub timeout_ms: u64,
    /// `LLM_CHUNK_CHARS` (12 000), `NaN` possible comme `Number("abc")`, lue au démarrage (écart 29).
    pub chunk_chars: f64,
}

/// `Number(s)` d'une variable d'environnement : vide = 0, illisible = NaN.
fn nombre_js(s: &str) -> f64 {
    let t = s.trim_matches(espace_js);
    if t.is_empty() {
        0.0
    } else {
        t.parse::<f64>().unwrap_or(f64::NAN)
    }
}

impl Llm {
    pub fn depuis(env: &dyn Fn(&str) -> Option<String>) -> Option<Llm> {
        let lire = |n: &str| env(n).filter(|v| !v.is_empty());
        let url = lire("LLM_BASE_URL")?;
        let modele = lire("LLM_MODEL").unwrap_or_else(|| "gpt-4o-mini".into());
        let delai = env("LLM_TIMEOUT_MS").map_or(300_000.0, |v| nombre_js(&v));
        Some(Llm {
            base_url: url.strip_suffix('/').unwrap_or(&url).to_string(),
            api_key: lire("LLM_API_KEY").map(Secret),
            summary_model: lire("LLM_SUMMARY_MODEL").unwrap_or_else(|| modele.clone()),
            model: modele,
            language: lire("LLM_LANGUAGE").unwrap_or_else(|| "en".into()),
            // Écart 29 : un délai négatif, infini ou illisible vaut le défaut (le TS lève une erreur à chaque appel).
            timeout_ms: if delai.is_finite() && delai >= 0.0 { delai as u64 } else { 300_000 },
            chunk_chars: env("LLM_CHUNK_CHARS").map_or(12_000.0, |v| nombre_js(&v)),
        })
    }

    fn langue(&self) -> &str {
        match self.language.as_str() {
            "fr" => "French",
            "en" => "English",
            "de" => "German",
            "nl" => "Dutch",
            "es" => "Spanish",
            autre => autre,
        }
    }
}

/// Longueur en unités UTF-16 (`String.length`) ; un substitut isolé porté par [`coupe16`] compte pour une unité.
pub fn long16(s: &str) -> usize {
    s.chars().map(|c| if substitut_isole(c).is_some() { 1 } else { c.len_utf16() }).sum()
}

/// Un substitut HAUT isolé (U+D800 à U+DBFF) ne tient pas dans une `String` : [`coupe16`] le porte par un caractère de l'usage privé du plan 16
/// (U+10F000 + écart), que [`chat`] réécrit en `\\udXXX` dans le corps JSON, comme `JSON.stringify` (JSON bien formé). Écart 4 fermé pour les
/// requêtes vers le LLM ; les journaux et avis gardent U+FFFD.
fn substitut_isole(c: char) -> Option<u16> {
    let n = c as u32;
    (0x10_F000..0x10_F400).contains(&n).then(|| (0xD800 + (n - 0x10_F000)) as u16)
}

/// `s.slice(0, n)` pour une charge utile envoyée au LLM (voir [`substitut_isole`]).
pub fn coupe16(s: &str, n: usize) -> String {
    let mut u = 0;
    let mut o = String::new();
    for c in s.chars() {
        let l = if substitut_isole(c).is_some() { 1 } else { c.len_utf16() };
        if u + l > n {
            if u < n {
                let mut b = [0u16; 2];
                c.encode_utf16(&mut b);
                o.push(char::from_u32(0x10_F000 + u32::from(b[0] - 0xD800)).unwrap_or('\u{fffd}'));
            }
            break;
        }
        u += l;
        o.push(c);
    }
    o
}

fn en_json_bien_forme(json: &str) -> String {
    json.chars().map(|c| substitut_isole(c).map_or_else(|| c.to_string(), |u| format!("\\u{u:04x}"))).collect()
}

fn objet(paires: Vec<(&str, J)>) -> J {
    J::Obj(paires.into_iter().map(|(k, v)| (k.to_string(), v)).collect())
}

/// Une complétion de chat (`chat()` du TS). Les erreurs sont les messages que l'ancien code lève : `LLM <code>: <début du corps>`,
/// `fetch failed`, `The operation was aborted due to timeout`, ou le message de V8 pour un JSON illisible.
///
/// SEUL point de sortie vers le modèle : les deux invites passent par `masque` (une même table de repères par envoi) ; si le masquage échoue,
/// aucune requête n'est faite.
pub fn chat(llm: &Llm, modele: &str, system: &str, user: &str, json: bool) -> Result<String, String> {
    let mut masque = crate::masque::Masque::default();
    let (system, user) = (masque.texte(system)?, masque.texte(user)?);
    let mut champs = vec![
        ("model", J::Str(modele.to_string())),
        ("temperature", J::Num(0.1)),
        ("messages", J::Arr(vec![objet(vec![("role", J::Str("system".into())), ("content", J::Str(system))]), objet(vec![("role", J::Str("user".into())), ("content", J::Str(user))])])),
    ];
    if json {
        champs.push(("response_format", objet(vec![("type", J::Str("json_object".into()))])));
    }
    let corps = en_json_bien_forme(&jsjson::chaine(&objet(champs)));
    let mut entetes = vec![("Content-Type".to_string(), "application/json".to_string())];
    if let Some(k) = llm.api_key.as_ref().filter(|k| !k.0.is_empty()) {
        entetes.push(("Authorization".to_string(), format!("Bearer {}", k.0)));
    }
    let url = format!("{}/chat/completions", llm.base_url);
    let delai = Duration::from_millis(llm.timeout_ms.max(1));
    let rep = client::requete_undici("POST", &url, &entetes, Some(corps.as_bytes()), delai).map_err(|m| {
        if m.contains("timed out") || m.contains("(os error 11)") {
            "The operation was aborted due to timeout".to_string()
        } else {
            "fetch failed".to_string()
        }
    })?;
    if !(200..300).contains(&rep.code) {
        return Err(format!("LLM {}: {}", rep.code, tranche16(&rep.texte(), 200)));
    }
    let j = jsjson::lire(&rep.texte()).map_err(|_| v8::message_json(&rep.texte()))?;
    extraire(&j)
}

/// `choices[0].message` : `content` s'il n'est pas vide, sinon `reasoning_content`, `reasoning`, `content`, `""`.
fn extraire(j: &J) -> Result<String, String> {
    if matches!(j, J::Null) {
        return Err("Cannot read properties of null (reading 'choices')".into());
    }
    let m = match j.get("choices") {
        None => return Err("Cannot read properties of undefined (reading '0')".into()),
        Some(J::Null) => return Err("Cannot read properties of null (reading '0')".into()),
        Some(J::Arr(v)) => v.first().and_then(|c| c.get("message")),
        Some(_) => None,
    };
    let Some(m) = m else { return Ok(String::new()) };
    let champ = |n: &str| m.get(n).filter(|v| !matches!(v, J::Null));
    match m.get("content") {
        Some(J::Str(c)) if !c.trim_matches(espace_js).is_empty() => return Ok(c.clone()),
        None | Some(J::Null | J::Str(_)) => {}
        Some(_) => return Err("m?.content?.trim is not a function".into()),
    }
    // Écart 30 : un champ de réponse qui n'est pas une chaîne est converti en texte (le TS le rend tel quel puis échoue plus loin).
    Ok(champ("reasoning_content").or_else(|| champ("reasoning")).or_else(|| champ("content")).map(J::en_chaine).unwrap_or_default())
}

fn rogne(s: &str) -> &str {
    s.trim_matches(espace_js)
}

/// Résumé en deux phrases et titre court d'une alerte envoyée, dans la langue configurée. Modèle de résumé.
pub fn summarize_alert(llm: &Llm, a: &AlertRow) -> Result<(String, String), String> {
    let system = format!(
        "You triage Docker container alerts for an operator. Answer in {}. Return JSON {{\"title\": string, \"summary\": string}}. title: under 90 characters, \"<container> <what happened> — <cause>\". summary: 2 sentences, quote the exact error, say what to check. No speculation beyond the evidence.",
        llm.langue()
    );
    let user = format!("Container: {}\nRule: {}\nKind: {}\nEvidence:\n{}", a.container_name.as_deref().unwrap_or("null"), a.source, a.kind, coupe16(a.sample.as_deref().unwrap_or(""), 3000));
    let out = chat(llm, &llm.summary_model, &system, &user, true)?;
    let j = jsjson::lire(&out).map_err(|_| v8::message_json(&out))?;
    if matches!(j, J::Null) {
        return Err("Cannot read properties of null (reading 'title')".into());
    }
    // Écart 31 : un `title` ou `summary` qui n'est pas une chaîne est traité comme absent.
    let chaine = |n: &str| match j.get(n) {
        Some(J::Str(s)) => Some(s.clone()),
        _ => None,
    };
    Ok((chaine("title").or_else(|| a.title.clone()).unwrap_or_default(), chaine("summary").unwrap_or_default()))
}

/// Question ponctuelle de l'opérateur sur une alerte, un constat ou un conteneur (« Ask about this » du Cloud). Modèle de résumé.
pub fn ask_about(llm: &Llm, topic: &str, evidence: &str, question: &str) -> Result<String, String> {
    let system = format!("You are the operator's assistant for a self-hosted Dozzle. Answer in {}. Be concrete: quote the evidence, say what to check, what to change. No filler. If the evidence is thin, say so.", llm.langue());
    let q = rogne(question);
    let user = format!("Topic:\n{topic}\n\nEvidence:\n{}\n\nQuestion: {}", coupe16(evidence, 12_000), if q.is_empty() { "What happened, why, and what should I do?" } else { q });
    chat(llm, &llm.summary_model, &system, &user, false)
}

/// Issue visible d'une question : réponse, ou avis (jamais rien). `model` : celui qui a répondu (`investigate`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reponse {
    pub ask: Option<String>,
    pub notice: Option<String>,
    pub model: Option<String>,
}

/// `askAbout` avec une issue visible : une réponse vide ou une erreur devient un avis, et chaque appel est journalisé.
pub fn ask_result(llm: &Llm, topic: &str, evidence: &str, question: &str, horloge: &dyn Fn() -> i64, log: &dyn Fn(&str)) -> Reponse {
    let t0 = horloge();
    match ask_about(llm, topic, evidence, question) {
        Ok(brut) => {
            let out = rogne(&brut).to_string();
            log(&format!("ask: model={} ms={} chars={}", llm.summary_model, horloge() - t0, long16(&out)));
            if out.is_empty() {
                let fr = llm.language == "fr";
                return Reponse { notice: Some(if fr { "Le modèle n'a rien rendu. Réessayez ou précisez la question." } else { "The model returned nothing. Try again or make the question more specific." }.into()), ..Default::default() };
            }
            Reponse { ask: Some(out), ..Default::default() }
        }
        Err(e) => {
            log(&format!("ask: model={} ms={} error={}", llm.summary_model, horloge() - t0, tranche16(&e, 120)));
            Reponse { notice: Some(tranche16(&e, 240)), ..Default::default() }
        }
    }
}

/// Invite dédiée de « Ask about this » (ticket 4310) : elle lance l'enquête elle-même.
fn investigate_prompt(llm: &Llm) -> String {
    format!(
        "You investigate a Docker incident for the operator of a self-hosted Dozzle. Answer in {}. The evidence below (logs, events, related alerts) was gathered for you: do not ask for it. Structure the answer in three short parts: 1) What happened, quoting the exact error line. 2) Most likely cause, and how sure you are. 3) What to check or change first. If the evidence is not enough, say the cause is still unclear and name the missing piece. No filler.",
        llm.langue()
    )
}

/// « Ask about this » riche : `LLM_MODEL` d'abord, `LLM_SUMMARY_MODEL` s'il échoue ou ne rend rien, puis un avis explicite. Jamais vide.
pub fn investigate(llm: &Llm, topic: &str, evidence: &str, question: &str, horloge: &dyn Fn() -> i64, log: &dyn Fn(&str)) -> Reponse {
    let mut modeles: Vec<&str> = vec![];
    for m in [llm.model.as_str(), llm.summary_model.as_str()] {
        if !m.is_empty() && !modeles.contains(&m) {
            modeles.push(m);
        }
    }
    let q = rogne(question);
    let user = format!("Topic:\n{topic}\n\nEvidence:\n{}\n\nQuestion: {}", coupe16(evidence, 12_000), if q.is_empty() { "Investigate: what happened, why, and what should I do?" } else { q });
    let mut derniere = String::new();
    for m in &modeles {
        let t0 = horloge();
        match chat(llm, m, &investigate_prompt(llm), &user, false) {
            Ok(brut) => {
                let out = rogne(&brut).to_string();
                log(&format!("ask: model={m} ms={} chars={} rich=1", horloge() - t0, long16(&out)));
                if !out.is_empty() {
                    return Reponse { ask: Some(out), model: Some((*m).to_string()), ..Default::default() };
                }
                derniere = "empty".into();
            }
            Err(e) => {
                derniere = tranche16(&e, 120);
                log(&format!("ask: model={m} ms={} error={derniere} rich=1", horloge() - t0));
            }
        }
    }
    let liste = modeles.join(", ");
    let avis = if llm.language == "fr" {
        format!("Aucun modèle n'a répondu ({liste} : {derniere}). Réessayez dans un instant ou posez une question plus précise.")
    } else {
        format!("No model answered ({liste}: {derniere}). Try again in a moment or ask something more specific.")
    };
    Reponse { notice: Some(avis), ..Default::default() }
}

/// Le constat dont on génère le correctif (`f` du TS).
pub struct Constat<'a> {
    pub id: i64,
    pub headline: &'a str,
    pub why: Option<&'a str>,
    pub fix: Option<&'a str>,
    pub containers: &'a str,
}

/// Un constat ne s.affiche jamais sans correctif suggéré : le génère avec le modèle de résumé quand la revue l'a laissé vide.
pub fn ensure_fix(db: &Db, llm: &Llm, f: &Constat, evidence: &str, log: &dyn Fn(&str)) -> String {
    let Constat { id, headline, why, fix, containers } = *f;
    if let Some(f) = fix.filter(|f| !rogne(f).is_empty()) {
        return f.to_string();
    }
    let system = format!("You write the suggested fix of a Docker log finding, in {}. One or two sentences, concrete (what to check, what to change), no filler.", llm.langue());
    let user = format!("Finding: {headline}\nWhy: {}\nContainers: {containers}\nLogs:\n{}", why.unwrap_or(""), coupe16(evidence, 4000));
    match chat(llm, &llm.summary_model, &system, &user, false) {
        Ok(brut) => {
            let out = rogne(&brut).to_string();
            if out.is_empty() {
                return String::new();
            }
            match db.requete("UPDATE findings SET fix=? WHERE id=? AND (fix IS NULL OR fix='')", &[Val::Text(out.clone()), Val::Int(id)]) {
                Ok(_) => {
                    log(&format!("finding {id}: fix generated by {}", llm.summary_model));
                    out
                }
                Err(e) => {
                    log(&format!("finding {id}: fix generation failed {}", tranche16(&e, 100)));
                    String::new()
                }
            }
        }
        Err(e) => {
            log(&format!("finding {id}: fix generation failed {}", tranche16(&e, 100)));
            String::new()
        }
    }
}
