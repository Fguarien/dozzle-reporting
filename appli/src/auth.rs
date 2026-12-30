//! Authentification (U6) : OIDC Authentik (`oidc`), cookies signés HMAC (`session`), porte de secours scrypt et son limiteur (`porte`), `clientIp` et
//! plages CIDR (`cidr`), primitives sans crate (`octets`). `access_line` (U0) : le journal d'accès, avec `user=` et `ip=`.

mod cidr;
mod octets;
pub mod oidc;
mod porte;
mod session;
#[cfg(test)]
mod faux_idp;
#[cfg(test)]
pub mod oidc_banc;
#[cfg(test)]
mod oracle_oidc;
#[cfg(test)]
mod tests_porte;
#[cfg(test)]
mod tests_tls;

pub use cidr::{ip_client, parse_cidrs, Cidr};
pub use porte::{prochain, Porte};

use std::cell::RefCell;

// Une requête = un fil (`main.rs` en lance un par connexion) : l'IP du pair et l'acteur (`actor` de l'ancien, pour `user=`) vivent donc le temps du fil.
thread_local! {
    static PAIR: RefCell<String> = const { RefCell::new(String::new()) };
    static ACTEUR: RefCell<Option<String>> = const { RefCell::new(None) };
}

pub fn poser_pair(ip: &str) {
    PAIR.with(|p| *p.borrow_mut() = ip.to_string());
}

pub fn pair() -> String {
    PAIR.with(|p| p.borrow().clone())
}

/// `actor = …` : qui a fait la requête (utilisateur de l'interface, nom du jeton MCP).
pub fn poser_acteur(nom: Option<String>) {
    ACTEUR.with(|a| *a.borrow_mut() = nom);
}

pub fn prendre_acteur() -> Option<String> {
    ACTEUR.with(|a| a.borrow_mut().take())
}

/// `\s` de JavaScript (ECMAScript `WhiteSpace` + `LineTerminator`) : ni U+0085, mais U+FEFF.
pub(crate) fn espace_js(c: char) -> bool {
    matches!(c, '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'..='\u{200a}' | '\u{2028}' | '\u{2029}' | '\u{202f}' | '\u{205f}' | '\u{3000}' | '\u{feff}')
}

/// `clean` de `accessLine` (oidc-gate.ts) : chaque suite de blancs devient `_`, puis `slice(0, 200)` en unités UTF-16.
fn nettoyer(v: &str) -> String {
    let mut o = String::new();
    let mut dans_blancs = false;
    for c in v.chars() {
        if espace_js(c) {
            if !dans_blancs {
                o.push('_');
            }
            dans_blancs = true;
        } else {
            o.push(c);
            dans_blancs = false;
        }
    }
    if o.encode_utf16().count() <= 200 {
        return o;
    }
    let u: Vec<u16> = o.encode_utf16().take(200).collect();
    String::from_utf16_lossy(&u)
}

/// `accessLine` : une ligne par requête, jamais de query string ni de jeton (le chemin seul est passé).
pub fn access_line(methode: Option<&str>, chemin: &str, statut: u16, user: Option<&str>, ip: Option<&str>) -> String {
    let queue = match ip {
        None => String::new(),
        Some("") => " ip=-".to_string(),
        Some(i) => format!(" ip={}", nettoyer(i)),
    };
    let u = match user {
        Some(u) if !u.is_empty() => nettoyer(u),
        _ => "-".into(),
    };
    format!("access: {} {} {statut} user={u}{queue}", methode.unwrap_or("-"), nettoyer(chemin))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Cas rejoués sur l'ANCIEN TS (`oracle/auth/access-attendu.json`), sortie à l'octet.
    #[test]
    fn access_line_identique_a_l_ancien_ts() {
        let cas: Vec<Value> = serde_json::from_str(include_str!("../../oracle/auth/access-cas.json")).unwrap();
        let att: Vec<String> = serde_json::from_str(include_str!("../../oracle/auth/access-attendu.json")).unwrap();
        assert_eq!(cas.len(), att.len());
        assert!(cas.len() >= 6);
        for (c, a) in cas.iter().zip(&att) {
            let s = |k: &str| c[k].as_str();
            let r = access_line(s("method"), s("path").unwrap(), u16::try_from(c["status"].as_u64().unwrap()).unwrap(), s("user"), s("ip"));
            assert_eq!(&r, a, "cas {c}");
        }
    }
}
