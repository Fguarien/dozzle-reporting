//! La porte de l'interface (`OidcGate` de `oidc-gate.ts`) : routes `/auth/login`, `/auth/callback`, `/auth/logout`, `/auth/breakglass`, session dans un cookie signé,
//! limiteur de la porte de secours. Chaque requête arrive avec son IP de pair (`auth::pair`) ; l'IP réelle suit `OIDC_TRUSTED_PROXIES`.
//!
//! **Écart 68 (voulu, ticket 6195, porte de secours v5)**, sur quatre points où l'ancien n'est plus suivi : `next` avec un caractère de contrôle est refusé ;
//! l'essai de secours est réservé avant le calcul scrypt, un calcul à la fois ; un blocage (429) s'alerte ; les alertes d'échec et de blocage sont groupées.

use super::cidr::{dans_cidrs, ip_client};
use super::oidc::{jeton_aleatoire, verifier_secours, ConfPorte, Fournisseur};
use super::session::{lire_cookie, poser, signer, verifier, COOKIE, FLOW};
use crate::http::{Reponse, Requete};
use crate::jsjson::J;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Qui est connecté (`User` de l'ancien, réduit à ce que l'interface lit).
pub struct Utilisateur {
    pub nom: String,
    pub secours: bool,
}

/// 5 échecs par IP et par 15 minutes, 20 en tout (`Limiter`). Essais en cours et échecs récents : (numéro, quand, adresse).
#[derive(Default)]
pub struct Limiteur {
    essais: Vec<(u64, i64, String)>,
    numero: u64,
}

impl Limiteur {
    /// Réserve un essai AVANT le calcul, sous le même verrou que le compte : des essais simultanés ne dépassent pas la limite (écart 68).
    /// L'essai compte comme un échec jusqu'à `reussi` ; `None` : bloqué.
    pub fn reserver(&mut self, ip: &str, now: i64) -> Option<u64> {
        self.essais.retain(|(_, t, _)| now - t < 900_000);
        if self.essais.len() >= 20 || self.essais.iter().filter(|(_, _, i)| i == ip).count() >= 5 {
            return None;
        }
        self.numero += 1;
        self.essais.push((self.numero, now, ip.to_string()));
        Some(self.numero)
    }
    pub fn reussi(&mut self, essai: u64) {
        self.essais.retain(|(n, _, _)| *n != essai);
    }
}

/// Une alerte groupée par titre et par période (ms) ; le journal, lui, garde tout.
const ALERTE_PERIODE: i64 = 600_000;
/// Envoi raté : le groupe se rouvre après ce délai (ms), avec le compte des alertes retenues (6195).
const ALERTE_REPRISE: i64 = 45_000;
/// Attentes, en secondes, entre les essais d'une alerte non groupée.
const ALERTE_REPRISES: [u64; 3] = [2, 8, 30];

pub struct Porte {
    pub cfg: ConfPorte,
    fournisseur: Mutex<Option<(Fournisseur, i64)>>,
    limiteur: Mutex<Limiteur>,
    /// Un seul calcul scrypt à la fois.
    pub(super) calcul: Mutex<()>,
    /// Par titre : dernier envoi, et alertes retenues depuis.
    alertes: Arc<Mutex<HashMap<String, (i64, u32)>>>,
}

fn s(x: &str) -> J {
    J::Str(x.to_string())
}

/// `safeNext` : un chemin relatif du site seulement, jamais une redirection ouverte.
/// Écart 68 : un caractère de contrôle (le paramètre est déjà décodé, donc encodé ou non) est refusé, car un navigateur retire tabulations et sauts de ligne
/// avant de lire l'adresse. L'ancien les laissait passer.
pub fn prochain(n: Option<&str>, base: &str) -> String {
    let debut = if base.is_empty() { "/" } else { base };
    match n {
        Some(n) if !n.is_empty() && !n.chars().any(char::is_control) && n.starts_with(debut) && !n.starts_with("//") && !n.contains('\\') => n.to_string(),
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
        Porte { cfg, fournisseur: Mutex::new(None), limiteur: Mutex::new(Limiteur::default()), calcul: Mutex::new(()), alertes: Arc::new(Mutex::new(HashMap::new())) }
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

    /// `groupee` : au plus une alerte de ce titre par période, avec le nombre de celles retenues (écart 68). Une ouverture de la porte n'est jamais groupée.
    fn alerte(&self, titre: &str, message: &str, groupee: bool, now: i64, log: &dyn Fn(&str)) {
        log(&format!("{titre}: {message}"));
        let Some(url) = self.cfg.secours.alerte_url.clone() else { return };
        let mut message = message.to_string();
        // (titre, alertes que ce message porte avec la sienne) : de quoi rouvrir le groupe si l'envoi rate.
        let mut groupe = None;
        if groupee {
            let mut a = self.alertes.lock().unwrap_or_else(|p| p.into_inner());
            let mut portees = 0;
            if let Some((quand, retenues)) = a.get_mut(titre) {
                if now - *quand < ALERTE_PERIODE {
                    *retenues += 1;
                    return;
                }
                if *retenues > 0 {
                    message.push_str(&format!(" (and {retenues} more since the last alert)"));
                    portees = *retenues;
                }
            }
            a.insert(titre.to_string(), (now, 0));
            groupe = Some((titre.to_string(), portees + 1));
        }
        let corps = crate::jsjson::chaine(&J::Obj(vec![("channel".into(), s("security")), ("title".into(), s(titre)), ("message".into(), s(&message))]));
        let alertes = self.alertes.clone();
        let rouvrir = move || {
            if let Some((titre, portees)) = &groupe {
                let mut a = alertes.lock().unwrap_or_else(|p| p.into_inner());
                if let Some(g) = a.get_mut(titre) {
                    g.0 = now - ALERTE_PERIODE + ALERTE_REPRISE;
                    g.1 += portees;
                }
            }
        };
        let sinon = rouvrir.clone();
        // Alerte non groupée (porte OUVERTE) : rien ne la reprendrait, donc nouveaux essais ici, en nombre borné.
        let reprises: &[u64] = if groupee { &[] } else { &ALERTE_REPRISES };
        // `void this.alert(...)` : l'envoi ne retient pas la réponse. Un échec est journalisé sur la sortie du processus.
        let envoi = move || {
            let livrer = || match crate::source::client::requete("POST", &url, &[("Content-Type".into(), "application/json".into())], Some(corps.as_bytes()), Duration::from_secs(5)) {
                Ok(r) if (200..300).contains(&r.code) => true,
                Ok(r) => {
                    println!("break-glass alert not delivered: HTTP {}", r.code);
                    false
                }
                Err(m) => {
                    println!("break-glass alert not delivered: {m}");
                    false
                }
            };
            let livree = livrer()
                || reprises.iter().any(|s| {
                    std::thread::sleep(Duration::from_secs(*s));
                    livrer()
                });
            if !livree {
                rouvrir();
            }
        };
        if let Err(m) = std::thread::Builder::new().spawn(envoi) {
            log(&format!("break-glass alert not sent: {m}"));
            sinon();
        }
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
        let essai = self.limiteur.lock().unwrap_or_else(|p| p.into_inner()).reserver(&ip, now);
        let Some(essai) = essai else {
            self.alerte("Break-glass login BLOCKED", &format!("dozzle-reporting: too many break-glass attempts from {ip}"), true, now, log);
            return Ok(texte(429, "text/plain", "too many attempts"));
        };
        // `readBody` : au-delà de 10 000 octets le corps est abandonné (un seul morceau dans l'ancien : corps vide).
        let corps = if r.corps.len() > 10_000 { String::new() } else { String::from_utf8_lossy(&r.corps).into_owned() };
        let form = crate::pages::url_search(&corps);
        let champ = |k: &str| form.iter().find(|(c, _)| c == k).map(|(_, v)| v.as_str());
        // Un hash illisible rend une erreur et l'essai reste compté.
        // Le mot de passe est calculé même sous un mauvais nom : la durée de la réponse ne dit pas si le nom existe.
        let bon_mot = {
            let _un = self.calcul.lock().unwrap_or_else(|p| p.into_inner());
            verifier_secours(champ("password").unwrap_or(""), self.cfg.secours.hash.as_deref().unwrap_or(""))?
        };
        let bon_nom = champ("username") == Some(self.cfg.secours.user.as_str());
        if !(bon_nom && bon_mot) {
            self.alerte("Break-glass login FAILED", &format!("dozzle-reporting: failed break-glass login from {ip}"), true, now, log);
            return Ok(texte(401, "text/html; charset=utf-8", &formulaire("Refusé · Denied", next)));
        }
        self.limiteur.lock().unwrap_or_else(|p| p.into_inner()).reussi(essai);
        self.alerte("Break-glass login used", &format!("dozzle-reporting: break-glass session opened from {ip}"), false, now, log);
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
