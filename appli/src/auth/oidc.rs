//! Le fournisseur OIDC (partie réseau de `oidc-gate.ts`, `openid-client` 6.8.9 / `oauth4webapi` 3.8.8 de l'ancien, lus dans l'image) : configuration par
//! l'environnement, découverte (cache 10 min), URL d'autorisation avec PKCE, échange du code, contrôle des revendications du jeton d'identité.
//!
//! Écarts 53 (fermé) et 56-57 : le client parle HTTPS lui-même (`source/tls.rs`, rustls). L'émetteur est joint à son adresse publique ; `OIDC_INTERNAL_URL` (`http://` interne,
//! avec l'en-tête `Host` public) reste un saut OPTIONNEL. La signature du jeton d'identité est vérifiée (RS256 par le `jwks_uri`, HS256 par le secret du client) quand la
//! découverte annonce un `jwks_uri` : ce que `openid-client` ne fait pas, voir l'écart 57.

use super::cidr::{dans_cidrs, parse_cidrs, Cidr};
use super::octets::{b64u, b64u_decode, hasard, hmac_sha256};
use crate::config::Secret;
use crate::jsjson::{self, J};
use crate::source::client;
use std::time::Duration;

pub const AGENT: &str = "openid-client/v6.8.9";

#[derive(Debug, Clone)]
pub struct Secours {
    pub hash: Option<String>,
    pub user: String,
    pub toujours: bool,
    pub cidrs: Vec<Cidr>,
    pub de_confiance: Vec<Cidr>,
    pub duree: f64,
    pub alerte_url: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ConfPorte {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: Secret,
    pub session_secret: Secret,
    pub public_url: String,
    pub base_path: String,
    pub groupe: Option<String>,
    pub duree_session: f64,
    pub secours: Secours,
    /// `OIDC_INTERNAL_URL` (écart 53).
    pub interne: Option<String>,
}

/// `configFromEnv` : `Ok(None)` sans `OIDC_ISSUER`. Les messages d'erreur sont ceux de l'ancien.
pub fn config_depuis(env: &dyn Fn(&str) -> Option<String>, public_url: &str, base_path: &str) -> Result<Option<ConfPorte>, String> {
    let lire = |k: &str| env(k).filter(|v| !v.is_empty());
    let Some(issuer) = lire("OIDC_ISSUER") else { return Ok(None) };
    let besoin = |k: &str| lire(k).ok_or_else(|| format!("{k} is required when OIDC_ISSUER is set"));
    let client_id = besoin("OIDC_CLIENT_ID")?;
    let client_secret = besoin("OIDC_CLIENT_SECRET")?;
    let session_secret = besoin("SESSION_SECRET")?;
    let nombre = |k: &str, defaut: f64| lire(k).map_or(defaut, |v| crate::alerts::rogne_js(&v).parse::<f64>().unwrap_or(f64::NAN));
    let mode = lire("OIDC_BREAKGLASS_MODE").unwrap_or_else(|| "idp-down".into());
    let secours = Secours {
        hash: lire("OIDC_BREAKGLASS_HASH").map(|h| crate::alerts::rogne_js(&h).to_string()).filter(|h| !h.is_empty()),
        user: lire("OIDC_BREAKGLASS_USER").unwrap_or_else(|| "secours".into()),
        toujours: mode == "always",
        cidrs: parse_cidrs(&lire("OIDC_BREAKGLASS_CIDRS").unwrap_or_else(|| "100.64.0.0/10".into()))?,
        de_confiance: parse_cidrs(&lire("OIDC_TRUSTED_PROXIES").unwrap_or_else(|| "127.0.0.1/32,::1/128".into()))?,
        duree: nombre("OIDC_BREAKGLASS_MAX_AGE", 3600.0),
        alerte_url: lire("OIDC_BREAKGLASS_ALERT_URL"),
    };
    if mode != "idp-down" && mode != "always" {
        return Err(format!("invalid OIDC_BREAKGLASS_MODE {mode}"));
    }
    for ip in lire("OIDC_BREAKGLASS_FORBIDDEN_IPS").unwrap_or_default().split(',').map(crate::alerts::rogne_js).filter(|x| !x.is_empty()) {
        if dans_cidrs(ip, &secours.cidrs) {
            return Err(format!("OIDC_BREAKGLASS_CIDRS covers {ip} (forbidden: it would open break-glass to the Internet)"));
        }
    }
    if session_secret.encode_utf16().count() < 32 {
        return Err("SESSION_SECRET must be at least 32 characters".into());
    }
    Ok(Some(ConfPorte {
        issuer,
        client_id,
        client_secret: Secret(client_secret),
        session_secret: Secret(session_secret),
        public_url: public_url.to_string(),
        base_path: base_path.to_string(),
        groupe: lire("OIDC_REQUIRE_GROUP"),
        duree_session: nombre("SESSION_MAX_AGE", 8.0 * 3600.0),
        secours,
        interne: lire("OIDC_INTERNAL_URL").map(|u| u.trim_end_matches('/').to_string()),
    }))
}

/// `URLSearchParams#toString` : alphanumériques et `*-._` tels quels, l'espace en `+`, le reste en `%XX` majuscule.
pub fn form_encoder(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        match b {
            b'0'..=b'9' | b'a'..=b'z' | b'A'..=b'Z' | b'*' | b'-' | b'.' | b'_' => o.push(b as char),
            b' ' => o.push('+'),
            _ => o.push_str(&format!("%{b:02X}")),
        }
    }
    o
}

pub fn form(paires: &[(&str, &str)]) -> String {
    paires.iter().map(|(k, v)| format!("{}={}", form_encoder(k), form_encoder(v))).collect::<Vec<_>>().join("&")
}

/// `(autorité en minuscules, chemin + requête)` d'une URL `https://`.
fn decouper_https(url: &str) -> Option<(String, String)> {
    let reste = url.get(..8).filter(|p| p.eq_ignore_ascii_case("https://")).map(|_| &url[8..])?;
    let reste = reste.split('#').next().unwrap_or("");
    let (aut, chemin) = match reste.find(['/', '?']) {
        Some(i) => (&reste[..i], &reste[i..]),
        None => (reste, ""),
    };
    let aut = aut.to_ascii_lowercase();
    let aut = aut.strip_suffix(":443").map_or(aut.clone(), str::to_string);
    if aut.is_empty() {
        return None;
    }
    let chemin = if chemin.is_empty() || chemin.starts_with('?') { format!("/{chemin}") } else { chemin.to_string() };
    Some((aut, chemin))
}

/// `new URL(x).href` pour une adresse `https://` : le seul usage est la comparaison de l'émetteur.
pub fn href(url: &str) -> Option<String> {
    decouper_https(url).map(|(a, c)| format!("https://{a}{c}"))
}

#[derive(Debug, Clone)]
pub struct Fournisseur {
    pub issuer: String,
    pub authorization_endpoint: Option<String>,
    pub token_endpoint: Option<String>,
    pub end_session_endpoint: Option<String>,
    pub iss_param: bool,
    pub algs: Option<Vec<String>>,
    pub jwks_uri: Option<String>,
}

fn chaine_de(j: &J, k: &str) -> Option<String> {
    j.get(k).and_then(J::as_str).map(str::to_string)
}

impl ConfPorte {
    pub fn callback_url(&self) -> String {
        format!("{}{}/auth/callback", self.public_url, self.base_path)
    }

    /// Adresse à joindre pour une adresse publique de l'émetteur : `(URL, en-tête Host à imposer)`. Sans `OIDC_INTERNAL_URL`, la requête part en HTTPS vers l'adresse publique
    /// elle-même (écart 53 fermé : pile TLS) ; avec, le saut interne reste possible (écart 56).
    fn vers_interne(&self, public: &str) -> Result<(String, Option<String>), String> {
        let (aut_iss, _) = decouper_https(&self.issuer).ok_or("only requests to HTTPS are allowed")?;
        let (aut, chemin) = decouper_https(public).ok_or_else(|| format!("only requests to HTTPS are allowed : {public}"))?;
        if aut != aut_iss {
            return Err(format!("adresse hors de l'émetteur : {public}"));
        }
        match self.interne.as_deref() {
            Some(interne) => Ok((format!("{interne}{chemin}"), Some(aut))),
            None => Ok((format!("https://{aut}{chemin}"), None)),
        }
    }

    /// `oidc.discovery(new URL(issuer), …)` : `GET <émetteur>/.well-known/openid-configuration`.
    pub fn decouvrir(&self, delai: Duration) -> Result<Fournisseur, String> {
        let (aut, chemin) = decouper_https(&self.issuer).ok_or("only requests to HTTPS are allowed")?;
        let chemin_base = chemin.split('?').next().unwrap_or("/").to_string();
        let mut p = format!("{chemin_base}/.well-known/openid-configuration");
        while p.contains("//") {
            p = p.replace("//", "/");
        }
        let (url, hote) = self.vers_interne(&format!("https://{aut}{p}"))?;
        let mut entetes = vec![];
        if let Some(h) = hote {
            entetes.push(("Host".to_string(), h));
        }
        entetes.extend([("accept".to_string(), "application/json".to_string()), ("user-agent".to_string(), AGENT.to_string())]);
        let rep = client::requete("GET", &url, &entetes, None, delai)?;
        if rep.code != 200 {
            return Err("\"response\" is not a conform Authorization Server Metadata response (unexpected HTTP status code)".into());
        }
        let j = jsjson::lire(&rep.texte()).map_err(|_| "failed to parse \"response\" body as JSON".to_string())?;
        let iss = chaine_de(&j, "issuer").ok_or("\"response\" body \"issuer\" property must be a string")?;
        if href(&iss) != href(&self.issuer) {
            return Err("\"response\" body \"issuer\" property does not match the expected value".into());
        }
        Ok(Fournisseur {
            issuer: iss,
            authorization_endpoint: chaine_de(&j, "authorization_endpoint"),
            token_endpoint: chaine_de(&j, "token_endpoint"),
            end_session_endpoint: chaine_de(&j, "end_session_endpoint"),
            iss_param: matches!(j.get("authorization_response_iss_parameter_supported"), Some(J::Bool(true))),
            jwks_uri: chaine_de(&j, "jwks_uri"),
            algs: match j.get("id_token_signing_alg_values_supported") {
                Some(J::Arr(v)) => Some(v.iter().filter_map(J::as_str).map(str::to_string).collect()),
                _ => None,
            },
        })
    }

    /// `endpoint?…` : les paramètres existants, puis ceux de l'appelant, tous re-sérialisés comme `searchParams.append`.
    fn avec_parametres(endpoint: &str, ajout: &[(&str, &str)]) -> String {
        let (base, requete) = endpoint.split_once('?').map_or((endpoint, ""), |(b, q)| (b, q));
        let mut paires: Vec<(String, String)> = crate::pages::url_search(requete.split('#').next().unwrap_or(""));
        paires.extend(ajout.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        let q = paires.iter().map(|(k, v)| format!("{}={}", form_encoder(k), form_encoder(v))).collect::<Vec<_>>().join("&");
        format!("{}?{q}", base.split('#').next().unwrap_or(base))
    }

    /// `buildAuthorizationUrl` : redirect_uri, scope, code_challenge, code_challenge_method, state, nonce, puis `client_id` et `response_type=code` (ordre d'`openid-client`).
    pub fn url_autorisation(&self, f: &Fournisseur, verifier: &str, state: &str, nonce: &str) -> Result<String, String> {
        let ep = f.authorization_endpoint.as_deref().ok_or("authorization_endpoint must be a string")?;
        let challenge = b64u(&crate::sha256::digest(verifier.as_bytes()));
        let cb = self.callback_url();
        Ok(Self::avec_parametres(
            ep,
            &[("redirect_uri", &cb), ("scope", "openid profile email groups"), ("code_challenge", &challenge), ("code_challenge_method", "S256"), ("state", state), ("nonce", nonce), ("client_id", &self.client_id), ("response_type", "code")],
        ))
    }

    /// `buildEndSessionUrl` : `post_logout_redirect_uri`, puis `client_id`.
    pub fn url_fin_de_session(&self, f: &Fournisseur) -> Option<String> {
        let ep = f.end_session_endpoint.as_deref()?;
        Some(Self::avec_parametres(ep, &[("post_logout_redirect_uri", &format!("{}{}/", self.public_url, self.base_path)), ("client_id", &self.client_id)]))
    }

    /// `authorizationCodeGrant` : contrôle de la réponse d'autorisation (`iss`, `state`, `error`, `code`), échange du code (client_secret_post, PKCE), puis des
    /// revendications du jeton d'identité. Rend les revendications, ou le message d'erreur de l'ancien (journalisé, jamais montré).
    pub fn echanger(&self, f: &Fournisseur, requete: &str, flux: (&str, &str, &str), now_ms: i64, delai: Duration) -> Result<J, String> {
        let (verifier, state, nonce) = flux;
        let params = crate::pages::url_search(requete);
        let un = |k: &str| params.iter().find(|(c, _)| c == k).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty());
        let iss = un("iss");
        if iss.is_none() && f.iss_param {
            return Err("response parameter \"iss\" (issuer) missing".into());
        }
        if iss.is_some_and(|i| i != f.issuer) {
            return Err("unexpected \"iss\" (issuer) response parameter value".into());
        }
        match params.iter().find(|(c, _)| c == "state").map(|(_, v)| v.as_str()) {
            None => return Err("response parameter \"state\" missing".into()),
            Some(s) if s != state => return Err("unexpected \"state\" response parameter value".into()),
            _ => {}
        }
        if un("error").is_some() {
            return Err("authorization response from the server is an error".into());
        }
        let code = un("code").ok_or("no authorization code in \"callbackParameters\"")?;
        let ep = f.token_endpoint.as_deref().ok_or("token_endpoint must be a string")?;
        let (url, hote) = self.vers_interne(ep)?;
        let corps = form(&[("redirect_uri", &self.callback_url()), ("code", code), ("code_verifier", verifier), ("grant_type", "authorization_code"), ("client_id", &self.client_id), ("client_secret", &self.client_secret.0)]);
        let mut entetes: Vec<(String, String)> = hote.into_iter().map(|h| ("Host".to_string(), h)).collect();
        entetes.extend([
            ("accept".to_string(), "application/json".to_string()),
            ("user-agent".to_string(), AGENT.to_string()),
            ("content-type".to_string(), "application/x-www-form-urlencoded;charset=UTF-8".to_string()),
        ]);
        let rep = client::requete("POST", &url, &entetes, Some(corps.as_bytes()), delai)?;
        if rep.code != 200 {
            let erreur = jsjson::lire(&rep.texte()).ok().and_then(|j| chaine_de(&j, "error"));
            return Err(if erreur.is_some() { "server responded with an error in the response body".into() } else { "\"response\" is not a conform Token Endpoint response (unexpected HTTP status code)".into() });
        }
        let type_contenu = rep.entete("content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        if type_contenu != "application/json" {
            return Err("\"response\" content-type must be application/json".into());
        }
        let j = jsjson::lire(&rep.texte()).map_err(|_| "failed to parse \"response\" body as JSON".to_string())?;
        let a_chaine = |k: &str| j.get(k).and_then(J::as_str);
        a_chaine("access_token").ok_or("\"response\" body \"access_token\" property must be a string")?;
        let tt = a_chaine("token_type").ok_or("\"response\" body \"token_type\" property must be a string")?.to_ascii_lowercase();
        let idt = a_chaine("id_token").ok_or("\"response\" body \"id_token\" property must be a string")?;
        let claims = self.revendications(f, idt, nonce, now_ms)?;
        self.verifier_signature(f, idt, delai)?;
        if tt != "bearer" && tt != "dpop" {
            return Err("unsupported `token_type` value".into());
        }
        Ok(claims)
    }

    /// Signature du jeton d'identité (écart 57, ferme la moitié de l'écart 53) : `HS256` par le secret du client, `RS256` par la clé du `jwks_uri` de l'émetteur (même chemin
    /// de connexion que la découverte) ; sans `jwks_uri` ou pour un autre algorithme, rien n'est vérifié (la confiance reste dans le canal TLS, comme `openid-client`).
    fn verifier_signature(&self, f: &Fournisseur, jeton: &str, delai: Duration) -> Result<(), String> {
        let Some(uri) = f.jwks_uri.as_deref() else { return Ok(()) };
        let m: Vec<&str> = jeton.split('.').collect();
        if m.len() != 3 {
            return Err("Invalid JWT".into());
        }
        let illisible = || "Failed to parse JWT".to_string();
        let entete = jsjson::lire(&String::from_utf8(b64u_decode(m[0]).ok_or_else(illisible)?).map_err(|_| illisible())?).map_err(|_| illisible())?;
        let signe = format!("{}.{}", m[0], m[1]);
        let echec = || "JWT signature verification failed".to_string();
        let sig = b64u_decode(m[2]).ok_or_else(echec)?;
        match chaine_de(&entete, "alg").as_deref() {
            Some("HS256") => {
                let attendu = hmac_sha256(self.client_secret.0.as_bytes(), signe.as_bytes());
                let egal = sig.len() == 32 && sig.iter().zip(attendu.iter()).fold(0u8, |a, (x, y)| a | (x ^ y)) == 0;
                if egal {
                    Ok(())
                } else {
                    Err(echec())
                }
            }
            Some("RS256") => {
                let (url, hote) = self.vers_interne(uri)?;
                let mut entetes: Vec<(String, String)> = hote.into_iter().map(|h| ("Host".to_string(), h)).collect();
                entetes.extend([("accept".to_string(), "application/json".to_string()), ("user-agent".to_string(), AGENT.to_string())]);
                let rep = client::requete("GET", &url, &entetes, None, delai)?;
                if rep.code != 200 {
                    return Err("failed to fetch the JWKS (unexpected HTTP status code)".into());
                }
                let j = jsjson::lire(&rep.texte()).map_err(|_| "failed to parse the JWKS".to_string())?;
                let kid = chaine_de(&entete, "kid");
                let Some(J::Arr(cles)) = j.get("keys") else { return Err("JWKS \"keys\" must be an array".into()) };
                for k in cles {
                    let bonne = chaine_de(k, "kty").as_deref() == Some("RSA") && chaine_de(k, "use").as_deref() != Some("enc") && (kid.is_none() || chaine_de(k, "kid") == kid);
                    let (Some(n), Some(e)) = (chaine_de(k, "n").and_then(|v| b64u_decode(&v)), chaine_de(k, "e").and_then(|v| b64u_decode(&v))) else { continue };
                    if bonne && (ring::signature::RsaPublicKeyComponents { n: &n, e: &e }).verify(&ring::signature::RSA_PKCS1_2048_8192_SHA256, signe.as_bytes(), &sig).is_ok() {
                        return Ok(());
                    }
                }
                Err(echec())
            }
            _ => Ok(()),
        }
    }

    /// `validateIdTokenClaims` : entête (algorithme), `iss`, `sub`, `aud`, `exp`, `iat`, `nonce`, partie autorisée ; tolérance d'horloge de 30 s.
    fn revendications(&self, f: &Fournisseur, jeton: &str, nonce: &str, now_ms: i64) -> Result<J, String> {
        let morceaux: Vec<&str> = jeton.split('.').collect();
        if morceaux.len() != 3 {
            return Err("Invalid JWT".into());
        }
        let lire = |m: &str| -> Result<J, String> {
            let t = String::from_utf8(b64u_decode(m).ok_or("Failed to parse JWT")?).map_err(|_| "Failed to parse JWT".to_string())?;
            jsjson::lire(&t).map_err(|_| "Failed to parse JWT".to_string())
        };
        let (entete, c) = (lire(morceaux[0])?, lire(morceaux[1])?);
        let alg = chaine_de(&entete, "alg").ok_or("JWT \"alg\" (algorithm) header parameter must be a string")?;
        let permis = match &f.algs {
            Some(l) => l.contains(&alg),
            None => alg == "RS256",
        };
        if !permis {
            return Err("unexpected JWT \"alg\" header parameter".into());
        }
        let now = (now_ms / 1000) as f64;
        for k in ["iss", "sub", "aud", "exp", "iat", "nonce"] {
            if c.get(k).is_none() || matches!(c.get(k), Some(J::Null)) {
                return Err(format!("missing required JWT property {k}"));
            }
        }
        if c.get("iss").and_then(J::as_str) != Some(f.issuer.as_str()) {
            return Err("unexpected JWT \"iss\" (issuer) claim value".into());
        }
        let nombre = |k: &str| match c.get(k) {
            Some(J::Num(n)) if n.is_finite() => Some(*n),
            _ => None,
        };
        let exp = nombre("exp").ok_or("JWT \"exp\" (expiration time) claim must be a number")?;
        nombre("iat").ok_or("JWT \"iat\" (issued at) claim must be a number")?;
        if exp <= now - 30.0 {
            return Err("JWT \"exp\" (expiration time) claim value is in the past".into());
        }
        if let Some(nbf) = nombre("nbf") {
            if nbf > now + 30.0 {
                return Err("JWT \"nbf\" (not before) claim value is in the future".into());
            }
        }
        let auditoire: Vec<&str> = match c.get("aud") {
            Some(J::Str(a)) => vec![a.as_str()],
            Some(J::Arr(v)) => v.iter().filter_map(J::as_str).collect(),
            _ => return Err("JWT \"aud\" (audience) claim must be a string or an array".into()),
        };
        if !auditoire.contains(&self.client_id.as_str()) {
            return Err("unexpected JWT \"aud\" (audience) claim value".into());
        }
        let azp = c.get("azp");
        if matches!(c.get("aud"), Some(J::Arr(v)) if v.len() > 1) && azp.is_none() {
            return Err("missing required JWT property azp".into());
        }
        if azp.is_some_and(|a| a.as_str() != Some(self.client_id.as_str())) {
            return Err("unexpected ID Token \"azp\" (authorized party) claim value".into());
        }
        if c.get("nonce").and_then(J::as_str) != Some(nonce) {
            return Err("unexpected ID Token \"nonce\" claim value".into());
        }
        Ok(c)
    }
}

/// 32 octets aléatoires en base64url : `randomPKCECodeVerifier`, `randomState`, `randomNonce`.
pub fn jeton_aleatoire() -> Result<String, String> {
    Ok(b64u(&hasard(32)?))
}

/// `verifyBreakglass` : `scrypt:n:r:p:sel:clé` ; illisible : erreur (l'ancien lève).
pub fn verifier_secours(mdp: &str, h: &str) -> Result<bool, String> {
    let p: Vec<&str> = h.split(':').collect();
    if p.len() != 6 || p[0] != "scrypt" {
        return Err("OIDC_BREAKGLASS_HASH unreadable (expected scrypt:n:r:p:salt:key)".into());
    }
    // Écart 68 (ticket 6195) : une clé vide ou illisible donnait 0 octet calculé contre 0 octet attendu, donc n'importe quel mot de passe passait ; une clé
    // tronquée se comparait sur sa seule longueur. Sel et clé illisibles sont des erreurs, et la clé fait 32 octets au moins.
    let sel = b64u_decode(p[4]).ok_or("OIDC_BREAKGLASS_HASH: salt unreadable")?;
    if sel.is_empty() {
        return Err("OIDC_BREAKGLASS_HASH: salt empty".into());
    }
    let cle = b64u_decode(p[5]).ok_or("OIDC_BREAKGLASS_HASH: key unreadable")?;
    if cle.len() < 32 {
        return Err("OIDC_BREAKGLASS_HASH: key shorter than 32 bytes".into());
    }
    let (n, r, pp) = (p[1].parse::<u64>().unwrap_or(0), p[2].parse::<u64>().unwrap_or(0), p[3].parse::<u64>().unwrap_or(0));
    let recu = super::octets::scrypt(mdp.as_bytes(), &sel, n, r, pp, cle.len())?;
    Ok(recu.len() == cle.len() && super::octets::egaux_temps_constant(&recu, &cle))
}

/// `hashBreakglass` (outil de pose du hash) : `scrypt:n:r:p:sel:clé`.
pub fn hacher_secours(mdp: &str, n: u64, r: u64, p: u64) -> Result<String, String> {
    let sel = hasard(16)?;
    let cle = super::octets::scrypt(mdp.as_bytes(), &sel, n, r, p, 32)?;
    Ok(format!("scrypt:{n}:{r}:{p}:{}:{}", b64u(&sel), b64u(&cle)))
}
