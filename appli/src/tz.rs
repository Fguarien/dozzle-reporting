//! Fuseaux horaires sans crate : lecture des fichiers TZif (`/usr/share/zoneinfo`, RFC 9636) et de leur règle POSIX finale.
//! Sert à `muteDeadline("tomorrow")` (prochain minuit local), à l'heure locale du planificateur (rapport quotidien, résumé du
//! lundi) et à rien d'autre. Le TS s'appuie sur `Intl` (données ICU de Node, présentes partout) ; l'image finale du port devra
//! donc embarquer `tzdata` OU un dossier `ZONEINFO_DIR` (écart 19, à traiter avant la bascule).

use crate::horloge::{civil, jours_depuis_civil};

#[derive(Debug, Clone, PartialEq)]
struct Regle {
    mois: i64,
    semaine: i64,
    jour: i64,
    /// Secondes depuis minuit local (peut être négatif ou dépasser 24 h).
    heure: i64,
}

#[derive(Debug, Clone, PartialEq)]
struct Posix {
    std: i64,
    dst: Option<(i64, Regle, Regle)>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Fuseau {
    transitions: Vec<i64>,
    indices: Vec<usize>,
    /// (décalage UTC en secondes, heure d'été ?)
    types: Vec<(i64, bool)>,
    posix: Option<Posix>,
}

fn nom_posix(s: &str) -> Option<&str> {
    if let Some(r) = s.strip_prefix('<') {
        let f = r.find('>')?;
        return Some(&r[f + 1..]);
    }
    let n = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    (n >= 3).then(|| &s[n..])
}

/// `[+-]hh[:mm[:ss]]` → (secondes, reste).
fn duree_posix(s: &str) -> Option<(i64, &str)> {
    let (signe, r) = match s.as_bytes().first()? {
        b'-' => (-1, &s[1..]),
        b'+' => (1, &s[1..]),
        _ => (1, s),
    };
    let n = r.bytes().take_while(|b| b.is_ascii_digit() || *b == b':').count();
    if n == 0 {
        return None;
    }
    let mut total = 0;
    for (k, p) in r[..n].split(':').enumerate() {
        let v: i64 = p.parse().ok()?;
        total += v * [3600, 60, 1].get(k).copied()?;
    }
    Some((signe * total, &r[n..]))
}

fn regle_posix(s: &str) -> Option<(Regle, &str)> {
    let r = s.strip_prefix('M')?;
    let fin = r.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(r.len());
    let p: Vec<i64> = r[..fin].split('.').map(|x| x.parse().ok()).collect::<Option<Vec<_>>>()?;
    if p.len() != 3 {
        return None;
    }
    let (heure, reste) = match r[fin..].strip_prefix('/') {
        Some(t) => duree_posix(t)?,
        None => (7200, &r[fin..]),
    };
    Some((Regle { mois: p[0], semaine: p[1], jour: p[2], heure }, reste))
}

fn lire_posix(s: &str) -> Option<Posix> {
    let r = nom_posix(s)?;
    let (std, r) = duree_posix(r)?;
    let std = -std;
    if r.is_empty() {
        return Some(Posix { std, dst: None });
    }
    let r = nom_posix(r)?;
    let (dst, r) = if r.starts_with(',') { (std + 3600, r) } else { let (d, r) = duree_posix(r)?; (-d, r) };
    let (debut, r) = regle_posix(r.strip_prefix(',')?)?;
    let (fin, _) = regle_posix(r.strip_prefix(',')?)?;
    Some(Posix { std, dst: Some((dst, debut, fin)) })
}

fn jours_du_mois(a: i64, m: i64) -> i64 {
    jours_depuis_civil(if m == 12 { a + 1 } else { a }, if m == 12 { 1 } else { m + 1 }, 1) - jours_depuis_civil(a, m, 1)
}

/// Secondes (UTC, comme si l'heure locale était UTC) du jour désigné par la règle `Mm.w.d`, à minuit.
fn jour_de_la_regle(a: i64, r: &Regle) -> i64 {
    let premier = jours_depuis_civil(a, r.mois, 1);
    let sem_premier = (premier + 4).rem_euclid(7);
    let mut jour = 1 + (r.jour - sem_premier).rem_euclid(7) + 7 * (r.semaine - 1);
    while jour > jours_du_mois(a, r.mois) {
        jour -= 7;
    }
    (premier - 1 + jour) * 86_400
}

impl Posix {
    fn decalage(&self, t: i64) -> i64 {
        let Some((dst, debut, fin)) = &self.dst else { return self.std };
        let (a, _, _) = civil((t + self.std).div_euclid(86_400));
        let d = jour_de_la_regle(a, debut) + debut.heure - self.std;
        let f = jour_de_la_regle(a, fin) + fin.heure - dst;
        let ete = if d < f { t >= d && t < f } else { t >= d || t < f };
        if ete { *dst } else { self.std }
    }
}

fn u32_be(b: &[u8], i: usize) -> Result<usize, String> {
    let s = b.get(i..i + 4).ok_or("TZif tronqué")?;
    Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize)
}

impl Fuseau {
    pub fn utc() -> Fuseau {
        Fuseau { transitions: vec![], indices: vec![], types: vec![(0, false)], posix: None }
    }

    /// `nom` : « UTC » ou un nom IANA (`Europe/Brussels`) lu sous `dossier`.
    pub fn charger(nom: &str, dossier: &str) -> Result<Fuseau, String> {
        if nom.is_empty() || nom == "UTC" || nom == "Etc/UTC" {
            return Ok(Fuseau::utc());
        }
        if nom.contains("..") || nom.starts_with('/') || !nom.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'_' | b'-' | b'+')) {
            return Err(format!("nom de fuseau refusé : {nom:?}"));
        }
        let octets = std::fs::read(std::path::Path::new(dossier).join(nom)).map_err(|e| format!("fuseau {nom} introuvable sous {dossier} : {e}"))?;
        Fuseau::lire(&octets)
    }

    pub fn lire(b: &[u8]) -> Result<Fuseau, String> {
        if b.len() < 44 || &b[..4] != b"TZif" {
            return Err("pas un fichier TZif".into());
        }
        let version = b[4];
        let comptes = |h: usize| -> Result<[usize; 6], String> {
            let mut c = [0usize; 6];
            for (k, x) in c.iter_mut().enumerate() {
                *x = u32_be(b, h + 20 + 4 * k)?;
            }
            Ok(c)
        };
        // [isutcnt, isstdcnt, leapcnt, timecnt, typecnt, charcnt]
        let taille = |c: &[usize; 6], t: usize| c[3] * t + c[3] + c[4] * 6 + c[5] + c[2] * (t + 4) + c[1] + c[0];
        let c1 = comptes(0)?;
        let (entete, c, t) = if version >= b'2' {
            let h2 = 44 + taille(&c1, 4);
            if b.len() < h2 + 44 || &b[h2..h2 + 4] != b"TZif" {
                return Err("TZif v2 : seconde en-tête absente".into());
            }
            (h2, comptes(h2)?, 8)
        } else {
            (0, c1, 4)
        };
        let mut i = entete + 44;
        let mut transitions = Vec::with_capacity(c[3]);
        for _ in 0..c[3] {
            let s = b.get(i..i + t).ok_or("TZif tronqué")?;
            transitions.push(if t == 8 { i64::from_be_bytes([s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7]]) } else { i64::from(i32::from_be_bytes([s[0], s[1], s[2], s[3]])) });
            i += t;
        }
        let indices: Vec<usize> = b.get(i..i + c[3]).ok_or("TZif tronqué")?.iter().map(|x| usize::from(*x)).collect();
        i += c[3];
        let mut types = Vec::with_capacity(c[4]);
        for _ in 0..c[4] {
            let s = b.get(i..i + 6).ok_or("TZif tronqué")?;
            types.push((i64::from(i32::from_be_bytes([s[0], s[1], s[2], s[3]])), s[4] != 0));
            i += 6;
        }
        if types.is_empty() || indices.iter().any(|x| *x >= types.len()) {
            return Err("TZif incohérent".into());
        }
        i += c[5] + c[2] * (t + 4) + c[1] + c[0];
        let posix = if t == 8 {
            b.get(i..).and_then(|r| std::str::from_utf8(r).ok()).map(str::trim).filter(|s| !s.is_empty()).and_then(lire_posix)
        } else {
            None
        };
        Ok(Fuseau { transitions, indices, types, posix })
    }

    /// Décalage UTC (secondes) en vigueur à l'instant `t` (secondes epoch).
    pub fn decalage(&self, t: i64) -> i64 {
        match (self.transitions.first(), self.transitions.last()) {
            (None, _) | (_, None) => self.posix.as_ref().map_or(self.types[0].0, |p| p.decalage(t)),
            (Some(premiere), Some(derniere)) => {
                if t < *premiere {
                    self.types[0].0
                } else if t >= *derniere && self.posix.is_some() {
                    self.posix.as_ref().map_or(0, |p| p.decalage(t))
                } else {
                    let k = self.transitions.partition_point(|x| *x <= t).saturating_sub(1);
                    self.types[self.indices[k]].0
                }
            }
        }
    }

    /// Heure locale (0-23), jour local `AAAA-MM-JJ` et jour de la semaine (0 = dimanche) à l'instant `ms`.
    pub fn parties(&self, ms: i64) -> (i64, String, i64) {
        let local = ms + self.decalage(ms.div_euclid(1000)) * 1000;
        let jours = local.div_euclid(86_400_000);
        let (a, m, j) = civil(jours);
        (local.rem_euclid(86_400_000) / 3_600_000, format!("{a:04}-{m:02}-{j:02}"), (jours + 4).rem_euclid(7))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn regles_posix_lues() {
        let p = lire_posix("CET-1CEST,M3.5.0,M10.5.0/3");
        assert_eq!(p.as_ref().map(|p| p.std), Some(3600));
        assert_eq!(p.as_ref().and_then(|p| p.dst.as_ref()).map(|d| d.0), Some(7200));
        assert_eq!(lire_posix("<+0530>-5:30").map(|p| (p.std, p.dst.is_none())), Some((19800, true)));
        assert_eq!(lire_posix("<+1030>-10:30<+11>-11,M10.1.0,M4.1.0").and_then(|p| p.dst).map(|d| d.0), Some(39600));
        assert!(lire_posix("n'importe quoi").is_none());
    }
}
