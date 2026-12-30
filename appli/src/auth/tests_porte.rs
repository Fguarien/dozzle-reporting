//! Tests de la porte contre le faux fournisseur OIDC (`faux_idp.rs`). L'ancien (`openid-client`) refuse `http://` et l'oracle n'a pas de fournisseur à joindre :
//! ce sont des tests de SPÉCIFICATION, qui ne valent que ce que dit la lecture de `oidc-gate.ts`, d'`openid-client` 6.8.9 et d'`oauth4webapi` 3.8.8 (écart 55).

use super::faux_idp::{FauxIdp, EMETTEUR};
use super::oidc::{config_depuis, hacher_secours};
use super::octets::b64u;
use super::session::verifier;
use super::{poser_pair, Porte};
use crate::http::{Reponse, Requete};
use crate::jsjson::J;
use std::io::Write;
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier, Mutex};
use std::time::{Duration, Instant};

const NOW: i64 = 1_796_700_000_000;
const SECRET_CLIENT: &str = "secret-client-de-test";
const SESSION: &str = "0123456789abcdef0123456789abcdef";

fn env_de(paires: Vec<(String, String)>) -> impl Fn(&str) -> Option<String> {
    move |k| paires.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone())
}

fn porte(interne: &str, extra: &[(&str, &str)]) -> Porte {
    // Les réglages de l'essai passent AVANT ceux de base : `env_de` rend la première occurrence.
    let mut v: Vec<(String, String)> = extra.iter().map(|(k, x)| (k.to_string(), x.to_string())).collect();
    v.extend([("OIDC_ISSUER", EMETTEUR), ("OIDC_CLIENT_ID", "dzr"), ("OIDC_CLIENT_SECRET", SECRET_CLIENT), ("SESSION_SECRET", SESSION), ("OIDC_INTERNAL_URL", interne)].iter().map(|(k, x)| (k.to_string(), x.to_string())));
    Porte::nouvelle(config_depuis(&env_de(v), "https://dozzle.example.org", "/reporting").unwrap_or_else(|e| panic!("{e}")).unwrap_or_else(|| panic!("pas de porte")))
}

fn req(methode: &str, chemin: &str, requete: &str, cookie: Option<&str>, corps: &str) -> Requete {
    let mut entetes = vec![];
    if let Some(c) = cookie {
        entetes.push(("Cookie".to_string(), c.to_string()));
    }
    Requete { methode: methode.into(), chemin: chemin.into(), requete: requete.into(), entetes, corps: corps.as_bytes().to_vec() }
}

fn en_tete<'a>(r: &'a Reponse, nom: &str) -> Vec<&'a str> {
    r.entetes.iter().filter(|(k, _)| k.eq_ignore_ascii_case(nom)).map(|(_, v)| v.as_str()).collect()
}

fn aller(p: &Porte, r: &Requete, sub: &str, now: i64, journal: &Mutex<Vec<String>>) -> Reponse {
    p.traiter(r, sub, now, &|m| journal.lock().unwrap_or_else(|e| e.into_inner()).push(m.to_string())).unwrap_or_else(|| panic!("route inconnue {sub}")).unwrap_or_else(|e| panic!("{e}"))
}

/// Le `Set-Cookie` nommé, réduit à sa valeur décodée.
fn valeur_du_cookie(r: &Reponse, nom: &str) -> Option<String> {
    en_tete(r, "set-cookie").iter().find_map(|c| c.strip_prefix(&format!("{nom}=")).map(|v| v.split(';').next().unwrap_or("").to_string())).and_then(|v| crate::pages::decoder_uri(&v))
}

fn requete_de(l: &str) -> Vec<(String, String)> {
    crate::pages::url_search(l.split_once('?').map_or("", |(_, q)| q))
}

#[test]
fn parcours_oidc_complet_et_requetes_exactes() {
    let idp = FauxIdp::demarrer();
    let p = porte(&idp.adresse, &[]);
    let log = Mutex::new(vec![]);
    poser_pair("203.0.113.9");
    // 1. Login : découverte (une fois), cookie de flux, redirection PKCE.
    let rep = aller(&p, &req("GET", "/reporting/auth/login", "next=%2Freporting%2Falerts%3Ftab%3Dmuted", None, ""), "/auth/login", NOW, &log);
    assert_eq!((rep.code, en_tete(&rep, "cache-control")), (302, vec!["no-store"]));
    let vers = en_tete(&rep, "location")[0].to_string();
    assert!(vers.starts_with("https://idp.test/application/o/authorize/?redirect_uri=https%3A%2F%2Fdozzle.example.org%2Freporting%2Fauth%2Fcallback&scope=openid+profile+email+groups&code_challenge="), "{vers}");
    let q = requete_de(&vers);
    let g = |k: &str| q.iter().find(|(c, _)| c == k).map(|(_, v)| v.clone()).unwrap_or_default();
    assert_eq!(q.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["redirect_uri", "scope", "code_challenge", "code_challenge_method", "state", "nonce", "client_id", "response_type"]);
    assert_eq!((g("code_challenge_method"), g("client_id"), g("response_type")), ("S256".to_string(), "dzr".to_string(), "code".to_string()));
    let cookie_flux = en_tete(&rep, "set-cookie")[0].to_string();
    assert!(cookie_flux.starts_with("dzr_flow=") && cookie_flux.ends_with("; Path=/reporting; HttpOnly; Secure; SameSite=Lax; Max-Age=600"), "{cookie_flux}");
    let valeur_flux = valeur_du_cookie(&rep, "dzr_flow").unwrap_or_default();
    let flux = verifier(SESSION, Some(&valeur_flux)).unwrap_or(J::Null);
    let champ = |k: &str| flux.get(k).and_then(J::as_str).unwrap_or("").to_string();
    assert_eq!(g("code_challenge"), b64u(&crate::sha256::digest(champ("verifier").as_bytes())), "PKCE : challenge = S256(verifier)");
    assert_eq!((g("state"), g("nonce"), champ("next")), (champ("state"), champ("nonce"), "/reporting/alerts?tab=muted".to_string()));
    assert!(champ("verifier").len() == 43 && champ("state").len() == 43 && champ("nonce").len() == 43 && champ("state") != champ("nonce"));
    assert_eq!(flux.get("exp"), Some(&J::Num(NOW as f64 / 1000.0 + 600.0)));
    // Découverte : la requête exacte, une seule (cache de 10 minutes).
    assert_eq!(idp.requetes(), vec!["GET /application/o/dozzle/.well-known/openid-configuration HTTP/1.1\r\nConnection: close\r\nHost: idp.test\r\naccept: application/json\r\nuser-agent: openid-client/v6.8.9\r\n\r\n".to_string()]);
    aller(&p, &req("GET", "/reporting/auth/login", "", None, ""), "/auth/login", NOW + 599_000, &log);
    assert_eq!(idp.requetes().len(), 1);
    // 2. Callback : échange du code (requête exacte), puis cookie de session.
    let claims = |nonce: &str, extra: &str| format!(r#"{{"iss":"{EMETTEUR}","sub":"u-1","aud":"dzr","exp":{},"iat":{},"nonce":"{nonce}","preferred_username":"fred","email":"fred@example.org","groups":["admins","ops"]{extra}}}"#, NOW / 1000 + 300, NOW / 1000);
    *idp.revendications.lock().unwrap_or_else(|e| e.into_inner()) = Some(claims(&champ("nonce"), ""));
    let cb = req("GET", "/reporting/auth/callback", &format!("code=CODE-1&state={}", champ("state")), Some(&format!("dzr_flow={}", crate::pages::encoder_composant(&valeur_flux))), "");
    let rep = aller(&p, &cb, "/auth/callback", NOW + 5_000, &log);
    assert_eq!((rep.code, en_tete(&rep, "location")), (302, vec!["/reporting/alerts?tab=muted"]));
    let corps = format!(
        "redirect_uri=https%3A%2F%2Fdozzle.example.org%2Freporting%2Fauth%2Fcallback&code=CODE-1&code_verifier={}&grant_type=authorization_code&client_id=dzr&client_secret={SECRET_CLIENT}",
        champ("verifier")
    );
    assert_eq!(
        idp.requetes()[1],
        format!("POST /application/o/token/ HTTP/1.1\r\nConnection: close\r\nHost: idp.test\r\naccept: application/json\r\nuser-agent: openid-client/v6.8.9\r\ncontent-type: application/x-www-form-urlencoded;charset=UTF-8\r\nContent-Length: {}\r\n\r\n{corps}", corps.len())
    );
    let cookies = en_tete(&rep, "set-cookie");
    assert_eq!(cookies.len(), 2);
    assert_eq!(cookies[0], "dzr_flow=; Path=/reporting; HttpOnly; Secure; SameSite=Lax; Max-Age=0");
    assert!(cookies[1].starts_with("dzr_session=") && cookies[1].ends_with("; Path=/reporting; HttpOnly; Secure; SameSite=Lax; Max-Age=28800"));
    let session = valeur_du_cookie(&rep, "dzr_session").unwrap_or_default();
    let u = verifier(SESSION, Some(&session)).unwrap_or(J::Null);
    assert_eq!(
        crate::jsjson::chaine(&u),
        format!(r#"{{"sub":"u-1","name":"fred","email":"fred@example.org","groups":["admins","ops"],"exp":{}}}"#, (NOW + 5_000) / 1000 + 28_800),
        "ordre des clés et contenu de la session ; aucun jeton dedans"
    );
    assert_eq!(log.lock().unwrap_or_else(|e| e.into_inner()).clone(), vec!["oidc: login ok user=fred ip=203.0.113.9".to_string()]);
    // 3. La session ouvre l'interface, jusqu'à son expiration ; une altération la ferme.
    let cookie = format!("dzr_session={}", crate::pages::encoder_composant(&session));
    let avec = |c: &str, now: i64| p.utilisateur(&req("GET", "/reporting/", "", Some(c), ""), now).map(|u| (u.nom, u.secours));
    assert_eq!(avec(&cookie, NOW + 60_000), Some(("fred".to_string(), false)));
    assert_eq!(avec(&cookie, NOW + 5_000 + 28_801_000), None, "expirée");
    assert_eq!(avec(&cookie.replacen("dzr_session=e", "dzr_session=f", 1), NOW), None, "altérée");
    assert_eq!(avec("dzr_session=n-importe-quoi", NOW), None);
    assert!(p.utilisateur(&req("GET", "/reporting/", "", None, ""), NOW).is_none());
}

#[test]
fn refus_du_callback() {
    let idp = FauxIdp::demarrer();
    let p = porte(&idp.adresse, &[("OIDC_REQUIRE_GROUP", "ops")]);
    let log = Mutex::new(vec![]);
    poser_pair("203.0.113.9");
    let rep = aller(&p, &req("GET", "/reporting/auth/login", "", None, ""), "/auth/login", NOW, &log);
    let flux = verifier(SESSION, valeur_du_cookie(&rep, "dzr_flow").as_deref()).unwrap_or(J::Null);
    let c = |k: &str| flux.get(k).and_then(J::as_str).unwrap_or("").to_string();
    let cookie = format!("dzr_flow={}", crate::pages::encoder_composant(&valeur_du_cookie(&rep, "dzr_flow").unwrap_or_default()));
    let claims = |nonce: &str, groupes: &str, aud: &str| format!(r#"{{"iss":"{EMETTEUR}","sub":"u-9","aud":{aud},"exp":{},"iat":{},"nonce":"{nonce}","preferred_username":"eve","groups":{groupes}}}"#, NOW / 1000 + 300, NOW / 1000);
    let pose = |x: String| *idp.revendications.lock().unwrap_or_else(|e| e.into_inner()) = Some(x);
    let essai = |requete: &str, cookie: Option<&str>, now: i64| aller(&p, &req("GET", "/reporting/auth/callback", requete, cookie, ""), "/auth/callback", now, &log);
    let dernier = || log.lock().unwrap_or_else(|e| e.into_inner()).last().cloned().unwrap_or_default();
    // Hors groupe : 403 et journal.
    pose(claims(&c("nonce"), r#"["dev"]"#, r#""dzr""#));
    let rep = essai(&format!("code=x&state={}", c("state")), Some(cookie.as_str()), NOW + 1_000);
    assert_eq!((rep.code, String::from_utf8_lossy(&rep.corps).to_string()), (403, "Forbidden: your account is not allowed to use this application.".to_string()));
    assert_eq!(dernier(), "oidc: eve refused (not in ops)");
    assert!(en_tete(&rep, "set-cookie").is_empty());
    // `state` faux ou absent, nonce faux, audience fausse, erreur du fournisseur, pas de code : 400, sans session.
    for (requete, claims_servies, message) in [
        ("code=x&state=autre".to_string(), claims(&c("nonce"), r#"["ops"]"#, r#""dzr""#), "unexpected \"state\" response parameter value"),
        ("code=x".to_string(), claims(&c("nonce"), r#"["ops"]"#, r#""dzr""#), "response parameter \"state\" missing"),
        (format!("error=access_denied&state={}", c("state")), claims(&c("nonce"), r#"["ops"]"#, r#""dzr""#), "authorization response from the server is an error"),
        (format!("state={}", c("state")), claims(&c("nonce"), r#"["ops"]"#, r#""dzr""#), "no authorization code in \"callbackParameters\""),
        (format!("code=x&state={}", c("state")), claims("autre-nonce", r#"["ops"]"#, r#""dzr""#), "unexpected ID Token \"nonce\" claim value"),
        (format!("code=x&state={}", c("state")), claims(&c("nonce"), r#"["ops"]"#, r#""autre""#), "unexpected JWT \"aud\" (audience) claim value"),
        (format!("code=x&state={}&iss=https%3A%2F%2Fautre.example", c("state")), claims(&c("nonce"), r#"["ops"]"#, r#""dzr""#), "unexpected \"iss\" (issuer) response parameter value"),
    ] {
        pose(claims_servies);
        let rep = essai(&requete, Some(cookie.as_str()), NOW + 1_000);
        assert_eq!((rep.code, String::from_utf8_lossy(&rep.corps).to_string()), (400, "Login failed. Retry from the start.".to_string()), "{requete}");
        assert_eq!(dernier(), format!("oidc callback failed: {message}"), "{requete}");
        assert!(en_tete(&rep, "set-cookie").is_empty(), "aucune session posée : {requete}");
    }
    // Pas de cookie de flux, flux expiré : retour au login (302, sans échange).
    let avant = idp.requetes().len();
    for (cookie, now) in [(None, NOW), (Some(cookie.as_str()), NOW + 601_000)] {
        let rep = essai("code=x&state=y", cookie, now);
        assert_eq!((rep.code, en_tete(&rep, "location")), (302, vec!["/reporting/auth/login"]));
    }
    // L'ancien relit la découverte (cache de 10 minutes échu) AVANT de juger le flux, mais n'échange jamais le code.
    assert!(idp.requetes()[avant..].iter().all(|q| q.starts_with("GET /application/o/dozzle/.well-known")));
    // Le point de terminaison de jeton refuse : 400 aussi.
    *idp.revendications.lock().unwrap_or_else(|e| e.into_inner()) = None;
    let rep = essai(&format!("code=x&state={}", c("state")), Some(cookie.as_str()), NOW + 1_000);
    assert_eq!(rep.code, 400);
    assert_eq!(dernier(), "oidc callback failed: server responded with an error in the response body");
}

#[test]
fn deconnexion() {
    let idp = FauxIdp::demarrer();
    let p = porte(&idp.adresse, &[]);
    let log = Mutex::new(vec![]);
    // Avant toute découverte : retour à l'accueil, cookie effacé.
    let rep = aller(&p, &req("GET", "/reporting/auth/logout", "", None, ""), "/auth/logout", NOW, &log);
    assert_eq!((rep.code, en_tete(&rep, "location"), en_tete(&rep, "set-cookie")), (302, vec!["/reporting/"], vec!["dzr_session=; Path=/reporting; HttpOnly; Secure; SameSite=Lax; Max-Age=0"]));
    assert!(idp.requetes().is_empty(), "la déconnexion ne lance pas de découverte");
    aller(&p, &req("GET", "/reporting/auth/login", "", None, ""), "/auth/login", NOW, &log);
    let rep = aller(&p, &req("GET", "/reporting/auth/logout", "", None, ""), "/auth/logout", NOW + 1, &log);
    assert_eq!(en_tete(&rep, "location"), vec!["https://idp.test/application/o/dozzle/end-session/?post_logout_redirect_uri=https%3A%2F%2Fdozzle.example.org%2Freporting%2F&client_id=dzr"]);
}

#[test]
fn porte_de_secours_et_limiteur() {
    // Un fournisseur injoignable : le port d'écoute est libéré avant l'essai.
    let mort = {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
        format!("http://{}", l.local_addr().map_or_else(|_| String::new(), |a| a.to_string()))
    };
    let hash = hacher_secours("le-mot-de-passe", 16, 1, 1).unwrap_or_default();
    let p = porte(&mort, &[("OIDC_BREAKGLASS_HASH", &hash), ("OIDC_BREAKGLASS_CIDRS", "203.0.113.0/24")]);
    let log = Mutex::new(vec![]);
    let get = |ip: &str| {
        poser_pair(ip);
        aller(&p, &req("GET", "/reporting/auth/breakglass", "next=%2Freporting%2Ffindings", None, ""), "/auth/breakglass", NOW, &log)
    };
    // Hors plage : introuvable (et rien ne dit qu'une porte existe) ; dans la plage : le formulaire, avec `next` échappé.
    let rep = get("198.51.100.4");
    assert_eq!((rep.code, en_tete(&rep, "content-type"), String::from_utf8_lossy(&rep.corps).to_string()), (404, vec!["text/plain"], "not found".to_string()));
    let rep = get("203.0.113.7");
    let html = String::from_utf8_lossy(&rep.corps).to_string();
    assert_eq!((rep.code, en_tete(&rep, "cache-control")), (200, vec!["no-store"]));
    assert!(html.contains(r#"<input type="hidden" name="next" value="/reporting/findings">"#) && html.contains("Porte de secours") && !html.contains("color:#b91c1c\">"));
    // Login sans fournisseur : redirige vers la porte de secours si l'IP est dans la plage, sinon 503.
    poser_pair("203.0.113.7");
    let rep = aller(&p, &req("GET", "/reporting/auth/login", "next=%2Freporting%2Falerts", None, ""), "/auth/login", NOW, &log);
    assert_eq!((rep.code, en_tete(&rep, "location")), (302, vec!["/reporting/auth/breakglass?next=%2Freporting%2Falerts"]));
    poser_pair("198.51.100.4");
    let rep = aller(&p, &req("GET", "/reporting/auth/login", "", None, ""), "/auth/login", NOW, &log);
    assert_eq!((rep.code, String::from_utf8_lossy(&rep.corps).to_string()), (503, "Identity provider unreachable.".to_string()));
    assert!(log.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|l| l.starts_with("oidc discovery failed: ")));
    // Mauvais mot de passe : 401 + alerte ; bon : session de secours, de la durée du secours.
    poser_pair("203.0.113.7");
    let post = |mdp: &str, now: i64| aller(&p, &req("POST", "/reporting/auth/breakglass", "next=%2Freporting%2Ffindings", None, &format!("username=secours&password={mdp}")), "/auth/breakglass", now, &log);
    let rep = post("faux", NOW);
    assert_eq!(rep.code, 401);
    assert!(String::from_utf8_lossy(&rep.corps).contains("<p style=\"color:#b91c1c\">Refusé · Denied</p>"));
    assert!(log.lock().unwrap_or_else(|e| e.into_inner()).contains(&"Break-glass login FAILED: dozzle-reporting: failed break-glass login from 203.0.113.7".to_string()));
    let faux_nom = aller(&p, &req("POST", "/reporting/auth/breakglass", "", None, "username=root&password=le-mot-de-passe"), "/auth/breakglass", NOW, &log);
    assert_eq!(faux_nom.code, 401, "mauvais nom : refusé même avec le bon mot de passe");
    let rep = post("le-mot-de-passe", NOW + 1_000);
    assert_eq!((rep.code, en_tete(&rep, "location")), (302, vec!["/reporting/findings"]));
    assert!(en_tete(&rep, "set-cookie")[0].ends_with("Max-Age=3600"));
    let u = verifier(SESSION, valeur_du_cookie(&rep, "dzr_session").as_deref()).unwrap_or(J::Null);
    assert_eq!(crate::jsjson::chaine(&u), format!(r#"{{"sub":"breakglass","name":"secours","groups":[],"breakglass":true,"exp":{}}}"#, (NOW + 1_000) / 1000 + 3600));
    let sec = p.utilisateur(&req("GET", "/", "", Some(&format!("dzr_session={}", crate::pages::encoder_composant(&valeur_du_cookie(&rep, "dzr_session").unwrap_or_default()))), ""), NOW + 2_000);
    assert_eq!(sec.map(|u| (u.nom, u.secours)), Some(("secours".to_string(), true)));
    // Limiteur : 5 échecs par IP (les 2 déjà comptés + 3), puis 429 même avec le bon mot de passe ; une autre IP passe ; 15 minutes plus tard, c'est fini.
    for _ in 0..3 {
        assert_eq!(post("faux", NOW + 2_000).code, 401);
    }
    assert_eq!(post("le-mot-de-passe", NOW + 3_000).code, 429);
    poser_pair("203.0.113.8");
    assert_eq!(post("le-mot-de-passe", NOW + 3_000).code, 302);
    poser_pair("203.0.113.7");
    assert_eq!(post("le-mot-de-passe", NOW + 901_000).code, 302);
}

#[test]
fn secours_seulement_quand_le_fournisseur_est_en_panne_sauf_mode_always() {
    let idp = FauxIdp::demarrer();
    let hash = hacher_secours("pw", 16, 1, 1).unwrap_or_default();
    let log = Mutex::new(vec![]);
    poser_pair("100.64.0.5");
    for (mode, attendu) in [("idp-down", 404), ("always", 200)] {
        let p = porte(&idp.adresse, &[("OIDC_BREAKGLASS_HASH", &hash), ("OIDC_BREAKGLASS_MODE", mode)]);
        assert_eq!(aller(&p, &req("GET", "/reporting/auth/breakglass", "", None, ""), "/auth/breakglass", NOW, &log).code, attendu, "{mode}");
    }
    // Sans hash : jamais.
    let p = porte(&idp.adresse, &[("OIDC_BREAKGLASS_MODE", "always")]);
    assert_eq!(aller(&p, &req("GET", "/reporting/auth/breakglass", "", None, ""), "/auth/breakglass", NOW, &log).code, 404);
    assert!(p.traiter(&req("GET", "/reporting/auth/zzz", "", None, ""), "/auth/zzz", NOW, &|_| {}).is_none());
}

#[test]
fn configuration_de_la_porte() {
    let base = [("OIDC_ISSUER", "https://i/"), ("OIDC_CLIENT_ID", "c"), ("OIDC_CLIENT_SECRET", "s"), ("SESSION_SECRET", SESSION)];
    let essai = |extra: &[(&str, &str)]| {
        let mut v: Vec<(String, String)> = extra.iter().map(|(k, x)| (k.to_string(), x.to_string())).collect();
        v.extend(base.iter().map(|(k, x)| (k.to_string(), x.to_string())));
        config_depuis(&env_de(v), "https://d", "/r").map(|c| c.is_some())
    };
    assert_eq!(config_depuis(&|_| None, "https://d", "/r").map(|c| c.is_some()), Ok(false), "sans OIDC_ISSUER : pas de porte");
    assert_eq!(essai(&[]), Ok(true));
    assert_eq!(config_depuis(&env_de(vec![("OIDC_ISSUER".into(), "https://i/".into())]), "https://d", "/r").map(|c| c.is_some()), Err("OIDC_CLIENT_ID is required when OIDC_ISSUER is set".to_string()));
    assert_eq!(essai(&[("SESSION_SECRET", "trop-court")]), Err("SESSION_SECRET must be at least 32 characters".to_string()));
    assert_eq!(essai(&[("OIDC_BREAKGLASS_MODE", "jamais")]), Err("invalid OIDC_BREAKGLASS_MODE jamais".to_string()));
    assert_eq!(
        essai(&[("OIDC_BREAKGLASS_CIDRS", "0.0.0.0/0"), ("OIDC_BREAKGLASS_FORBIDDEN_IPS", "54.37.39.2")]),
        Err("OIDC_BREAKGLASS_CIDRS covers 54.37.39.2 (forbidden: it would open break-glass to the Internet)".to_string())
    );
    assert_eq!(essai(&[("OIDC_BREAKGLASS_CIDRS", "100.64.0.0/10"), ("OIDC_BREAKGLASS_FORBIDDEN_IPS", "54.37.39.2")]), Ok(true));
    assert_eq!(essai(&[("OIDC_TRUSTED_PROXIES", "nope")]), Err("invalid CIDR nope".to_string()));
    // Un émetteur en http:// : refusé comme l'ancien (`tlsOnly`), la porte reste « injoignable ».
    let p = porte("http://127.0.0.1:1", &[("OIDC_ISSUER", "http://idp.test/x/")]);
    assert!(p.cfg.decouvrir(std::time::Duration::from_millis(200)).is_err_and(|e| e.contains("HTTPS")));
    // Sans adresse interne (écart 53 fermé) : la découverte part en HTTPS direct ; un émetteur injoignable échoue à la connexion, plus sur l'absence de pile TLS.
    let p = porte("", &[("OIDC_ISSUER", "https://127.0.0.1:1/x/")]);
    assert!(p.cfg.decouvrir(std::time::Duration::from_millis(500)).is_err_and(|e| e.contains("connexion") && !e.contains("OIDC_INTERNAL_URL")));
    assert_eq!(super::porte::prochain(Some("/reporting/x"), "/reporting"), "/reporting/x");
    for mauvais in [Some("//evil.example"), Some("https://evil.example"), Some("/autre"), Some("/reporting\\x"), Some(""), None] {
        assert_eq!(super::porte::prochain(mauvais, "/reporting"), "/reporting/", "{mauvais:?}");
    }
}

// Écart 68 (ticket 6195) : ce qui suit n'a pas d'équivalent dans l'ancien.

#[test]
fn next_avec_caractere_de_controle_refuse() {
    // Sans BASE_PATH, seul ce refus sépare « /<tab>/hôte » d'un retour vers un autre site.
    for c in ['\t', '\n', '\r', '\0', '\u{b}', '\u{1f}', '\u{7f}', '\u{85}'] {
        for mauvais in [format!("/{c}/evil.example"), format!("/a{c}"), format!("{c}/a")] {
            assert_eq!(super::porte::prochain(Some(&mauvais), ""), "/", "{mauvais:?}");
        }
        let sous_base = format!("/reporting/a{c}b");
        assert_eq!(super::porte::prochain(Some(&sous_base), "/reporting"), "/reporting/", "{sous_base:?}");
    }
    // Encodé dans la requête : décodé avant le contrôle, jusqu'au formulaire.
    let p = porte_de_secours("scrypt:16:1:1:AA:AA", &[]);
    let log = Mutex::new(vec![]);
    poser_pair("203.0.113.7");
    for code in ["%09", "%0A", "%0d", "%00", "%7F", "%C2%85"] {
        let q = format!("next=%2Freporting%2F{code}x");
        let rep = aller(&p, &req("GET", "/reporting/auth/breakglass", &q, None, ""), "/auth/breakglass", NOW, &log);
        assert!(String::from_utf8_lossy(&rep.corps).contains(r#"name="next" value="/reporting/">"#), "{code}");
    }
}

/// Faux alerts-hub : garde les corps reçus ; répond après `attente`.
fn faux_hub(attente: Duration) -> (String, Arc<Mutex<Vec<String>>>) {
    let ecoute = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let url = format!("http://{}/notify", ecoute.local_addr().unwrap_or_else(|e| panic!("{e}")));
    let recues = Arc::new(Mutex::new(Vec::new()));
    let r = recues.clone();
    std::thread::spawn(move || {
        for mut flux in ecoute.incoming().flatten() {
            let r = r.clone();
            std::thread::spawn(move || {
                let Ok(q) = crate::http::lire_requete(&flux) else { return };
                r.lock().unwrap_or_else(|e| e.into_inner()).push(String::from_utf8_lossy(&q.corps).into_owned());
                std::thread::sleep(attente);
                let _ = flux.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            });
        }
    });
    (url, recues)
}

/// Porte de secours toujours ouverte à 203.0.113.0/24.
fn porte_de_secours(hash: &str, extra: &[(&str, &str)]) -> Porte {
    let mut v = vec![("OIDC_BREAKGLASS_HASH", hash), ("OIDC_BREAKGLASS_CIDRS", "203.0.113.0/24"), ("OIDC_BREAKGLASS_MODE", "always")];
    v.extend_from_slice(extra);
    porte("http://127.0.0.1:1", &v)
}

fn essai(p: &Porte, ip: &str, mdp: &str, now: i64) -> u16 {
    poser_pair(ip);
    let corps = format!("username=secours&password={mdp}");
    aller(p, &req("POST", "/reporting/auth/breakglass", "", None, &corps), "/auth/breakglass", now, &Mutex::new(vec![])).code
}

#[test]
fn des_essais_simultanes_ne_passent_pas_la_limite() {
    let hash = hacher_secours("le-mot-de-passe", 4096, 8, 1).unwrap_or_default();
    let p = porte_de_secours(&hash, &[]);
    let depart = Barrier::new(8);
    let codes: Vec<u16> = std::thread::scope(|s| {
        let fils: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    depart.wait();
                    essai(&p, "203.0.113.7", "faux", NOW)
                })
            })
            .collect();
        fils.into_iter().map(|f| f.join().unwrap_or(0)).collect()
    });
    let n = |c: u16| codes.iter().filter(|x| **x == c).count();
    assert_eq!((n(401), n(429)), (5, 3), "{codes:?}");
}

#[test]
fn un_essai_reussi_est_rendu() {
    let hash = hacher_secours("pw", 16, 1, 1).unwrap_or_default();
    let p = porte_de_secours(&hash, &[]);
    for _ in 0..4 {
        assert_eq!(essai(&p, "203.0.113.7", "faux", NOW), 401);
    }
    for _ in 0..30 {
        assert_eq!(essai(&p, "203.0.113.7", "pw", NOW), 302);
    }
    assert_eq!((essai(&p, "203.0.113.7", "faux", NOW), essai(&p, "203.0.113.7", "pw", NOW)), (401, 429));
}

#[test]
fn un_seul_calcul_scrypt_a_la_fois() {
    let hash = hacher_secours("pw", 16, 1, 1).unwrap_or_default();
    let p = porte_de_secours(&hash, &[]);
    let fini = AtomicBool::new(false);
    std::thread::scope(|s| {
        let tenu = p.calcul.lock().unwrap_or_else(|e| e.into_inner());
        let fil = s.spawn(|| {
            let code = essai(&p, "203.0.113.7", "pw", NOW);
            fini.store(true, Ordering::SeqCst);
            code
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(!fini.load(Ordering::SeqCst), "un calcul est parti pendant qu'un autre tenait le verrou");
        drop(tenu);
        assert_eq!(fil.join().unwrap_or(0), 302);
    });
}

#[test]
fn alertes_hors_de_la_requete_et_groupees_sauf_les_ouvertures() {
    let (url, recues) = faux_hub(Duration::from_secs(2));
    let hash = hacher_secours("pw", 16, 1, 1).unwrap_or_default();
    let p = porte_de_secours(&hash, &[("OIDC_BREAKGLASS_ALERT_URL", &url)]);
    let t = Instant::now();
    for i in 0..8 {
        assert_eq!(essai(&p, "203.0.113.7", "faux", NOW), if i < 5 { 401 } else { 429 });
    }
    for _ in 0..2 {
        assert_eq!(essai(&p, "203.0.113.8", "pw", NOW), 302);
    }
    assert!(t.elapsed() < Duration::from_millis(1500), "la requête attend l'alerte : {:?}", t.elapsed());
    let attendre = |combien: usize| {
        let debut = Instant::now();
        while recues.lock().unwrap_or_else(|e| e.into_inner()).len() < combien && debut.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
        }
        // Laisse arriver une alerte en trop.
        std::thread::sleep(Duration::from_millis(300));
        recues.lock().unwrap_or_else(|e| e.into_inner()).clone()
    };
    let n = |l: &[String], m: &str| l.iter().filter(|x| x.contains(m)).count();
    let l = attendre(4);
    assert_eq!((n(&l, "login FAILED"), n(&l, "login BLOCKED"), n(&l, "login used"), l.len()), (1, 1, 2, 4), "{l:?}");
    // Juste avant la fin de la période : rien. Après : une alerte, avec le compte des retenues (4 échecs, puis celui-ci de moins de 10 min).
    assert_eq!(essai(&p, "203.0.113.9", "faux", NOW + 599_999), 401);
    assert_eq!(attendre(4).len(), 4);
    assert_eq!(essai(&p, "203.0.113.9", "faux", NOW + 600_000), 401);
    let l = attendre(5);
    assert_eq!((n(&l, "login FAILED"), n(&l, "(and 5 more since the last alert)")), (2, 1), "{l:?}");
}

#[test]
fn mauvais_nom_le_calcul_a_lieu_quand_meme() {
    let hash = hacher_secours("pw", 16, 1, 1).unwrap_or_default();
    let p = porte_de_secours(&hash, &[]);
    let fini = AtomicBool::new(false);
    std::thread::scope(|s| {
        let tenu = p.calcul.lock().unwrap_or_else(|e| e.into_inner());
        let fil = s.spawn(|| {
            poser_pair("203.0.113.7");
            let code = aller(&p, &req("POST", "/reporting/auth/breakglass", "", None, "username=root&password=pw"), "/auth/breakglass", NOW, &Mutex::new(vec![])).code;
            fini.store(true, Ordering::SeqCst);
            code
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(!fini.load(Ordering::SeqCst), "mauvais nom refusé sans calcul du mot de passe");
        drop(tenu);
        assert_eq!(fil.join().unwrap_or(0), 401);
    });
}

#[test]
fn hash_de_secours_vide_illisible_ou_tronque_refuse() {
    use super::oidc::verifier_secours;
    let bon = hacher_secours("pw", 16, 1, 1).unwrap_or_default();
    assert_eq!(verifier_secours("pw", &bon), Ok(true));
    let avec = |i: usize, v: &str| {
        let mut p: Vec<&str> = bon.split(':').collect();
        p[i] = v;
        p.join(":")
    };
    // La clé coupée à 16 octets est le début de la bonne : sans la borne, le bon mot de passe passait encore.
    let cle = bon.rsplit(':').next().unwrap_or("");
    let court = "OIDC_BREAKGLASS_HASH: key shorter than 32 bytes";
    for (i, v, attendu) in [
        (5, "", court),
        (5, "!!!", "OIDC_BREAKGLASS_HASH: key unreadable"),
        (5, &cle[..22], court),
        (5, &cle[..42], court),
        (4, "", "OIDC_BREAKGLASS_HASH: salt empty"),
        (4, "!!!", "OIDC_BREAKGLASS_HASH: salt unreadable"),
    ] {
        for mdp in ["pw", "autre", ""] {
            assert_eq!(verifier_secours(mdp, &avec(i, v)), Err(attendu.to_string()), "champ {i} = {v:?}");
        }
    }
    // Par la porte : erreur, aucune session, et l'essai reste compté.
    let p = porte_de_secours(&avec(5, ""), &[]);
    let tenter = || {
        poser_pair("203.0.113.7");
        p.traiter(&req("POST", "/reporting/auth/breakglass", "", None, "username=secours&password=nimporte"), "/auth/breakglass", NOW, &|_| {})
    };
    for _ in 0..5 {
        assert!(matches!(tenter(), Some(Err(_))));
    }
    assert!(matches!(tenter(), Some(Ok(r)) if r.code == 429));
}

/// Récepteur qui répond 500 tant qu'il est en panne ; `essais` compte tout, `livrees` ce qu'il a accepté.
struct HubAPannes {
    url: String,
    panne: Arc<AtomicBool>,
    essais: Arc<Mutex<usize>>,
    livrees: Arc<Mutex<Vec<String>>>,
}

fn hub_a_pannes() -> HubAPannes {
    let ecoute = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let hub = HubAPannes {
        url: format!("http://{}/notify", ecoute.local_addr().unwrap_or_else(|e| panic!("{e}"))),
        panne: Arc::new(AtomicBool::new(true)),
        essais: Arc::default(),
        livrees: Arc::default(),
    };
    let (panne, essais, livrees) = (hub.panne.clone(), hub.essais.clone(), hub.livrees.clone());
    std::thread::spawn(move || {
        for mut flux in ecoute.incoming().flatten() {
            let Ok(q) = crate::http::lire_requete(&flux) else { continue };
            let en_panne = panne.load(Ordering::SeqCst);
            if !en_panne {
                livrees.lock().unwrap_or_else(|e| e.into_inner()).push(String::from_utf8_lossy(&q.corps).into_owned());
            }
            *essais.lock().unwrap_or_else(|e| e.into_inner()) += 1;
            let code = if en_panne { "500 Internal Server Error" } else { "200 OK" };
            let _ = flux.write_all(format!("HTTP/1.1 {code}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").as_bytes());
        }
    });
    hub
}

/// Attend `combien` essais, puis laisse au fil d'envoi le temps de rouvrir le groupe et à un essai en trop d'arriver.
fn attendre_essais(hub: &HubAPannes, combien: usize) -> usize {
    let debut = Instant::now();
    let lire = || *hub.essais.lock().unwrap_or_else(|e| e.into_inner());
    while lire() < combien && debut.elapsed() < Duration::from_secs(15) {
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(500));
    lire()
}

#[test]
fn alerte_non_livree_repart_apres_un_delai_avec_le_compte() {
    let hub = hub_a_pannes();
    let hash = hacher_secours("pw", 16, 1, 1).unwrap_or_default();
    let p = porte_de_secours(&hash, &[("OIDC_BREAKGLASS_ALERT_URL", &hub.url)]);
    let echec = |n: u8, apres: i64| assert_eq!(essai(&p, &format!("203.0.113.{n}"), "faux", NOW + apres), 401);
    echec(1, 0);
    assert_eq!(attendre_essais(&hub, 1), 1);
    echec(2, 10_000);
    echec(3, 10_000);
    assert_eq!(attendre_essais(&hub, 1), 1, "pas de nouvel envoi avant le délai de reprise");
    echec(4, 46_000);
    echec(5, 46_000);
    assert_eq!(attendre_essais(&hub, 2), 2, "un seul nouvel envoi par délai de reprise");
    hub.panne.store(false, Ordering::SeqCst);
    echec(6, 92_000);
    assert_eq!(attendre_essais(&hub, 3), 3);
    let livrees = hub.livrees.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert!(livrees.len() == 1 && livrees[0].contains("and 5 more"), "{livrees:?}");
}

#[test]
fn alerte_d_ouverture_reprise_jusqu_a_livraison_une_seule_fois() {
    let hub = hub_a_pannes();
    let hash = hacher_secours("pw", 16, 1, 1).unwrap_or_default();
    let p = porte_de_secours(&hash, &[("OIDC_BREAKGLASS_ALERT_URL", &hub.url)]);
    assert_eq!(essai(&p, "203.0.113.7", "pw", NOW), 302);
    assert_eq!(attendre_essais(&hub, 1), 1);
    hub.panne.store(false, Ordering::SeqCst);
    assert_eq!(attendre_essais(&hub, 2), 2);
    // Au-delà de l'attente suivante : livrée, elle ne repart plus.
    std::thread::sleep(Duration::from_secs(9));
    assert_eq!(*hub.essais.lock().unwrap_or_else(|e| e.into_inner()), 2);
    assert_eq!(hub.livrees.lock().unwrap_or_else(|e| e.into_inner()).len(), 1);
}
