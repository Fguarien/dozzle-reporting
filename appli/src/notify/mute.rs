//! Sourdine globale (port de `src/notify/mute.ts`) : `kv mute_until`, et les échéances « 1 h / 8 h / 7 j / minuit local ».

use crate::store::{kv_get, kv_set, Db};
use crate::tz::Fuseau;

const CLE: &str = "mute_until";

/// `Number(v)` d'une valeur écrite par `setMuteUntil` ; 0 pour tout ce qui n'est pas un nombre fini.
pub fn mute_until(db: &Db) -> Result<f64, String> {
    let Some(v) = kv_get(db, CLE)? else { return Ok(0.0) };
    let t = crate::alerts::rogne_js(&v);
    let propre = !t.is_empty() && t.bytes().all(|c| c.is_ascii_digit() || matches!(c, b'+' | b'-' | b'.' | b'e' | b'E'));
    Ok(if propre { t.parse::<f64>().ok().filter(|n| n.is_finite()).unwrap_or(0.0) } else { 0.0 })
}

pub fn is_muted(db: &Db, now: i64) -> Result<bool, String> {
    Ok(mute_until(db)? > now as f64)
}

pub fn set_mute_until(db: &Db, until: i64) -> Result<(), String> {
    kv_set(db, CLE, &until.to_string())
}

pub fn clear_mute(db: &Db) -> Result<(), String> {
    kv_set(db, CLE, "0")
}

/// Prochain minuit local, en ms. Reprend la méthode du TS À L'IDENTIQUE, y compris ses deux défauts : le décalage est celui de `now`
/// (un changement d'heure entre `now` et minuit décale l'échéance d'une heure) et il garde les millisecondes de `now`
/// (`Date.UTC(parts) - now`), qui s'ajoutent à l'échéance. Écart 20 : ils sont reproduits, pas corrigés.
pub fn next_midnight(z: &Fuseau, now: i64) -> i64 {
    let local_s = now.div_euclid(1000) + z.decalage(now.div_euclid(1000));
    let comme_utc = local_s * 1000;
    let decalage = comme_utc - now;
    let (a, m, j) = crate::horloge::civil(comme_utc.div_euclid(86_400_000));
    crate::horloge::jours_depuis_civil(a, m, j + 1) * 86_400_000 - decalage
}

pub fn mute_deadline(which: &str, now: i64, z: &Fuseau) -> Result<i64, String> {
    match which {
        "1h" => Ok(now + 3_600_000),
        "8h" => Ok(now + 8 * 3_600_000),
        "week" => Ok(now + 7 * 86_400_000),
        "tomorrow" => Ok(next_midnight(z, now)),
        _ => Err("bad mute span".into()),
    }
}
