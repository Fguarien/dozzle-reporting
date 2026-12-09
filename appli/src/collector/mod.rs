//! Collecteur (port de `src/collector.ts`, partie LOGIQUE) — U1.
//!
//! NE se branche PAS sur /api/events/stream de Dozzle (décision de Fred, ticket 4213) : ce module ne connaît que des messages
//! `handle(événement, données)` de même forme que ceux du TS ; c'est la SOURCE (Prometheus + `list_containers` du MCP de Dozzle,
//! docs/conception-collecteur.md) qui les produit. Même schéma de tables, mêmes règles : diff par (hôte, nom), niveaux d'exit,
//! conteneurs fantômes (3456), buckets de 30 s avg+pic, `live_metrics`, `metric_roll`, retrait par hôte, liste vide inerte.
//! Horloge injectée (`now`, en ms) : rejouable.
//! Écart 6 : `config_json` garde les clés triées (serde_json sans `preserve_order`), le TS garde l'ordre d'insertion de Dozzle ;
//! même JSON, comparé comme tel par l'oracle. Écart 7 : `update-host` (rafraîchissement des hôtes) appartient à la source, pas à ce cœur.

use crate::horloge::parse_iso;
use crate::store::{Db, Val};
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// Niveau minimum posé par le label de conteneur `dozzle.reporting.niveau` (4317, extension sans oracle TS).
pub const LABEL_NIVEAU: &str = "dozzle.reporting.niveau";

#[derive(Default)]
struct Acc {
    name: String,
    host: String,
    n: i64,
    cpu_sum: f64,
    cpu_max: f64,
    mem_sum: f64,
    mem_max: f64,
    pct_sum: f64,
    pct_max: f64,
    first: Option<Io>,
    last: Option<Io>,
}

#[derive(Clone, Copy)]
struct Io {
    t: i64,
    rx: f64,
    tx: f64,
    dr: f64,
    dw: f64,
}

pub struct Collecteur {
    pub instance: String,
    bucket_ms: i64,
    bucket_start: i64,
    acc: Vec<(String, Acc)>,
    known: HashMap<String, Value>,
    pub dernier_message: i64,
}

fn s<'a>(v: &'a Value, k: &str) -> Option<&'a str> {
    v.get(k).and_then(Value::as_str)
}

fn f(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(Value::as_f64).unwrap_or(0.0)
}

fn texte(o: Option<&str>) -> Val {
    o.map_or(Val::Null, |x| Val::Text(x.to_string()))
}

/// `slice(0, n)` d'une chaîne ASCII (identifiants, empreintes) en points de code.
fn tete(x: &str, n: usize) -> String {
    x.chars().take(n).collect()
}

/// Rang d'un niveau d'événement (`info` 1, `warning` 2, `error` 3).
fn rang_evenement(n: &str) -> u8 {
    match n {
        "error" => 3,
        "warning" => 2,
        _ => 1,
    }
}

/// Valeur du label `dozzle.reporting.niveau` en rang minimum : `debug`/`info` 1, `warn`/`warning` 2, `error` 3, `off` 4 (tout ignorer).
/// Valeur absente ou inconnue : 1 (rien n'est filtré : un label mal écrit ne doit pas faire taire un conteneur).
pub fn niveau_min_du_label(v: Option<&str>) -> u8 {
    match v.map(str::trim).map(str::to_lowercase).as_deref() {
        Some("warn" | "warning") => 2,
        Some("error") => 3,
        Some("off") => 4,
        _ => 1,
    }
}

impl Collecteur {
    /// Rang minimum posé par le label du conteneur connu (4317, filtre à la source) ; 1 si inconnu.
    pub fn niveau_min(&self, id: &str) -> u8 {
        niveau_min_du_label(self.known.get(id).and_then(|c| c.get("labels")).and_then(|l| l.get(LABEL_NIVEAU)).and_then(Value::as_str))
    }

    pub fn new(instance: &str, bucket_seconds: i64, now: i64) -> Collecteur {
        let mut c = Collecteur { instance: instance.into(), bucket_ms: bucket_seconds * 1000, bucket_start: 0, acc: Vec::new(), known: HashMap::new(), dernier_message: 0 };
        c.bucket_start = c.plancher(now);
        c
    }

    fn plancher(&self, t: i64) -> i64 {
        t.div_euclid(self.bucket_ms) * self.bucket_ms
    }

    /// Un message de la source. `Err` = JSON illisible ou erreur SQL (le TS lève de même).
    pub fn handle(&mut self, db: &Db, now: i64, event: &str, data: &str) -> Result<(), String> {
        self.dernier_message = now;
        let parse = |d: &str| serde_json::from_str::<Value>(d).map_err(|e| format!("JSON illisible : {e}"));
        match event {
            "containers-changed" => {
                let v = parse(data)?;
                let list = v.as_array().ok_or("containers-changed : tableau attendu")?;
                // Autoritatif pour les hôtes nommés. Une charge vide est un raté d'analyse, pas « tout le monde est parti ».
                if list.is_empty() {
                    return Ok(());
                }
                for c in list {
                    self.upsert(db, now, c, false)?;
                }
                self.retire_missing(db, list)?;
            }
            "container-updated" => self.upsert(db, now, &parse(data)?, true)?,
            "container-stat" => self.stat(db, now, &parse(data)?)?,
            "container-event" => self.evenement(db, now, &parse(data)?)?,
            "container-health" => {
                let p = parse(data)?;
                let id = s(&p, "actorId").unwrap_or("");
                let h = s(&p, "health").unwrap_or("");
                let c = self.known.get(id).cloned();
                let niveau = if h == "unhealthy" { "warning" } else { "info" };
                if rang_evenement(niveau) < self.niveau_min(id) || self.niveau_min(id) >= 4 {
                    return Ok(());
                }
                let mut d = Map::new();
                d.insert("healthStatus".into(), json!(h));
                self.insert_event(db, now, c.as_ref().and_then(|c| s(c, "host")), id, c.as_ref().and_then(|c| s(c, "name")), "health_status", niveau, &d)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn upsert(&mut self, db: &Db, now: i64, c: &Value, mise_a_jour: bool) -> Result<(), String> {
        let id = s(c, "id").unwrap_or("").to_string();
        let (host, name, image) = (s(c, "host"), s(c, "name").unwrap_or(""), s(c, "image"));
        let label = |k: &str| c.get("labels").and_then(|l| l.get(k)).and_then(Value::as_str).map(str::to_string);
        let config_hash = label("com.docker.compose.config-hash");
        let image_id = label("com.docker.compose.image").or_else(|| s(c, "imageId").map(str::to_string));
        // Un conteneur recréé a un nouvel id, même nom sur le même hôte : on compare à la dernière ligne par (hôte, nom).
        let prev: Option<(Option<String>, Option<String>, Option<String>)> = if let Some(p) = self.known.get(&id) {
            let pl = |k: &str| p.get("labels").and_then(|l| l.get(k)).and_then(Value::as_str).map(str::to_string);
            Some((s(p, "image").map(str::to_string), s(p, "imageId").map(str::to_string).or_else(|| pl("com.docker.compose.image")), pl("com.docker.compose.config-hash")))
        } else {
            let r = db.requete(
                "SELECT id, image, image_id AS imageId, config_hash AS configHash, state FROM containers WHERE instance_id=? AND host=? AND name=? AND id<>? ORDER BY last_seen DESC LIMIT 1",
                &[Val::Text(self.instance.clone()), texte(host), Val::Text(name.into()), Val::Text(id.clone())],
            )?;
            r.first().map(|l| (l[1].texte().map(str::to_string), l[2].texte().map(str::to_string), l[3].texte().map(str::to_string)))
        };
        let rang_c = niveau_min_du_label(c.get("labels").and_then(|l| l.get(LABEL_NIVEAU)).and_then(Value::as_str));
        if let Some((prev_image, prev_image_id, prev_hash)) = prev.filter(|_| rang_c < 4) {
            let changed_id = matches!((&prev_image_id, &image_id), (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() && a != b);
            if prev_image.as_deref() != image || changed_id {
                let av = |img: &str, id: &Option<String>| format!("{img}{}", id.as_ref().filter(|x| !x.is_empty()).map(|x| format!("@{}", tete(x, 19))).unwrap_or_default());
                self.insert_change(
                    db,
                    now,
                    (&id, name, host),
                    "image",
                    Some(if mise_a_jour { "dozzle" } else { "outside" }),
                    Some(&av(prev_image.as_deref().unwrap_or("undefined"), &prev_image_id)),
                    Some(&av(image.unwrap_or("undefined"), &image_id)),
                    None,
                )?;
            }
            if let (Some(ph), Some(ch)) = (&prev_hash, &config_hash) {
                if !ph.is_empty() && !ch.is_empty() && ph != ch {
                    self.insert_change(db, now, (&id, name, host), "config", Some("outside"), Some(&tete(ph, 12)), Some(&tete(ch, 12)), Some("compose config hash changed"))?;
                }
            }
        }
        self.known.insert(id.clone(), c.clone());
        let mut slim = c.as_object().cloned().unwrap_or_default();
        slim.remove("labels");
        let mut cles: Vec<String> = c.get("labels").and_then(Value::as_object).map(|l| l.keys().cloned().collect()).unwrap_or_default();
        cles.sort();
        slim.insert("labelKeys".into(), json!(cles));
        db.requete(
            "INSERT INTO containers(instance_id,id,host,name,image,image_id,state,health,config_hash,config_json,first_seen,last_seen)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?)
             ON CONFLICT(instance_id,id) DO UPDATE SET host=excluded.host,name=excluded.name,image=excluded.image,image_id=excluded.image_id,
               state=excluded.state,health=excluded.health,config_hash=excluded.config_hash,config_json=excluded.config_json,last_seen=excluded.last_seen",
            &[
                Val::Text(self.instance.clone()),
                Val::Text(id),
                texte(host),
                Val::Text(name.into()),
                texte(image),
                image_id.map_or(Val::Null, Val::Text),
                texte(s(c, "state")),
                texte(s(c, "health")),
                config_hash.map_or(Val::Null, Val::Text),
                Val::Text(Value::Object(slim).to_string()),
                Val::Int(now),
                Val::Int(now),
            ],
        )?;
        Ok(())
    }

    /// Retire les ids que l'hôte ne rapporte plus. Les hôtes absents de la charge sont laissés tels quels.
    fn retire_missing(&mut self, db: &Db, list: &[Value]) -> Result<(), String> {
        let mut par_hote: Vec<(String, Vec<String>)> = Vec::new();
        for c in list {
            let Some(h) = s(c, "host").filter(|h| !h.is_empty()) else { continue };
            let id = s(c, "id").unwrap_or("").to_string();
            match par_hote.iter_mut().find(|(k, _)| k == h) {
                Some((_, v)) => v.push(id),
                None => par_hote.push((h.to_string(), vec![id])),
            }
        }
        for (host, ids) in par_hote {
            let vus = db.requete("SELECT id FROM containers WHERE instance_id=? AND host=? AND state='running'", &[Val::Text(self.instance.clone()), Val::Text(host)])?;
            for l in vus {
                let id = l[0].texte().unwrap_or("").to_string();
                if ids.contains(&id) {
                    continue;
                }
                self.sortir(db, &id)?;
                self.known.remove(&id);
            }
        }
        Ok(())
    }

    fn sortir(&self, db: &Db, id: &str) -> Result<(), String> {
        let p = [Val::Text(self.instance.clone()), Val::Text(id.into())];
        db.requete("UPDATE containers SET state='exited' WHERE instance_id=? AND id=?", &p)?;
        db.requete("DELETE FROM live_metrics WHERE instance_id=? AND container_id=?", &p)?;
        Ok(())
    }

    fn evenement(&mut self, db: &Db, now: i64, e: &Value) -> Result<(), String> {
        let id = s(e, "actorId").unwrap_or("");
        let nom_ev = s(e, "name").unwrap_or("");
        let host = s(e, "host");
        let c = self.known.get(id);
        let ts = s(e, "time").and_then(parse_iso).filter(|t| *t != 0).unwrap_or(now);
        let attrs = e.get("actorAttributes");
        let attr = |k: &str| attrs.and_then(|a| a.get(k)).and_then(Value::as_str);
        let mut niveau = "info";
        if nom_ev == "die" {
            let code = attr("exitCode");
            niveau = if code.is_some_and(|c| !c.is_empty() && !["0", "130", "143"].contains(&c)) { "error" } else { "info" };
            if code == Some("137") {
                niveau = "warning";
            }
        } else if nom_ev == "oom" {
            niveau = "error";
        }
        let name: Option<String> = c.and_then(|c| s(c, "name")).or_else(|| attr("name")).map(str::to_string);
        let mut d = Map::new();
        if let Some(x) = attr("exitCode") {
            d.insert("exitCode".into(), json!(x));
        }
        if let Some(x) = attr("image") {
            d.insert("image".into(), json!(x));
        }
        // 4317 : filtre à la source par label (extension). L'état (die/destroy/start) suit toujours, rien n'est écrit sous le niveau.
        let garde = rang_evenement(niveau) >= self.niveau_min(id) && self.niveau_min(id) < 4;
        if garde {
            self.insert_event(db, ts, host, id, name.as_deref(), nom_ev, niveau, &d)?;
        }
        if let Some(n) = name.as_deref().filter(|_| garde) {
            if nom_ev == "die" {
                let det = format!("exit code {}", attr("exitCode").unwrap_or("?"));
                self.insert_change(db, ts, (id, n, host), "exit", None, None, None, Some(&det))?;
            }
            if nom_ev == "oom" {
                self.insert_change(db, ts, (id, n, host), "oom", None, None, None, Some("killed: out of memory"))?;
            }
        }
        // Ticket 3456 : l'état suit les événements, pas seulement les instantanés.
        if nom_ev == "die" || nom_ev == "destroy" {
            self.sortir(db, id)?;
        } else if nom_ev == "start" {
            db.requete("UPDATE containers SET state='running' WHERE instance_id=? AND id=?", &[Val::Text(self.instance.clone()), Val::Text(id.into())])?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_event(&self, db: &Db, ts: i64, host: Option<&str>, id: &str, name: Option<&str>, ev: &str, niveau: &str, detail: &Map<String, Value>) -> Result<(), String> {
        let d = if detail.is_empty() { Val::Null } else { Val::Text(Value::Object(detail.clone()).to_string()) };
        db.requete(
            "INSERT INTO events(ts,instance_id,host,container_id,container_name,name,level,detail) VALUES(?,?,?,?,?,?,?,?)",
            &[Val::Int(ts), Val::Text(self.instance.clone()), texte(host), Val::Text(id.into()), texte(name), Val::Text(ev.into()), Val::Text(niveau.into()), d],
        )
        .map(|_| ())
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_change(&self, db: &Db, ts: i64, c: (&str, &str, Option<&str>), kind: &str, origin: Option<&str>, before: Option<&str>, after: Option<&str>, detail: Option<&str>) -> Result<(), String> {
        db.requete(
            "INSERT INTO changes(ts,instance_id,host,container_id,container_name,kind,origin,before,after,detail) VALUES(?,?,?,?,?,?,?,?,?,?)",
            &[Val::Int(ts), Val::Text(self.instance.clone()), texte(c.2), Val::Text(c.0.into()), Val::Text(c.1.into()), Val::Text(kind.into()), texte(origin), texte(before), texte(after), texte(detail)],
        )
        .map(|_| ())
    }

    fn stat(&mut self, db: &Db, now: i64, st: &Value) -> Result<(), String> {
        if self.plancher(now) != self.bucket_start {
            self.flush(db, now, false)?;
        }
        let id = s(st, "id").unwrap_or("").to_string();
        let (nom, host) = match self.known.get(&id) {
            Some(c) => (s(c, "name").unwrap_or("").to_string(), s(c, "host").unwrap_or("").to_string()),
            None => (id.clone(), String::new()),
        };
        let i = match self.acc.iter().position(|(k, _)| *k == id) {
            Some(i) => i,
            None => {
                self.acc.push((id, Acc { name: nom, host, ..Acc::default() }));
                self.acc.len() - 1
            }
        };
        let a = &mut self.acc[i].1;
        a.n += 1;
        let (cpu, mem, pct) = (f(st, "cpu"), f(st, "memoryUsage"), f(st, "memory"));
        a.cpu_sum += cpu;
        a.cpu_max = a.cpu_max.max(cpu);
        a.mem_sum += mem;
        a.mem_max = a.mem_max.max(mem);
        a.pct_sum += pct;
        a.pct_max = a.pct_max.max(pct);
        let io = Io { t: now, rx: f(st, "networkRxTotal"), tx: f(st, "networkTxTotal"), dr: f(st, "diskReadTotal"), dw: f(st, "diskWriteTotal") };
        if a.first.is_none() {
            a.first = Some(io);
        }
        a.last = Some(io);
        Ok(())
    }

    /// Appel périodique (1 s dans le TS) : écrit le bucket si l'horloge en a changé.
    pub fn maybe_flush(&mut self, db: &Db, now: i64) -> Result<(), String> {
        if self.plancher(now) != self.bucket_start {
            self.flush(db, now, false)?;
        }
        Ok(())
    }

    /// Écrit le bucket courant. Les débits viennent des compteurs cumulés premier/dernier du bucket.
    pub fn flush(&mut self, db: &Db, now: i64, fin: bool) -> Result<(), String> {
        if self.acc.is_empty() {
            self.bucket_start = self.plancher(now);
            return Ok(());
        }
        let hour = self.bucket_start.div_euclid(3_600_000) * 3_600_000;
        let rate = |a: &Acc, k: fn(&Io) -> f64| -> f64 {
            match (a.first, a.last) {
                (Some(p), Some(d)) if d.t > p.t => {
                    let diff = k(&d) - k(&p);
                    if diff > 0.0 {
                        diff / ((d.t - p.t) as f64 / 1000.0)
                    } else {
                        0.0
                    }
                }
                _ => 0.0,
            }
        };
        db.exec("BEGIN")?;
        let r = (|| -> Result<(), String> {
            for (id, a) in &self.acc {
                let n = a.n as f64;
                let (cpu, mem, pct) = (a.cpu_sum / n, a.mem_sum / n, a.pct_sum / n);
                let (rx, tx, dr, dw) = (rate(a, |i| i.rx), rate(a, |i| i.tx), rate(a, |i| i.dr), rate(a, |i| i.dw));
                let inst = Val::Text(self.instance.clone());
                let (idv, namev, hostv) = (Val::Text(id.clone()), Val::Text(a.name.clone()), Val::Text(a.host.clone()));
                let r = Val::Real;
                db.requete(
                    "INSERT OR REPLACE INTO metrics(ts,instance_id,container_id,container_name,host,cpu_avg,cpu_max,mem_avg,mem_max,mem_pct_avg,mem_pct_max,net_rx_bps,net_tx_bps,disk_r_bps,disk_w_bps,samples)
                     VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                    &[Val::Int(self.bucket_start), inst.clone(), idv.clone(), namev.clone(), hostv.clone(), r(cpu), r(a.cpu_max), r(mem), r(a.mem_max), r(pct), r(a.pct_max), r(rx), r(tx), r(dr), r(dw), Val::Int(a.n)],
                )?;
                db.requete(
                    "INSERT OR REPLACE INTO live_metrics(instance_id,container_id,container_name,host,ts,cpu,cpu_max,mem,mem_pct,net_rx,net_tx,disk_r,disk_w)
                     VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
                    &[inst.clone(), idv.clone(), namev.clone(), hostv.clone(), Val::Int(now), r(cpu), r(a.cpu_max), r(mem), r(pct), r(rx), r(tx), r(dr), r(dw)],
                )?;
                db.requete(ROLL, &[Val::Int(hour), inst, idv, namev, hostv, r(cpu), r(a.cpu_max), r(mem), r(a.mem_max), r(pct), r(rx), r(tx), r(dr), r(dw), Val::Int(a.n)])?;
            }
            Ok(())
        })();
        match r {
            Ok(()) => db.exec("COMMIT")?,
            Err(e) => {
                let _ = db.exec("ROLLBACK");
                return Err(e);
            }
        }
        self.acc.clear();
        if !fin {
            self.bucket_start = self.plancher(now);
        }
        Ok(())
    }
}

const ROLL: &str = "INSERT INTO metric_roll(ts,instance_id,container_id,container_name,host,cpu_avg,cpu_max,mem_avg,mem_max,mem_pct_avg,net_rx,net_tx,disk_r,disk_w,samples)
       VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)
       ON CONFLICT(ts, instance_id, container_id) DO UPDATE SET
         container_name=excluded.container_name, host=excluded.host,
         cpu_avg=(metric_roll.cpu_avg*metric_roll.samples + excluded.cpu_avg*excluded.samples)/(metric_roll.samples+excluded.samples),
         cpu_max=max(metric_roll.cpu_max, excluded.cpu_max),
         mem_avg=(metric_roll.mem_avg*metric_roll.samples + excluded.mem_avg*excluded.samples)/(metric_roll.samples+excluded.samples),
         mem_max=max(metric_roll.mem_max, excluded.mem_max),
         mem_pct_avg=(metric_roll.mem_pct_avg*metric_roll.samples + excluded.mem_pct_avg*excluded.samples)/(metric_roll.samples+excluded.samples),
         net_rx=(metric_roll.net_rx*metric_roll.samples + excluded.net_rx*excluded.samples)/(metric_roll.samples+excluded.samples),
         net_tx=(metric_roll.net_tx*metric_roll.samples + excluded.net_tx*excluded.samples)/(metric_roll.samples+excluded.samples),
         disk_r=(metric_roll.disk_r*metric_roll.samples + excluded.disk_r*excluded.samples)/(metric_roll.samples+excluded.samples),
         disk_w=(metric_roll.disk_w*metric_roll.samples + excluded.disk_w*excluded.samples)/(metric_roll.samples+excluded.samples),
         samples=metric_roll.samples+excluded.samples";

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_ts;
