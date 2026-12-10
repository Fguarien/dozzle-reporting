//! Configuration par variables d'environnement (port de `src/config.ts`).
//!
//! Seuls les NOMS des variables figurent ici ; aucune valeur par défaut n'est un secret.
//! `Config::depuis(&dyn Fn(&str) -> Option<String>)` : l'environnement est injecté, pour que le
//! banc et les tests ne dépendent jamais de celui du processus.

/// Une variable absente OU vide vaut « non posée » (`env()` de config.ts).
fn lire(env: &dyn Fn(&str) -> Option<String>, nom: &str) -> Option<String> {
    env(nom).filter(|v| !v.is_empty())
}

/// Une valeur secrète : jamais imprimée par `Debug`.
#[derive(Clone, PartialEq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Secret(***)")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub dozzle_url: String,
    pub db_path: String,
    pub port: u16,
    pub base_path: String,
    pub public_url: String,
    pub retention_days: u32,
    pub bucket_seconds: u32,
    pub review_hour: u32,
    pub timezone: String,
    pub allow_actions: bool,
    pub web_dir: String,
    pub assets_dir: String,
    /// Noms seulement : les valeurs (MCP_TOKEN, WEBHOOK_SECRET, LLM_API_KEY, OIDC_CLIENT_SECRET,
    /// SESSION_SECRET, OIDC_BREAKGLASS_HASH) sont lues au besoin, jamais gardées dans un journal.
    pub mcp_token_pose: bool,
    pub webhook_secret_pose: bool,
    /// `WEBHOOK_SECRET` : jeton porteur attendu sur le webhook, et envoyé à Dozzle dans l'en-tête du dispatcher.
    pub webhook_secret: Option<Secret>,
    /// `DOZZLE_INSTANCE_ID` (« main ») : la seule instance (écart 23).
    pub instance_id: String,
    /// `DOZZLE_INSTANCE_NAME` (défaut : `DOZZLE_URL` tel que posée) : libellé de l'instance dans la barre latérale.
    pub instance_nom: String,
    /// `WEBHOOK_BASE_URL` (défaut `http://localhost:<PORT>`), sans `/` final.
    pub webhook_base_url: String,
    /// `LLM_LANGUAGE == "fr"` → `fr`, sinon `en` (langue des rapports).
    pub langue: String,
    /// `ZONEINFO_DIR` (défaut `/usr/share/zoneinfo`) : fichiers TZif des fuseaux (écart 19).
    pub zoneinfo_dir: String,
    /// Présent seulement quand `LLM_BASE_URL` est posée (unité 4).
    pub llm: Option<crate::llm::Llm>,
}

impl Config {
    pub fn depuis(env: &dyn Fn(&str) -> Option<String>) -> Result<Config, String> {
        let dozzle_url = lire(env, "DOZZLE_URL").ok_or("DOZZLE_URL est requis")?;
        let nombre = |nom: &str, defaut: u32| -> Result<u32, String> {
            match lire(env, nom) {
                None => Ok(defaut),
                Some(v) => v.parse::<u32>().map_err(|_| format!("{nom} n'est pas un entier : {v:?}")),
            }
        };
        let port = nombre("PORT", 8095)?;
        Ok(Config {
            dozzle_url: dozzle_url.trim_end_matches('/').to_string(),
            db_path: lire(env, "DB_PATH").unwrap_or_else(|| "./dozzle-reporting.db".into()),
            port: u16::try_from(port).map_err(|_| format!("PORT hors plage : {port}"))?,
            base_path: lire(env, "BASE_PATH").unwrap_or_else(|| "/reporting".into()).trim_end_matches('/').to_string(),
            public_url: lire(env, "PUBLIC_URL").unwrap_or_else(|| "http://localhost:8095".into()).trim_end_matches('/').to_string(),
            retention_days: nombre("RETENTION_DAYS", 30)?,
            bucket_seconds: nombre("BUCKET_SECONDS", 30)?,
            review_hour: nombre("REVIEW_HOUR", 21)?,
            timezone: lire(env, "TZ").unwrap_or_else(|| "UTC".into()),
            allow_actions: lire(env, "ALLOW_ACTIONS").as_deref() != Some("false"),
            web_dir: lire(env, "WEB_DIR").unwrap_or_else(|| "./web".into()),
            assets_dir: lire(env, "ASSETS_DIR").unwrap_or_else(|| "/app/assets".into()),
            mcp_token_pose: lire(env, "MCP_TOKEN").is_some(),
            webhook_secret_pose: lire(env, "WEBHOOK_SECRET").is_some(),
            webhook_secret: lire(env, "WEBHOOK_SECRET").map(Secret),
            instance_id: lire(env, "DOZZLE_INSTANCE_ID").unwrap_or_else(|| "main".into()),
            instance_nom: lire(env, "DOZZLE_INSTANCE_NAME").or_else(|| lire(env, "DOZZLE_URL")).unwrap_or_default(),
            webhook_base_url: lire(env, "WEBHOOK_BASE_URL").unwrap_or_else(|| format!("http://localhost:{port}")).trim_end_matches('/').to_string(),
            langue: if lire(env, "LLM_LANGUAGE").as_deref() == Some("fr") { "fr".into() } else { "en".into() },
            zoneinfo_dir: lire(env, "ZONEINFO_DIR").unwrap_or_else(|| "/usr/share/zoneinfo".into()),
            llm: crate::llm::Llm::depuis(env),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_de(paires: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |k| paires.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
    }

    #[test]
    fn defauts_de_config_ts() {
        let c = Config::depuis(&env_de(&[("DOZZLE_URL", "http://dozzle:8080/")])).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(c.dozzle_url, "http://dozzle:8080");
        assert_eq!((c.port, c.base_path.as_str(), c.retention_days, c.bucket_seconds, c.review_hour), (8095, "/reporting", 30, 30, 21));
        assert!(c.allow_actions && !c.mcp_token_pose);
    }

    #[test]
    fn variable_vide_vaut_absente_et_url_obligatoire() {
        assert!(Config::depuis(&env_de(&[("DOZZLE_URL", "")])).is_err());
        let c = Config::depuis(&env_de(&[("DOZZLE_URL", "http://d"), ("PORT", ""), ("ALLOW_ACTIONS", "false")])).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!(c.port, 8095);
        assert!(!c.allow_actions);
    }

    #[test]
    fn reglages_de_l_unite_2() {
        let c = Config::depuis(&env_de(&[("DOZZLE_URL", "http://d"), ("WEBHOOK_SECRET", "s3"), ("LLM_LANGUAGE", "fr"), ("WEBHOOK_BASE_URL", "http://10.234.1.43:8295/")])).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((c.instance_id.as_str(), c.webhook_base_url.as_str(), c.langue.as_str()), ("main", "http://10.234.1.43:8295", "fr"));
        assert_eq!(format!("{:?}", c.webhook_secret), "Some(Secret(***))");
        let d = Config::depuis(&env_de(&[("DOZZLE_URL", "http://d")])).unwrap_or_else(|e| panic!("{e}"));
        assert_eq!((d.webhook_base_url.as_str(), d.langue.as_str(), d.webhook_secret.is_none()), ("http://localhost:8095", "en", true));
    }

    #[test]
    fn entier_invalide_refuse() {
        assert!(Config::depuis(&env_de(&[("DOZZLE_URL", "http://d"), ("PORT", "80x")])).is_err());
    }
}
