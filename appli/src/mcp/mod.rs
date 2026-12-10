//! Serveur MCP « streamable HTTP » sans session (port de `src/mcp/tools.ts`, `src/mcp/tokens.ts` et du gestionnaire `/mcp` de `index.ts`).
//! Le SDK MCP 1.32.2 et zod 4.6.7 de l'ancien TS sont reproduits à la main : protocole JSON-RPC, validation des messages et des
//! arguments, mêmes codes et mêmes textes d'erreur (oracle : l'ancien code exécuté, `oracle/u3/`).

pub mod defs;
pub mod fmt;
pub mod outils;
pub mod zod;

#[cfg(test)]
mod tests;

use crate::http::{Requete, Reponse};
use crate::jsjson::{self, J};
use crate::source::dozzle::Dozzle;
use crate::store::Val;
use crate::tz::Fuseau;
use crate::webhook::Etat;
use std::sync::Mutex;
use zod::{valider, Args, Outil};

pub const VERSION: &str = "0.1.0";
const VERSIONS: [&str; 5] = ["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05", "2024-10-07"];

/// Réglages lus au démarrage (`Config` du TS pour l'instance et les outils).
pub struct Rt {
    pub fuseau: Fuseau,
    pub instance: String,
    pub instance_nom: String,
    pub instance_url: String,
    pub allow_actions: bool,
    pub llm: bool,
    pub webhook_secret: Option<String>,
    pub webhook_base: String,
    /// `MCP_TOKEN` : jeton global (le « litellm » du TS).
    pub mcp_token: Option<String>,
    pub base_path: String,
}

pub struct Mcp {
    pub r: Rt,
    pub dz: Mutex<Dozzle>,
    pub(crate) outils: Vec<Outil>,
}

fn json_rep(code: u16, corps: String) -> Reponse {
    Reponse { code, entetes: vec![("Content-Type".into(), "application/json".into())], corps: corps.into_bytes() }
}

fn erreur_sdk(code: u16, c: i64, msg: &str) -> Reponse {
    json_rep(code, jsjson::chaine(&J::Obj(vec![("jsonrpc".into(), s("2.0")), ("error".into(), J::Obj(vec![("code".into(), J::Num(c as f64)), ("message".into(), s(msg))])), ("id".into(), J::Null)])))
}

fn s(x: &str) -> J {
    J::Str(x.to_string())
}

fn entier_sur(x: f64) -> bool {
    x.fract() == 0.0 && x.abs() <= zod::SAFE_MAX
}

enum Msg {
    Requete { id: J, methode: String, params: Option<J> },
    Autre,
}

fn params_ok(p: Option<&J>) -> bool {
    match p {
        None => true,
        Some(J::Obj(c)) => match c.iter().find(|(k, _)| k == "_meta") {
            None => true,
            Some((_, J::Obj(m))) => match m.iter().find(|(k, _)| k == "progressToken") {
                None => true,
                Some((_, J::Str(_))) => true,
                Some((_, J::Num(n))) => entier_sur(*n),
                _ => false,
            },
            _ => false,
        },
        _ => false,
    }
}

/// `JSONRPCMessageSchema` : requête, notification, réponse ou erreur, objets stricts.
fn message(m: &J) -> Option<Msg> {
    let J::Obj(c) = m else { return None };
    let cles: Vec<&str> = c.iter().map(|(k, _)| k.as_str()).collect();
    if m.get("jsonrpc") != Some(&s("2.0")) {
        return None;
    }
    let id_ok = |id: Option<&J>| matches!(id, Some(J::Str(_))) || matches!(id, Some(J::Num(n)) if entier_sur(*n));
    if let Some(J::Str(methode)) = m.get("method") {
        if !cles.iter().all(|k| matches!(*k, "jsonrpc" | "id" | "method" | "params")) || !params_ok(m.get("params")) {
            return None;
        }
        return match m.get("id") {
            None => Some(Msg::Autre),
            Some(id) if id_ok(Some(id)) => Some(Msg::Requete { id: id.clone(), methode: methode.clone(), params: m.get("params").cloned() }),
            _ => None,
        };
    }
    if m.get("method").is_some() || !id_ok(m.get("id")) {
        return None;
    }
    match (m.get("result"), m.get("error")) {
        (Some(J::Obj(_)), None) if cles.iter().all(|k| matches!(*k, "jsonrpc" | "id" | "result")) => Some(Msg::Autre),
        (None, Some(e @ J::Obj(_))) if cles.iter().all(|k| matches!(*k, "jsonrpc" | "id" | "error")) => {
            let ok = matches!(e.get("code"), Some(J::Num(n)) if n.fract() == 0.0) && matches!(e.get("message"), Some(J::Str(_)));
            ok.then_some(Msg::Autre)
        }
        _ => None,
    }
}

fn issue(attendu: &str, recu: &str, chemin: &[&str]) -> J {
    J::Obj(vec![
        ("expected".into(), s(attendu)),
        ("code".into(), s("invalid_type")),
        ("path".into(), J::Arr(chemin.iter().map(|c| s(c)).collect())),
        ("message".into(), s(&format!("Invalid input: expected {attendu}, received {recu}"))),
    ])
}

fn verifie(v: Option<&J>, attendu: &str, chemin: &[&str], issues: &mut Vec<J>) -> bool {
    let bon = match attendu {
        "string" => matches!(v, Some(J::Str(_))),
        _ => matches!(v, Some(J::Obj(_))),
    };
    if !bon {
        issues.push(issue(attendu, zod::recu(v), chemin));
    }
    bon
}

fn rep_ok(id: &J, resultat: J) -> J {
    J::Obj(vec![("result".into(), resultat), ("jsonrpc".into(), s("2.0")), ("id".into(), id.clone())])
}

fn rep_err(id: &J, code: i64, msg: &str) -> J {
    J::Obj(vec![("jsonrpc".into(), s("2.0")), ("id".into(), id.clone()), ("error".into(), J::Obj(vec![("code".into(), J::Num(code as f64)), ("message".into(), s(msg))]))])
}

fn texte_rep(t: &str, erreur: bool) -> J {
    let mut o = vec![("content".to_string(), J::Arr(vec![J::Obj(vec![("type".into(), s("text")), ("text".into(), s(t))])]))];
    if erreur {
        o.push(("isError".into(), J::Bool(true)));
    }
    J::Obj(o)
}

/// `toolOf` : le nom d'outil d'un corps JSON-RPC, pour `mcp_calls`.
fn nom_outil(corps: &J) -> String {
    let un = |m: &J| -> String {
        let J::Obj(_) = m else { return String::new() };
        match m.get("method") {
            Some(J::Str(x)) if x == "tools/call" => match m.get("params").and_then(|p| p.get("name")) {
                None | Some(J::Null) => "tools/call".into(),
                Some(n) => n.en_chaine(),
            },
            Some(J::Str(x)) => x.clone(),
            _ => String::new(),
        }
    };
    match corps {
        J::Arr(a) => {
            let noms: Vec<String> = a.iter().map(un).filter(|n| !n.is_empty()).collect();
            if noms.is_empty() {
                "batch".into()
            } else {
                noms.join(",")
            }
        }
        autre => {
            let n = un(autre);
            if n.is_empty() {
                "request".into()
            } else {
                n
            }
        }
    }
}

fn egal_constant(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

impl Mcp {
    pub fn new(r: Rt, dz: Dozzle) -> Mcp {
        Mcp { r, dz: Mutex::new(dz), outils: defs::catalogue() }
    }

    /// `None` : la requête n'est pas pour `/mcp`.
    pub fn traiter(&self, etat: &Etat, req: &Requete, now: i64) -> Option<Reponse> {
        let ch = req.chemin.as_str();
        if ch != "/mcp" && ch != format!("{}/mcp", self.r.base_path) {
            return None;
        }
        let texte = |c: u16, t: &str| Reponse::texte(c, t);
        let presente = req.entete("authorization").and_then(|h| h.strip_prefix("Bearer ")).unwrap_or("").to_string();
        let (mintes, qui) = {
            let db = etat.db.lock().unwrap_or_else(|p| p.into_inner());
            let mut qui: Option<(Option<i64>, String)> = None;
            if !presente.is_empty() && self.r.mcp_token.as_deref().is_some_and(|t| !t.is_empty() && egal_constant(presente.as_bytes(), t.as_bytes())) {
                qui = Some((None, "litellm".into()));
            } else if !presente.is_empty() {
                if let Ok(l) = db.requete("SELECT id, name, hash FROM api_tokens WHERE hash=? AND revoked=0", &[Val::Text(crate::sha256::hex(presente.as_bytes()))]) {
                    if let Some(l) = l.first() {
                        qui = Some((l[0].entier(), l[1].texte().unwrap_or("").to_string()));
                    }
                }
            }
            let mintes = db.requete("SELECT count(*) n FROM api_tokens WHERE revoked=0", &[]).ok().and_then(|l| l.first().and_then(|x| x[0].entier())).unwrap_or(0);
            (mintes, qui)
        };
        crate::auth::poser_acteur(qui.as_ref().map(|(_, n)| n.clone()));
        let global_pose = self.r.mcp_token.as_deref().is_some_and(|t| !t.is_empty());
        if (global_pose || mintes > 0) && qui.is_none() {
            return Some(texte(401, "unauthorized"));
        }
        if req.methode != "POST" {
            return Some(texte(405, "method not allowed"));
        }
        let corps = match jsjson::lire(&String::from_utf8_lossy(&req.corps)) {
            Ok(j) => j,
            Err(_) => return Some(texte(500, "internal error")),
        };
        let debut = std::time::Instant::now();
        let rep = self.sdk(etat, req, &corps, now);
        if let Some((id, nom)) = qui {
            let ms = debut.elapsed().as_millis() as i64;
            let d = etat.db.lock().unwrap_or_else(|p| p.into_inner());
            let outil = crate::alerts::tranche16(&nom_outil(&corps), 80);
            let _ = d.requete("INSERT INTO mcp_calls(ts,token_name,tool,ms) VALUES(?,?,?,?)", &[Val::Int(now), Val::Text(nom), Val::Text(outil), Val::Int(ms.max(0))]);
            if let Some(id) = id {
                let _ = d.requete("UPDATE api_tokens SET last_used=?, calls=calls+1 WHERE id=?", &[Val::Int(now), Val::Int(id)]);
            }
        }
        Some(rep)
    }

    /// `StreamableHTTPServerTransport.handleRequest` (sans session, réponse JSON).
    fn sdk(&self, etat: &Etat, req: &Requete, corps: &J, now: i64) -> Reponse {
        let accepte = req.entete("accept").unwrap_or("");
        if !(accepte.contains("application/json") && accepte.contains("text/event-stream")) {
            return erreur_sdk(406, -32000, "Not Acceptable: Client must accept both application/json and text/event-stream");
        }
        if !req.entete("content-type").unwrap_or("").contains("application/json") {
            return erreur_sdk(415, -32000, "Unsupported Media Type: Content-Type must be application/json");
        }
        let brut: Vec<&J> = match corps {
            J::Arr(a) => a.iter().collect(),
            autre => vec![autre],
        };
        let mut msgs = Vec::new();
        for m in brut {
            match message(m) {
                Some(x) => msgs.push(x),
                None => return erreur_sdk(400, -32700, "Parse error: Invalid JSON-RPC message"),
            }
        }
        let init = msgs.iter().any(|m| matches!(m, Msg::Requete { methode, .. } if methode == "initialize"));
        if !init {
            if let Some(v) = req.entete("mcp-protocol-version") {
                if !VERSIONS.contains(&v) {
                    return erreur_sdk(400, -32000, &format!("Bad Request: Unsupported protocol version: {v} (supported versions: {})", VERSIONS.join(", ")));
                }
            }
        }
        let mut reps: Vec<J> = Vec::new();
        for m in &msgs {
            if let Msg::Requete { id, methode, params } = m {
                reps.push(self.requete(etat, id, methode, params.as_ref(), now));
            }
        }
        match reps.len() {
            0 => Reponse { code: 202, entetes: vec![], corps: vec![] },
            1 => json_rep(200, jsjson::chaine(&reps[0])),
            _ => json_rep(200, jsjson::chaine(&J::Arr(reps))),
        }
    }

    fn requete(&self, etat: &Etat, id: &J, methode: &str, params: Option<&J>, now: i64) -> J {
        let echec_zod = |issues: Vec<J>| rep_err(id, -32603, &jsjson::indente(&J::Arr(issues), 2));
        match methode {
            "ping" => rep_ok(id, J::Obj(vec![])),
            "initialize" => {
                let mut issues = Vec::new();
                if verifie(params, "object", &["params"], &mut issues) {
                    let p = params;
                    verifie(p.and_then(|p| p.get("protocolVersion")), "string", &["params", "protocolVersion"], &mut issues);
                    verifie(p.and_then(|p| p.get("capabilities")), "object", &["params", "capabilities"], &mut issues);
                    let ci = p.and_then(|p| p.get("clientInfo"));
                    if verifie(ci, "object", &["params", "clientInfo"], &mut issues) {
                        verifie(ci.and_then(|c| c.get("name")), "string", &["params", "clientInfo", "name"], &mut issues);
                        verifie(ci.and_then(|c| c.get("version")), "string", &["params", "clientInfo", "version"], &mut issues);
                    }
                }
                if !issues.is_empty() {
                    return echec_zod(issues);
                }
                let demande = params.and_then(|p| p.get("protocolVersion")).and_then(J::as_str).unwrap_or("");
                let version = if VERSIONS.contains(&demande) { demande } else { VERSIONS[0] };
                rep_ok(
                    id,
                    J::Obj(vec![
                        ("protocolVersion".into(), s(version)),
                        ("capabilities".into(), J::Obj(vec![("tools".into(), J::Obj(vec![("listChanged".into(), J::Bool(true))]))])),
                        ("serverInfo".into(), J::Obj(vec![("name".into(), s("dozzle-reporting")), ("version".into(), s(VERSION))])),
                    ]),
                )
            }
            "tools/list" => {
                if let Some(c) = params.and_then(|p| p.get("cursor")) {
                    let mut issues = Vec::new();
                    verifie(Some(c), "string", &["params", "cursor"], &mut issues);
                    if !issues.is_empty() {
                        return echec_zod(issues);
                    }
                }
                rep_ok(id, J::Obj(vec![("tools".into(), J::Arr(self.outils.iter().map(Outil::en_json).collect()))]))
            }
            "tools/call" => {
                let mut issues = Vec::new();
                if verifie(params, "object", &["params"], &mut issues) {
                    verifie(params.and_then(|p| p.get("name")), "string", &["params", "name"], &mut issues);
                    if let Some(a) = params.and_then(|p| p.get("arguments")) {
                        verifie(Some(a), "record", &["params", "arguments"], &mut issues);
                    }
                }
                if !issues.is_empty() {
                    return echec_zod(issues);
                }
                let nom = params.and_then(|p| p.get("name")).and_then(J::as_str).unwrap_or("");
                let args = params.and_then(|p| p.get("arguments")).cloned().unwrap_or(J::Obj(vec![]));
                rep_ok(id, self.appel(etat, nom, &args, now))
            }
            _ => rep_err(id, -32601, "Method not found"),
        }
    }

    fn appel(&self, etat: &Etat, nom: &str, args: &J, now: i64) -> J {
        let Some(outil) = self.outils.iter().find(|o| o.nom == nom) else { return texte_rep(&format!("MCP error -32602: Tool {nom} not found"), true) };
        match valider(&outil.params, args) {
            Err(m) => texte_rep(&format!("MCP error -32602: Input validation error: Invalid arguments for tool {nom}: {}", m.join("\n")), true),
            Ok(v) => {
                let r = outils::Appel { m: self, etat, now }.executer(nom, &Args(v));
                texte_rep(&r.texte, r.erreur)
            }
        }
    }
}
