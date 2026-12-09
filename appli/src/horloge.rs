//! Horodatage ISO 8601 UTC à la milliseconde (`new Date().toISOString()`), sans crate.

/// Jours depuis 1970-01-01 vers (année, mois, jour) — algorithme « civil_from_days » de H. Hinnant.
pub(crate) fn civil(jours: i64) -> (i64, i64, i64) {
    let z = jours + 719_468;
    let ere = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + ere * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn iso(ms: i64) -> String {
    let (y, m, d) = civil(ms.div_euclid(86_400_000));
    let r = ms.rem_euclid(86_400_000);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.{:03}Z", r / 3_600_000, r / 60_000 % 60, r / 1000 % 60, r % 1000)
}

pub fn maintenant_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(0))
}

pub(crate) fn jours_depuis_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let ere = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    ere * 146_097 + doe - 719_468
}

/// `Date.parse` pour les dates RFC 3339 que Dozzle émet (`2026-12-09T10:00:00.123456789Z`, `+01:00`) ; `None` = NaN.
/// Les décimales au-delà de la milliseconde sont tronquées (V8 aussi).
pub fn parse_iso(s: &str) -> Option<i64> {
    let b = s.as_bytes();
    let n = |i: usize, l: usize| -> Option<i64> { s.get(i..i + l)?.parse::<i64>().ok().filter(|_| s.as_bytes()[i..i + l].iter().all(u8::is_ascii_digit)) };
    if b.len() < 20 || b[4] != b'-' || b[7] != b'-' || !matches!(b[10], b'T' | b' ') || b[13] != b':' || b[16] != b':' {
        return None;
    }
    let (y, mo, d, h, mi, se) = (n(0, 4)?, n(5, 2)?, n(8, 2)?, n(11, 2)?, n(14, 2)?, n(17, 2)?);
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 24 || mi > 59 || se > 59 {
        return None;
    }
    let mut i = 19;
    let mut ms = 0;
    if b[i] == b'.' {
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
    let decalage = match &s[i..] {
        "Z" => 0,
        z if z.len() == 6 && (z.starts_with('+') || z.starts_with('-')) && z.as_bytes()[3] == b':' => {
            let t = z[1..3].parse::<i64>().ok()? * 60 + z[4..6].parse::<i64>().ok()?;
            if z.starts_with('+') { t } else { -t }
        }
        _ => return None,
    };
    Some(((jours_depuis_civil(y, mo, d) * 24 + h) * 60 + mi - decalage) * 60_000 + se * 1000 + ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn iso_comme_to_iso_string() {
        assert_eq!(iso(0), "1970-01-01T00:00:00.000Z");
        assert_eq!(iso(1_794_927_540_123), "2026-11-17T14:59:00.123Z");
        assert_eq!(iso(951_782_400_000), "2000-02-29T00:00:00.000Z");
        assert_eq!(iso(-1), "1969-12-31T23:59:59.999Z");
        assert_eq!(parse_iso("2026-11-17T14:59:00.123456789Z"), Some(1_794_927_540_123));
        assert_eq!(parse_iso("2026-11-17T15:59:00+01:00"), Some(1_794_927_540_000));
        assert_eq!(parse_iso("pas une date"), None);
    }
}
