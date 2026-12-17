//! Sources du collecteur (U1) : ce qui produit les messages `handle(événement, données)` du cœur, sans jamais ouvrir le flux
//! d'événements de Dozzle (décision de Fred, ticket 4213).

pub mod boucle;
pub mod client;
pub mod cycle;
pub mod dozzle;
#[cfg(test)]
pub mod faux_mcp;
pub mod logs;
pub mod prometheus;
pub mod tls;
#[cfg(test)]
pub mod tls_essai;

use crate::collector::Collecteur;
use crate::config::Config;
use std::time::Duration;

/// Collecteur configuré par l'environnement, ou `None` quand `PROMETHEUS_URL` n'est pas posée (le binaire reste alors le squelette
/// de la phase 1 : il sert `/healthz` et le statique, sans rien lire chez Dozzle). Variables NOUVELLES (aucune dans le TS) :
/// `PROMETHEUS_URL`, `PROM_INSTANCE_HOSTS` (JSON `{"instance":"id d'hôte Dozzle"}`), `LOGS_INTERVAL_S` (60 ; 0 = pas d'ingestion),
/// `LOGS_NIVEAU_MIN` (`info` = tout, `warn`, `error`). Reprises du TS : `DOZZLE_*` (auth), `DOZZLE_MCP_TOKEN`, `RETENTION_DAYS`, `BUCKET_SECONDS`.
pub fn depuis_env(env: &dyn Fn(&str) -> Option<String>, cfg: &Config, now_ms: i64) -> Result<Option<boucle::Boucle>, String> {
    let lire = |n: &str| env(n).filter(|v| !v.is_empty());
    let Some(purl) = lire("PROMETHEUS_URL") else { return Ok(None) };
    let entier = |n: &str, defaut: i64| -> Result<i64, String> { lire(n).map_or(Ok(defaut), |v| v.parse::<i64>().ok().filter(|x| *x >= 0).ok_or(format!("{n} n'est pas un entier positif : {v:?}"))) };
    let logs_ret = entier("LOGS_RETENTION_DAYS", i64::from(cfg.retention_days))?;
    if logs_ret < 1 {
        return Err("LOGS_RETENTION_DAYS doit valoir au moins 1".into());
    }
    let hotes: std::collections::HashMap<String, String> = match lire("PROM_INSTANCE_HOSTS") {
        None => Default::default(),
        Some(j) => serde_json::from_str(&j).map_err(|e| format!("PROM_INSTANCE_HOSTS : {e}"))?,
    };
    let niveau = match lire("LOGS_NIVEAU_MIN").as_deref() {
        None | Some("info") => 1,
        Some("warn") => 2,
        Some("error") => 3,
        Some(x) => return Err(format!("LOGS_NIVEAU_MIN : info, warn ou error attendu, pas {x:?}")),
    };
    let delai = Duration::from_secs(20);
    let dz = dozzle::Dozzle::new(&cfg.dozzle_url, dozzle::Auth::depuis_env(env), lire("DOZZLE_MCP_TOKEN"), delai);
    let prom = prometheus::Prom { base: purl.trim_end_matches('/').to_string(), delai };
    let reglages = boucle::Reglages { pas_logs_s: entier("LOGS_INTERVAL_S", 60)?, logs_niveau_min: niveau, retention_jours: i64::from(cfg.retention_days), logs_retention_jours: logs_ret, hote_par_instance: hotes, ..Default::default() };
    Ok(Some(boucle::Boucle::new(prom, dz, Collecteur::new("main", i64::from(cfg.bucket_seconds), now_ms), reglages, now_ms)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg() -> Config {
        Config::depuis(&|k| (k == "DOZZLE_URL").then(|| "http://dozzle:8080".to_string())).unwrap_or_else(|e| panic!("{e}"))
    }
    fn env_de(p: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| p.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn sans_prometheus_url_pas_de_collecteur() {
        assert!(depuis_env(&env_de(&[]), &cfg(), 0).map(|b| b.is_none()).unwrap_or(false));
    }

    #[test]
    fn reglages_lus_et_refus_des_valeurs_fausses() {
        let b = depuis_env(&env_de(&[("PROMETHEUS_URL", "http://prom:9090/"), ("LOGS_INTERVAL_S", "0"), ("LOGS_NIVEAU_MIN", "warn"), ("PROM_INSTANCE_HOSTS", r#"{"vm:8080":"H1"}"#)]), &cfg(), 0).unwrap_or_else(|e| panic!("{e}")).unwrap_or_else(|| panic!("absent"));
        assert_eq!((b.prom.base.as_str(), b.reglages.pas_logs_s, b.reglages.logs_niveau_min), ("http://prom:9090", 0, 2));
        assert_eq!(b.reglages.hote_par_instance.get("vm:8080").map(String::as_str), Some("H1"));
        for (k, v) in [("LOGS_NIVEAU_MIN", "debug"), ("LOGS_INTERVAL_S", "-1"), ("PROM_INSTANCE_HOSTS", "pas du json")] {
            let e = match (k, v) {
                ("LOGS_NIVEAU_MIN", _) => depuis_env(&env_de(&[("PROMETHEUS_URL", "http://p"), ("LOGS_NIVEAU_MIN", "debug")]), &cfg(), 0),
                ("LOGS_INTERVAL_S", _) => depuis_env(&env_de(&[("PROMETHEUS_URL", "http://p"), ("LOGS_INTERVAL_S", "-1")]), &cfg(), 0),
                _ => depuis_env(&env_de(&[("PROMETHEUS_URL", "http://p"), ("PROM_INSTANCE_HOSTS", "pas du json")]), &cfg(), 0),
            };
            assert!(e.is_err(), "{k}={v}");
        }
    }
}
