//! La porte de l'interface (`OidcGate` de `oidc-gate.ts`) : routes `/auth/login`, `/auth/callback`, `/auth/logout`, `/auth/breakglass`, session dans un cookie signé,
//! limiteur de la porte de secours. Chaque requête arrive avec son IP de pair (`auth::pair`) ; l'IP réelle suit `OIDC_TRUSTED_PROXIES`.

use super::cidr::{dans_cidrs, ip_client};
use super::oidc::{jeton_aleatoire, verifier_secours, ConfPorte, Fournisseur};
use super::session::{lire_cookie, poser, signer, verifier, COOKIE, FLOW};
use crate::http::{Reponse, Requete};
use crate::jsjson::J;
use std::sync::Mutex;
use std::time::Duration;

/// Qui est connecté (`User` de l'ancien, réduit à ce que l'interface lit).
pub struct Utilisateur {
    pub nom: String,
    pub secours: bool,
}

/// 5 échecs par IP et par 15 minutes, 20 en tout (`Limiter`).
#[derive(Default)]
pub struct Limiteur(Vec<(i64, String)>);

impl Limiteur {
    pub fn bloque(&mut self, ip: &str, now: i64) -> bool {
        self.0.retain(|(t, _)| now - t < 900_000);
        self.0.len() >= 20 || self.0.iter().filter(|(_, i)| i == ip).count() >= 5
    }
    pub fn echec(&mut self, ip: &str, now: i64) {
        self.0.push((now, ip.to_string()));
    }
}

pub struct Porte {
    pub cfg: ConfPorte,
    fournisseur: Mutex<Option<(Fournisseur, i64)>>,
    limiteur: Mutex<Limiteur>,
}

fn s(x: &str) -> J {
    J::Str(x.to_string())
}

/// `safeNext` : un chemin relatif du site seulement, jamais une redirection ouverte.
pub fn prochain(n: Option<&str>, base: &str) -> String {
    let debut = if base.is_empty() { "/" } else { base };
    match n {
        Some(n) if !n.is_empty() && n.starts_with(debut) && !n.starts_with("//") && !n.contains('\\') => n.to_string(),
        _ => format!("{base}/"),
    }
}

/// Le `e()` du formulaire de secours : `& < > "` seulement.
fn e(v: &str) -> String {
    v.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

fn formulaire(erreur: &str, next: &str) -> String {
    let err = if erreur.is_empty() { String::new() } else { crate::pages::gabarit("auth_secours_erreur", &[("texte_html", &e(erreur))]) };
    crate::pages::gabarit("auth_secours", &[("erreur_html", &err), ("next_html", &e(next))])
}

fn redirige(vers: &str) -> Reponse {
    Reponse { code: 302, entetes: vec![("Location".into(), vers.into()), ("Cache-Control".into(), "no-store".into())], corps: vec![] }
}

fn texte(code: u16, ct: &str, corps: &str) -> Reponse {
    Reponse { code, entetes: vec![("Content-Type".into(), ct.into())], corps: corps.as_bytes().to_vec() }
}

fn texte_utf8(code: u16, corps: &str) -> Reponse {
    texte(code, "text/plain; charset=utf-8", corps)
}

impl Porte {
    pub fn nouvelle(cfg: ConfPorte) -> Porte {
        Porte { cfg, fournisseur: Mutex::new(None), limiteur: Mutex::new(Limiteur::default()) }
    }

    fn secret(&self) -> &str {
        &self.cfg.session_secret.0
    }

    /// IP réelle du client de cette requête.
    pub fn ip(&self, r: &Requete) -> String {
        let xff: Vec<&str> = r.entetes.iter().filter(|(k, _)| k.eq_ignore_ascii_case("x-forwarded-for")).map(|(_, v)| v.as_str()).collect();
        ip_client(&super::pair(), &xff.join(", "), &self.cfg.secours.de_confiance)
    }

    /// Identité de la requête : cookie de session signé et non expiré.
    pub fn utilisateur(&self, r: &Requete, now: i64) -> Option<Utilisateur> {
        let u = verifier(self.secret(), lire_cookie(r.entete("cookie"), COOKIE).as_deref())?;
        match u.get("exp") {
            Some(J::Num(exp)) if *exp > now as f64 / 1000.0 => {}
            _ => return None,
        }
        Some(Utilisateur { nom: crate::jsjson::chaine_ou_vide(u.get("name")), secours: matches!(u.get("breakglass"), Some(J::Bool(true))) })
    }

    /// Configuration du fournisseur, gardée 10 minutes ; `None` quand la découverte échoue dans le délai.
    fn fournisseur(&self, now: i64, delai: Duration, log: &dyn Fn(&str)) -> Option<Fournisseur> {
        {
            let g = self.fournisseur.lock().unwrap_or_else(|p| p.into_inner());
            if let Some((f, a)) = g.as_ref() {
                if now - a < 600_000 {
                    return Some(f.clone());
                }
            }
        }
        match self.cfg.decouvrir(delai) {
            Ok(f) => {
                *self.fournisseur.lock().unwrap_or_else(|p| p.into_inner()) = Some((f.clone(), now));
                Some(f)
            }
            Err(m) => {
                log(&format!("oidc discovery failed: {m}"));
                None
            }
        }
    }

    fn secours_permis(&self, r: &Requete) -> bool {
        self.cfg.secours.hash.is_some() && dans_cidrs(&self.ip(r), &self.cfg.secours.cidrs)
    }

    fn cookie(&self, nom: &str, valeur: &str, duree: f64) -> (String, String) {
        ("Set-Cookie".into(), poser(nom, valeur, &self.cfg.base_path, duree))
    }

    fn alerte(&self, titre: &str, message: &str, log: &dyn Fn(&str)) {
        log(&format!("{titre}: {message}"));
        let Some(url) = self.cfg.secours.alerte_url.clone() else { return };
        let corps = crate::jsjson::chaine(&J::Obj(vec![("channel".into(), s("security")), ("title".into(), s(titre)), ("message".into(), s(message))]));
        // `void this.alert(...)` : l'envoi ne retient pas la réponse. Un échec est journalisé sur la sortie du processus.
        std::thread::spawn(move || {
            if let Err(m) = crate::source::client::requete("POST", &url, &[("Content-Type".into(), "application/json".into())], Some(corps.as_bytes()), Duration::from_secs(5)) {
                println!("break-glass alert not delivered: {m}");
            }
        });
    }

    /// Les routes `/auth/*` ; `None` : la porte n'en connaît pas (l'appelant rend 404). `sub` est le chemin sous `BASE_PATH`.
    pub fn traiter(&self, r: &Requete, sub: &str, now: i64, log: &dyn Fn(&str)) -> Option<Result<Reponse, String>> {
        let b = self.cfg.base_path.as_str();
        let params = crate::pages::url_search(&r.requete);
        let next = || prochain(params.iter().find(|(k, _)| k == "next").map(|(_, v)| v.as_str()), b);
        let delai = Duration::from_secs(3);
        match sub {
            "/auth/login" => {
                let next = next();
                let Some(f) = self.fournisseur(now, delai, log) else {
                    if self.secours_permis(r) {
                        return Some(Ok(redirige(&format!("{b}/auth/breakglass?next={}", crate::pages::encoder_composant(&next)))));
                    }
                    return Some(Ok(texte_utf8(503, "Identity provider unreachable.")));
                };
                let (verifier_pkce, state, nonce) = match (jeton_aleatoire(), jeton_aleatoire(), jeton_aleatoire()) {
                    (Ok(a), Ok(b), Ok(c)) => (a, b, c),
                    (Err(m), _, _) | (_, Err(m), _) | (_, _, Err(m)) => return Some(Err(m)),
                };
                let flux = J::Obj(vec![
                    ("verifier".into(), s(&verifier_pkce)),
                    ("state".into(), s(&state)),
                    ("nonce".into(), s(&nonce)),
                    ("next".into(), s(&next)),
                    ("exp".into(), J::Num(now as f64 / 1000.0 + 600.0)),
                ]);
                let vers = match self.cfg.url_autorisation(&f, &verifier_pkce, &state, &nonce) {
                    Ok(u) => u,
                    Err(m) => return Some(Err(m)),
                };
                let mut rep = redirige(&vers);
                rep.entetes.insert(0, self.cookie(FLOW, &signer(self.secret(), &flux), 600.0));
                Some(Ok(rep))
            }
            "/auth/callback" => {
                let flux = verifier(self.secret(), lire_cookie(r.entete("cookie"), FLOW).as_deref());
                let f = self.fournisseur(now, delai, log);
                let (Some(flux), Some(f)) = (flux, f) else { return Some(Ok(redirige(&format!("{b}/auth/login")))) };
                let champ = |k: &str| crate::jsjson::chaine_ou_vide(flux.get(k));
                if !matches!(flux.get("exp"), Some(J::Num(e)) if *e >= now as f64 / 1000.0) {
                    return Some(Ok(redirige(&format!("{b}/auth/login"))));
                }
                let c = match self.cfg.echanger(&f, &r.requete, (&champ("verifier"), &champ("state"), &champ("nonce")), now, Duration::from_secs(30)) {
                    Ok(c) => c,
                    Err(m) => {
                        log(&format!("oidc callback failed: {m}"));
                        return Some(Ok(texte_utf8(400, "Login failed. Retry from the start.")));
                    }
                };
                let groupes: Vec<J> = match c.get("groups") {
                    Some(J::Arr(v)) => v.clone(),
                    _ => vec![],
                };
                if let Some(g) = &self.cfg.groupe {
                    if !groupes.iter().any(|x| x.as_str() == Some(g.as_str())) {
                        let qui = c.get("preferred_username").filter(|v| !matches!(v, J::Null)).or_else(|| c.get("sub")).map(J::en_chaine).unwrap_or_else(|| "undefined".into());
                        log(&format!("oidc: {qui} refused (not in {g})"));
                        return Some(Ok(texte_utf8(403, "Forbidden: your account is not allowed to use this application.")));
                    }
                }
                let premier = |k: &str| c.get(k).filter(|v| !matches!(v, J::Null));
                let nom = premier("preferred_username").or_else(|| premier("name")).or_else(|| premier("email")).or_else(|| c.get("sub")).map(J::en_chaine).unwrap_or_else(|| "undefined".into());
                let mut u = vec![("sub".to_string(), s(&c.get("sub").map(J::en_chaine).unwrap_or_else(|| "undefined".into()))), ("name".into(), s(&nom))];
                if c.get("email").is_some_and(J::truthy) {
                    u.push(("email".into(), s(&c.get("email").map(J::en_chaine).unwrap_or_default())));
                }
                u.push(("groups".into(), J::Arr(groupes)));
                u.push(("exp".into(), J::Num((now / 1000) as f64 + self.cfg.duree_session)));
                log(&format!("oidc: login ok user={nom} ip={}", self.ip(r)));
                let mut rep = redirige(&champ("next"));
                rep.entetes.insert(0, self.cookie(COOKIE, &signer(self.secret(), &J::Obj(u)), self.cfg.duree_session));
                rep.entetes.insert(0, self.cookie(FLOW, "", 0.0));
                Some(Ok(rep))
            }
            "/auth/logout" => {
                // Pas de nouvelle découverte : la configuration déjà gardée, même périmée.
                let f = self.fournisseur.lock().unwrap_or_else(|p| p.into_inner()).as_ref().map(|(f, _)| f.clone());
                let vers = f.and_then(|f| self.cfg.url_fin_de_session(&f)).unwrap_or_else(|| format!("{b}/"));
                let mut rep = redirige(&vers);
                rep.entetes.insert(0, self.cookie(COOKIE, "", 0.0));
                Some(Ok(rep))
            }
            "/auth/breakglass" => Some(self.secours(r, &next(), now, delai, log)),
            _ => None,
        }
    }

    fn secours(&self, r: &Requete, next: &str, now: i64, delai: Duration, log: &dyn Fn(&str)) -> Result<Reponse, String> {
        let ouvert = self.secours_permis(r) && (self.cfg.secours.toujours || self.fournisseur(now, delai, log).is_none());
        if !ouvert {
            return Ok(texte(404, "text/plain", "not found"));
        }
        let ip = self.ip(r);
        if r.methode == "GET" {
            let mut rep = texte(200, "text/html; charset=utf-8", &formulaire("", next));
            rep.entetes.push(("Cache-Control".into(), "no-store".into()));
            return Ok(rep);
        }
        if self.limiteur.lock().unwrap_or_else(|p| p.into_inner()).bloque(&ip, now) {
            return Ok(texte(429, "text/plain", "too many attempts"));
        }
        // `readBody` : au-delà de 10 000 octets le corps est abandonné (un seul morceau dans l'ancien : corps vide).
        let corps = if r.corps.len() > 10_000 { String::new() } else { String::from_utf8_lossy(&r.corps).into_owned() };
        let form = crate::pages::url_search(&corps);
        let champ = |k: &str| form.iter().find(|(c, _)| c == k).map(|(_, v)| v.as_str());
        let bon = champ("username") == Some(self.cfg.secours.user.as_str()) && verifier_secours(champ("password").unwrap_or(""), self.cfg.secours.hash.as_deref().unwrap_or(""))?;
        if !bon {
            self.limiteur.lock().unwrap_or_else(|p| p.into_inner()).echec(&ip, now);
            self.alerte("Break-glass login FAILED", &format!("dozzle-reporting: failed break-glass login from {ip}"), log);
            return Ok(texte(401, "text/html; charset=utf-8", &formulaire("Refusé · Denied", next)));
        }
        self.alerte("Break-glass login used", &format!("dozzle-reporting: break-glass session opened from {ip}"), log);
        let u = J::Obj(vec![
            ("sub".into(), s("breakglass")),
            ("name".into(), s(&self.cfg.secours.user)),
            ("groups".into(), J::Arr(vec![])),
            ("breakglass".into(), J::Bool(true)),
            ("exp".into(), J::Num((now / 1000) as f64 + self.cfg.secours.duree)),
        ]);
        let mut rep = redirige(next);
        rep.entetes.insert(0, self.cookie(COOKIE, &signer(self.secret(), &u), self.cfg.secours.duree));
        Ok(rep)
    }
}
