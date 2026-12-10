//! Adresses IP, plages CIDR (IPv4 et IPv6) et IP réelle d'un client (`ipToBig`, `parseCidrs`, `inCidrs`, `clientIp` de `oidc-gate.ts`).
//! Écart 54 : une adresse IPv6 illisible (plus de 8 groupes, groupe non hexadécimal) est « illisible » (`None`), l'ancien lève (`RangeError`) et répond 500 ;
//! un préfixe CIDR non entier ou hors de 0..=largeur est refusé au démarrage avec le message de l'ancien (`invalid CIDR`), l'ancien lève une `RangeError` à ce moment-là.

#[derive(Debug, Clone, PartialEq)]
pub struct Cidr {
    pub v6: bool,
    pub net: u128,
    pub bits: u32,
}

/// `parseInt(x, 16)` : préfixe hexadécimal ; aucun chiffre : `None` (NaN).
fn parse_int_hex(x: &str) -> Option<u128> {
    let t = x.trim_start_matches(crate::auth::espace_js);
    let t = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")).unwrap_or(t);
    let chiffres: String = t.chars().take_while(char::is_ascii_hexdigit).collect();
    if chiffres.is_empty() {
        return None;
    }
    Some(chiffres.chars().fold(0u128, |a, c| a.wrapping_mul(16).wrapping_add(u128::from(c.to_digit(16).unwrap_or(0)))))
}

/// `(v6, valeur)` ; `None` quand l'adresse est illisible.
pub fn ip_vers_entier(ip: &str) -> Option<(bool, u128)> {
    let ip = if ip.len() >= 7 && ip[..7].eq_ignore_ascii_case("::ffff:") && ip[7..].split('.').count() == 4 && ip[7..].bytes().all(|b| b.is_ascii_digit() || b == b'.') && ip[7..].split('.').all(|p| !p.is_empty()) { &ip[7..] } else { ip };
    let v4 = ip.split('.').count() == 4 && ip.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    if v4 {
        let mut n: u128 = 0;
        for p in ip.split('.') {
            let v: u128 = p.parse().ok().filter(|v| *v <= 255)?;
            n = (n << 8) + v;
        }
        return Some((false, n));
    }
    if !ip.contains(':') {
        return None;
    }
    let mut it = ip.split("::");
    let tete = it.next().unwrap_or("");
    let queue = it.next();
    let h: Vec<&str> = if tete.is_empty() { vec![] } else { tete.split(':').collect() };
    let t: Vec<&str> = match queue {
        Some(q) if !q.is_empty() => q.split(':').collect(),
        _ => vec![],
    };
    let trou = if ip.contains("::") { 8usize.checked_sub(h.len() + t.len())? } else { 0 };
    let mut parts: Vec<&str> = h;
    parts.extend(std::iter::repeat("0").take(trou));
    parts.extend(t);
    if parts.len() != 8 {
        return None;
    }
    let mut n: u128 = 0;
    for x in parts {
        let v = if x.is_empty() { 0 } else { parse_int_hex(x)? };
        n = (n << 16).wrapping_add(v);
    }
    Some((true, n))
}

fn masque(v6: bool, bits: u32) -> u128 {
    let largeur: u32 = if v6 { 128 } else { 32 };
    if bits == 0 {
        return 0;
    }
    let uns = if bits >= 128 { u128::MAX } else { (1u128 << bits) - 1 };
    uns << (largeur - bits)
}

pub fn parse_cidrs(s: &str) -> Result<Vec<Cidr>, String> {
    let mut sortie = Vec::new();
    for c in s.split(',').map(crate::alerts::rogne_js).filter(|c| !c.is_empty()) {
        let (ip, b) = match c.split_once('/') {
            Some((ip, rest)) => (ip, Some(rest.split('/').next().unwrap_or(""))),
            None => (c, None),
        };
        let (v6, n) = ip_vers_entier(ip).ok_or_else(|| format!("invalid CIDR {c}"))?;
        let largeur: u32 = if v6 { 128 } else { 32 };
        let bits = match b {
            None => largeur,
            Some(b) if b.trim().is_empty() => 0,
            Some(b) => b.trim().parse::<u32>().ok().filter(|v| *v <= largeur).ok_or_else(|| format!("invalid CIDR {c}"))?,
        };
        sortie.push(Cidr { v6, net: n & masque(v6, bits), bits });
    }
    Ok(sortie)
}

pub fn dans_cidrs(ip: &str, cidrs: &[Cidr]) -> bool {
    let Some((v6, n)) = ip_vers_entier(ip) else { return false };
    cidrs.iter().any(|c| c.v6 == v6 && (n & masque(c.v6, c.bits)) == c.net)
}

/// IP réelle : `X-Forwarded-For` n'est cru que d'un proxy de confiance, de droite à gauche.
pub fn ip_client(pair: &str, xff: &str, de_confiance: &[Cidr]) -> String {
    let mut ip = pair.to_string();
    let mut liste: Vec<&str> = xff.split(',').map(crate::alerts::rogne_js).filter(|x| !x.is_empty()).collect();
    while dans_cidrs(&ip, de_confiance) {
        match liste.pop() {
            Some(x) => ip = x.to_string(),
            None => break,
        }
    }
    ip.strip_prefix("::ffff:").map_or(ip.clone(), str::to_string)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lecture_des_adresses() {
        assert_eq!(ip_vers_entier("10.1.2.3"), Some((false, 0x0a010203)));
        assert_eq!(ip_vers_entier("::ffff:10.1.2.3"), Some((false, 0x0a010203)));
        assert_eq!(ip_vers_entier("::FFFF:10.1.2.3"), Some((false, 0x0a010203)));
        assert_eq!(ip_vers_entier("::1"), Some((true, 1)));
        assert_eq!(ip_vers_entier("fe80::1:2"), Some((true, 0xfe80_0000_0000_0000_0000_0000_0001_0002)));
        assert_eq!(ip_vers_entier("1:2:3:4:5:6:7:8"), Some((true, 0x0001_0002_0003_0004_0005_0006_0007_0008)));
        for mauvais in ["", "256.1.1.1", "1.2.3", "abc", "1:2:3:4:5:6:7:8:9", "zz::1", "1.2.3.4.5"] {
            assert_eq!(ip_vers_entier(mauvais), None, "{mauvais:?}");
        }
    }

    #[test]
    fn plages() -> Result<(), String> {
        let tailnet = parse_cidrs("100.64.0.0/10")?;
        assert!(dans_cidrs("100.64.0.1", &tailnet) && dans_cidrs("100.127.255.254", &tailnet));
        assert!(!dans_cidrs("100.128.0.1", &tailnet) && !dans_cidrs("10.0.0.1", &tailnet) && !dans_cidrs("::1", &tailnet));
        let les_deux = parse_cidrs(" 127.0.0.1/32 , ::1/128,, ")?;
        assert!(les_deux.len() == 2 && dans_cidrs("127.0.0.1", &les_deux) && dans_cidrs("::1", &les_deux) && !dans_cidrs("127.0.0.2", &les_deux));
        assert!(dans_cidrs("1.2.3.4", &parse_cidrs("0.0.0.0/0")?) && dans_cidrs("fd00::5", &parse_cidrs("fd00::/8")?));
        assert!(dans_cidrs("10.0.0.7", &parse_cidrs("10.0.0.7")?), "sans préfixe : /32");
        for mauvais in ["10.0.0.0/33", "10.0.0.0/x", "nope/8", "::1/129"] {
            assert_eq!(parse_cidrs(mauvais), Err(format!("invalid CIDR {mauvais}")), "{mauvais}");
        }
        Ok(())
    }

    #[test]
    fn ip_reelle_selon_les_proxys_de_confiance() -> Result<(), String> {
        let sur = parse_cidrs("127.0.0.1/32,::1/128,172.18.0.0/16")?;
        // Pair non fiable : X-Forwarded-For est ignoré (sinon n'importe qui se déclarerait 100.64.0.9).
        assert_eq!(ip_client("203.0.113.9", "100.64.0.9", &sur), "203.0.113.9");
        assert_eq!(ip_client("127.0.0.1", "100.64.0.9", &sur), "100.64.0.9");
        // De droite à gauche : le dernier saut ajouté par un proxy de confiance, jamais le premier (forgeable).
        assert_eq!(ip_client("172.18.0.2", "6.6.6.6, 203.0.113.9, 172.18.0.5", &sur), "203.0.113.9");
        assert_eq!(ip_client("127.0.0.1", "", &sur), "127.0.0.1");
        assert_eq!(ip_client("::ffff:203.0.113.9", "", &sur), "203.0.113.9");
        assert_eq!(ip_client("::1", "::ffff:100.64.0.2", &sur), "100.64.0.2");
        Ok(())
    }
}
