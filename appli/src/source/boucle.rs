//! Boucle du collecteur : cadences, reprise après coupure, arrêt. Le TS lit un flux continu ; le port INTERROGE.
//!
//! - liste de Dozzle (`list_containers{include_labels}`, ~0,5 Mo) toutes les `pas_liste_s` (60 s par défaut) → événements dérivés + `containers-changed` ;
//! - Prometheus toutes les `pas_metriques_s` (30 s) : `query_range` depuis le dernier échantillon vu jusqu'à `maintenant - DECALAGE_S`
//!   (un scrape tardif d'un autre hôte n'est jamais sauté), pas `pas_echantillon_s` (15 s) ;
//! - logs (D3, `logs.rs`) toutes les `pas_logs_s` (60 s) ;
//! - `maybe_flush` chaque tour (le TS : chaque seconde) ; `prune` toutes les heures (rétention).
//!
//! Écart 14 (reprise) : après une coupure, le port RATTRAPE depuis Prometheus, au plus `RATTRAPAGE_MAX_S` (30 min) en arrière ; le TS
//! perdait les échantillons de la coupure. Les erreurs ne sont journalisées qu'au franchissement (première panne, retour), jamais à chaque tour.

use super::cycle::Cycle;
use super::dozzle::Dozzle;
use super::prometheus::Prom;
use crate::collector::Collecteur;
use crate::store::{self, Db};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

pub const DECALAGE_S: i64 = 30;
pub const RATTRAPAGE_MAX_S: i64 = 1800;
pub const TRANCHE_ATTENTE: Duration = Duration::from_millis(100);

#[derive(Clone, Debug)]
pub struct Reglages {
    pub pas_liste_s: i64,
    pub pas_metriques_s: i64,
    pub pas_echantillon_s: i64,
    /// Ingestion des logs (D3) : cadence en secondes (0 = désactivée) et rang minimum global (1 = tout, comme le TS).
    pub pas_logs_s: i64,
    pub logs_niveau_min: u8,
    pub retention_jours: i64,
    /// Rétention propre à `log_lines` (index de recherche, 85 % de la base) ; `LOGS_RETENTION_DAYS`, défaut = `RETENTION_DAYS` (ticket 4604).
    pub logs_retention_jours: i64,
    /// `instance` Prometheus → identifiant d'hôte de Dozzle (utile seulement quand un même nom de conteneur existe sur deux hôtes).
    pub hote_par_instance: HashMap<String, String>,
}

impl Default for Reglages {
    fn default() -> Self {
        Reglages { pas_liste_s: 60, pas_metriques_s: 30, pas_echantillon_s: 15, pas_logs_s: 60, logs_niveau_min: 1, retention_jours: 30, logs_retention_jours: 30, hote_par_instance: HashMap::new() }
    }
}

pub struct Boucle {
    pub prom: Prom,
    pub dozzle: Dozzle,
    pub collecteur: Collecteur,
    pub reglages: Reglages,
    cycle: Cycle,
    /// nom → [(hôte, id)] des conteneurs `running` de la dernière liste.
    index: HashMap<String, Vec<(String, String)>>,
    dernier_echantillon_s: i64,
    prochaine_liste: i64,
    prochaines_metriques: i64,
    prochaines_logs: i64,
    prochain_prune: i64,
    en_panne: HashMap<&'static str, bool>,
}

/// Identifiant Dozzle d'un conteneur vu par cAdvisor : le seul de ce nom, sinon celui de l'hôte de l'`instance`.
pub fn resoudre(index: &HashMap<String, Vec<(String, String)>>, hotes: &HashMap<String, String>, nom: &str, instance: &str) -> Option<String> {
    let c = index.get(nom)?;
    match c.as_slice() {
        [(_, id)] => Some(id.clone()),
        _ => {
            let h = hotes.get(instance)?;
            c.iter().find(|(hote, _)| hote == h).map(|(_, id)| id.clone())
        }
    }
}

impl Boucle {
    pub fn new(prom: Prom, dozzle: Dozzle, collecteur: Collecteur, reglages: Reglages, now_ms: i64) -> Boucle {
        let depart = now_ms / 1000 - DECALAGE_S;
        Boucle {
            prom,
            dozzle,
            collecteur,
            reglages,
            cycle: Cycle::default(),
            index: HashMap::new(),
            dernier_echantillon_s: depart,
            prochaine_liste: now_ms,
            prochaines_metriques: now_ms,
            prochaines_logs: now_ms + 5_000,
            prochain_prune: now_ms + 3_600_000,
            en_panne: HashMap::new(),
        }
    }

    fn rapport(&mut self, source: &'static str, r: &Result<(), String>) {
        let etait = self.en_panne.get(source).copied().unwrap_or(false);
        match r {
            Err(e) if !etait => eprintln!("source {source} en panne : {e}"),
            Ok(()) if etait => eprintln!("source {source} rétablie"),
            _ => {}
        }
        self.en_panne.insert(source, r.is_err());
    }

    pub fn passe_liste(&mut self, db: &Db, now: i64) -> Result<(), String> {
        let messages = self.cycle.passe(now, &mut self.dozzle)?;
        for (ev, d) in &messages {
            self.collecteur.handle(db, now, ev, d)?;
            if ev == "containers-changed" {
                self.index.clear();
                for c in serde_json::from_str::<Vec<serde_json::Value>>(d).unwrap_or_default() {
                    if c.get("state").and_then(|x| x.as_str()) == Some("running") {
                        let t = |k: &str| c.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string();
                        self.index.entry(t("name")).or_default().push((t("host"), t("id")));
                    }
                }
            }
        }
        Ok(())
    }

    pub fn passe_metriques(&mut self, db: &Db, now: i64) -> Result<(), String> {
        let pas = self.reglages.pas_echantillon_s;
        let fin = (now / 1000 - DECALAGE_S).div_euclid(pas) * pas;
        let debut = (self.dernier_echantillon_s.max(fin - RATTRAPAGE_MAX_S).div_euclid(pas) + 1) * pas;
        if debut > fin {
            return Ok(());
        }
        let (index, hotes) = (&self.index, &self.reglages.hote_par_instance);
        let stats = self.prom.stats(debut, fin, pas, &|n, i| resoudre(index, hotes, n, i))?;
        for (t, m) in stats {
            self.collecteur.handle(db, t, "container-stat", &m.to_string())?;
        }
        self.dernier_echantillon_s = fin;
        Ok(())
    }

    /// Un tour : fait ce qui est dû à `now` (ms). Une source en panne ne bloque pas l'autre.
    pub fn tour(&mut self, db: &Db, now: i64) {
        if now >= self.prochaine_liste {
            let r = self.passe_liste(db, now);
            self.rapport("dozzle", &r);
            self.prochaine_liste = now + self.reglages.pas_liste_s * 1000;
        }
        if now >= self.prochaines_metriques {
            let r = self.passe_metriques(db, now);
            self.rapport("prometheus", &r);
            self.prochaines_metriques = now + self.reglages.pas_metriques_s * 1000;
        }
        if self.reglages.pas_logs_s > 0 && now >= self.prochaines_logs {
            let r = super::logs::passe(db, &self.collecteur, &mut self.dozzle, now, self.reglages.logs_retention_jours, self.reglages.logs_niveau_min).map(|b| {
                for e in b.erreurs {
                    eprintln!("{e}");
                }
            });
            self.rapport("logs", &r);
            self.prochaines_logs = now + self.reglages.pas_logs_s * 1000;
        }
        let r = self.collecteur.maybe_flush(db, now);
        self.rapport("base", &r);
        if now >= self.prochain_prune {
            let r = store::prune(db, self.reglages.retention_jours, self.reglages.logs_retention_jours, now);
            self.rapport("prune", &r);
            self.prochain_prune = now + 3_600_000;
        }
    }

    /// Tourne jusqu'à `arret` ; vide le bucket en cours à la sortie. `dormir` est injecté (test sans attente réelle).
    pub fn executer(&mut self, db: &Db, arret: &AtomicBool, horloge: &dyn Fn() -> i64, dormir: &dyn Fn(Duration)) {
        while !arret.load(Ordering::SeqCst) {
            self.tour(db, horloge());
            // Tranches de 100 ms : un arrêt demandé en plein sommeil est vu en moins de 100 ms (écart 5).
            for _ in 0..10 {
                if arret.load(Ordering::SeqCst) {
                    break;
                }
                dormir(TRANCHE_ATTENTE);
            }
        }
        let _ = self.collecteur.flush(db, horloge(), true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn idx(v: &[(&str, &str, &str)]) -> HashMap<String, Vec<(String, String)>> {
        let mut m: HashMap<String, Vec<(String, String)>> = HashMap::new();
        for (n, h, i) in v {
            m.entry(n.to_string()).or_default().push((h.to_string(), i.to_string()));
        }
        m
    }

    use super::super::client::tests::{faux, http};
    use super::super::dozzle::Auth;
    use crate::store::open_db;
    use serde_json::json;

    fn liste(etat: &str, label: Option<&str>) -> String {
        let labels = label.map_or(json!({}), |l| json!({"dozzle.reporting.niveau": l}));
        let rpc = json!([
            {"id":"a","name":"web","host":"H","image":"i","state":etat,"health":"","labels":labels},
            {"id":"b","name":"muet","host":"H","image":"i","state":etat,"health":"","labels":{"dozzle.reporting.niveau":"off"}}
        ]);
        json!({"jsonrpc":"2.0","id":2,"result":{"content":[{"type":"text","text":rpc.to_string()}]}}).to_string()
    }

    fn boucle(durl: &str, purl: &str) -> Boucle {
        let dz = Dozzle::new(durl, Auth::Aucune, None, Duration::from_secs(5));
        let prom = Prom { base: purl.into(), delai: Duration::from_secs(5) };
        Boucle::new(prom, dz, Collecteur::new("i", 30, 0), Reglages::default(), 0)
    }

    #[test]
    fn deux_passes_de_liste_une_sortie_avec_code_et_le_label_off_se_tait() {
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        let (durl, j) = faux(vec![
            http(200, "", "{}"), http(202, "", ""), http(200, "", &liste("running", None)),
            http(200, "", &liste("exited", None)),
            http(200, "", r#"{"State":{"ExitCode":2,"OOMKilled":false,"FinishedAt":"2026-12-09T10:00:00Z"}}"#),
        ]);
        let mut b = boucle(&durl, "http://127.0.0.1:1");
        b.passe_liste(&db, 1_000).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(b.index.get("web").map(Vec::len), Some(1));
        b.passe_liste(&db, 61_000).unwrap_or_else(|e| panic!("{e}"));
        let ev = db.requete("SELECT container_name, name, level, detail FROM events ORDER BY rowid", &[]).unwrap_or_default();
        let ev: Vec<String> = ev.iter().map(|l| l.iter().map(|v| v.texte().unwrap_or("-").to_string()).collect::<Vec<_>>().join("|")).collect();
        assert_eq!(ev, vec![r#"web|die|error|{"exitCode":"2","image":"i"}"#.to_string()], "le conteneur au label off ne produit ni événement ni changement");
        let vu = j.lock().map(|g| g.clone()).unwrap_or_default();
        assert_eq!(vu.len(), 5, "une seule initialisation MCP, un seul inspect (celui de web)");
        assert!(vu[4].starts_with("GET /api/hosts/H/containers/a/inspect"), "{}", vu[4]);
        assert_eq!(db.requete("SELECT count(*) FROM changes WHERE kind='exit'", &[]).unwrap_or_default()[0][0].entier(), Some(1));
    }

    #[test]
    fn passe_metriques_ecrit_un_bucket_et_reprend_apres_coupure() {
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        let m = |v: &str| http(200, "", &format!(r#"{{"status":"success","data":{{"resultType":"matrix","result":[{{"metric":{{"name":"web","instance":"i:1"}},"values":{v}}}]}}}}"#));
        let serie = || vec![m(r#"[[75,"10"],[90,"30"]]"#), m(r#"[[75,"100"],[90,"300"]]"#), m(r#"[[75,"1000"],[90,"1000"]]"#), m("[]"), m("[]"), m("[]"), m("[]")];
        let (purl, pj) = faux(serie());
        let (durl, _) = faux(vec![http(200, "", "{}"), http(202, "", ""), http(200, "", &liste("running", None))]);
        let mut b = boucle(&durl, &purl);
        b.passe_liste(&db, 1_000).unwrap_or_else(|e| panic!("{e}"));
        b.passe_metriques(&db, 120_000).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(b.dernier_echantillon_s, 90);
        let vu = pj.lock().map(|g| g.clone()).unwrap_or_default();
        assert!(vu[0].contains("&start=-15&end=90&step=15"), "{}", vu[0]);
        b.collecteur.flush(&db, 120_000, true).unwrap_or_else(|e| panic!("{e}"));
        let l = db.requete("SELECT ts, cpu_avg, mem_pct_max, samples FROM metrics ORDER BY ts", &[]).unwrap_or_default();
        let l: Vec<String> = l.iter().map(|r| r.iter().map(|v| format!("{v:?}")).collect::<Vec<_>>().join(",")).collect();
        assert_eq!(l.len(), 2, "{l:?}");
        assert!(l[0].contains("Real(10.0)") && l[1].contains("Real(30.0)"), "{l:?}");
        // rien à rattraper : aucune requête de plus
        assert!(b.passe_metriques(&db, 120_000).is_ok());
        assert_eq!(pj.lock().map(|g| g.len()).unwrap_or(0), 7);
    }

    #[test]
    fn executer_s_arrete_vite_et_vide_le_bucket() {
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        let mut b = boucle("http://127.0.0.1:1", "http://127.0.0.1:1");
        let arret = AtomicBool::new(false);
        let tours = std::cell::Cell::new(0);
        b.executer(&db, &arret, &|| 5_000, &|_| {
            tours.set(tours.get() + 1);
            if tours.get() >= 3 {
                arret.store(true, Ordering::SeqCst);
            }
        });
        assert_eq!(tours.get(), 3, "l'arrêt est vu entre deux tranches de 100 ms, pas à la fin des 1 s");
        assert_eq!(b.en_panne.get("dozzle"), Some(&true), "source injoignable : panne rapportée, la boucle continue");
    }

    #[test]
    fn resolution_par_nom_unique_ou_par_hote_de_l_instance() {
        let hotes: HashMap<String, String> = [("vm2:8080".to_string(), "H2".to_string())].into();
        let i = idx(&[("web", "H1", "a"), ("db", "H1", "b"), ("db", "H2", "c")]);
        assert_eq!(resoudre(&i, &hotes, "web", "n'importe").as_deref(), Some("a"));
        assert_eq!(resoudre(&i, &hotes, "db", "vm2:8080").as_deref(), Some("c"));
        assert_eq!(resoudre(&i, &hotes, "db", "vm9:8080"), None, "homonyme sans table d'instances : ambigu, ignoré");
        assert_eq!(resoudre(&i, &hotes, "absent", "vm2:8080"), None);
    }
}
