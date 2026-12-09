//! Cycle de vie des conteneurs, dérivé d'un DIFF d'état entre deux listes de Dozzle (la liste n'a ni code de sortie ni événement).
//! Un conteneur qui passe de `running` à autre chose a « died » : on demande ALORS, une fois, son `inspect` (code de sortie, OOM) et on
//! synthétise des `container-event` de même forme que ceux du TS (`die` avec `exitCode` ; `oom` avant `die`, ordre de Docker). Un
//! changement de `health` devient un `container-health`. La première liste ne produit aucun événement (état de référence).
//!
//! Écart 12 : au plus `INSPECTS_PAR_PASSE` inspections par passe (tempête de sorties) ; au-delà, `die` sans code (niveau `info`, le TS
//! n'a de toute façon pas de code pour un `die` dont l'attribut manque). Écart 13 : un conteneur qui disparaît de la liste sans être
//! passé par un état non-`running` n'émet rien ; `containers-changed` le retire (3456), comme dans le TS pour un `destroy` sans `die`.

use super::dozzle::Dozzle;
use crate::horloge;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

pub const INSPECTS_PAR_PASSE: usize = 25;

/// Ce que l'`inspect` d'un conteneur mort apprend.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Fin {
    pub code: Option<String>,
    pub oom: bool,
    pub fini_le: Option<String>,
}

/// Lecture de `State` d'un `inspect` Docker : `ExitCode` (nombre), `OOMKilled`, `FinishedAt` (`0001-…` = jamais fini).
pub fn fin_depuis_inspect(v: &Value) -> Fin {
    let st = v.get("State").unwrap_or(&Value::Null);
    Fin {
        code: st.get("ExitCode").and_then(Value::as_i64).map(|c| c.to_string()),
        oom: st.get("OOMKilled").and_then(Value::as_bool).unwrap_or(false),
        fini_le: st.get("FinishedAt").and_then(Value::as_str).filter(|t| !t.starts_with("0001-")).map(str::to_string),
    }
}

#[derive(Default)]
pub struct Cycle {
    precedent: Option<HashMap<String, (String, String)>>,
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

impl Cycle {
    /// Messages `(événement, données)` à passer au cœur pour cette liste, dans l'ordre : événements d'abord, `containers-changed` ensuite
    /// (le cœur connaît ainsi encore le nom du conteneur quand l'événement arrive). `inspecter(hôte, id)` est appelé pour les morts.
    pub fn diff(&mut self, now: i64, liste: &[Value], inspecter: &mut dyn FnMut(&str, &str) -> Option<Fin>) -> Vec<(String, String)> {
        let mut sortie = Vec::new();
        let actuel: HashMap<String, (String, String)> = liste.iter().filter_map(|c| Some((s(c, "id")?.to_string(), (s(c, "state").unwrap_or("").to_string(), s(c, "health").unwrap_or("").to_string())))).collect();
        if let Some(prec) = &self.precedent {
            let mut inspections = 0;
            for c in liste {
                let (Some(id), Some(host)) = (s(c, "id"), s(c, "host")) else { continue };
                let (Some((etat0, sante0)), Some((etat1, sante1))) = (prec.get(id), actuel.get(id)) else { continue };
                if etat0 == "running" && etat1 != "running" {
                    let fin = if inspections < INSPECTS_PAR_PASSE {
                        inspections += 1;
                        inspecter(host, id).unwrap_or_default()
                    } else {
                        Fin::default()
                    };
                    let quand = fin.fini_le.clone().unwrap_or_else(|| horloge::iso(now));
                    let mut attrs = Map::new();
                    attrs.insert("name".into(), json!(s(c, "name").unwrap_or("")));
                    if let Some(i) = s(c, "image") {
                        attrs.insert("image".into(), json!(i));
                    }
                    if let Some(code) = &fin.code {
                        attrs.insert("exitCode".into(), json!(code));
                    }
                    let ev = |nom: &str| json!({"name": nom, "host": host, "actorId": id, "time": quand, "actorAttributes": attrs}).to_string();
                    if fin.oom {
                        sortie.push(("container-event".to_string(), ev("oom")));
                    }
                    sortie.push(("container-event".to_string(), ev("die")));
                } else if etat0 != "running" && etat1 == "running" {
                    sortie.push(("container-event".to_string(), json!({"name": "start", "host": host, "actorId": id, "time": horloge::iso(now), "actorAttributes": {"name": s(c, "name").unwrap_or("")}}).to_string()));
                }
                if sante0 != sante1 && !sante1.is_empty() {
                    sortie.push(("container-health".to_string(), json!({"actorId": id, "health": sante1}).to_string()));
                }
            }
        }
        sortie.push(("containers-changed".to_string(), Value::Array(liste.to_vec()).to_string()));
        self.precedent = Some(actuel);
        sortie
    }

    /// Liste de Dozzle → messages, avec `inspect` réel (un échec d'inspection laisse le code absent : `die` sans `exitCode`).
    pub fn passe(&mut self, now: i64, dz: &mut Dozzle) -> Result<Vec<(String, String)>, String> {
        let liste = dz.liste_conteneurs().map_err(|e| e.message)?;
        Ok(self.diff(now, &liste, &mut |h, i| dz.inspect(h, i).ok().map(|v| fin_depuis_inspect(&v))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn c(id: &str, etat: &str, sante: &str) -> Value {
        json!({"id": id, "name": format!("n-{id}"), "host": "H", "image": "img", "state": etat, "health": sante})
    }
    fn noms(m: &[(String, String)]) -> Vec<String> {
        m.iter().map(|(e, d)| if e == "container-event" { format!("{e}:{}", serde_json::from_str::<Value>(d).map(|v| v["name"].as_str().unwrap_or("").to_string()).unwrap_or_default()) } else { e.clone() }).collect()
    }
    fn jamais(_: &str, _: &str) -> Option<Fin> {
        None
    }

    #[test]
    fn premiere_liste_sans_evenement() {
        let m = Cycle::default().diff(0, &[c("a", "running", "")], &mut jamais);
        assert_eq!(noms(&m), vec!["containers-changed"]);
    }

    #[test]
    fn mort_avec_code_et_oom_avant_die_puis_liste() {
        let mut cy = Cycle::default();
        cy.diff(0, &[c("a", "running", ""), c("b", "running", "")], &mut jamais);
        let mut vus = Vec::new();
        let m = cy.diff(1_000, &[c("a", "exited", ""), c("b", "running", "")], &mut |h, i| {
            vus.push(format!("{h}/{i}"));
            Some(Fin { code: Some("137".into()), oom: true, fini_le: Some("2026-12-09T10:00:00Z".into()) })
        });
        assert_eq!(vus, vec!["H/a"]);
        assert_eq!(noms(&m), vec!["container-event:oom", "container-event:die", "containers-changed"]);
        let die: Value = serde_json::from_str(&m[1].1).unwrap_or_default();
        assert_eq!(die["actorAttributes"]["exitCode"], json!("137"));
        assert_eq!((die["time"].as_str(), die["actorId"].as_str(), die["host"].as_str(), die["actorAttributes"]["name"].as_str()), (Some("2026-12-09T10:00:00Z"), Some("a"), Some("H"), Some("n-a")));
    }

    #[test]
    fn inspect_en_echec_donne_un_die_sans_code_et_l_heure_de_la_passe() {
        let mut cy = Cycle::default();
        cy.diff(0, &[c("a", "running", "")], &mut jamais);
        let m = cy.diff(1_000, &[c("a", "dead", "")], &mut jamais);
        let die: Value = serde_json::from_str(&m[0].1).unwrap_or_default();
        assert!(die["actorAttributes"].get("exitCode").is_none());
        assert_eq!(die["time"], json!(horloge::iso(1_000)));
    }

    #[test]
    fn redemarrage_sante_et_disparition() {
        let mut cy = Cycle::default();
        cy.diff(0, &[c("a", "exited", ""), c("b", "running", "healthy"), c("g", "running", "")], &mut jamais);
        let m = cy.diff(1_000, &[c("a", "running", ""), c("b", "running", "unhealthy")], &mut jamais);
        assert_eq!(noms(&m), vec!["container-event:start", "container-health", "containers-changed"]);
        assert_eq!(m[1].1, json!({"actorId": "b", "health": "unhealthy"}).to_string());
    }

    #[test]
    fn plafond_d_inspections_par_passe() {
        let avant: Vec<Value> = (0..30).map(|n| c(&format!("c{n}"), "running", "")).collect();
        let apres: Vec<Value> = (0..30).map(|n| c(&format!("c{n}"), "exited", "")).collect();
        let mut cy = Cycle::default();
        cy.diff(0, &avant, &mut jamais);
        let mut n = 0;
        let m = cy.diff(1, &apres, &mut |_, _| {
            n += 1;
            None
        });
        assert_eq!((n, m.len()), (INSPECTS_PAR_PASSE, 31));
    }

    #[test]
    fn lecture_de_l_inspect() {
        let f = fin_depuis_inspect(&json!({"State": {"ExitCode": 1, "OOMKilled": false, "FinishedAt": "0001-01-01T00:00:00Z"}}));
        assert_eq!(f, Fin { code: Some("1".into()), oom: false, fini_le: None });
        assert_eq!(fin_depuis_inspect(&json!({})), Fin::default());
    }
}
