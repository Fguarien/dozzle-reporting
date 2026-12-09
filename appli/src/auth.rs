//! Authentification (U6 : OIDC, cookies HMAC, porte de secours, limiteur, `clientIp`, CIDR) — NON COMMENCÉ.
//! Seule `access_line` est là (U0) : le journal d'accès est une fonction du socle.

/// `\s` de JavaScript (ECMAScript `WhiteSpace` + `LineTerminator`) : ni U+0085, mais U+FEFF.
fn espace_js(c: char) -> bool {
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
        Some(i) if i.is_empty() => " ip=-".to_string(),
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
