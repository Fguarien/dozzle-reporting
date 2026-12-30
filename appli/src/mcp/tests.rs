//! Oracle de l'unité 3 : les 276 requêtes de `oracle/u3/entrees.json` ont été rejouées sur l'ANCIEN serveur MCP (SDK 1.32.2, zod 4.6.7,
//! `registerTools` du TS, horloge figée, Dozzle simulé qui journalise les octets reçus, base de test). Ici le port répond aux mêmes
//! requêtes contre un faux Dozzle identique : statut, type de contenu, corps, requêtes reçues par Dozzle et état de la base doivent
//! coïncider à l'octet (`oracle/u3/attendus.json`, produit par l'ancien code, jamais écrit à la main).

use super::{Mcp, Rt};
use crate::http::Requete;
use crate::jsjson::{self, J};
use crate::source::dozzle::{Auth, Dozzle};
use crate::store::{kv_set, open_db, Db, Val};
use crate::tz::Fuseau;
use crate::webhook::Etat;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn nb(x: f64) -> J {
    J::Num(x)
}
fn st(x: &str) -> J {
    J::Str(x.to_string())
}
fn objet(v: Vec<(&str, J)>) -> J {
    J::Obj(v.into_iter().map(|(k, x)| (k.to_string(), x)).collect())
}
fn jstr(v: &J) -> String {
    jsjson::chaine(v)
}

struct Faux {
    port: u16,
    journal: Arc<Mutex<Vec<String>>>,
    arret: Arc<AtomicBool>,
}

impl Drop for Faux {
    fn drop(&mut self) {
        self.arret.store(true, Ordering::SeqCst);
    }
}

fn repondre(f: &mut TcpStream, code: u16, ctype: &str, corps: &str, extra: &str) {
    let tete = format!("HTTP/1.1 {code} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\n{extra}\r\n", corps.len());
    let _ = f.write_all(tete.as_bytes());
    let _ = f.write_all(corps.as_bytes());
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut o = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                o.push(v);
                i += 3;
                continue;
            }
        }
        o.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&o).into_owned()
}

/// Segments d'un chemin `/api/hosts/<h>/containers/<id>/<fin...>`.
fn conteneur(p: &str) -> Option<(String, String)> {
    let r = p.strip_prefix("/api/hosts/")?;
    let (h, r) = r.split_once("/containers/")?;
    let (id, reste) = r.split_once('/')?;
    if h.contains('/') || id.contains('/') {
        return None;
    }
    Some((decode(id), reste.to_string()))
}

fn traiter(cfg: &J, ligne: &str, corps: &str, f: &mut TcpStream) {
    let mut it = ligne.split(' ');
    let (methode, cible) = (it.next().unwrap_or(""), it.next().unwrap_or(""));
    let p = cible.split('?').next().unwrap_or("");
    let g = |k: &str| cfg.get(k).cloned().unwrap_or(J::Null);
    let json = |f: &mut TcpStream, code: u16, v: &J| repondre(f, code, "application/json", &jstr(v), "");
    if methode == "GET" && p == "/api/version" {
        return repondre(f, 200, "text/plain", g("version").as_str().unwrap_or(""), "");
    }
    if methode == "GET" && p == "/" {
        let html = format!(r#"<html><script>window.config={{"base":"","hosts":{},"x":"]\"["}}</script></html>"#, jstr(&g("hosts")));
        return repondre(f, 200, "text/html", &html, "");
    }
    if methode == "GET" && p == "/api/events/stream" {
        return repondre(f, 404, "text/plain", "not found", "");
    }
    if let Some((id, reste)) = conteneur(p) {
        if methode == "GET" && reste == "inspect" {
            return match g("inspect").get(&id) {
                Some(v) => json(f, 200, v),
                None => repondre(f, 404, "text/plain", "no such container", ""),
            };
        }
        if methode == "POST" && reste.starts_with("actions/") {
            let verbe = &reste["actions/".len()..];
            let statut = match g("action_status") {
                J::Num(n) => n as u16,
                _ => 200,
            };
            if statut != 200 {
                return repondre(f, statut, "text/plain", "action refused by dozzle", "");
            }
            if verbe == "update" {
                return repondre(f, 200, "text/plain", g("update_text").as_str().unwrap_or(""), "");
            }
            return repondre(f, 200, "text/plain", "", "");
        }
        if methode == "GET" && reste == "image/check" {
            return json(f, 200, &g("image_check_one"));
        }
    }
    if methode == "GET" && p == "/api/image/check" {
        return match g("image_check_all") {
            J::Null => repondre(f, 200, "application/json", "", ""),
            v => json(f, 200, &v),
        };
    }
    if p == "/api/notifications/rules" {
        if methode == "GET" {
            let statut = match g("rules_status") {
                J::Num(n) => n as u16,
                _ => 200,
            };
            return if statut != 200 { repondre(f, statut, "text/plain", "forbidden", "") } else { json(f, 200, &g("rules")) };
        }
        if methode == "POST" {
            let b = jsjson::lire(corps).unwrap_or(J::Null);
            let mut o = vec![("id".to_string(), nb(77.0))];
            if let J::Obj(c) = &b {
                o.extend(c.iter().cloned());
            }
            o.push(("triggerCount".into(), nb(0.0)));
            o.push(("triggeredContainers".into(), nb(0.0)));
            o.push(("lastTriggeredAt".into(), J::Null));
            o.push(("dispatcher".into(), objet(vec![("id", b.get("dispatcherId").cloned().unwrap_or(J::Null)), ("name", st("dozzle-reporting")), ("type", st("webhook"))])));
            return json(f, 200, &J::Obj(o));
        }
    }
    if p == "/api/notifications/dispatchers" {
        if methode == "GET" {
            return json(f, 200, &g("dispatchers"));
        }
        if methode == "POST" {
            return json(f, 200, &objet(vec![("id", nb(5.0))]));
        }
    }
    if methode == "PUT" && p.starts_with("/api/notifications/dispatchers/") {
        return json(f, 200, &J::Obj(vec![]));
    }
    if methode == "POST" && p == "/api/mcp" {
        let b = jsjson::lire(corps).unwrap_or(J::Null);
        let id = b.get("id").cloned().unwrap_or(J::Null);
        let enveloppe = |res: J| J::Obj(vec![("jsonrpc".into(), st("2.0")), ("id".into(), id.clone()), ("result".into(), res)]);
        match b.get("method").and_then(J::as_str) {
            Some("initialize") => {
                let r = objet(vec![("protocolVersion", st("2025-06-18")), ("capabilities", J::Obj(vec![])), ("serverInfo", objet(vec![("name", st("dozzle")), ("version", st("11.6.0"))]))]);
                return repondre(f, 200, "application/json", &jstr(&enveloppe(r)), "Mcp-Session-Id: sess-1\r\n");
            }
            Some("notifications/initialized") => return repondre(f, 202, "text/plain", "", ""),
            Some("tools/call") => {
                let params = b.get("params").cloned().unwrap_or(J::Null);
                let nom = params.get("name").and_then(J::as_str).unwrap_or("").to_string();
                let a = params.get("arguments").cloned().unwrap_or(J::Null);
                let contenu = |t: &str| objet(vec![("content", J::Arr(vec![objet(vec![("type", st("text")), ("text", st(t))])]))]);
                if nom == "list_containers" {
                    let conts = match g("containers") {
                        J::Arr(v) => J::Arr(v.into_iter().map(|c| if let J::Obj(c) = c { J::Obj(c.into_iter().filter(|(k, _)| k != "startedAt").collect()) } else { c }).collect()),
                        x => x,
                    };
                    return repondre(f, 200, "application/json", &jstr(&enveloppe(contenu(&jstr(&conts)))), "");
                }
                let cid = a.get("container_id").and_then(J::as_str).unwrap_or("").to_string();
                let lg = g("native_logs").get(&cid).cloned();
                if lg.as_ref().and_then(J::as_str) == Some("ERR") {
                    let r = objet(vec![("isError", J::Bool(true)), ("content", J::Arr(vec![objet(vec![("type", st("text")), ("text", st(&format!("container not reachable: {}", "x".repeat(200))))])]))]);
                    return repondre(f, 200, "application/json", &jstr(&enveloppe(r)), "");
                }
                let mut lignes: Vec<J> = match lg {
                    Some(J::Arr(v)) => v,
                    _ => vec![],
                };
                if nom == "search_container_logs" {
                    let q = a.get("query").map(J::en_chaine).unwrap_or_default().to_lowercase();
                    lignes.retain(|l| l.get("message").map(J::en_chaine).unwrap_or_default().to_lowercase().contains(&q));
                }
                if let Some(niv) = a.get("level").filter(|v| v.truthy()) {
                    lignes.retain(|l| l.get("level") == Some(niv));
                }
                let texte = format!("Logs for {cid}\n{}\n(end)", lignes.iter().map(jstr).collect::<Vec<_>>().join("\n"));
                return repondre(f, 200, "application/json", &jstr(&enveloppe(contenu(&texte))), "");
            }
            _ => {}
        }
    }
    repondre(f, 404, "text/plain", "not found", "");
}

fn faux_dozzle(cfg: J) -> Faux {
    let ecoute = TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"));
    let port = ecoute.local_addr().map(|a| a.port()).unwrap_or(0);
    let _ = ecoute.set_nonblocking(true);
    let journal = Arc::new(Mutex::new(Vec::new()));
    let arret = Arc::new(AtomicBool::new(false));
    let (j, a, cfg) = (journal.clone(), arret.clone(), Arc::new(cfg));
    std::thread::spawn(move || {
        while !a.load(Ordering::SeqCst) {
            match ecoute.accept() {
                Ok((flux, _)) => {
                    let (j, cfg) = (j.clone(), cfg.clone());
                    std::thread::spawn(move || {
                        let _ = flux.set_nonblocking(false);
                        let Ok(mut ecrit) = flux.try_clone() else { return };
                        let mut lect = BufReader::new(flux);
                        loop {
                            let mut tete = String::new();
                            let mut n = 0usize;
                            let mut ligne = String::new();
                            loop {
                                let mut l = String::new();
                                if lect.read_line(&mut l).unwrap_or(0) == 0 {
                                    return;
                                }
                                if l == "\r\n" {
                                    break;
                                }
                                if ligne.is_empty() {
                                    ligne = l.trim_end().to_string();
                                }
                                if let Some(v) = l.to_ascii_lowercase().strip_prefix("content-length:") {
                                    n = v.trim().parse().unwrap_or(0);
                                }
                                tete.push_str(&l);
                            }
                            let mut c = vec![0u8; n];
                            if lect.read_exact(&mut c).is_err() {
                                return;
                            }
                            let corps = String::from_utf8_lossy(&c).into_owned();
                            let brut = format!("{}\r\n\r\n{corps}", tete.trim_end_matches("\r\n"));
                            let cible = ligne.split(' ').nth(1).unwrap_or("");
                            if !(cible.starts_with("/api/events/stream") || (cible == "/api/mcp" && corps.contains("\"list_containers\""))) {
                                if let Ok(mut g) = j.lock() {
                                    g.push(brut);
                                }
                            }
                            traiter(&cfg, &ligne, &corps, &mut ecrit);
                        }
                    });
                }
                Err(_) => std::thread::sleep(Duration::from_millis(2)),
            }
        }
    });
    Faux { port, journal, arret }
}

/// Valeur d'entrée → valeur SQL, comme `better-sqlite3` (entier 32 bits en entier, le reste en flottant que l'affinité ramène).
fn val(j: &J) -> Val {
    match j {
        J::Null => Val::Null,
        J::Num(n) if n.fract() == 0.0 && n.abs() < 2_147_483_648.0 => Val::Int(*n as i64),
        J::Num(n) => Val::Real(*n),
        J::Str(s) => Val::Text(s.clone()),
        J::Bool(b) => Val::Int(i64::from(*b)),
        _ => panic!("graine non scalaire"),
    }
}

fn semer(db: &Db, lignes: &[J]) {
    for l in lignes {
        let J::Obj(champs) = l.get("row").unwrap_or_else(|| panic!("graine sans row")) else { panic!("row") };
        let cols: Vec<&str> = champs.iter().map(|(k, _)| k.as_str()).collect();
        let vals: Vec<Val> = champs.iter().map(|(_, v)| val(v)).collect();
        let table = l.get("table").and_then(J::as_str).unwrap_or("");
        let sql = format!("INSERT INTO {table}({}) VALUES({})", cols.join(","), vec!["?"; cols.len()].join(","));
        db.requete(&sql, &vals).unwrap_or_else(|e| panic!("graine {table} : {e}"));
    }
}

fn en_json(v: &Val) -> serde_json::Value {
    match v {
        Val::Null => serde_json::Value::Null,
        Val::Int(n) => (*n).into(),
        Val::Real(f) if f.fract() == 0.0 && f.abs() < 9e15 => (*f as i64).into(),
        Val::Real(f) => serde_json::json!(f),
        Val::Text(s) => s.clone().into(),
        Val::Blob(_) => serde_json::Value::Null,
    }
}

fn dump(db: &Db, cols: &[&str], sql: &str) -> serde_json::Value {
    let lignes = db.requete(sql, &[]).unwrap_or_else(|e| panic!("{sql} : {e}"));
    serde_json::Value::Array(
        lignes
            .iter()
            .map(|l| {
                let mut m = serde_json::Map::new();
                for (c, v) in cols.iter().zip(l) {
                    m.insert((*c).to_string(), en_json(v));
                }
                serde_json::Value::Object(m)
            })
            .collect(),
    )
}

fn fusion(base: &J, sur: Option<&J>) -> J {
    let J::Obj(b) = base else { return base.clone() };
    let mut o = b.clone();
    if let Some(J::Obj(s)) = sur {
        for (k, v) in s {
            match o.iter_mut().find(|(c, _)| c == k) {
                Some(e) => e.1 = v.clone(),
                None => o.push((k.clone(), v.clone())),
            }
        }
    }
    J::Obj(o)
}

fn colonnes(table: &str) -> (&'static [&'static str], &'static str) {
    match table {
        "findings" => (&["id", "ignored", "updated"], "SELECT id,ignored,updated FROM findings ORDER BY id"),
        "mute_rules" => (&["id", "created", "alert_id", "container_name", "kind", "patterns", "active"], "SELECT id,created,alert_id,container_name,kind,patterns,active FROM mute_rules ORDER BY id"),
        "alerts" => (&["id", "status"], "SELECT id,status FROM alerts ORDER BY id"),
        "changes" => (
            &["ts", "instance_id", "host", "container_id", "container_name", "kind", "origin", "before", "after", "detail"],
            "SELECT ts,instance_id,host,container_id,container_name,kind,origin,before,after,detail FROM changes ORDER BY rowid",
        ),
        // `ms` est la durée réellement mesurée : sa valeur n'est pas comparée (1 ms au lieu de 0 sous charge, ticket 6195). Une durée entière et positive
        // vaut le 0 de l'oracle ; une durée absente ou négative reste un écart.
        "mcp_calls" => (&["ts", "token_name", "tool", "ms"], "SELECT ts,token_name,tool,CASE WHEN typeof(ms)='integer' AND ms>=0 THEN 0 END AS ms FROM mcp_calls ORDER BY id"),
        "api_tokens" => (&["id", "calls", "last_used"], "SELECT id,calls,last_used FROM api_tokens ORDER BY id"),
        _ => (&["k", "v"], "SELECT k,v FROM kv ORDER BY k"),
    }
}

/// Rejoue tous les cas ; rend la liste des écarts (un texte par cas fautif).
fn rejouer() -> (usize, Vec<String>) {
    let entrees = jsjson::lire(include_str!("../../../oracle/u3/entrees.json")).unwrap_or_else(|e| panic!("entrees.json : {e}"));
    let attendus: serde_json::Value = serde_json::from_str(include_str!("../../../oracle/u3/attendus.json")).unwrap_or_else(|e| panic!("attendus.json : {e}"));
    let attendus = attendus.as_array().unwrap_or_else(|| panic!("attendus.json n'est pas un tableau"));
    let J::Arr(cas) = entrees.get("cas").cloned().unwrap_or(J::Null) else { panic!("cas") };
    let now = match entrees.get("now") {
        Some(J::Num(n)) => *n as i64,
        _ => panic!("now"),
    };
    let tz = entrees.get("tz").and_then(J::as_str).unwrap_or("UTC").to_string();
    let J::Arr(graine) = entrees.get("seed").cloned().unwrap_or(J::Null) else { panic!("seed") };
    let kv_base = entrees.get("kv").cloned().unwrap_or(J::Null);
    let dz_base = entrees.get("dozzle").cloned().unwrap_or(J::Null);
    assert_eq!(cas.len(), attendus.len(), "autant de cas que d'attendus");
    let mut ecarts = Vec::new();
    for (c, att) in cas.iter().zip(attendus) {
        let id = c.get("id").and_then(J::as_str).unwrap_or("?").to_string();
        assert_eq!(att["id"].as_str(), Some(id.as_str()), "ordre des cas");
        let reglages = c.get("settings");
        let rg = |k: &str| reglages.and_then(|r| r.get(k));
        let faux = faux_dozzle(fusion(&dz_base, c.get("dozzle")));
        let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
        semer(&db, &graine);
        if let Some(J::Arr(s)) = c.get("seed") {
            semer(&db, s);
        }
        if let Some(J::Arr(v)) = c.get("vide") {
            for t in v {
                db.exec(&format!("DELETE FROM {}", t.as_str().unwrap_or(""))).unwrap_or_else(|e| panic!("{e}"));
            }
        }
        if let J::Obj(kv) = fusion(&kv_base, c.get("kv")) {
            for (k, v) in kv {
                kv_set(&db, &k, v.as_str().unwrap_or("")).unwrap_or_else(|e| panic!("{e}"));
            }
        }
        let url = format!("http://127.0.0.1:{}", faux.port);
        let timezone = rg("timezone").and_then(J::as_str).unwrap_or(&tz).to_string();
        let fuseau = Fuseau::charger(&timezone, "/usr/share/zoneinfo").unwrap_or_else(|e| panic!("fuseau {timezone} : {e}"));
        let mut dz = Dozzle::new(&url, Auth::Aucune, None, Duration::from_secs(5));
        dz.undici = true;
        let mcp = Mcp::new(
            Rt {
                fuseau,
                instance: "main".into(),
                instance_nom: "Main".into(),
                instance_url: url.clone(),
                allow_actions: !matches!(rg("allowActions"), Some(J::Bool(false))),
                llm: matches!(rg("llm"), Some(J::Bool(true))),
                webhook_secret: Some("s3cret-hook".into()),
                webhook_base: "http://reporting:8095".into(),
                mcp_token: rg("mcpToken").and_then(J::as_str).map(str::to_string),
                base_path: "/reporting".into(),
            },
            dz,
        );
        let etat = Etat { db: Mutex::new(db), secret: Some("s3cret-hook".into()), instance: "main".into(), options: Default::default(), envoi: Box::new(|_| {}) };
        let q = c.get("req").cloned().unwrap_or(J::Null);
        let chemin_complet = q.get("path").and_then(J::as_str).unwrap_or("/");
        let (chemin, requete) = chemin_complet.split_once('?').map_or((chemin_complet, ""), |(a, b)| (a, b));
        let entetes: Vec<(String, String)> = match q.get("headers") {
            Some(J::Obj(h)) => h.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect(),
            _ => vec![],
        };
        let req = Requete {
            methode: q.get("method").and_then(J::as_str).unwrap_or("GET").to_string(),
            chemin: chemin.to_string(),
            requete: requete.to_string(),
            entetes,
            corps: q.get("body").and_then(J::as_str).unwrap_or("").as_bytes().to_vec(),
        };
        let rep = mcp.traiter(&etat, &req, now).unwrap_or_else(|| crate::http::Reponse::texte(404, "not found"));
        let masque = |s: &str| s.replace(&format!("127.0.0.1:{}", faux.port), "<DOZZLE>");
        let corps = masque(&String::from_utf8_lossy(&rep.corps));
        let ctype = rep.entetes.iter().find(|(k, _)| k.eq_ignore_ascii_case("content-type")).map(|(_, v)| v.clone());
        // Un 404 hors /mcp : l'oracle le sert lui-même (hors périmètre du port, qui rend la main au routeur) ; même texte.
        let mut ecart = Vec::new();
        if att["status"].as_u64() != Some(u64::from(rep.code)) {
            ecart.push(format!("statut {} attendu {}", rep.code, att["status"]));
        }
        if att["ctype"].as_str() != ctype.as_deref() {
            ecart.push(format!("type {:?} attendu {}", ctype, att["ctype"]));
        }
        if att["corps"].as_str() != Some(corps.as_str()) {
            ecart.push(format!("corps :\n   obtenu  {}\n   attendu {}", corps.chars().take(900).collect::<String>(), att["corps"].as_str().unwrap_or("").chars().take(900).collect::<String>()));
        }
        let mut vu: Vec<String> = faux.journal.lock().map(|g| g.iter().map(|s| masque(s)).collect()).unwrap_or_default();
        let mut attendu_j: Vec<String> = att["journal"].as_array().map(|a| a.iter().map(|s| s.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
        // Recherche dans les journaux de plusieurs conteneurs : le TS en interroge 8 à la fois, le port un par un (ordre non comparé).
        // `rpc_find_containers` : le TS lit la liste par le flux d'événements (`/api/events/stream`, hors journal) ; le port la lit par
        // `list_containers` du MCP natif (écart 26, ménage dockerd) : la poignée de main MCP est la seule trace de plus.
        if String::from_utf8_lossy(&req.corps).contains("\"rpc_find_containers\"") {
            vu.retain(|r| !(r.contains("\"method\":\"initialize\"") || r.contains("notifications/initialized")));
        }
        if corps_recherche(&req) {
            vu.sort();
            attendu_j.sort();
        }
        if vu != attendu_j {
            let i = vu.iter().zip(&attendu_j).position(|(a, b)| a != b).unwrap_or(vu.len().min(attendu_j.len()));
            let court = |v: &[String]| v.get(i).map_or("(rien)".to_string(), |x| x.chars().take(700).collect::<String>().replace("\r\n", "|"));
            ecart.push(format!("requêtes vers Dozzle : {} obtenues, {} attendues, 1re différence au rang {i} :\n   obtenu  {}\n   attendu {}", vu.len(), attendu_j.len(), court(&vu), court(&attendu_j)));
        }
        let d = etat.db.lock().unwrap_or_else(|p| p.into_inner());
        for t in ["findings", "mute_rules", "alerts", "changes", "mcp_calls", "api_tokens", "kv"] {
            let (cols, sql) = colonnes(t);
            let v = dump(&d, cols, sql);
            if v != att["db"][t] {
                ecart.push(format!("base {t} :\n   obtenu  {v}\n   attendu {}", att["db"][t]));
            }
        }
        if !ecart.is_empty() {
            ecarts.push(format!("## {id}\n{}", ecart.join("\n")));
        }
    }
    (cas.len(), ecarts)
}

fn corps_recherche(req: &Requete) -> bool {
    String::from_utf8_lossy(&req.corps).contains("\"search_logs\"")
}

#[test]
fn oracle_276_cas_identiques_a_l_ancien_serveur() {
    let (n, ecarts) = rejouer();
    assert_eq!(n, 276, "nombre de cas de l'oracle");
    assert!(ecarts.is_empty(), "{} cas sur {n} diffèrent de l'ancien serveur :\n{}", ecarts.len(), ecarts.iter().take(30).cloned().collect::<Vec<_>>().join("\n"));
}
