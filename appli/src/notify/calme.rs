//! Heures calmes par canal (ligne 12 de la parité Cloud, écart 63) : `QUIET_HOURS_EMAIL` et `QUIET_HOURS_HUB`, une plage d'heures LOCALES `HH:MM-HH:MM`
//! (fuseau `TZ`), qui peut franchir minuit (`22:00-07:00`). Pendant la plage, le canal ne reçoit rien ; l'alerte reste dans la base et l'interface, et il n'y a pas de rattrapage.
//! `debut == fin` : plage vide. Sans variable : aucun silence (l'ancien).

use crate::tz::Fuseau;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Plage {
    /// Minutes depuis minuit local.
    pub debut: i64,
    pub fin: i64,
}

fn minutes(h: &str) -> Option<i64> {
    let (a, b) = h.split_once(':')?;
    let (a, b) = (a.parse::<i64>().ok()?, b.parse::<i64>().ok()?);
    ((0..24).contains(&a) && (0..60).contains(&b) && a.to_string().len() <= 2 && b.to_string().len() <= 2).then_some(a * 60 + b)
}

impl Plage {
    pub fn lire(s: &str) -> Result<Plage, String> {
        let (d, f) = s.trim().split_once('-').ok_or_else(|| format!("plage d'heures illisible : {s:?} (attendu HH:MM-HH:MM)"))?;
        match (minutes(d.trim()), minutes(f.trim())) {
            (Some(debut), Some(fin)) => Ok(Plage { debut, fin }),
            _ => Err(format!("plage d'heures illisible : {s:?} (attendu HH:MM-HH:MM)")),
        }
    }

    /// `minute` : minutes depuis minuit local. Le début est inclus, la fin exclue.
    pub fn contient(&self, minute: i64) -> bool {
        match self.debut.cmp(&self.fin) {
            std::cmp::Ordering::Less => self.debut <= minute && minute < self.fin,
            std::cmp::Ordering::Greater => minute >= self.debut || minute < self.fin,
            std::cmp::Ordering::Equal => false,
        }
    }
}

/// Minutes écoulées depuis minuit, heure locale, à l'instant `now` (ms).
pub fn minute_locale(fz: &Fuseau, now: i64) -> i64 {
    let local = now + fz.decalage(now.div_euclid(1000)) * 1000;
    local.rem_euclid(86_400_000) / 60_000
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notify::{notifier, Canaux};
    use crate::store::open_db;

    #[test]
    fn la_plage_se_lit_et_franchit_minuit() {
        assert_eq!(Plage::lire("22:00-07:00"), Ok(Plage { debut: 1320, fin: 420 }));
        assert_eq!(Plage::lire(" 09:30 - 17:05 "), Ok(Plage { debut: 570, fin: 1025 }));
        for mauvaise in ["", "22:00", "22-07", "24:00-07:00", "22:60-07:00", "22:00-07", "a:b-c:d", "22:00-07:00-08:00"] {
            assert!(Plage::lire(mauvaise).is_err(), "{mauvaise:?}");
        }
        let nuit = Plage { debut: 1320, fin: 420 };
        assert!(nuit.contient(1320) && nuit.contient(1439) && nuit.contient(0) && nuit.contient(419), "début inclus, minuit franchi");
        assert!(!nuit.contient(420) && !nuit.contient(1319) && !nuit.contient(720), "fin exclue");
        let jour = Plage { debut: 540, fin: 1020 };
        assert!(jour.contient(540) && jour.contient(1019) && !jour.contient(1020) && !jour.contient(539));
        assert!(!Plage { debut: 600, fin: 600 }.contient(600), "début = fin : plage vide");
    }

    #[test]
    fn la_minute_est_celle_du_fuseau() {
        let utc = Fuseau::utc();
        let t = crate::horloge::parse_iso("2026-12-08T22:30:00Z").unwrap_or_default();
        assert_eq!(minute_locale(&utc, t), 22 * 60 + 30);
    }

    #[test]
    fn les_variables_se_lisent_au_demarrage() {
        let env = |k: &str| (k == "QUIET_HOURS_HUB").then(|| "22:00-07:00".to_string());
        let c = Canaux::depuis_env(&env).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((c.calme_mail, c.calme_hub), (None, Some(Plage { debut: 1320, fin: 420 })));
        let mauvaise = |k: &str| (k == "QUIET_HOURS_EMAIL").then(|| "bientôt".to_string());
        assert!(Canaux::depuis_env(&mauvaise).err().is_some_and(|e| e.contains("QUIET_HOURS_EMAIL")));
    }

    #[test]
    fn un_canal_en_heures_calmes_ne_recoit_rien() {
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        let hub = crate::notify::hub::Hub { url: "http://127.0.0.1:1/".into(), jeton: None, json: false, canal: "general".into() };
        let canaux = Canaux { hub: Some(hub), calme_hub: Some(Plage { debut: 1320, fin: 420 }), fuseau: Some(Fuseau::utc()), ..Canaux::default() };
        let (nuit, jour) = (crate::horloge::parse_iso("2026-12-08T23:00:00Z").unwrap_or_default(), crate::horloge::parse_iso("2026-12-08T12:00:00Z").unwrap_or_default());
        let journal = std::cell::RefCell::new(Vec::<String>::new());
        notifier(&db, &canaux, "t", "c", nuit, &|m| journal.borrow_mut().push(m.to_string()));
        assert!(journal.borrow().is_empty(), "silence la nuit : {:?}", journal.borrow());
        notifier(&db, &canaux, "t", "c", jour, &|m| journal.borrow_mut().push(m.to_string()));
        assert!(journal.borrow().iter().any(|m| m.contains("notify failed")), "le jour, le hub est tenté (et le port 1 refuse) : {:?}", journal.borrow());
    }
}
