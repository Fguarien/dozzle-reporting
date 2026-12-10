//! Les 27 outils MCP (port de `src/mcp/tools.ts`) : mêmes requêtes SQL, mêmes textes. Un outil rend un texte et un drapeau d'erreur ;
//! une exception du TS (`throw`) devient « <outil> failed: <message> ».

use super::fmt::{fmt_bytes, fmt_temps, fmt_time, iso_ms, pad_end, parse_time, pct, H};
use super::zod::Args;
use super::Mcp;
use crate::alerts::{tranche16, Alerts};
use crate::jsjson::{self, interpole, J};
use crate::notify::dispatcher::{encoder_composant, ensure};
use crate::source::dozzle::{Dozzle, ErrDozzle};
use crate::store::{kv_get, Db, Val};
use crate::webhook::Etat;
use std::sync::MutexGuard;

pub struct Rep {
    pub texte: String,
    pub erreur: bool,
}

fn ok(t: impl Into<String>) -> Result<Rep, String> {
    Ok(Rep { texte: t.into(), erreur: false })
}
fn echec(t: impl Into<String>) -> Result<Rep, String> {
    Ok(Rep { texte: t.into(), erreur: true })
}

fn f(v: &Val) -> Option<f64> {
    match v {
        Val::Int(i) => Some(*i as f64),
        Val::Real(x) => Some(*x),
        _ => None,
    }
}
fn txt(v: &Val) -> Option<&str> {
    v.texte()
}
fn t_s(v: &Val) -> String {
    txt(v).unwrap_or("").to_string()
}
/// `${col}` d'une colonne SQL en JavaScript (NULL s'écrit « null »).
fn js(v: &Val) -> String {
    match v {
        Val::Null => "null".into(),
        Val::Int(i) => i.to_string(),
        Val::Real(x) => jsjson::nombre(*x),
        Val::Text(s) => s.clone(),
        Val::Blob(_) => "[object Uint8Array]".into(),
    }
}
fn truthy(v: &Val) -> bool {
    match v {
        Val::Null => false,
        Val::Int(i) => *i != 0,
        Val::Real(x) => *x != 0.0 && !x.is_nan(),
        Val::Text(s) => !s.is_empty(),
        Val::Blob(_) => true,
    }
}
fn p_t(s: &str) -> Val {
    Val::Text(s.to_string())
}
fn p_n(x: f64) -> Val {
    if x.fract() == 0.0 && x.abs() < 9e15 {
        Val::Int(x as i64)
    } else {
        Val::Real(x)
    }
}

pub struct Cont {
    pub instance: String,
    pub id: String,
    pub host: String,
    pub name: String,
    pub state: String,
}

fn marques(n: usize) -> String {
    if n == 0 {
        "''".into()
    } else {
        vec!["?"; n].join(",")
    }
}

pub fn cont_de(l: &[Val]) -> Cont {
    Cont { instance: t_s(&l[0]), id: t_s(&l[1]), host: t_s(&l[2]), name: t_s(&l[3]), state: t_s(&l[4]) }
}

pub const COLS_C: &str = "instance_id,id,host,name,state";

fn host_ids_par_nom(db: &Db, nom: &str) -> Result<Vec<String>, String> {
    Ok(db.requete("SELECT id FROM hosts WHERE name = ? OR id = ? OR name LIKE ?", &[p_t(nom), p_t(nom), p_t(&format!("%{nom}%"))])?.iter().map(|l| t_s(&l[0])).collect())
}

fn host_nom(db: &Db, instance: &str, id: &Val) -> Result<String, String> {
    let Some(id) = txt(id) else { return Ok("-".into()) };
    let r = db.requete("SELECT name FROM hosts WHERE instance_id=? AND id=?", &[p_t(instance), p_t(id)])?;
    Ok(match r.first().and_then(|l| txt(&l[0])) {
        Some(n) => n.to_string(),
        None => tranche16(id, 8),
    })
}

fn host_nom_s(db: &Db, instance: &str, id: &str) -> Result<String, String> {
    host_nom(db, instance, &Val::Text(id.to_string()))
}

/// `resolveContainer` : nom exact, puis préfixe d'identifiant, préfixe de nom, sous-chaîne ; le plus récent d'abord ; un par (hôte, nom).
pub fn resoudre(db: &Db, nom: &str, host_name: Option<&str>, instance: Option<&str>) -> Result<Vec<Cont>, String> {
    let hotes = host_name.map(|h| host_ids_par_nom(db, h)).transpose()?;
    let essais = [("name = ?", nom.to_string()), ("id LIKE ?", format!("{nom}%")), ("name LIKE ?", format!("{nom}%")), ("name LIKE ?", format!("%{nom}%"))];
    let mut rows: Vec<Cont> = Vec::new();
    for (w, arg) in essais {
        let sql = format!("SELECT {COLS_C} FROM containers WHERE {w} ORDER BY (state='running') DESC, last_seen DESC");
        rows = db.requete(&sql, &[Val::Text(arg)])?.iter().map(|l| cont_de(l)).filter(|c| instance.is_none_or(|i| c.instance == i) && hotes.as_ref().is_none_or(|h| h.contains(&c.host))).collect();
        if !rows.is_empty() {
            break;
        }
    }
    let mut vus: Vec<String> = Vec::new();
    Ok(rows
        .into_iter()
        .filter(|r| {
            let k = format!("{}/{}/{}", r.instance, r.host, r.name);
            if vus.contains(&k) {
                false
            } else {
                vus.push(k);
                true
            }
        })
        .collect())
}

pub struct Appel<'a> {
    pub m: &'a Mcp,
    pub etat: &'a Etat,
    pub now: i64,
}

impl Appel<'_> {
    fn db(&self) -> MutexGuard<'_, Db> {
        self.etat.db.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn dz(&self) -> MutexGuard<'_, Dozzle> {
        self.m.dz.lock().unwrap_or_else(|p| p.into_inner())
    }
    fn t(&self) -> f64 {
        self.now as f64
    }
    fn ft(&self, ms: i64) -> String {
        fmt_time(Some(ms), &self.m.r.fuseau)
    }
    fn pt(&self, v: Option<&str>) -> Option<f64> {
        parse_time(v, self.t(), &self.m.r.fuseau)
    }

    /// `one` : un conteneur, ou le texte d'erreur à rendre (`fail`).
    fn un(&self, db: &Db, nom: &str, host_name: Option<&str>, instance: Option<&str>) -> Result<Result<Cont, String>, String> {
        let mut rows = resoudre(db, nom, host_name, instance)?;
        if rows.is_empty() {
            return Ok(Err(format!("No container matches \"{nom}\". Use rpc_find_containers to list them.")));
        }
        let exact: Vec<usize> = rows.iter().enumerate().filter(|(_, r)| r.name == nom).map(|(i, _)| i).collect();
        let pool: Vec<Cont> = if exact.is_empty() {
            rows
        } else {
            let mut garde = Vec::new();
            for (i, r) in rows.drain(..).enumerate() {
                if exact.contains(&i) {
                    garde.push(r);
                }
            }
            garde
        };
        if pool.len() > 1 {
            let mut l = Vec::new();
            for r in pool.iter().take(10) {
                l.push(format!("- {} on {} ({}, id {})", r.name, host_nom_s(db, &r.instance, &r.host)?, r.state, tranche16(&r.id, 12)));
            }
            return Ok(Err(format!("\"{nom}\" is ambiguous ({} containers):\n{}\nPass host_name to pick one.", pool.len(), l.join("\n"))));
        }
        let c = pool.into_iter().next().ok_or("conteneur absent")?;
        if c.instance != self.m.r.instance {
            return Ok(Err(format!("Instance {} is not configured.", c.instance)));
        }
        Ok(Ok(c))
    }

    fn garde_actions(&self) -> Option<Result<Rep, String>> {
        (!self.m.r.allow_actions).then(|| echec("Actions are disabled on this server (ALLOW_ACTIONS=false)."))
    }

    /// `firstClient` : l'instance demandée, sinon la première ; l'identifiant inconnu lève.
    fn instance(&self, id: Option<&str>) -> Result<(), String> {
        match id {
            Some(i) if i != self.m.r.instance => Err(format!("unknown instance_id {i}")),
            _ => Ok(()),
        }
    }

    pub fn executer(&self, nom: &str, a: &Args) -> Rep {
        match self.outil(nom, a) {
            Ok(r) => r,
            Err(e) => Rep { texte: format!("{nom} failed: {e}"), erreur: true },
        }
    }

    fn outil(&self, nom: &str, a: &Args) -> Result<Rep, String> {
        match nom {
            "history_get_events" => self.events(a),
            "metrics_container_stats" => self.stats(a),
            "metrics_container_timeseries" => self.timeseries(a),
            "history_get_alerts" => self.alertes(a),
            "history_get_findings" => self.constats(a),
            "ignore_finding" => self.ignorer(a),
            "mute_pattern" => self.mute(a),
            "list_mute_rules" => self.regles(),
            "unmute_pattern" => self.demute(a),
            "history_container_changes" => self.changements(a),
            "search_logs" => self.logs(a),
            "list_dozzle_instances" => self.instances(),
            "rpc_check_image_updates" => self.maj_images(a),
            "rpc_create_event_notification" => self.creer_regle(a, "event"),
            "rpc_create_log_notification" => self.creer_regle(a, "log"),
            "rpc_create_metric_notification" => self.creer_regle(a, "metric"),
            "rpc_find_containers" => self.trouver(a),
            "rpc_get_running_container_stats" => self.stats_vives(a),
            "rpc_inspect_container" => self.inspecter(a),
            "rpc_list_hosts" => self.hotes(),
            "rpc_list_notifications" => self.notifications(a),
            "rpc_remove_container" => self.agir(a, "remove"),
            "rpc_restart_container" => self.agir(a, "restart"),
            "rpc_rollback_container" => self.retour(a),
            "rpc_start_container" => self.agir(a, "start"),
            "rpc_stop_container" => self.agir(a, "stop"),
            "rpc_update_container" => self.mettre_a_jour(a),
            _ => echec(format!("no tool {nom}")),
        }
    }

    // ───────────── History ─────────────

    fn events(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let t = self.t();
        let from = self.pt(a.str_("after")).unwrap_or(t - 168.0 * H);
        let to = self.pt(a.str_("before")).unwrap_or(t + 60_000.0);
        let mut w = vec!["ts >= ?".to_string(), "ts <= ?".to_string()];
        let mut args: Vec<Val> = vec![Val::Real(from), Val::Real(to)];
        if let Some(c) = a.str_("container_name").filter(|c| !c.is_empty()) {
            let ids: Vec<String> = resoudre(&db, c, a.str_("host_name"), None)?.into_iter().map(|r| r.name).collect();
            w.push(format!("(container_name IN ({}) OR container_name LIKE ?)", marques(ids.len())));
            args.extend(ids.iter().map(|i| p_t(i)));
            args.push(p_t(&format!("%{c}%")));
        }
        if let Some(h) = a.str_("host_name").filter(|h| !h.is_empty()) {
            let hs = host_ids_par_nom(&db, h)?;
            w.push(format!("host IN ({})", marques(hs.len())));
            args.extend(hs.iter().map(|i| p_t(i)));
        }
        if let Some(l) = a.str_("level").filter(|l| !l.is_empty()) {
            w.push("level = ?".into());
            args.push(p_t(l));
        }
        if let Some(n) = a.str_("event_name").filter(|n| !n.is_empty()) {
            w.push("name = ?".into());
            args.push(p_t(n));
        }
        args.push(Val::Int(a.entier("limit")));
        let rows = db.requete(&format!("SELECT ts,instance_id,host,container_name,name,level,detail FROM events WHERE {} ORDER BY ts DESC LIMIT ?", w.join(" AND ")), &args)?;
        let fz = &self.m.r.fuseau;
        if rows.is_empty() {
            let pour = a.str_("container_name").filter(|c| !c.is_empty()).map_or(String::new(), |c| format!(" for \"{c}\""));
            return ok(format!("No events between {} and {}{pour}.", fmt_temps(from, fz), fmt_temps(to.min(t), fz)));
        }
        let mut l = Vec::new();
        for r in &rows {
            let detail = txt(&r[6]).filter(|d| !d.is_empty()).map_or(String::new(), |d| format!("  {d}"));
            l.push(format!("{}  {} {} {} @ {}{detail}", self.ft(f(&r[0]).unwrap_or(0.0) as i64), pad_end(&t_s(&r[5]), 7), pad_end(&t_s(&r[4]), 13), txt(&r[3]).unwrap_or("?"), host_nom(&db, &t_s(&r[1]), &r[2])?));
        }
        ok(format!("{} event(s), newest first:\n{}", rows.len(), l.join("\n")))
    }

    fn stats(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let hours = a.num("window_hours").unwrap_or(1.0);
        let from = self.t() - hours * H;
        let mut w = vec!["ts >= ?".to_string()];
        let mut args = vec![Val::Real(from)];
        if let Some(c) = a.str_("container_name").filter(|c| !c.is_empty()) {
            w.push("container_name LIKE ?".into());
            args.push(p_t(&format!("%{c}%")));
        }
        if let Some(h) = a.str_("host_name").filter(|h| !h.is_empty()) {
            let hs = host_ids_par_nom(&db, h)?;
            w.push(format!("host IN ({})", marques(hs.len())));
            args.extend(hs.iter().map(|i| p_t(i)));
        }
        let tri = a.str_("sort_by").unwrap_or("cpu");
        let ordre = match tri {
            "memory" => "mem_avg",
            "network" => "net",
            "disk" => "disk",
            _ => "cpu_avg",
        };
        args.push(Val::Int(a.entier("limit")));
        let rows = db.requete(
            &format!(
                "SELECT instance_id, host, container_name AS name,
             sum(cpu_avg*samples)/sum(samples) AS cpu_avg, max(cpu_max) AS cpu_max,
             sum(mem_avg*samples)/sum(samples) AS mem_avg, max(mem_max) AS mem_max,
             sum(mem_pct_avg*samples)/sum(samples) AS pct_avg, max(mem_pct_max) AS pct_max,
             avg(net_rx_bps)+avg(net_tx_bps) AS net, avg(disk_r_bps)+avg(disk_w_bps) AS disk, count(*) AS buckets
           FROM metrics WHERE {}
           GROUP BY instance_id, host, container_name ORDER BY {ordre} DESC LIMIT ?",
                w.join(" AND ")
            ),
            &args,
        )?;
        let h = jsjson::nombre(hours);
        if rows.is_empty() {
            return ok(format!("No metrics in the last {h} h. The collector may have just started."));
        }
        let mut l = Vec::new();
        for r in &rows {
            l.push(format!(
                "{} @ {} — CPU avg {} peak {} · mem avg {} ({}) peak {} ({}) · net {}/s · disk {}/s",
                js(&r[2]),
                host_nom(&db, &t_s(&r[0]), &r[1])?,
                pct(f(&r[3])),
                pct(f(&r[4])),
                fmt_bytes(f(&r[5])),
                pct(f(&r[7])),
                fmt_bytes(f(&r[6])),
                pct(f(&r[8])),
                fmt_bytes(f(&r[9])),
                fmt_bytes(f(&r[10]))
            ));
        }
        ok(format!("Last {h} h, ranked by {tri} (CPU % is of one core; memory % is of the container limit or host memory):\n{}", l.join("\n")))
    }

    fn timeseries(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let c = match self.un(&db, a.str_("container_name").unwrap_or(""), a.str_("host_name"), None)? {
            Ok(c) => c,
            Err(m) => return echec(m),
        };
        let hours = a.num("window_hours").unwrap_or(6.0);
        let points = a.num("points").unwrap_or(40.0);
        let from = self.t() - hours * H;
        let step = ((hours * H) / points / 30_000.0).ceil().max(1.0) * 30_000.0;
        let step = step.max(30_000.0);
        let rows = db.requete(
            "SELECT CAST(ts / ? AS INTEGER) * ? AS b, avg(cpu_avg) cpu, max(cpu_max) cpu_pk, avg(mem_avg) mem, max(mem_max) mem_pk, avg(mem_pct_avg) pct
           FROM metrics WHERE instance_id=? AND host=? AND container_name=? AND ts >= ? GROUP BY b ORDER BY b",
            &[Val::Real(step), Val::Real(step), p_t(&c.instance), p_t(&c.host), p_t(&c.name), Val::Real(from)],
        )?;
        let h = jsjson::nombre(hours);
        if rows.is_empty() {
            return ok(format!("No metrics for {} in the last {h} h.", c.name));
        }
        let mut l = Vec::new();
        for r in &rows {
            l.push(format!(
                "{}  {} {}  {}  {}  {}",
                self.ft(f(&r[0]).unwrap_or(0.0) as i64),
                super::fmt::pad_start(&pct(f(&r[1])), 7),
                super::fmt::pad_start(&pct(f(&r[2])), 8),
                super::fmt::pad_start(&fmt_bytes(f(&r[3])), 9),
                super::fmt::pad_start(&fmt_bytes(f(&r[4])), 9),
                pct(f(&r[5]))
            ));
        }
        ok(format!(
            "{} @ {}, {} points, step {} min:\ntime                 cpu_avg cpu_peak  mem_avg    mem_peak   mem%\n{}",
            c.name,
            host_nom_s(&db, &c.instance, &c.host)?,
            rows.len(),
            jsjson::nombre((step / 60_000.0).round()),
            l.join("\n")
        ))
    }

    fn alertes(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let t = self.t();
        let rows = Alerts::new(&db, Default::default()).list(
            self.pt(a.str_("after")).unwrap_or(t - 168.0 * H),
            self.pt(a.str_("before")).unwrap_or(t + 60_000.0),
            a.str_("source").filter(|s| !s.is_empty()),
            a.str_("level").filter(|s| !s.is_empty()),
            a.str_("status").filter(|s| !s.is_empty()),
            a.entier("limit"),
        )?;
        if rows.is_empty() {
            return ok("No alerts in this window.");
        }
        let mut l = Vec::new();
        for r in &rows {
            let st = if r.status == "suppressed" { format!("suppressed ({})", r.suppressed_reason.as_deref().unwrap_or("held back")) } else { r.status.clone() };
            let absorbe = if r.status == "sent" && r.absorbed != 0 { format!(" · follow-up batches absorbed: {}", r.absorbed) } else { String::new() };
            let resume = r.summary.as_deref().filter(|s| !s.is_empty()).map_or(String::new(), |s| format!("\n  {s}"));
            l.push(format!(
                "[alert #{}] {} · {} · {} · {}\n  {}\n  Status: {st}{absorbe} · events: {}\n  Container: {}{resume}",
                r.id,
                self.ft(r.ts),
                r.level,
                r.kind,
                r.source,
                r.title.as_deref().unwrap_or(""),
                r.event_count,
                r.container_name.as_deref().unwrap_or("-")
            ));
        }
        ok(l.join("\n\n"))
    }

    fn constats(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let statut = a.str_("status").unwrap_or("all");
        let mut w: Vec<String> = Vec::new();
        if statut == "unresolved" {
            w.push("status IN ('open','ongoing')".into());
        } else if statut != "all" {
            w.push(format!("status = '{statut}'"));
        }
        if !a.bool_("include_ignored") {
            w.push("ignored = 0".into());
        }
        let clause = if w.is_empty() { String::new() } else { format!("WHERE {}", w.join(" AND ")) };
        let rows = db.requete(&format!("SELECT id,created,updated,last_seen,resolved_at,severity,status,containers,headline,why,fix,ignored FROM findings {clause} ORDER BY (status='resolved'), updated DESC LIMIT ?"), &[Val::Int(a.entier("limit"))])?;
        if rows.is_empty() {
            return ok(format!("No findings. The log review has nothing open.{}", if self.m.r.llm { "" } else { " (No LLM configured: LLM_BASE_URL is unset, so the review does not run.)" }));
        }
        let t = self.t();
        let num = |k: &str| -> Result<f64, String> {
            Ok(match kv_get(&db, k)? {
                None => 0.0,
                Some(s) => {
                    let s = s.trim();
                    if s.is_empty() {
                        0.0
                    } else {
                        s.parse::<f64>().unwrap_or(f64::NAN)
                    }
                }
            })
        };
        let dernier_ok = num("review:last_ok")?;
        let derniere_erreur = kv_get(&db, "review:last_error")?.unwrap_or_default();
        let fige = !derniere_erreur.is_empty() && t - dernier_ok > 36.0 * H;
        let tete = if fige {
            format!(
                "⚠ The log review is FAILING (last complete review: {}; latest error: {}). Statuses below are frozen since then: \"ongoing\" means \"seen at the last complete review\", NOT \"still happening\". Recount the logs (search_logs) before acting.\n\n",
                if dernier_ok != 0.0 && !dernier_ok.is_nan() { fmt_temps(dernier_ok, &self.m.r.fuseau) } else { "never".to_string() },
                tranche16(&derniere_erreur, 240)
            )
        } else {
            String::new()
        };
        let mut l = Vec::new();
        for r in &rows {
            let fin = f(&r[4]).unwrap_or(t);
            let jours = ((fin - f(&r[1]).unwrap_or(0.0)) / 864e5).floor().max(0.0);
            let conteneurs = match jsjson::lire(&t_s(&r[7]))? {
                J::Arr(x) => x.iter().map(|e| if matches!(e, J::Null) { String::new() } else { e.en_chaine() }).collect::<Vec<_>>().join(", "),
                _ => return Err("JSON.parse(...).join is not a function".into()),
            };
            let pourquoi = if truthy(&r[9]) { format!("\n  Why it matters: {}", js(&r[9])) } else { String::new() };
            let correctif = if truthy(&r[10]) { format!("\n  Suggested fix: {}", js(&r[10])) } else { String::new() };
            l.push(format!(
                "[finding #{}] {} · {}{} · open {} day(s) · last seen {}\n  {}\n  Containers: {conteneurs}{pourquoi}{correctif}",
                js(&r[0]),
                js(&r[5]).to_uppercase(),
                js(&r[6]),
                if truthy(&r[11]) { " · ignored" } else { "" },
                jsjson::nombre(jours),
                fmt_temps(f(&r[3]).unwrap_or(f64::NAN), &self.m.r.fuseau),
                js(&r[8])
            ));
        }
        ok(format!("{tete}{}", l.join("\n\n")))
    }

    fn ignorer(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let id = a.num("finding_id").unwrap_or(0.0);
        let ignore = a.bool_("ignored");
        db.requete("UPDATE findings SET ignored=?, updated=? WHERE id=?", &[Val::Int(i64::from(ignore)), Val::Int(self.now), p_n(id)])?;
        if db.changes() > 0 {
            ok(format!("Finding #{} {}.", jsjson::nombre(id), if ignore { "ignored" } else { "restored" }))
        } else {
            echec(format!("No finding #{}.", jsjson::nombre(id)))
        }
    }

    fn mute(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let id = a.num("alert_id").unwrap_or(0.0);
        match Alerts::new(&db, Default::default()).mute(id as i64, self.now)? {
            Some((kind, cont, patterns)) => ok(format!("Muted alerts like #{}: {kind} on {}, patterns {patterns}.", jsjson::nombre(id), cont.as_deref().unwrap_or("any container"))),
            None => echec(format!("No alert #{}.", jsjson::nombre(id))),
        }
    }

    fn regles(&self) -> Result<Rep, String> {
        let db = self.db();
        let rows = db.requete("SELECT created,alert_id,container_name,kind,patterns FROM mute_rules WHERE active=1 ORDER BY created DESC", &[])?;
        if rows.is_empty() {
            return ok("No active mute rules.");
        }
        ok(rows.iter().map(|r| format!("from [alert #{}] · {} · {} on {} · patterns {}", js(&r[1]), self.ft(f(&r[0]).unwrap_or(0.0) as i64), js(&r[3]), txt(&r[2]).unwrap_or("any container"), js(&r[4]))).collect::<Vec<_>>().join("\n"))
    }

    fn demute(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let id = a.num("alert_id").unwrap_or(0.0);
        db.requete("UPDATE mute_rules SET active=0 WHERE alert_id=? AND active=1", &[p_n(id)])?;
        if db.changes() > 0 {
            ok(format!("Unmuted alerts like #{}.", jsjson::nombre(id)))
        } else {
            echec(format!("No active mute from alert #{}.", jsjson::nombre(id)))
        }
    }

    fn changements(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let heures = a.num("window_hours").unwrap_or(168.0);
        let from = self.t() - heures * H;
        let origine = |o: &Val| if txt(o) == Some("dozzle") { "made in Dozzle" } else { "made outside Dozzle" };
        if let Some(c) = a.str_("container_name").filter(|c| !c.is_empty()) {
            let motif = Val::Text(format!("%{c}%"));
            let rows = db.requete("SELECT ts,kind,origin,before,after,detail FROM changes WHERE ts >= ? AND container_name LIKE ? ORDER BY ts ASC", &[Val::Real(from), motif.clone()])?;
            let ev = db.requete("SELECT ts,name,level,detail,container_name FROM events WHERE ts >= ? AND container_name LIKE ? AND name IN ('start','die','health_status') ORDER BY ts ASC", &[Val::Real(from), motif])?;
            let mut lignes: Vec<(f64, String)> = Vec::new();
            for r in &rows {
                let o = if truthy(&r[2]) { format!(" ({})", origine(&r[2])) } else { String::new() };
                let corps = if truthy(&r[3]) { format!("{} → {}", js(&r[3]), js(&r[4])) } else { txt(&r[5]).unwrap_or("").to_string() };
                lignes.push((f(&r[0]).unwrap_or(0.0), format!("{}{o}: {corps}", js(&r[1]))));
            }
            for e in &ev {
                let d = if truthy(&e[3]) { format!(" {}", js(&e[3])) } else { String::new() };
                lignes.push((f(&e[0]).unwrap_or(0.0), format!("{}{d}", js(&e[1]))));
            }
            lignes.sort_by(|x, y| x.0.total_cmp(&y.0));
            if lignes.is_empty() {
                return ok(format!("Nothing recorded for \"{c}\" in the last {} h.", jsjson::nombre(heures)));
            }
            let plies = plier(lignes);
            return ok(format!("Timeline of {c}, oldest first:\n{}", plies.iter().map(|(ts, s)| format!("{}  {s}", self.ft(*ts as i64))).collect::<Vec<_>>().join("\n")));
        }
        let rows = db.requete("SELECT ts,container_name,instance_id,host,kind,origin,before,after FROM changes WHERE ts >= ? AND kind IN ('image','config') ORDER BY ts DESC LIMIT 200", &[Val::Real(from)])?;
        if rows.is_empty() {
            return ok(format!("No image or config change in the last {} h.", jsjson::nombre(heures)));
        }
        let mut l = Vec::new();
        for r in &rows {
            l.push(format!("{}  {} @ {} · {} ({}) {} → {}", self.ft(f(&r[0]).unwrap_or(0.0) as i64), js(&r[1]), host_nom(&db, &js(&r[2]), &r[3])?, js(&r[4]), origine(&r[5]), js(&r[6]), js(&r[7])));
        }
        ok(l.join("\n"))
    }

    // ───────────── Logs (MCP natif de Dozzle) ─────────────

    fn logs(&self, a: &Args) -> Result<Rep, String> {
        let t = self.t();
        let fz = &self.m.r.fuseau;
        let from = self.pt(a.str_("after")).unwrap_or(t - H);
        let to: Option<f64> = a.str_("before").filter(|b| !b.is_empty()).map(|b| self.pt(Some(b)).unwrap_or(f64::NAN));
        let (cibles, plafond) = {
            let db = self.db();
            let cibles: Vec<Cont> = if let Some(c) = a.str_("container_name").filter(|c| !c.is_empty()) {
                resoudre(&db, c, a.str_("host_name"), None)?
            } else {
                let hs = a.str_("host_name").filter(|h| !h.is_empty()).map(|h| host_ids_par_nom(&db, h)).transpose()?;
                db.requete(&format!("SELECT {COLS_C} FROM containers WHERE state='running' ORDER BY last_seen DESC"), &[])?.iter().map(|l| cont_de(l)).filter(|r| hs.as_ref().is_none_or(|h| h.contains(&r.host))).collect()
            };
            (cibles, a.entier("max_containers") as usize)
        };
        if cibles.is_empty() {
            return echec(format!("No container matches \"{}\".", a.str_("container_name").or(a.str_("host_name")).map_or("undefined".to_string(), str::to_string)));
        }
        let limite = a.entier("limit");
        let niveaux = a.liste("level").unwrap_or_default();
        let mut trouves: Vec<(f64, String)> = Vec::new();
        let mut erreurs: Vec<String> = Vec::new();
        let mut dz = self.dz();
        dz.amorcer_concurrent(cibles.iter().take(plafond).filter(|c| c.instance == self.m.r.instance && to.is_none_or(f64::is_finite)).count().min(8));
        for c in cibles.iter().take(plafond) {
            if c.instance != self.m.r.instance {
                continue;
            }
            match self.lignes_conteneur(&mut dz, c, from, to, a.str_("query").filter(|q| !q.is_empty()), &niveaux, limite) {
                Ok(l) => {
                    for (ts, niveau, msg) in l {
                        let quand = if ts.is_finite() { fmt_temps(ts, fz) } else { "-".to_string() };
                        trouves.push((ts, format!("{quand}  {} {}  {msg}", pad_end(&niveau, 7), c.name)));
                    }
                }
                Err(e) => erreurs.push(format!("{}: {}", c.name, tranche16(&e, 120))),
            }
        }
        drop(dz);
        trier_js(&mut trouves);
        let mut note = String::new();
        if cibles.len() > plafond {
            note.push_str(&format!("\n(searched {plafond} of {} containers; raise max_containers or pass container_name/host_name)", cibles.len()));
        }
        if !erreurs.is_empty() {
            note.push_str(&format!("\n(unreadable: {})", erreurs.iter().take(5).cloned().collect::<Vec<_>>().join("; ")));
        }
        if trouves.is_empty() {
            return ok(format!("No log line matched between {} and {}.{note}", fmt_temps(from, fz), fmt_temps(to.unwrap_or(t), fz)));
        }
        let n = trouves.len();
        let debut = n.saturating_sub(usize::try_from(limite).unwrap_or(0));
        ok(format!("{}{note}", trouves[debut..].iter().map(|x| x.1.clone()).collect::<Vec<_>>().join("\n")))
    }

    /// `containerLines` : les lignes d'un conteneur par l'outil natif (ts, niveau, message).
    #[allow(clippy::too_many_arguments)]
    fn lignes_conteneur(&self, dz: &mut Dozzle, c: &Cont, from: f64, to: Option<f64>, requete: Option<&str>, niveaux: &[String], limite: i64) -> Result<Vec<(f64, String, String)>, String> {
        lignes_conteneur(dz, &self.m.r.fuseau, c, Some(from), to, requete, niveaux, limite)
    }

    fn instances(&self) -> Result<Rep, String> {
        let v = match self.dz().version_texte() {
            Ok(v) => v,
            Err(_) => "unreachable".to_string(),
        };
        let db = self.db();
        let r = &self.m.r;
        let hotes = js(&db.requete("SELECT count(*) n FROM hosts WHERE instance_id=?", &[p_t(&r.instance)])?[0][0]);
        let conts = js(&db.requete("SELECT count(*) n FROM containers WHERE instance_id=? AND last_seen > ?", &[p_t(&r.instance), Val::Int(self.now - 86_400_000)])?[0][0]);
        ok(format!("{} · {} · {} · Dozzle {v} · {hotes} hosts · {conts} containers", r.instance, r.instance_nom, r.instance_url))
    }

    // ───────────── RPC (en direct) ─────────────

    fn maj_images(&self, a: &Args) -> Result<Rep, String> {
        let force = a.bool_("force");
        let q = if force { "?force=true" } else { "" };
        if let Some(nom) = a.str_("container_name").filter(|c| !c.is_empty()) {
            let c = {
                let db = self.db();
                match self.un(&db, nom, a.str_("host_name"), a.str_("instance_id"))? {
                    Ok(c) => c,
                    Err(m) => return echec(m),
                }
            };
            let chemin = format!("/api/hosts/{}/containers/{}/image/check{q}", encoder_composant(&c.host), encoder_composant(&c.id));
            let r = self.dz().json("GET", &chemin, None).map_err(|e| e.message)?;
            return ok(format!("{}: {}", c.name, r.map_or("undefined".to_string(), |j| jsjson::chaine(&j))));
        }
        self.instance(a.str_("instance_id"))?;
        let r = self.dz().json("GET", &format!("/api/image/check{q}"), None).map_err(|e| e.message)?;
        let Some(res) = r else { return Err("Cannot read properties of undefined (reading 'slice')".into()) };
        ok(resume_images(&res)?)
    }

    fn creer_regle(&self, a: &Args, kind: &str) -> Result<Rep, String> {
        if let Some(g) = self.garde_actions() {
            return g;
        }
        self.instance(a.str_("instance_id"))?;
        let r = &self.m.r;
        let mut dz = self.dz();
        let dispatcher = {
            let db = self.db();
            ensure(&db, r.webhook_secret.as_deref(), &mut dz, &r.instance, &r.webhook_base, &|_| {})?
        };
        let expr = a.str_("expression").unwrap_or("");
        let cont = a.str_("container_expression").unwrap_or("");
        let nom = match a.str_("name") {
            Some(n) => n.to_string(),
            None => tranche16(&format!("{kind} alert · {cont}"), 80),
        };
        let mut champs = vec![
            ("name".to_string(), J::Str(nom)),
            ("enabled".into(), J::Bool(true)),
            ("dispatcherId".into(), J::Num(dispatcher as f64)),
            ("containerExpression".into(), J::Str(cont.to_string())),
            ("logExpression".into(), J::Str(if kind == "log" { expr.to_string() } else { String::new() })),
        ];
        if kind == "metric" {
            champs.push(("metricExpression".into(), J::Str(expr.to_string())));
        }
        if kind == "event" {
            champs.push(("eventExpression".into(), J::Str(expr.to_string())));
        }
        if let Some(c) = a.num("cooldown") {
            champs.push(("cooldown".into(), J::Num(c)));
        }
        if let Some(c) = a.num("sample_window") {
            champs.push(("sampleWindow".into(), J::Num(c)));
        }
        let cree = dz.json("POST", "/api/notifications/rules", Some(&jsjson::chaine(&J::Obj(champs)))).map_err(|e| e.message)?;
        let (id, nom) = match &cree {
            Some(j) => (interpole(j.get("id")), interpole(j.get("name"))),
            None => return Err("Cannot read properties of undefined (reading 'id')".into()),
        };
        ok(format!("Created {kind} alert #{id} \"{nom}\" on {}, delivered to dozzle-reporting.", r.instance))
    }

    fn trouver(&self, a: &Args) -> Result<Rep, String> {
        let (hotes, conts) = {
            let mut dz = self.dz();
            let hotes = dz.hotes().map_err(|e| e.message)?;
            let conts = dz.liste_conteneurs().map_err(|e| e.message)?;
            (hotes, conts)
        };
        let nom_hote = |id: &str| hotes.iter().find(|h| interpole(h.get("id")) == id).map_or_else(|| id.to_string(), |h| interpole(h.get("name")));
        let mut out: Vec<String> = Vec::new();
        for c in &conts {
            let s = |k: &str| c.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let (id, nom, image, etat, sante, hote) = (s("id"), s("name"), s("image"), s("state"), s("health"), s("host"));
            if a.str_("name").filter(|x| !x.is_empty()).is_some_and(|x| !nom.contains(x)) {
                continue;
            }
            if a.str_("image").filter(|x| !x.is_empty()).is_some_and(|x| !image.contains(x)) {
                continue;
            }
            if a.str_("state").filter(|x| !x.is_empty()).is_some_and(|x| etat != x) {
                continue;
            }
            if a.str_("health").filter(|x| !x.is_empty()).is_some_and(|x| sante != x) {
                continue;
            }
            let hn = nom_hote(&hote);
            if a.str_("host_name").filter(|x| !x.is_empty()).is_some_and(|x| hn != x && hote != x) {
                continue;
            }
            let sante_aff = if sante.is_empty() { String::new() } else { format!("/{sante}") };
            out.push(format!("{}  {nom}  {image}  {etat}{sante_aff}  {hn}  started -", tranche16(&id, 12)));
        }
        if out.is_empty() {
            return ok("No container matches.");
        }
        let n = out.len();
        out.truncate(usize::try_from(a.entier("limit")).unwrap_or(0));
        ok(format!("{n} container(s):\n{}", out.join("\n")))
    }

    fn stats_vives(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let from = self.t() - 5.0 * 60_000.0;
        let hs = a.str_("host_name").filter(|h| !h.is_empty()).map(|h| host_ids_par_nom(&db, h)).transpose()?;
        let rows = db.requete(
            "SELECT m.instance_id, m.host, m.container_name name,
               (SELECT cpu_avg FROM metrics x WHERE x.instance_id=m.instance_id AND x.container_id=m.container_id ORDER BY ts DESC LIMIT 1) cpu_now,
               (SELECT mem_avg FROM metrics x WHERE x.instance_id=m.instance_id AND x.container_id=m.container_id ORDER BY ts DESC LIMIT 1) mem_now,
               max(m.cpu_max) cpu_pk, max(m.mem_max) mem_pk, sum((m.net_rx_bps+m.net_tx_bps)*m.samples) net5
             FROM metrics m WHERE m.ts >= ? GROUP BY m.instance_id, m.container_id ORDER BY cpu_now DESC",
            &[Val::Real(from)],
        )?;
        let rows: Vec<&Vec<Val>> = rows.iter().filter(|r| hs.as_ref().is_none_or(|h| txt(&r[1]).is_some_and(|x| h.iter().any(|y| y == x)))).collect();
        if rows.is_empty() {
            return ok("No stats in the last 5 minutes (collector starting or disconnected).");
        }
        let mut l = Vec::new();
        for r in rows.iter().take(usize::try_from(a.entier("limit")).unwrap_or(0)) {
            l.push(format!("{} @ {} — CPU {} (5 min peak {}) · mem {} (peak {}) · net 5 min {}", js(&r[2]), host_nom(&db, &t_s(&r[0]), &r[1])?, pct(f(&r[3])), pct(f(&r[5])), fmt_bytes(f(&r[4])), fmt_bytes(f(&r[6])), fmt_bytes(f(&r[7]))));
        }
        ok(l.join("\n"))
    }

    fn inspecter(&self, a: &Args) -> Result<Rep, String> {
        let c = {
            let db = self.db();
            match self.un(&db, a.str_("container_name").unwrap_or(""), a.str_("host_name"), None)? {
                Ok(c) => c,
                Err(m) => return echec(m),
            }
        };
        let chemin = format!("/api/hosts/{}/containers/{}/inspect", encoder_composant(&c.host), encoder_composant(&c.id));
        let r = self.dz().json("GET", &chemin, None).map_err(|e| e.message)?;
        let Some(j) = r else { return Err("Cannot read properties of undefined (reading 'slice')".into()) };
        ok(tranche16(&jsjson::indente(&j, 1), 60_000))
    }

    fn hotes(&self) -> Result<Rep, String> {
        let hotes = self.dz().hotes().map_err(|e| e.message)?;
        let mut out = Vec::new();
        for h in &hotes {
            let g = |k: &str| h.get(k);
            let defaut = |k: &str, d: &str| match g(k) {
                None | Some(J::Null) => d.to_string(),
                Some(x) => x.en_chaine(),
            };
            let memoire = match g("memTotal") {
                Some(J::Num(n)) => fmt_bytes(Some(*n)),
                _ => "-".into(),
            };
            let endpoint = g("endpoint").filter(|e| e.truthy()).map_or(String::new(), |e| format!(" {}", e.en_chaine()));
            let dispo = if matches!(g("available"), Some(J::Bool(false))) { "UNAVAILABLE" } else { "available" };
            out.push(format!("{} ({}) · {} CPU · {memoire} · Docker {} · {}{endpoint} · {dispo}", interpole(g("name")), interpole(g("id")), defaut("nCPU", "?"), defaut("dockerVersion", "?"), defaut("type", "")));
        }
        ok(out.join("\n"))
    }

    fn notifications(&self, a: &Args) -> Result<Rep, String> {
        self.instance(a.str_("instance_id"))?;
        let r = self.dz().json("GET", "/api/notifications/rules", None).map_err(|e| e.message)?;
        let regles = match r {
            Some(J::Arr(x)) => x,
            _ => return Err("Cannot read properties of undefined (reading 'length')".into()),
        };
        if regles.is_empty() {
            return ok("No alert rules.");
        }
        let mut out = Vec::new();
        for r in &regles {
            let disp = r.get("dispatcher").filter(|d| !matches!(d, J::Null));
            let dn = |k: &str| match disp.and_then(|d| d.get(k)) {
                None | Some(J::Null) => "?".to_string(),
                Some(x) => x.en_chaine(),
            };
            let opt = |k: &str, etiq: &str| r.get(k).filter(|v| v.truthy()).map_or(String::new(), |v| format!("\n  {etiq}: {}", v.en_chaine()));
            let dernier = match r.get("lastTriggeredAt") {
                None | Some(J::Null) => "never".to_string(),
                Some(x) => x.en_chaine(),
            };
            out.push(format!(
                "#{} {} {} → {} ({})\n  containers: {}{}{}{}\n  triggered {}× on {} container(s), last {dernier}",
                interpole(r.get("id")),
                if r.get("enabled").is_some_and(J::truthy) { "on " } else { "off" },
                interpole(r.get("name")),
                dn("name"),
                dn("type"),
                interpole(r.get("containerExpression")),
                opt("logExpression", "log"),
                opt("eventExpression", "event"),
                opt("metricExpression", "metric"),
                interpole(r.get("triggerCount")),
                interpole(r.get("triggeredContainers"))
            ));
        }
        ok(out.join("\n"))
    }

    fn agir(&self, a: &Args, action: &str) -> Result<Rep, String> {
        if let Some(g) = self.garde_actions() {
            return g;
        }
        let (c, hote) = {
            let db = self.db();
            let c = match self.un(&db, a.str_("container_name").unwrap_or(""), a.str_("host_name"), None)? {
                Ok(c) => c,
                Err(m) => return echec(m),
            };
            let h = host_nom_s(&db, &c.instance, &c.host)?;
            (c, h)
        };
        let chemin = format!("/api/hosts/{}/containers/{}/actions/{action}", encoder_composant(&c.host), encoder_composant(&c.id));
        let r = self.dz().requete("POST", &chemin, &[], None).map_err(|e| e.message)?;
        if !(200..300).contains(&r.code) {
            return Err(format!("{action} → {} {}", r.code, tranche16(&r.texte(), 300)));
        }
        ok(format!("{action} sent to {} on {hote}.", c.name))
    }

    fn retour(&self, a: &Args) -> Result<Rep, String> {
        let db = self.db();
        let nom = a.str_("container_name").unwrap_or("");
        let prev = db.requete("SELECT ts, before, after FROM changes WHERE container_name=? AND kind='image' ORDER BY ts DESC LIMIT 1", &[p_t(nom)])?;
        let suite = match prev.first() {
            Some(r) => format!(" Last recorded image change of {nom} at {}: {} → {}. Redeploy the previous image with your compose file.", self.ft(f(&r[0]).unwrap_or(0.0) as i64), js(&r[1]), js(&r[2])),
            None => format!(" No image change recorded for {nom}."),
        };
        echec(format!("Rollback is not exposed by Dozzle's local API, so this server cannot perform it.{suite}"))
    }

    fn mettre_a_jour(&self, a: &Args) -> Result<Rep, String> {
        if let Some(g) = self.garde_actions() {
            return g;
        }
        let (c, image) = {
            let db = self.db();
            let c = match self.un(&db, a.str_("container_name").unwrap_or(""), a.str_("host_name"), None)? {
                Ok(c) => c,
                Err(m) => return echec(m),
            };
            let image = db.requete("SELECT image FROM containers WHERE instance_id=? AND id=?", &[p_t(&c.instance), p_t(&c.id)])?.first().map_or(Val::Null, |l| l[0].clone());
            (c, image)
        };
        let chemin = format!("/api/hosts/{}/containers/{}/actions/update", encoder_composant(&c.host), encoder_composant(&c.id));
        let r = self.dz().requete("POST", &chemin, &[], None).map_err(|e| e.message)?;
        let t = r.texte();
        if !(200..300).contains(&r.code) {
            return Err(format!("update → {} {}", r.code, tranche16(&t, 300)));
        }
        let db = self.db();
        db.requete(
            "INSERT INTO changes(ts,instance_id,host,container_id,container_name,kind,origin,before,after,detail) VALUES(?,?,?,?,?,?,?,?,?,?)",
            &[Val::Int(self.now), p_t(&c.instance), p_t(&c.host), p_t(&c.id), p_t(&c.name), p_t("update-request"), p_t("dozzle"), image, Val::Null, p_t("update requested through dozzle-reporting")],
        )?;
        let fin = fin16(&t, 2000);
        ok(format!("Update of {}: {}", c.name, if fin.is_empty() { "done".to_string() } else { fin }))
    }
}

/// Lecture des journaux d'un conteneur par le MCP natif de Dozzle (`containerLines`), partagée avec l'interface (`logfetch`).
#[allow(clippy::too_many_arguments)]
pub fn lignes_conteneur(dz: &mut Dozzle, fuseau: &crate::tz::Fuseau, c: &Cont, from: Option<f64>, to: Option<f64>, requete: Option<&str>, niveaux: &[String], limite: i64) -> Result<Vec<(f64, String, String)>, String> {
    let mut args = vec![("host".to_string(), J::Str(c.host.clone())), ("container_id".into(), J::Str(c.id.clone())), ("limit".into(), J::Num(limite as f64))];
    if let Some(from) = from {
        args.push(("start".into(), J::Str(iso_ms(from).ok_or("Invalid time value")?)));
    }
    if let Some(t) = to {
        args.push(("end".into(), J::Str(iso_ms(t).ok_or("Invalid time value")?)));
    }
    if niveaux.len() == 1 {
        args.push(("level".into(), J::Str(niveaux[0].clone())));
    }
    let nom = if let Some(q) = requete {
        args.push(("query".into(), J::Str(q.to_string())));
        "search_container_logs"
    } else {
        "get_container_logs"
    };
    let texte = dz.outil_ordonne(nom, &jsjson::chaine(&J::Obj(args))).map_err(|e| e.message)?;
    let mut out = Vec::new();
    for l in texte.split('\n') {
        if !l.trim_start_matches(crate::auth::espace_js).starts_with('{') {
            continue;
        }
        let Ok(j) = jsjson::lire(l) else { continue };
        let niveau_brut = j.get("level");
        if !niveaux.is_empty() && !niveaux.contains(&jsjson::interpole(niveau_brut)) {
            continue;
        }
        let ts = match j.get("timestamp") {
            Some(x) if x.truthy() => {
                let s = x.en_chaine();
                crate::horloge::parse_iso(&s).or_else(|| super::fmt::date_parse(&s, fuseau)).map_or(f64::NAN, |v| v as f64)
            }
            _ => f64::NAN,
        };
        let niveau = match niveau_brut {
            None | Some(J::Null) => "unknown".to_string(),
            Some(x) => x.en_chaine(),
        };
        let msg = match j.get("message") {
            Some(J::Str(s)) => s.clone(),
            None => "undefined".to_string(),
            Some(x) => jsjson::chaine(x),
        };
        out.push((ts, niveau, msg));
    }
    Ok(out)
}

/// `s.slice(-n)` : les `n` dernières unités UTF-16.
fn fin16(s: &str, n: usize) -> String {
    let u: Vec<u16> = s.encode_utf16().collect();
    String::from_utf16_lossy(&u[u.len().saturating_sub(n)..])
}

/// `foldExits` : les « die » identiques consécutifs deviennent une ligne « (×N) ».
fn plier(lignes: Vec<(f64, String)>) -> Vec<(f64, String)> {
    let mut out: Vec<(f64, String, usize)> = Vec::new();
    for (ts, s) in lignes {
        if let Some(prev) = out.last_mut() {
            if s.starts_with("die") && sans_compteur(&prev.1) == s {
                prev.2 = if prev.2 == 0 { 2 } else { prev.2 + 1 };
                prev.1 = format!("{s} (×{})", prev.2);
                continue;
            }
        }
        out.push((ts, s, 0));
    }
    out.into_iter().map(|(a, b, _)| (a, b)).collect()
}

/// `s.replace(/ \(×\d+\)$/, "")`.
fn sans_compteur(s: &str) -> &str {
    if let Some(p) = s.rfind(" (×") {
        let reste = &s[p + " (×".len()..];
        if let Some(chiffres) = reste.strip_suffix(')') {
            if !chiffres.is_empty() && chiffres.bytes().all(|c| c.is_ascii_digit()) {
                return &s[..p];
            }
        }
    }
    s
}

/// `found.sort((x, y) => x.ts - y.ts)` : tri stable ; un NaN (ligne sans horodatage) rend le comparateur incohérent, V8 range alors par
/// insertion dichotomique (écart 27 : exact pour moins de 64 lignes, l'ordre au-delà n'est pas garanti).
fn trier_js(v: &mut Vec<(f64, String)>) {
    if !v.iter().any(|x| x.0.is_nan()) {
        v.sort_by(|x, y| x.0.total_cmp(&y.0));
        return;
    }
    let cmp = |a: f64, b: f64| -> f64 {
        let d = a - b;
        if d.is_nan() {
            0.0
        } else {
            d
        }
    };
    let mut sorti: Vec<(f64, String)> = Vec::with_capacity(v.len());
    for x in v.drain(..) {
        let (mut g, mut d) = (0usize, sorti.len());
        while g < d {
            let m = g + (d - g) / 2;
            if cmp(x.0, sorti[m].0) < 0.0 {
                d = m;
            } else {
                g = m + 1;
            }
        }
        sorti.insert(g, x);
    }
    *v = sorti;
}

/// `summarizeImageCheck`.
fn resume_images(res: &J) -> Result<String, String> {
    let J::Arr(liste) = res else { return Ok(tranche16(&jsjson::chaine(res), 20_000)) };
    let mut par: Vec<(String, Vec<String>)> = Vec::new();
    for r in liste {
        if matches!(r, J::Null) {
            return Err("Cannot read properties of null (reading 'status')".into());
        }
        let g = |k: &str| r.get(k).filter(|v| !matches!(v, J::Null));
        let statut = match g("status") {
            Some(x) => x.en_chaine(),
            None => {
                if r.get("hasUpdate").is_some_and(J::truthy) {
                    "update-available".to_string()
                } else {
                    "unknown".to_string()
                }
            }
        };
        let nom = g("name").or_else(|| g("containerName")).or_else(|| g("id")).map_or("?".to_string(), J::en_chaine);
        match par.iter_mut().find(|(s, _)| *s == statut) {
            Some(e) => e.1.push(nom),
            None => par.push((statut, vec![nom])),
        }
    }
    Ok(par.iter().map(|(s, ns)| format!("{s} ({}): {}{}", ns.len(), ns.iter().take(50).cloned().collect::<Vec<_>>().join(", "), if ns.len() > 50 { "…" } else { "" })).collect::<Vec<_>>().join("\n"))
}

#[allow(dead_code)]
fn _types(_: ErrDozzle) {}
