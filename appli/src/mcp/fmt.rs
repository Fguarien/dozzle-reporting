//! Formats d'affichage des outils (`fmtTime`, `fmtBytes`, `pct`, `parseTime` de `src/mcp/tools.ts`) avec les arrondis de JavaScript.

use crate::horloge::{self, civil, jours_depuis_civil};
use crate::jsjson;
use crate::tz::Fuseau;

pub const H: f64 = 3_600_000.0;

/// `x.toFixed(d)` : la valeur EXACTE du double est arrondie, la moitié vers le haut (Rust arrondit la moitié au pair).
pub fn to_fixed(x: f64, d: usize) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.is_infinite() {
        return if x < 0.0 { "-Infinity".into() } else { "Infinity".into() };
    }
    if x.abs() >= 1e21 {
        return jsjson::nombre(x);
    }
    if x < 0.0 {
        return format!("-{}", to_fixed(-x, d));
    }
    let exact = format!("{:.60}", x.abs());
    let (ent, frac) = exact.split_once('.').unwrap_or((&exact, ""));
    let mut chiffres: Vec<u8> = ent.bytes().chain(frac.bytes().take(d)).collect();
    let monte = frac.as_bytes().get(d).is_some_and(|c| *c >= b'5');
    if monte {
        let mut i = chiffres.len();
        loop {
            if i == 0 {
                chiffres.insert(0, b'1');
                break;
            }
            i -= 1;
            if chiffres[i] == b'9' {
                chiffres[i] = b'0';
            } else {
                chiffres[i] += 1;
                break;
            }
        }
    }
    let n_ent = chiffres.len() - d;
    let mut o = String::from_utf8_lossy(&chiffres[..n_ent]).into_owned();
    if d > 0 {
        o.push('.');
        o.push_str(&String::from_utf8_lossy(&chiffres[n_ent..]));
    }
    o
}

/// `fmtBytes`.
pub fn fmt_bytes(n: Option<f64>) -> String {
    let Some(n) = n.filter(|n| n.is_finite()) else { return "-".into() };
    let u = ["B", "KiB", "MiB", "GiB", "TiB"];
    let (mut i, mut v) = (0, n);
    while v >= 1024.0 && i < u.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{} {}", to_fixed(v, if v >= 100.0 || i == 0 { 0 } else { 1 }), u[i])
}

/// `pct`.
pub fn pct(n: Option<f64>) -> String {
    match n {
        None => "-".into(),
        Some(n) => format!("{}%", to_fixed(n, if n >= 10.0 { 0 } else { 1 })),
    }
}

/// `new Date(ms).toLocaleString("sv-SE", { timeZone, hour12: false })` ; `None` = date invalide (« Invalid Date »).
pub fn fmt_time(ms: Option<i64>, fz: &Fuseau) -> String {
    let Some(ms) = ms else { return "Invalid Date".into() };
    let local = ms + fz.decalage(ms.div_euclid(1000)) * 1000;
    let (a, m, j) = civil(local.div_euclid(86_400_000));
    let r = local.rem_euclid(86_400_000);
    format!("{a:04}-{m:02}-{j:02} {:02}:{:02}:{:02}", r / 3_600_000, r / 60_000 % 60, r / 1000 % 60)
}

/// `fmtTime` d'un nombre JavaScript : un `Date` tronque les millisecondes fractionnaires ; NaN = date invalide.
pub fn fmt_temps(x: f64, fz: &Fuseau) -> String {
    fmt_time(if x.is_finite() { Some(x.trunc() as i64) } else { None }, fz)
}

fn blanc_js(c: char) -> bool {
    crate::auth::espace_js(c)
}

/// `parseTime` : « 2h », « 1.5d », « 30m », « 10s », sinon une date (`Date.parse`). `None` = `undefined`.
pub fn parse_time(v: Option<&str>, now: f64, fz: &Fuseau) -> Option<f64> {
    let v = v.filter(|v| !v.is_empty())?;
    if let Some(r) = relatif(v) {
        return Some(now - r);
    }
    date_parse(v, fz).map(|t| t as f64)
}

/// `^(\d+(?:\.\d+)?)\s*([smhd])$` → durée en millisecondes.
fn relatif(v: &str) -> Option<f64> {
    let b = v.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
    }
    if i == 0 {
        return None;
    }
    if i < b.len() && b[i] == b'.' {
        let d = i + 1;
        i = d;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        if i == d {
            return None;
        }
    }
    let nombre: f64 = v[..i].parse().ok()?;
    let reste = v[i..].trim_start_matches(blanc_js);
    let mut it = reste.chars();
    let u = it.next()?;
    if it.next().is_some() {
        return None;
    }
    let f = match u {
        's' => 1e3,
        'm' => 6e4,
        'h' => 36e5,
        'd' => 864e5,
        _ => return None,
    };
    Some(nombre * f)
}

/// `Date.parse` pour les formes ISO 8601 (`AAAA`, `AAAA-MM`, `AAAA-MM-JJ`, avec `T` ou espace puis `HH:MM[:SS[.fff]]`, `Z` ou `±HH:MM`).
/// Date seule = UTC ; heure sans décalage = heure locale du fuseau configuré (celle du processus Node). Écart 28 : les formes du
/// parseur historique de V8 (« Jan 14 2027 », `2027/01/14`, `2027-1-4`) ne sont pas reconnues.
pub fn date_parse(s: &str, fz: &Fuseau) -> Option<i64> {
    let s = s.trim_matches(blanc_js);
    let b = s.as_bytes();
    let n = |i: usize, l: usize| -> Option<i64> {
        let t = s.get(i..i + l)?;
        t.bytes().all(|c| c.is_ascii_digit()).then(|| t.parse().ok()).flatten()
    };
    let y = n(0, 4)?;
    let (mut mo, mut d) = (1, 1);
    let mut i = 4;
    if b.get(i) == Some(&b'-') {
        mo = n(i + 1, 2)?;
        i += 3;
        if b.get(i) == Some(&b'-') {
            d = n(i + 1, 2)?;
            i += 3;
        }
    }
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) {
        return None;
    }
    let jours = jours_depuis_civil(y, mo, d);
    if i == b.len() {
        return Some(jours * 86_400_000);
    }
    if !matches!(b[i], b'T' | b't' | b' ') {
        return None;
    }
    let (h, mi) = (n(i + 1, 2)?, {
        if b.get(i + 3) != Some(&b':') {
            return None;
        }
        n(i + 4, 2)?
    });
    i += 6;
    let (mut se, mut ms) = (0, 0);
    if b.get(i) == Some(&b':') {
        se = n(i + 1, 2)?;
        i += 3;
        if b.get(i) == Some(&b'.') {
            let debut = i + 1;
            i = debut;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let f = &s[debut..i];
            if f.is_empty() {
                return None;
            }
            ms = format!("{:0<3}", &f[..f.len().min(3)]).parse::<i64>().ok()?;
        }
    }
    if h > 24 || mi > 59 || se > 59 || (h == 24 && (mi > 0 || se > 0 || ms > 0)) {
        return None;
    }
    let local = ((jours * 24 + h) * 60 + mi) * 60_000 + se * 1000 + ms;
    let reste = &s[i..];
    let decalage = match reste {
        "" => {
            // Heure locale : le décalage du fuseau à cet instant (deux passes pour les changements d'heure).
            let d1 = fz.decalage((local / 1000) - fz.decalage(local / 1000));
            return Some(local - d1 * 1000);
        }
        "Z" | "z" => 0,
        z if z.len() == 6 && matches!(z.as_bytes()[0], b'+' | b'-') && z.as_bytes()[3] == b':' => off(&z[1..3], &z[4..6], z.starts_with('-'))?,
        z if z.len() == 5 && matches!(z.as_bytes()[0], b'+' | b'-') => off(&z[1..3], &z[3..5], z.starts_with('-'))?,
        _ => return None,
    };
    Some(local - decalage * 60_000)
}

fn off(h: &str, m: &str, neg: bool) -> Option<i64> {
    let (h, m): (i64, i64) = (h.parse().ok()?, m.parse().ok()?);
    if h > 23 || m > 59 {
        return None;
    }
    let t = h * 60 + m;
    Some(if neg { -t } else { t })
}

/// `s.padEnd(n)` : longueur en unités UTF-16.
pub fn pad_end(s: &str, n: usize) -> String {
    let l = s.encode_utf16().count();
    if l >= n {
        s.to_string()
    } else {
        format!("{s}{}", " ".repeat(n - l))
    }
}

/// `s.padStart(n)`.
pub fn pad_start(s: &str, n: usize) -> String {
    let l = s.encode_utf16().count();
    if l >= n {
        s.to_string()
    } else {
        format!("{}{s}", " ".repeat(n - l))
    }
}

/// `new Date(ms).toISOString()` (millisecondes tronquées), `None` si la date est invalide.
pub fn iso_ms(x: f64) -> Option<String> {
    x.is_finite().then(|| horloge::iso(x.trunc() as i64))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn to_fixed_arrondit_la_moitie_vers_le_haut() {
        assert_eq!(to_fixed(0.25, 1), "0.3");
        assert_eq!(to_fixed(2.5, 0), "3");
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(9.95, 1), "9.9");
        assert_eq!(to_fixed(99.96, 1), "100.0");
        assert_eq!(to_fixed(0.0, 1), "0.0");
        assert_eq!(to_fixed(-0.04, 1), "-0.0");
        assert_eq!(to_fixed(1e21, 1), "1e+21");
    }

    #[test]
    fn octets_et_pourcentages() {
        assert_eq!(fmt_bytes(Some(1536.0)), "1.5 KiB");
        assert_eq!(fmt_bytes(Some(1023.0)), "1023 B");
        assert_eq!(fmt_bytes(None), "-");
        assert_eq!(pct(Some(9.96)), "10.0%");
        assert_eq!(pct(Some(10.5)), "11%");
        assert_eq!(pct(None), "-");
    }

    #[test]
    fn dates_iso_et_relatives() {
        let u = Fuseau::utc();
        assert_eq!(date_parse("2027-01-14", &u), Some(1_799_884_800_000));
        assert_eq!(date_parse("2027-02-30", &u), Some(1_803_945_600_000));
        assert_eq!(date_parse("2027-01-14T10:00", &u), Some(1_799_920_800_000));
        assert_eq!(date_parse("2027-01-14T10:00:00.123456", &u), Some(1_799_920_800_123));
        assert_eq!(date_parse("2027-01-14T10:00:00+0100", &u), Some(1_799_917_200_000));
        assert_eq!(date_parse("2027-01-14T10:00:00-00:00", &u), Some(1_799_920_800_000));
        assert_eq!(date_parse("2027-01-14T24:00:00Z", &u), Some(1_799_971_200_000));
        assert_eq!(date_parse("2027-01-14T24:00:01Z", &u), None);
        assert_eq!(date_parse("2027-01-14T10:00:00+01", &u), None);
        assert_eq!(date_parse("hier", &u), None);
        assert_eq!(parse_time(Some("2h"), 10_000_000.0, &u), Some(10_000_000.0 - 7_200_000.0));
        assert_eq!(parse_time(Some("1.5 d"), 0.0, &u), Some(-129_600_000.0));
        assert_eq!(parse_time(Some(""), 0.0, &u), None);
    }
}
