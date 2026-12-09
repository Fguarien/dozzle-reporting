//! Source des métriques (D3 / conception § 1) : Prometheus `query_range` → messages `container-stat` du cœur du collecteur.
//! Aucune connexion à Dozzle : le flux `/api/events/stream` (qui rallume le StatsCollector et coûte ~58 % d'un cœur de dockerd)
//! n'est jamais ouvert. Les séries viennent de cAdvisor ; les compteurs réseau et disque sont rendus CUMULÉS (le cœur en fait les
//! débits, comme le TS avec `networkRxTotal`…), le CPU en % d'un cœur (`rate(...[1m]) * 100`), la mémoire en octets et en % de la limite.
//!
//! Écart 9 : le cœur reçoit un échantillon par pas de la plage (15 s par défaut) et en fait moyenne et pic sur 30 s, là où la
//! conception parlait d'`avg_over_time`/`max_over_time` côté Prometheus : même résultat, une requête de moins par métrique, et le
//! pic reste celui des échantillons (pas d'un pas plus fin). Écart 10 : une limite mémoire nulle (conteneur sans limite) donne 0 %,
//! Dozzle la rapportait à la mémoire de l'hôte.

use super::client;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::time::Duration;

pub struct Prom {
    pub base: String,
    pub delai: Duration,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Serie {
    pub etiquettes: Vec<(String, String)>,
    pub points: Vec<(f64, f64)>,
}

impl Serie {
    pub fn etiquette(&self, nom: &str) -> Option<&str> {
        self.etiquettes.iter().find(|(k, _)| k == nom).map(|(_, v)| v.as_str())
    }
}

/// Lit une réponse `query_range` : `status:"error"` et type de résultat inattendu sont des erreurs ; `NaN`/`±Inf` sont écartés.
pub fn lire_matrice(texte: &str) -> Result<Vec<Serie>, String> {
    let v: Value = serde_json::from_str(texte).map_err(|e| format!("Prometheus : JSON illisible : {e}"))?;
    if v.get("status").and_then(Value::as_str) != Some("success") {
        let m = v.get("error").and_then(Value::as_str).unwrap_or("?");
        return Err(format!("Prometheus : {}", m.chars().take(200).collect::<String>()));
    }
    let data = v.get("data").ok_or("Prometheus : data absent")?;
    if data.get("resultType").and_then(Value::as_str) != Some("matrix") {
        return Err("Prometheus : résultat autre qu'une matrice".into());
    }
    let mut out = Vec::new();
    for s in data.get("result").and_then(Value::as_array).ok_or("Prometheus : result absent")? {
        let mut etiquettes: Vec<(String, String)> = s.get("metric").and_then(Value::as_object).map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
        etiquettes.sort();
        let points = s
            .get("values")
            .and_then(Value::as_array)
            .map(|vs| {
                vs.iter()
                    .filter_map(|p| {
                        let t = p.first()?.as_f64()?;
                        let x: f64 = p.get(1)?.as_str()?.parse().ok()?;
                        x.is_finite().then_some((t, x))
                    })
                    .collect()
            })
            .unwrap_or_default();
        out.push(Serie { etiquettes, points });
    }
    Ok(out)
}

impl Prom {
    pub fn plage(&self, requete: &str, debut_s: i64, fin_s: i64, pas_s: i64) -> Result<Vec<Serie>, String> {
        let url = format!("{}/api/v1/query_range?query={}&start={debut_s}&end={fin_s}&step={pas_s}", self.base.trim_end_matches('/'), client::encoder(requete));
        let r = client::requete("GET", &url, &[("Accept".into(), "application/json".into())], None, self.delai)?;
        if r.code != 200 && r.code != 400 && r.code != 422 {
            return Err(format!("Prometheus : HTTP {}", r.code));
        }
        lire_matrice(&r.texte())
    }

    /// Échantillons `container-stat` de `[depuis_s, jusqu_a_s]`, triés par temps puis identifiant. `resoudre(nom, instance)` donne l'identifiant
    /// Dozzle du conteneur ; une série sans identifiant connu est ignorée (le cœur ne saurait pas lui donner d'hôte).
    pub fn stats(&self, depuis_s: i64, jusqu_a_s: i64, pas_s: i64, resoudre: &dyn Fn(&str, &str) -> Option<String>) -> Result<Vec<(i64, Value)>, String> {
        const PAR: &str = "sum by (name, instance)";
        let requetes: [(&str, String); 7] = [
            ("cpu", format!("{PAR} (rate(container_cpu_usage_seconds_total{{name!=\"\"}}[1m])) * 100")),
            ("mem", format!("{PAR} (container_memory_working_set_bytes{{name!=\"\"}})")),
            ("lim", "max by (name, instance) (container_spec_memory_limit_bytes{name!=\"\"})".to_string()),
            ("rx", format!("{PAR} (container_network_receive_bytes_total{{name!=\"\"}})")),
            ("tx", format!("{PAR} (container_network_transmit_bytes_total{{name!=\"\"}})")),
            ("dr", format!("{PAR} (container_fs_reads_bytes_total{{name!=\"\"}})")),
            ("dw", format!("{PAR} (container_fs_writes_bytes_total{{name!=\"\"}})")),
        ];
        // (t en ms, identifiant) → champs
        let mut table: BTreeMap<(i64, String), BTreeMap<&str, f64>> = BTreeMap::new();
        for (cle, q) in &requetes {
            for s in self.plage(q, depuis_s, jusqu_a_s, pas_s)? {
                let (Some(nom), Some(inst)) = (s.etiquette("name"), s.etiquette("instance")) else { continue };
                let Some(id) = resoudre(nom, inst) else { continue };
                for (t, x) in &s.points {
                    table.entry(((t * 1000.0).round() as i64, id.clone())).or_default().insert(cle, *x);
                }
            }
        }
        let mut out = Vec::new();
        for ((t, id), c) in table {
            let (Some(cpu), Some(mem)) = (c.get("cpu"), c.get("mem")) else { continue };
            let limite = c.get("lim").copied().unwrap_or(0.0);
            let pct = if limite > 0.0 { mem / limite * 100.0 } else { 0.0 };
            let mut m = json!({ "id": id, "cpu": cpu, "memory": pct, "memoryUsage": mem });
            for (cle, champ) in [("rx", "networkRxTotal"), ("tx", "networkTxTotal"), ("dr", "diskReadTotal"), ("dw", "diskWriteTotal")] {
                if let Some(x) = c.get(cle) {
                    m[champ] = json!(x);
                }
            }
            out.push((t, m));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::super::client::tests::{faux, http};
    use super::*;

    fn matrice(metric: &str, valeurs: &str) -> String {
        format!(r#"{{"status":"success","data":{{"resultType":"matrix","result":[{{"metric":{metric},"values":{valeurs}}}]}}}}"#)
    }

    #[test]
    fn lit_la_matrice_et_ecarte_nan_et_inf() {
        let s = lire_matrice(&matrice(r#"{"name":"a","instance":"h:1"}"#, r#"[[10,"1.5"],[25,"NaN"],[40,"+Inf"],[55,"2"]]"#)).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].points, vec![(10.0, 1.5), (55.0, 2.0)]);
        assert_eq!(s[0].etiquette("name"), Some("a"));
    }

    #[test]
    fn erreurs_de_prometheus_et_forme_inattendue() {
        assert_eq!(lire_matrice(r#"{"status":"error","errorType":"bad_data","error":"parse error"}"#).err().as_deref(), Some("Prometheus : parse error"));
        assert!(lire_matrice(r#"{"status":"success","data":{"resultType":"vector","result":[]}}"#).is_err());
        assert!(lire_matrice("<html>").is_err());
    }

    #[test]
    fn stats_joint_les_sept_series_et_emet_des_container_stat() {
        let m = |v: &str| http(200, "", &matrice(r#"{"name":"web","instance":"vm:8080"}"#, v));
        let (url, journal) = faux(vec![
            m(r#"[[30,"12.5"],[45,"20"]]"#),
            m(r#"[[30,"1000"],[45,"2000"]]"#),
            m(r#"[[30,"4000"],[45,"4000"]]"#),
            m(r#"[[30,"100"],[45,"160"]]"#),
            m(r#"[[30,"10"],[45,"16"]]"#),
            m(r#"[[30,"5"]]"#),
            m(r#"[[30,"7"],[45,"9"]]"#),
        ]);
        let p = Prom { base: url, delai: Duration::from_secs(5) };
        let out = p.stats(30, 45, 15, &|n, i| (n == "web" && i == "vm:8080").then(|| "c1".to_string())).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].0, 30_000);
        assert_eq!(out[0].1, json!({"id":"c1","cpu":12.5,"memory":25.0,"memoryUsage":1000.0,"networkRxTotal":100.0,"networkTxTotal":10.0,"diskReadTotal":5.0,"diskWriteTotal":7.0}));
        assert_eq!(out[1].1["memory"], json!(50.0));
        assert!(out[1].1.get("diskReadTotal").is_none());
        let vu = journal.lock().map(|g| g.clone()).unwrap_or_default();
        assert_eq!(vu.len(), 7);
        assert!(vu[0].starts_with("GET /api/v1/query_range?query=sum%20by%20%28name%2C%20instance%29%20%28rate%28container_cpu_usage_seconds_total%7Bname%21%3D%22%22%7D%5B1m%5D%29%29%20%2A%20100&start=30&end=45&step=15 HTTP/1.1"), "{}", vu[0]);
    }

    #[test]
    fn serie_inconnue_ignoree_et_limite_nulle_donne_zero_pour_cent() {
        let m = |v: &str| http(200, "", &matrice(r#"{"name":"web","instance":"vm:8080"}"#, v));
        let (url, _) = faux(vec![m(r#"[[30,"1"]]"#), m(r#"[[30,"10"]]"#), m(r#"[[30,"0"]]"#), m("[]"), m("[]"), m("[]"), m("[]")]);
        let p = Prom { base: url, delai: Duration::from_secs(5) };
        let out = p.stats(30, 30, 15, &|_, _| Some("c1".into())).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(out[0].1["memory"], json!(0.0));
        let (url, _) = faux((0..7).map(|_| http(200, "", &matrice(r#"{"name":"x","instance":"i"}"#, r#"[[30,"1"]]"#))).collect());
        let p = Prom { base: url, delai: Duration::from_secs(5) };
        assert!(p.stats(30, 30, 15, &|_, _| None).unwrap_or_default().is_empty());
    }

    #[test]
    fn http_500_est_une_erreur() {
        let (url, _) = faux(vec![http(500, "", "boom")]);
        let p = Prom { base: url, delai: Duration::from_secs(5) };
        assert_eq!(p.plage("up", 0, 1, 1).err().as_deref(), Some("Prometheus : HTTP 500"));
    }
}
