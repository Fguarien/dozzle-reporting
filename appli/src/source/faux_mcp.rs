//! Faux MCP natif de Dozzle pour les ORACLES de l'interface (U5b) : une seule fonction pure, incluse (`#[path]`) par le banc
//! (`banc-capture`, faux Dozzle de l'ancien TS) ET par les tests du port, pour que l'ancien et le port lisent les MÊMES lignes de journal.
//! Les lignes viennent de `dozzle_logs` d'`oracle/u5/entrees.json` : `{ "<id de conteneur>": [{"timestamp","level","message"}…] }`.
//! `get_container_logs` / `search_container_logs` filtrent `start`/`end` (texte ISO), `level` et `query` (sous-chaîne, casse ignorée).

use serde_json::{json, Value};

pub struct Rep {
    pub code: u16,
    pub ctype: &'static str,
    pub corps: String,
    /// En-tête supplémentaire (`Mcp-Session-Id`), au format `Nom: valeur`.
    pub extra: Option<&'static str>,
}

fn rep(code: u16, ctype: &'static str, corps: String, extra: Option<&'static str>) -> Rep {
    Rep { code, ctype, corps, extra }
}

pub fn repondre(corps: &str, logs: &Value) -> Rep {
    let m: Value = serde_json::from_str(corps).unwrap_or(Value::Null);
    let id = m.get("id").cloned().unwrap_or(Value::Null);
    match m.get("method").and_then(Value::as_str) {
        Some("initialize") => rep(
            200,
            "application/json",
            json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake-dozzle","version":"0"}}}).to_string(),
            Some("Mcp-Session-Id: fake-session"),
        ),
        Some("tools/call") => {
            let p = m.get("params").cloned().unwrap_or(Value::Null);
            let nom = p.get("name").and_then(Value::as_str).unwrap_or("");
            let a = p.get("arguments").cloned().unwrap_or(Value::Null);
            let cid = a.get("container_id").and_then(Value::as_str).unwrap_or("");
            let texte = match nom {
                "get_container_logs" | "search_container_logs" => {
                    let s = |k: &str| a.get(k).and_then(Value::as_str).map(str::to_string);
                    let (debut, fin, niveau, q) = (s("start"), s("end"), s("level"), s("query").map(|q| q.to_lowercase()));
                    let lignes: Vec<String> = logs
                        .get(cid)
                        .and_then(Value::as_array)
                        .map(Vec::as_slice)
                        .unwrap_or(&[])
                        .iter()
                        .filter(|l| {
                            let ts = l.get("timestamp").and_then(Value::as_str).unwrap_or("");
                            debut.as_deref().is_none_or(|d| ts >= d)
                                && fin.as_deref().is_none_or(|f| ts <= f)
                                && niveau.as_deref().is_none_or(|n| l.get("level").and_then(Value::as_str) == Some(n))
                                && q.as_deref().is_none_or(|q| l.get("message").and_then(Value::as_str).unwrap_or("").to_lowercase().contains(q))
                        })
                        .map(Value::to_string)
                        .collect();
                    format!("Logs for {cid}\n{}\n(end)", lignes.join("\n"))
                }
                _ => String::new(),
            };
            rep(200, "application/json", json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":texte}]}}).to_string(), None)
        }
        _ => rep(202, "text/plain", String::new(), None),
    }
}
