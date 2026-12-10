//! Faux serveurs de l'oracle : un faux Dozzle (HTTP + SSE + MCP natif + dispatchers) et un faux LLM
//! compatible OpenAI. Aucun vrai service, aucun secret : données fixes, compteurs déterministes.
//! Chaque requête reçue est JOURNALISÉE à l'octet (méthode, chemin, en-têtes utiles, corps) : le
//! journal est lui-même un attendu pour le port (ce que l'appli émet vers l'extérieur).

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct Faux {
    pub port: u16,
    pub journal: Arc<Mutex<Vec<String>>>,
    arret: Arc<AtomicBool>,
}

impl Faux {
    pub fn arreter(&self) {
        self.arret.store(true, Ordering::SeqCst);
    }
    pub fn journal_texte(&self) -> String {
        self.journal.lock().map(|j| j.join("\n")).unwrap_or_default()
    }
}

struct Req {
    methode: String,
    chemin: String,
    entetes: Vec<(String, String)>,
    corps: String,
}

fn lire(flux: &TcpStream) -> Option<Req> {
    let _ = flux.set_read_timeout(Some(Duration::from_secs(10)));
    let mut l = BufReader::new(flux.try_clone().ok()?);
    let mut ligne = String::new();
    l.read_line(&mut ligne).ok()?;
    let mut mots = ligne.split_whitespace();
    let (methode, chemin) = (mots.next()?.to_string(), mots.next()?.to_string());
    let mut entetes = Vec::new();
    loop {
        let mut h = String::new();
        if l.read_line(&mut h).ok()? == 0 {
            break;
        }
        let h = h.trim_end_matches(['\r', '\n']);
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            entetes.push((k.trim().to_ascii_lowercase(), v.trim().to_string()));
        }
    }
    let n = entetes.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse::<usize>().ok()).unwrap_or(0);
    let mut buf = vec![0u8; n];
    l.read_exact(&mut buf).ok()?;
    Some(Req { methode, chemin, entetes, corps: String::from_utf8_lossy(&buf).to_string() })
}

fn repondre(mut f: &TcpStream, code: u16, ctype: &str, extra: &[(&str, &str)], corps: &str) {
    let mut s = format!("HTTP/1.1 {code} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n", corps.len());
    for (k, v) in extra {
        s.push_str(&format!("{k}: {v}\r\n"));
    }
    s.push_str("\r\n");
    s.push_str(corps);
    let _ = f.write_all(s.as_bytes());
}

fn entete<'a>(r: &'a Req, nom: &str) -> &'a str {
    r.entetes.iter().find(|(k, _)| k == nom).map(|(_, v)| v.as_str()).unwrap_or("")
}

fn journaliser(j: &Mutex<Vec<String>>, r: &Req) {
    let corps: String = r.corps.chars().take(400).collect();
    let ligne = format!("{} {} ct={} accept={} auth={} body={}", r.methode, r.chemin, entete(r, "content-type"), entete(r, "accept"), if entete(r, "authorization").is_empty() { "-" } else { "<present>" }, corps.replace('\n', "\\n"));
    if let Ok(mut v) = j.lock() {
        v.push(ligne);
    }
}

fn demarrer(traiter: impl Fn(&Req, &TcpStream, &AtomicBool) + Send + Sync + 'static, journal_ok: bool) -> Result<Faux, String> {
    let ecoute = TcpListener::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    let port = ecoute.local_addr().map_err(|e| e.to_string())?.port();
    let journal = Arc::new(Mutex::new(Vec::new()));
    let arret = Arc::new(AtomicBool::new(false));
    let (j2, a2) = (journal.clone(), arret.clone());
    let traiter = Arc::new(traiter);
    std::thread::spawn(move || {
        for flux in ecoute.incoming().flatten() {
            if a2.load(Ordering::SeqCst) {
                break;
            }
            let (j, a, t) = (j2.clone(), a2.clone(), traiter.clone());
            std::thread::spawn(move || {
                if let Some(r) = lire(&flux) {
                    if journal_ok {
                        journaliser(&j, &r);
                    }
                    t(&r, &flux, &a);
                }
            });
        }
    });
    Ok(Faux { port, journal, arret })
}

/// Hôtes du faux Dozzle : h1 (agent « vm-a »), h2 (local « vm-b »).
fn hotes() -> Value {
    json!([
        {"id":"h1","name":"vm-a","nCPU":4,"memTotal":8589934592u64,"dockerVersion":"28.0.1","agentVersion":"v11.6.0","type":"agent","endpoint":"vm-a:7007","available":true},
        {"id":"h2","name":"vm-b","nCPU":2,"memTotal":4294967296u64,"dockerVersion":"28.0.1","type":"local","endpoint":"local","available":true}
    ])
}

fn conteneurs(image_web: &str, image_id: &str) -> Value {
    let c = |id: &str, name: &str, image: &str, iid: &str, state: &str, health: &str, host: &str| {
        json!({"id":id,"name":name,"image":image,"imageId":iid,"state":state,"health":health,"host":host,"startedAt":"2026-12-01T08:00:00Z",
               "labels":{"com.docker.compose.project":"shop","com.docker.compose.config-hash":"cfg0001","com.docker.compose.image":iid}})
    };
    json!([
        c("c1aaaaaaaaaa","web-1",image_web,image_id,"running","healthy","h1"),
        c("c2bbbbbbbbbb","db-1","postgres:16","sha256:bbbb0001","running","","h1"),
        c("c3cccccccccc","web-2","nginx:1.27","sha256:cccc0001","running","healthy","h2"),
        c("c4dddddddddd","old-job","busybox:1","sha256:dddd0001","exited","","h2")
    ])
}

fn sse(f: &mut &TcpStream, evt: &str, data: &Value) -> bool {
    f.write_all(format!("event: {evt}\ndata: {data}\n\n").as_bytes()).and_then(|_| f.flush()).is_ok()
}

/// Flux d'événements : instantané, puis un `container-stat` par conteneur et par seconde, et quelques
/// événements à dates relatives (die, start, santé, mise à jour d'image) aux ticks 3 à 6.
fn flux_evenements(mut f: &TcpStream, arret: &AtomicBool, duree_s: u32) {
    let _ = f.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nCache-Control: no-cache\r\nConnection: close\r\n\r\n");
    if !sse(&mut f, "containers-changed", &conteneurs("nginx:1.27", "sha256:aaaa0001")) {
        return;
    }
    for t in 1..=duree_s {
        if arret.load(Ordering::SeqCst) {
            return;
        }
        std::thread::sleep(Duration::from_secs(1));
        for (id, cpu, mem) in [("c1aaaaaaaaaa", 12.5, 150_000_000u64), ("c2bbbbbbbbbb", 40.0, 600_000_000), ("c3cccccccccc", 3.25, 80_000_000)] {
            let k = u64::from(t);
            let ok = sse(&mut f, "container-stat", &json!({"id":id,"cpu":cpu+f64::from(t%3),"memory":mem as f64/1.0e8,"memoryUsage":mem+k*1000,"networkRxTotal":k*10_000,"networkTxTotal":k*4_000,"diskReadTotal":k*512,"diskWriteTotal":k*2048}));
            if !ok {
                return;
            }
        }
        let ok = match t {
            3 => sse(&mut f, "container-event", &json!({"name":"die","host":"h1","actorId":"c2bbbbbbbbbb","actorAttributes":{"name":"db-1","exitCode":"1"}})),
            4 => sse(&mut f, "container-event", &json!({"name":"start","host":"h1","actorId":"c2bbbbbbbbbb","actorAttributes":{"name":"db-1"}})),
            5 => sse(&mut f, "container-health", &json!({"actorId":"c3cccccccccc","health":"unhealthy"})),
            6 => sse(&mut f, "container-updated", &conteneurs("nginx:1.28", "sha256:aaaa0002")[0]),
            _ => true,
        };
        if !ok {
            return;
        }
    }
}

fn lignes_mcp() -> String {
    ["connection refused to 10.0.0.5:5432", "retrying in 5s", "listening on :8080"]
        .iter()
        .zip(["error", "warn", "info"])
        .enumerate()
        .map(|(i, (m, l))| json!({"timestamp": format!("2026-12-08T10:0{i}:00Z"), "level": l, "stream": "stderr", "message": m}).to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn dozzle(duree_flux_s: u32, maintenant_ms: u64, logs: Value) -> Result<Faux, String> {
    // U5b : sans flux, le faux Dozzle ne nomme AUCUN hôte ni conteneur (liste vide = « rien à dire », jamais « tout le monde est parti » :
    // l'ancien collecteur n'écrit ni ne retire rien) ; la base ne porte que les semis du cas, identiques des deux côtés.
    let sans_flux = duree_flux_s == 0;
    let dispatchers: Arc<Mutex<Vec<Value>>> = Arc::new(Mutex::new(Vec::new()));
    demarrer(
        move |r, f, arret| {
            let chemin = r.chemin.split('?').next().unwrap_or("");
            match (r.methode.as_str(), chemin) {
                ("GET", "/") => {
                    let page = format!("<!doctype html><script>window.config={{\"version\":\"v11.6.0\",\"hosts\":{}}}</script>", if sans_flux { json!([]) } else { hotes() });
                    repondre(f, 200, "text/html", &[], &page);
                }
                ("GET", "/api/version") => repondre(f, 200, "text/plain", &[], "v11.6.0"),
                // `duree_flux_s == 0` : faux Dozzle SANS flux d'événements (U5) — l'ancien collecteur n'écrit rien, la base ne porte que ce que les cas sèment.
                ("GET", "/api/events/stream") if duree_flux_s > 0 => flux_evenements(f, arret, duree_flux_s),
                // Sans flux : l'ingestion de l'ancien ne reçoit rien, la lecture « les plus récentes » rend les lignes de `dozzle_logs`.
                ("POST", "/api/containers/logs") if sans_flux => repondre(f, 200, "application/x-ndjson", &[], &crate::faux_mcp::journal_http(&r.corps, &logs)),
                ("POST", "/api/containers/logs") => {
                    let msgs = ["connection refused to 10.0.0.5:5432", "retrying in 5s", "listening on :8080"];
                    let niveaux = ["error", "warn", "info"];
                    let corps: String = (0..3usize)
                        .map(|k| json!({"m": msgs[k], "ts": maintenant_ms - 5000 * (3 - k as u64), "l": niveaux[k]}).to_string())
                        .collect::<Vec<_>>()
                        .join("\n");
                    repondre(f, 200, "application/x-ndjson", &[], &corps);
                }
                // Sans flux (U5b) : MCP des journaux, les MÊMES lignes que celles du port (`faux_mcp`, `dozzle_logs` d'entrees.json).
                ("POST", "/api/mcp") if sans_flux => {
                    let m = crate::faux_mcp::repondre(&r.corps, &logs);
                    let extra: Vec<(&str, &str)> = m.extra.and_then(|e| e.split_once(": ")).into_iter().collect();
                    repondre(f, m.code, m.ctype, &extra, &m.corps);
                }
                ("POST", "/api/mcp") => {
                    let m: Value = serde_json::from_str(&r.corps).unwrap_or(Value::Null);
                    let id = m.get("id").cloned().unwrap_or(Value::Null);
                    match m.get("method").and_then(Value::as_str) {
                        Some("initialize") => {
                            let rep = json!({"jsonrpc":"2.0","id":id,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake-dozzle","version":"0"}}});
                            repondre(f, 200, "application/json", &[("Mcp-Session-Id", "fake-session")], &rep.to_string());
                        }
                        Some("tools/call") => {
                            let rep = json!({"jsonrpc":"2.0","id":id,"result":{"content":[{"type":"text","text":lignes_mcp()}]}});
                            repondre(f, 200, "application/json", &[], &rep.to_string());
                        }
                        _ => repondre(f, 202, "text/plain", &[], ""),
                    }
                }
                ("GET", "/api/notifications/dispatchers") => {
                    let v = dispatchers.lock().map(|d| Value::Array(d.clone())).unwrap_or(Value::Null);
                    repondre(f, 200, "application/json", &[], &v.to_string());
                }
                ("POST", "/api/notifications/dispatchers") => {
                    let mut d: Value = serde_json::from_str(&r.corps).unwrap_or(Value::Null);
                    if let Some(o) = d.as_object_mut() {
                        o.insert("id".into(), json!(2));
                    }
                    if let Ok(mut l) = dispatchers.lock() {
                        l.push(d.clone());
                    }
                    repondre(f, 200, "application/json", &[], &d.to_string());
                }
                ("PUT", p) if p.starts_with("/api/notifications/dispatchers/") => repondre(f, 200, "application/json", &[], "{}"),
                ("GET", "/api/notifications/rules") => repondre(f, 200, "application/json", &[], "[]"),
                _ => repondre(f, 404, "text/plain", &[], "not found"),
            }
        },
        true,
    )
}

pub fn llm() -> Result<Faux, String> {
    demarrer(
        |r, f, _| {
            if r.methode == "POST" && r.chemin.ends_with("/chat/completions") {
                let json_demande = r.corps.contains("response_format");
                let contenu = if json_demande { json!({"title":"web-1 refused connection - db down","summary":"Quoted error: connection refused. Check the database."}).to_string() } else { "fake answer: check the database first.".to_string() };
                let rep = json!({"choices":[{"message":{"content":contenu}}]});
                repondre(f, 200, "application/json", &[], &rep.to_string());
            } else {
                repondre(f, 404, "text/plain", &[], "not found");
            }
        },
        true,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client;

    #[test]
    fn le_faux_dozzle_sert_version_hotes_et_journalise() -> Result<(), String> {
        let f = dozzle(1, 1_796_000_000_000, Value::Null)?;
        let a = format!("127.0.0.1:{}", f.port);
        assert_eq!(client::requete(&a, "GET", "/api/version", &[], b"")?.corps, b"v11.6.0");
        let page = client::requete(&a, "GET", "/", &[], b"")?;
        assert!(String::from_utf8_lossy(&page.corps).contains("\"hosts\":[{") && String::from_utf8_lossy(&page.corps).contains("\"id\":\"h1\""));
        assert_eq!(client::requete(&a, "GET", "/nope", &[], b"")?.code, 404);
        let j = f.journal_texte();
        f.arreter();
        assert!(j.contains("GET /api/version") && j.contains("GET /nope"));
        Ok(())
    }

    #[test]
    fn le_faux_llm_distingue_json_et_texte() -> Result<(), String> {
        let f = llm()?;
        let a = format!("127.0.0.1:{}", f.port);
        let j = client::requete(&a, "POST", "/chat/completions", &[], br#"{"response_format":{"type":"json_object"}}"#)?;
        assert!(String::from_utf8_lossy(&j.corps).contains("\\\"title\\\""));
        let t = client::requete(&a, "POST", "/chat/completions", &[], b"{}")?;
        assert!(String::from_utf8_lossy(&t.corps).contains("fake answer"));
        f.arreter();
        Ok(())
    }
}
