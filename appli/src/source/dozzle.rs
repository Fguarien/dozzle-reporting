//! Client de Dozzle pour le collecteur (port de `DozzleClient` : `headers`, `login`, `request`, `nativeTool`, `inspect`).
//! Jamais `/api/events/stream`. Trois modes d'auth, comme le TS : `none`, `forward-proxy` (en-têtes d'identité posés par nous),
//! `simple` (POST `/api/token`, cookie `jwt=`, un seul nouvel essai sur 401).
//!
//! Écart 11 : le TS ouvre une session MCP (`initialize` + `notifications/initialized`) à CHAQUE appel quand Dozzle ne rend pas
//! d'`Mcp-Session-Id` (cas mesuré en production, le 2026-12-09) ; le port n'initialise qu'une fois, et recommence sur 400/404 comme le TS.

use super::client::{self, Rep};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq)]
pub enum Auth {
    Aucune,
    ForwardProxy { entete_utilisateur: String, utilisateur: String, entete_roles: Option<String>, roles: Option<String> },
    Simple { utilisateur: String, mot_de_passe: String },
}

impl Auth {
    /// `DOZZLE_AUTH` et variables associées (mêmes noms et défauts que `authFromEnv`). Valeur vide = non posée.
    pub fn depuis_env(env: &dyn Fn(&str) -> Option<String>) -> Auth {
        let lire = |n: &str| env(n).filter(|v| !v.is_empty());
        match lire("DOZZLE_AUTH").as_deref() {
            Some("forward-proxy") => Auth::ForwardProxy {
                entete_utilisateur: lire("DOZZLE_PROXY_USER_HEADER").unwrap_or_else(|| "Remote-User".into()),
                utilisateur: lire("DOZZLE_PROXY_USER").unwrap_or_else(|| "dozzle-reporting".into()),
                entete_roles: lire("DOZZLE_PROXY_ROLES_HEADER"),
                roles: Some(lire("DOZZLE_PROXY_ROLES").unwrap_or_else(|| "all".into())),
            },
            Some("simple") => Auth::Simple { utilisateur: lire("DOZZLE_USERNAME").unwrap_or_default(), mot_de_passe: lire("DOZZLE_PASSWORD").unwrap_or_default() },
            _ => Auth::Aucune,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ErrDozzle {
    /// 0 = transport (connexion, lecture, JSON).
    pub statut: u16,
    pub message: String,
}

impl std::fmt::Display for ErrDozzle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.message)
    }
}

fn transport(m: String) -> ErrDozzle {
    ErrDozzle { statut: 0, message: m }
}

pub struct Dozzle {
    pub url: String,
    pub auth: Auth,
    /// `DOZZLE_MCP_TOKEN` (jeton porteur du MCP natif), jamais journalisé.
    pub jeton_mcp: Option<String>,
    pub delai: Duration,
    cookie: Option<String>,
    /// Vrai : les requêtes sont écrites comme le `fetch` de Node (octets comparés à l'oracle, unité 2) ; faux : client du collecteur.
    pub undici: bool,
    mcp_initialise: bool,
    session: Option<String>,
}

/// `URLSearchParams` : tout est encodé sauf `*-._` et les alphanumériques ; l'espace devient `+`.
pub(crate) fn formulaire(v: &str) -> String {
    let mut o = String::new();
    for b in v.bytes() {
        match b {
            b' ' => o.push('+'),
            b'*' | b'-' | b'.' | b'_' => o.push(b as char),
            _ if b.is_ascii_alphanumeric() => o.push(b as char),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

/// `eventMessage` du TS : le champ `m` d'une ligne `jsonl` de Dozzle (texte, tableau d'événements ou objet).
fn message_evenement(m: Option<&crate::jsjson::J>) -> String {
    use crate::jsjson::{chaine, J};
    match m {
        Some(J::Str(s)) => s.clone(),
        Some(J::Arr(a)) => a
            .iter()
            .map(|x| match x {
                J::Obj(_) | J::Arr(_) if x.get("m").is_some() => message_evenement(x.get("m")),
                _ => message_evenement(Some(x)),
            })
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Some(o @ J::Obj(_)) => match (o.get("message"), o.get("msg")) {
            (Some(J::Str(s)), _) | (_, Some(J::Str(s))) => s.clone(),
            _ => chaine(o),
        },
        None | Some(J::Null) => String::new(),
        Some(x) => x.en_chaine(),
    }
}

fn coupe(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

impl Dozzle {
    pub fn new(url: &str, auth: Auth, jeton_mcp: Option<String>, delai: Duration) -> Dozzle {
        Dozzle { url: url.trim_end_matches('/').to_string(), auth, jeton_mcp, delai, cookie: None, undici: false, mcp_initialise: false, session: None }
    }

    fn connexion(&mut self) -> Result<(), ErrDozzle> {
        let Auth::Simple { utilisateur, mot_de_passe } = &self.auth else { return Ok(()) };
        let corps = format!("username={}&password={}", client::encoder(utilisateur), client::encoder(mot_de_passe));
        let h = [("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string())];
        let r = client::requete("POST", &format!("{}/api/token", self.url), &h, Some(corps.as_bytes()), self.delai).map_err(transport)?;
        let jwt = r.entetes.iter().filter(|(k, _)| k.eq_ignore_ascii_case("set-cookie")).find_map(|(_, v)| v.split(';').map(str::trim).find(|p| p.starts_with("jwt=") && p.len() > 4).map(str::to_string));
        match jwt {
            Some(j) => {
                self.cookie = Some(j);
                Ok(())
            }
            None => Err(ErrDozzle { statut: r.code, message: "Dozzle login failed (no jwt cookie)".into() }),
        }
    }

    fn entetes(&mut self, supp: &[(String, String)]) -> Result<Vec<(String, String)>, ErrDozzle> {
        let mut h: Vec<(String, String)> = supp.to_vec();
        match self.auth.clone() {
            Auth::ForwardProxy { entete_utilisateur, utilisateur, entete_roles, roles } => {
                h.push((entete_utilisateur, utilisateur));
                if let (Some(k), Some(v)) = (entete_roles, roles) {
                    h.push((k, v));
                }
            }
            Auth::Simple { .. } => {
                if self.cookie.is_none() {
                    self.connexion()?;
                }
                if let Some(c) = &self.cookie {
                    h.push(("Cookie".into(), c.clone()));
                }
            }
            Auth::Aucune => {}
        }
        Ok(h)
    }

    fn envoyer(&self, methode: &str, url: &str, h: &[(String, String)], corps: Option<&[u8]>) -> Result<Rep, String> {
        if self.undici {
            client::requete_undici(methode, url, h, corps, self.delai)
        } else {
            client::requete(methode, url, h, corps, self.delai)
        }
    }

    /// `request` du TS : en mode `simple`, un 401 jette le cookie et recommence une fois.
    pub fn requete(&mut self, methode: &str, chemin: &str, supp: &[(String, String)], corps: Option<&[u8]>) -> Result<Rep, ErrDozzle> {
        let url = format!("{}{chemin}", self.url);
        let h = self.entetes(supp)?;
        let r = self.envoyer(methode, &url, &h, corps).map_err(transport)?;
        if r.code == 401 && matches!(self.auth, Auth::Simple { .. }) {
            self.cookie = None;
            let h = self.entetes(supp)?;
            return self.envoyer(methode, &url, &h, corps).map_err(transport);
        }
        Ok(r)
    }

    fn poster_mcp(&mut self, corps: &str) -> Result<(Option<String>, Option<Value>), ErrDozzle> {
        let mut h = vec![("Content-Type".to_string(), "application/json".to_string()), ("Accept".to_string(), "application/json, text/event-stream".to_string())];
        if let Some(s) = &self.session {
            h.push(("Mcp-Session-Id".into(), s.clone()));
        }
        if let Some(t) = &self.jeton_mcp {
            h.push(("Authorization".into(), format!("Bearer {t}")));
        }
        let r = self.requete("POST", "/api/mcp", &h, Some(corps.as_bytes()))?;
        let brut = r.texte();
        if !(200..300).contains(&r.code) {
            return Err(ErrDozzle { statut: r.code, message: format!("native MCP {} {}", r.code, coupe(&brut, 200)) });
        }
        let sid = r.entete("mcp-session-id").map(str::to_string).or_else(|| self.session.clone());
        let mut dernier = None;
        for l in brut.lines().filter(|l| l.starts_with("data:")) {
            dernier = Some(serde_json::from_str::<Value>(&l[5..]).map_err(|e| transport(format!("MCP : JSON illisible : {e}")))?);
        }
        if dernier.is_none() && !brut.trim().is_empty() {
            dernier = Some(serde_json::from_str::<Value>(&brut).map_err(|e| transport(format!("MCP : JSON illisible : {e}")))?);
        }
        Ok((sid, dernier))
    }

    fn initialiser(&mut self) -> Result<(), ErrDozzle> {
        self.session = None;
        let (sid, _) = self.poster_mcp(r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"dozzle-reporting","version":"0.1.0"}}}"#)?;
        self.session = sid;
        self.poster_mcp(r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#)?;
        self.mcp_initialise = true;
        Ok(())
    }

    /// `nativeTool` : un outil du MCP natif de Dozzle ; rend le texte du résultat.
    pub fn outil(&mut self, nom: &str, args: &Value) -> Result<String, ErrDozzle> {
        self.outil_ordonne(nom, &args.to_string())
    }

    /// Même appel, arguments déjà écrits (l'ordre des clés est celui de l'appelant : le TS écrit `host`, `container_id`, `limit`, ...).
    pub fn outil_ordonne(&mut self, nom: &str, args: &str) -> Result<String, ErrDozzle> {
        if !self.mcp_initialise {
            self.initialiser()?;
        }
        let appel = format!(r#"{{"jsonrpc":"2.0","id":2,"method":"tools/call","params":{{"name":{},"arguments":{args}}}}}"#, Value::String(nom.to_string()));
        let (_, msg) = match self.poster_mcp(&appel) {
            Err(e) if e.statut == 400 || e.statut == 404 => {
                self.initialiser()?;
                self.poster_mcp(&appel)?
            }
            autre => autre?,
        };
        let msg = msg.unwrap_or(Value::Null);
        if let Some(e) = msg.get("error") {
            return Err(ErrDozzle { statut: 500, message: e.get("message").and_then(Value::as_str).unwrap_or("").to_string() });
        }
        let texte = msg.pointer("/result/content").and_then(Value::as_array).map(|c| c.iter().map(|x| x.get("text").and_then(Value::as_str).unwrap_or("")).collect::<Vec<_>>().join("\n")).unwrap_or_default();
        if msg.pointer("/result/isError").and_then(Value::as_bool) == Some(true) {
            return Err(ErrDozzle { statut: 500, message: texte });
        }
        Ok(texte)
    }

    /// Le TS lance jusqu'à 8 lectures de journaux À LA FOIS (`mapLimit(…, 8, …)`) : aucune n'a encore de session MCP, chacune fait donc sa
    /// propre poignée de main (écart 27). On l'imite : `k` poignées de main avant les `k` appels (écart sans effet sur les réponses).
    pub fn amorcer_concurrent(&mut self, k: usize) {
        if !self.mcp_initialise {
            for _ in 0..k {
                if self.initialiser().is_err() {
                    break;
                }
            }
        }
    }

    /// Liste des conteneurs, étiquettes comprises (spike du 2026-12-09 : ~0,5 Mo, ~0,5 s, ne passe pas par le flux d'événements).
    pub fn liste_conteneurs(&mut self) -> Result<Vec<Value>, ErrDozzle> {
        let t = self.outil("list_containers", &json!({"include_labels": true}))?;
        let v: Value = serde_json::from_str(&t).map_err(|e| transport(format!("list_containers : JSON illisible : {e}")))?;
        match v {
            Value::Array(a) => Ok(a),
            _ => Err(transport("list_containers : tableau attendu".into())),
        }
    }

    /// `json()` du TS : requête JSON (`Accept` puis `Content-Type`), erreur `<méthode> <chemin> → <code> <début du corps>` si le statut n'est
    /// pas 2xx ; corps vide → `None`. La réponse est lue par `jsjson` (ordre des clés conservé).
    pub fn json(&mut self, methode: &str, chemin: &str, corps: Option<&str>) -> Result<Option<crate::jsjson::J>, ErrDozzle> {
        let mut h = vec![("Accept".to_string(), "application/json".to_string())];
        if corps.is_some() {
            h.push(("Content-Type".into(), "application/json".into()));
        }
        let r = self.requete(methode, chemin, &h, corps.map(str::as_bytes))?;
        let t = r.texte();
        if !(200..300).contains(&r.code) {
            return Err(ErrDozzle { statut: r.code, message: format!("{methode} {chemin} → {} {}", r.code, crate::alerts::tranche16(&t, 300)) });
        }
        if t.is_empty() {
            return Ok(None);
        }
        crate::jsjson::lire(&t).map(Some).map_err(transport)
    }

    /// `version()` du TS : texte de `/api/version`, balises retirées.
    pub fn version_texte(&mut self) -> Result<String, ErrDozzle> {
        let r = self.requete("GET", "/api/version", &[], None)?;
        let t = r.texte();
        let mut o = String::new();
        let mut dedans = false;
        let mut brut = String::new();
        for c in t.chars() {
            match (dedans, c) {
                (false, '<') => {
                    brut.push(c);
                    dedans = true;
                }
                (true, '>') => {
                    dedans = false;
                    brut.clear();
                }
                (true, _) => brut.push(c),
                (false, _) => o.push(c),
            }
        }
        // `<[^>]+>` : un « < » jamais refermé reste du texte.
        o.push_str(&brut);
        Ok(o.trim_matches(crate::auth::espace_js).to_string())
    }

    /// `hosts()` du TS : le tableau `"hosts":[...]` de la page d'accueil (aucun point d'accès JSON).
    pub fn hotes(&mut self) -> Result<Vec<crate::jsjson::J>, ErrDozzle> {
        let r = self.requete("GET", "/", &[], None)?;
        let html = r.texte();
        let Some(at) = html.find("\"hosts\":[") else { return Ok(Vec::new()) };
        let debut = at + "\"hosts\":".len();
        let (mut profondeur, mut chaine, mut esc) = (0i32, false, false);
        for (i, c) in html[debut..].char_indices() {
            if chaine {
                if esc {
                    esc = false;
                } else if c == '\\' {
                    esc = true;
                } else if c == '"' {
                    chaine = false;
                }
                continue;
            }
            match c {
                '"' => chaine = true,
                '[' | '{' => profondeur += 1,
                ']' | '}' => {
                    profondeur -= 1;
                    if profondeur == 0 {
                        return match crate::jsjson::lire(&html[debut..debut + i + 1]).map_err(transport)? {
                            crate::jsjson::J::Arr(a) => Ok(a),
                            _ => Ok(Vec::new()),
                        };
                    }
                }
                _ => {}
            }
        }
        Ok(Vec::new())
    }

    /// `logsNewest` du TS : les `limite` lignes les plus récentes d'un conteneur sur les 5 dernières minutes (`POST /api/containers/logs`,
    /// formulaire, `min` = taille d'un anneau : Dozzle garde les plus récentes). `maintenant` (ms) fixe la fin de la fenêtre.
    /// Rend `(ts, niveau, message)` dans l'ordre reçu ; une ligne sans message ou sans horodatage fini et positif est écartée.
    pub fn logs_newest(&mut self, hote: &str, id: &str, limite: i64, niveaux: &[String], maintenant: i64) -> Result<Vec<(i64, String, String)>, ErrDozzle> {
        let n = limite.clamp(1, 500);
        let mut champs: Vec<(String, String)> = vec![
            ("container".into(), format!("{hote}/{id}")),
            ("stdout".into(), "1".into()),
            ("stderr".into(), "1".into()),
            ("format".into(), "jsonl".into()),
            ("from".into(), crate::horloge::iso(maintenant - 300_000)),
            ("to".into(), crate::horloge::iso(maintenant)),
            ("min".into(), n.to_string()),
        ];
        const TOUS: [&str; 8] = ["error", "warn", "info", "debug", "trace", "fatal", "unknown", "log"];
        if niveaux.is_empty() {
            champs.extend(TOUS.iter().map(|l| ("levels".to_string(), (*l).to_string())));
        } else {
            champs.extend(niveaux.iter().map(|l| ("levels".to_string(), l.clone())));
        }
        let corps = champs.iter().map(|(k, v)| format!("{}={}", formulaire(k), formulaire(v))).collect::<Vec<_>>().join("&");
        let h = [("Content-Type".to_string(), "application/x-www-form-urlencoded".to_string()), ("Accept-Encoding".to_string(), "identity".to_string())];
        let r = self.requete("POST", "/api/containers/logs", &h, Some(corps.as_bytes()))?;
        if !(200..300).contains(&r.code) {
            return Err(ErrDozzle { statut: r.code, message: format!("logs newest \u{2192} {} {}", r.code, crate::alerts::tranche16(&r.texte(), 200)) });
        }
        let mut sortie: Vec<(i64, String, String)> = Vec::new();
        for l in r.texte().split('\n') {
            if l.trim_matches(crate::auth::espace_js).is_empty() {
                continue;
            }
            let Ok(j) = crate::jsjson::lire(l) else { continue };
            let message = crate::alerts::tranche16(&message_evenement(j.get("m")), 500);
            let ts = match j.get("ts") {
                Some(crate::jsjson::J::Num(x)) => *x,
                Some(crate::jsjson::J::Str(x)) => {
                    let t = x.trim_matches(crate::auth::espace_js);
                    if t.is_empty() { 0.0 } else { t.parse::<f64>().unwrap_or(f64::NAN) }
                }
                Some(crate::jsjson::J::Bool(true)) => 1.0,
                Some(crate::jsjson::J::Null) => 0.0,
                _ => f64::NAN,
            };
            if message.is_empty() || !ts.is_finite() || ts <= 0.0 {
                continue;
            }
            let niveau = match j.get("l") {
                Some(v) if v.truthy() => v.en_chaine(),
                _ => "unknown".to_string(),
            };
            sortie.push((ts as i64, niveau, message));
        }
        let trop = sortie.len().saturating_sub(usize::try_from(n).unwrap_or(0));
        sortie.drain(..trop);
        Ok(sortie)
    }

    /// `inspect` ponctuel (code de sortie d'un conteneur qui vient de mourir).
    pub fn inspect(&mut self, hote: &str, id: &str) -> Result<Value, ErrDozzle> {
        let chemin = format!("/api/hosts/{}/containers/{}/inspect", client::encoder(hote), client::encoder(id));
        let r = self.requete("GET", &chemin, &[("Accept".into(), "application/json".into())], None)?;
        if !(200..300).contains(&r.code) {
            return Err(ErrDozzle { statut: r.code, message: format!("GET {chemin} → {} {}", r.code, coupe(&r.texte(), 300)) });
        }
        serde_json::from_slice(&r.corps).map_err(|e| transport(format!("inspect : JSON illisible : {e}")))
    }
}

#[cfg(test)]
mod tests {
    use super::super::client::tests::{faux, http};
    use super::*;

    fn d(url: &str, auth: Auth) -> Dozzle {
        Dozzle::new(url, auth, None, Duration::from_secs(5))
    }
    fn rpc(texte: &str) -> String {
        json!({"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":texte}]}}).to_string()
    }
    fn auth_env(paires: &'static [(&'static str, &'static str)]) -> Auth {
        Auth::depuis_env(&move |k| paires.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()))
    }

    #[test]
    fn auth_depuis_env_comme_le_ts() {
        assert_eq!(auth_env(&[]), Auth::Aucune);
        assert_eq!(auth_env(&[("DOZZLE_AUTH", "none")]), Auth::Aucune);
        assert_eq!(
            auth_env(&[("DOZZLE_AUTH", "forward-proxy")]),
            Auth::ForwardProxy { entete_utilisateur: "Remote-User".into(), utilisateur: "dozzle-reporting".into(), entete_roles: None, roles: Some("all".into()) }
        );
        assert_eq!(auth_env(&[("DOZZLE_AUTH", "simple"), ("DOZZLE_USERNAME", "u"), ("DOZZLE_PASSWORD", "")]), Auth::Simple { utilisateur: "u".into(), mot_de_passe: String::new() });
    }

    #[test]
    fn mode_aucun_pas_d_en_tete_d_identite_et_liste_des_conteneurs() {
        let liste = r#"[{"id":"a","name":"web","host":"h1","labels":{"x":"y"}}]"#;
        let (url, j) = faux(vec![http(200, "Content-Type: application/json\r\n", r#"{"jsonrpc":"2.0","id":1,"result":{}}"#), http(202, "", ""), http(200, "", &rpc(liste))]);
        let mut c = d(&url, Auth::Aucune);
        let l = c.liste_conteneurs().unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(l[0]["labels"]["x"], json!("y"));
        let vu = j.lock().map(|g| g.clone()).unwrap_or_default();
        assert_eq!(vu.len(), 3);
        assert!(vu[0].starts_with("POST /api/mcp HTTP/1.1\r\n") && vu[0].contains("\"method\":\"initialize\"") && !vu[0].contains("Remote-User") && !vu[0].contains("Authorization"), "{}", vu[0]);
        assert!(vu[1].contains("notifications/initialized"));
        assert!(vu[2].contains(r#""arguments":{"include_labels":true}"#) && vu[2].contains(r#""name":"list_containers""#), "{}", vu[2]);
    }

    #[test]
    fn forward_proxy_pose_les_en_tetes_et_le_jeton_porteur() {
        let (url, j) = faux(vec![http(200, "Mcp-Session-Id: S1\r\n", "{}"), http(202, "", ""), http(200, "", &rpc("[]"))]);
        let mut c = Dozzle::new(&url, Auth::ForwardProxy { entete_utilisateur: "Remote-User".into(), utilisateur: "dr".into(), entete_roles: Some("Remote-Roles".into()), roles: Some("all".into()) }, Some("TOK".into()), Duration::from_secs(5));
        assert!(c.liste_conteneurs().unwrap_or_default().is_empty());
        let vu = j.lock().map(|g| g.clone()).unwrap_or_default();
        for r in &vu {
            assert!(r.contains("Remote-User: dr\r\n") && r.contains("Remote-Roles: all\r\n") && r.contains("Authorization: Bearer TOK\r\n"), "{r}");
        }
        assert!(!vu[0].contains("Mcp-Session-Id") && vu[1].contains("Mcp-Session-Id: S1\r\n") && vu[2].contains("Mcp-Session-Id: S1\r\n"));
    }

    #[test]
    fn simple_ouvre_une_session_par_cookie_et_la_refait_sur_401() {
        let (url, j) = faux(vec![
            http(302, "Set-Cookie: other=1; Path=/\r\nSet-Cookie: jwt=AAA; Path=/; HttpOnly\r\n", ""),
            http(401, "", "no"),
            http(200, "Set-Cookie: jwt=BBB; Path=/\r\n", ""),
            http(200, "", r#"{"jsonrpc":"2.0","id":1,"result":{}}"#),
            http(202, "", ""),
            http(200, "", &rpc("[]")),
        ]);
        let mut c = d(&url, Auth::Simple { utilisateur: "u v".into(), mot_de_passe: "p&q".into() });
        assert!(c.liste_conteneurs().unwrap_or_default().is_empty());
        let vu = j.lock().map(|g| g.clone()).unwrap_or_default();
        assert!(vu[0].starts_with("POST /api/token ") && vu[0].ends_with("username=u%20v&password=p%26q"), "{}", vu[0]);
        assert!(vu[1].contains("Cookie: jwt=AAA\r\n"));
        assert!(vu[3].contains("Cookie: jwt=BBB\r\n"), "{}", vu[3]);
    }

    #[test]
    fn simple_sans_cookie_jwt_est_une_erreur_nommee() {
        let (url, _) = faux(vec![http(403, "", "")]);
        let e = d(&url, Auth::Simple { utilisateur: "u".into(), mot_de_passe: "p".into() }).liste_conteneurs().err();
        assert_eq!(e, Some(ErrDozzle { statut: 403, message: "Dozzle login failed (no jwt cookie)".into() }));
    }

    #[test]
    fn mcp_flux_sse_erreur_d_outil_et_reinitialisation_sur_404() {
        let sse = format!("event: message\ndata: {}\n\n", rpc("[]"));
        let (url, j) = faux(vec![
            http(200, "", "{}"), http(202, "", ""), http(404, "", "session inconnue"), // appel : 404
            http(200, "", "{}"), http(202, "", ""), http(200, "", &sse),               // nouvelle session, nouvel essai
        ]);
        let mut c = d(&url, Auth::Aucune);
        assert!(c.liste_conteneurs().unwrap_or_default().is_empty());
        assert_eq!(j.lock().map(|g| g.len()).unwrap_or(0), 6);
        let erreur = json!({"jsonrpc":"2.0","id":2,"result":{"isError":true,"content":[{"type":"text","text":"nope"}]}}).to_string();
        let (url, _) = faux(vec![http(200, "", "{}"), http(202, "", ""), http(200, "", &erreur)]);
        assert_eq!(d(&url, Auth::Aucune).outil("x", &json!({})).err().map(|e| (e.statut, e.message)), Some((500, "nope".to_string())));
        let (url, _) = faux(vec![http(200, "", "{}"), http(202, "", ""), http(200, "", &rpc("pas du json"))]);
        assert!(d(&url, Auth::Aucune).liste_conteneurs().is_err());
    }

    #[test]
    fn inspect_encode_le_chemin() {
        let (url, j) = faux(vec![http(200, "", r#"{"State":{"ExitCode":137,"OOMKilled":true}}"#)]);
        let v = d(&url, Auth::Aucune).inspect("h/1", "c 2").unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(v["State"]["ExitCode"], json!(137));
        assert!(j.lock().map(|g| g[0].starts_with("GET /api/hosts/h%2F1/containers/c%202/inspect ")).unwrap_or(false));
    }

    #[test]
    fn logs_newest_poste_un_formulaire_et_lit_les_lignes_jsonl() {
        let corps = [
            r#"{"m":"a","ts":1000,"l":"info"}"#,
            r#"{"m":{"msg":"objet"},"ts":"2000","l":""}"#,
            r#"{"m":["x",{"m":"y"},null,""],"ts":3000}"#,
            r#"{"m":"sans ts"}"#,
            r#"{"m":"ts nul","ts":0,"l":"warn"}"#,
            r#"{"m":"","ts":5}"#,
            "pas du json",
            r#"{"m":{"foo":1},"ts":true,"l":"debug"}"#,
            "[1]",
        ]
        .join("\n");
        let (url, j) = faux(vec![http(200, "", &corps)]);
        let l = d(&url, Auth::Aucune).logs_newest("h/1", "c 2", 3, &["error".into(), "warn".into()], 1_000_000).unwrap_or_default();
        assert_eq!(l, vec![(2000, "unknown".to_string(), "objet".to_string()), (3000, "unknown".into(), "x\ny".into()), (1, "debug".into(), "{\"foo\":1}".into())]);
        let vu = j.lock().map(|g| g[0].clone()).unwrap_or_default();
        assert!(vu.starts_with("POST /api/containers/logs "), "{vu}");
        assert!(vu.to_lowercase().contains("content-type: application/x-www-form-urlencoded\r\n"));
        assert!(vu.ends_with("container=h%2F1%2Fc+2&stdout=1&stderr=1&format=jsonl&from=1970-01-01T00%3A11%3A40.000Z&to=1970-01-01T00%3A16%3A40.000Z&min=3&levels=error&levels=warn"), "{vu}");
        let (url, _) = faux(vec![http(503, "", "indisponible")]);
        assert_eq!(d(&url, Auth::Aucune).logs_newest("h", "c", 9999, &[], 0).err().map(|e| e.message), Some("logs newest \u{2192} 503 indisponible".to_string()));
    }
}
