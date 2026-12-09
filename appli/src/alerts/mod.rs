//! Webhook d'alertes et triage (port de `src/alerts.ts`) — U2.
//!
//! `describe`, `logPattern` et le triage en quatre étapes sont repris de l'ancien TS : même SQL, mêmes fenêtres (60 s, 6 h, ×4 si un
//! pouce bas existe, 6 par conteneur et par heure), mêmes messages. L'horloge est un PARAMÈTRE (`now`, en ms), jamais lue ici.
//! Oracle : `oracle/u2/` (l'ancien TS exécuté à horloge figée, deux passes identiques), comparé dans `tests.rs`.
//! Les expressions régulières de `logPattern` sont écrites à la main (aucune crate) : chacune suit l'algorithme de recul de
//! JavaScript, `\b` ASCII compris ; le détail de chaque forme est commenté devant sa fonction.

use crate::auth::espace_js;
use crate::jsjson::{self, chaine_ou_vide, interpole, J};
use crate::store::{Db, Val};

#[cfg(test)]
mod tests;

// ---- aides JavaScript

/// `s.slice(0, n)` : `n` unités UTF-16. Un substitut coupé en deux devient U+FFFD (écart 4).
pub fn tranche16(s: &str, n: usize) -> String {
    let mut u = 0;
    let mut o = String::new();
    for c in s.chars() {
        let l = c.len_utf16();
        if u + l > n {
            if u < n {
                o.push('\u{fffd}');
            }
            break;
        }
        u += l;
        o.push(c);
    }
    o
}

/// `s.trim()` de JavaScript (ni U+0085, mais U+FEFF).
pub fn rogne_js(s: &str) -> &str {
    s.trim_matches(espace_js)
}

// ---- logPattern

fn mot(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `\b` : frontière entre un caractère de mot ASCII et le reste.
fn borne(c: &[char], i: usize) -> bool {
    let avant = i > 0 && mot(c[i - 1]);
    let apres = i < c.len() && mot(c[i]);
    avant != apres
}

fn chiffre(c: &[char], i: usize) -> bool {
    c.get(i).is_some_and(char::is_ascii_digit)
}

fn hexa(c: &[char], i: usize) -> bool {
    c.get(i).is_some_and(char::is_ascii_hexdigit)
}

fn serie(c: &[char], i: usize, f: fn(&[char], usize) -> bool) -> usize {
    let mut n = 0;
    while f(c, i + n) {
        n += 1;
    }
    n
}

fn remplacer(c: &[char], jeton: &str, f: fn(&[char], usize) -> Option<usize>) -> Vec<char> {
    let mut o = Vec::with_capacity(c.len());
    let mut i = 0;
    while i < c.len() {
        match f(c, i) {
            Some(e) if e > i => {
                o.extend(jeton.chars());
                i = e;
            }
            _ => {
                o.push(c[i]);
                i += 1;
            }
        }
    }
    o
}

/// `\b[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}\b` (insensible à la casse, ASCII).
fn uuid(c: &[char], i: usize) -> Option<usize> {
    if !borne(c, i) || i + 36 > c.len() {
        return None;
    }
    for k in 0..36 {
        let ok = if matches!(k, 8 | 13 | 18 | 23) { c[i + k] == '-' } else { hexa(c, i + k) };
        if !ok {
            return None;
        }
    }
    borne(c, i + 36).then_some(i + 36)
}

/// `\b(?:\d{1,3}\.){3}\d{1,3}(?::\d+)?\b`. Chaque suite de chiffres est prise en entier : une suite de 4 chiffres ne peut pas
/// être découpée (le caractère suivant serait un chiffre, ni `.` ni frontière), donc le recul ne change rien.
fn ip(c: &[char], i: usize) -> Option<usize> {
    if !borne(c, i) || !chiffre(c, i) {
        return None;
    }
    let mut p = i;
    for _ in 0..3 {
        let d = serie(c, p, chiffre);
        if d == 0 || d > 3 || c.get(p + d) != Some(&'.') {
            return None;
        }
        p += d + 1;
    }
    let d = serie(c, p, chiffre);
    if d == 0 || d > 3 {
        return None;
    }
    p += d;
    if c.get(p) == Some(&':') {
        let pd = serie(c, p + 1, chiffre);
        if pd > 0 && borne(c, p + 1 + pd) {
            return Some(p + 1 + pd);
        }
    }
    borne(c, p).then_some(p)
}

/// Fuseau `Z` ou `[+-]\d{2}:?\d{2}` à partir de `p` ; rend la fin.
fn fuseau(c: &[char], p: usize) -> Option<usize> {
    match c.get(p)? {
        'Z' => Some(p + 1),
        '+' | '-' => {
            if !(chiffre(c, p + 1) && chiffre(c, p + 2)) {
                return None;
            }
            let q = p + 3;
            let q = if c.get(q) == Some(&':') { q + 1 } else { q };
            (chiffre(c, q) && chiffre(c, q + 1)).then_some(q + 2)
        }
        _ => None,
    }
}

/// `\b\d{4}-\d{2}-\d{2}[T ][\d:.]+(?:Z|[+-]\d{2}:?\d{2})?\b` : `[\d:.]+` est gourmand puis recule d'un caractère à la fois ;
/// à chaque recul on essaie d'abord le fuseau (possible seulement tout au bout de la suite, ces trois caractères n'en font pas
/// partie), puis rien, avec une frontière `\b` exigée à chaque fois.
fn horodatage(c: &[char], i: usize) -> Option<usize> {
    if !borne(c, i) || i + 11 > c.len() {
        return None;
    }
    let dates = (0..4).all(|k| chiffre(c, i + k)) && c[i + 4] == '-' && (5..7).all(|k| chiffre(c, i + k)) && c[i + 7] == '-' && (8..10).all(|k| chiffre(c, i + k));
    if !dates || !matches!(c[i + 10], 'T' | ' ') {
        return None;
    }
    let debut = i + 11;
    let mut fin = debut;
    while fin < c.len() && (c[fin].is_ascii_digit() || c[fin] == ':' || c[fin] == '.') {
        fin += 1;
    }
    for k in (debut + 1..=fin).rev() {
        if let Some(e) = fuseau(c, k) {
            if borne(c, e) {
                return Some(e);
            }
        }
        if borne(c, k) {
            return Some(k);
        }
    }
    None
}

/// `\b[0-9a-f]{12,64}\b` : seule une suite maximale de 12 à 64 chiffres hexadécimaux, bornée des deux côtés, convient.
fn hexadecimal(c: &[char], i: usize) -> Option<usize> {
    if !borne(c, i) || !hexa(c, i) {
        return None;
    }
    let l = serie(c, i, hexa);
    ((12..=64).contains(&l) && borne(c, i + l)).then_some(i + l)
}

/// `\b\d+(?:\.\d+)?\b`.
fn entier_ou_decimal(c: &[char], i: usize) -> Option<usize> {
    if !borne(c, i) || !chiffre(c, i) {
        return None;
    }
    let e = i + serie(c, i, chiffre);
    if c.get(e) == Some(&'.') {
        let fd = serie(c, e + 1, chiffre);
        if fd > 0 && borne(c, e + 1 + fd) {
            return Some(e + 1 + fd);
        }
    }
    borne(c, e).then_some(e)
}

/// Remplace les parties variables d'une ligne de log pour que les répétitions d'un problème partagent un motif.
pub fn log_pattern(msg: &str) -> String {
    let mut c: Vec<char> = msg.chars().collect();
    c = remplacer(&c, "<uuid>", uuid);
    c = remplacer(&c, "<ip>", ip);
    c = remplacer(&c, "<time>", horodatage);
    c = remplacer(&c, "<hex>", hexadecimal);
    c = remplacer(&c, "<n>", entier_ou_decimal);
    // `.replace(/\s+/g, " ")` puis `.trim()` puis `.slice(0, 300)`.
    let mut o = String::new();
    let mut dans = false;
    for ch in c {
        if espace_js(ch) {
            if !dans {
                o.push(' ');
            }
            dans = true;
        } else {
            o.push(ch);
            dans = false;
        }
    }
    tranche16(rogne_js(&o), 300)
}

// ---- describe

pub struct Description {
    pub kind: String,
    pub level: String,
    pub pattern: String,
    pub title: String,
    pub sample: String,
}

/// `messageText` : chaîne telle quelle ; objet → `msg ?? message ?? error ?? JSON.stringify` ; le reste → `String(m ?? "")`.
fn texte_du_message(m: Option<&J>) -> String {
    match m {
        Some(o @ (J::Obj(_) | J::Arr(_))) => {
            for k in ["msg", "message", "error"] {
                match o.get(k) {
                    None | Some(J::Null) => {}
                    Some(x) => return x.en_chaine(),
                }
            }
            jsjson::chaine(o)
        }
        autre => chaine_ou_vide(autre),
    }
}

fn nom_du_conteneur(n: &J) -> Result<String, String> {
    n.get("container").and_then(|c| c.get("name")).map(J::en_chaine).ok_or_else(|| "notification sans container.name".to_string())
}

pub fn describe(n: &J) -> Result<Description, String> {
    if !matches!(n, J::Obj(_)) {
        return Err("notification : objet attendu".into());
    }
    let c = nom_du_conteneur(n)?;
    let type_ = n.get("type");
    let est = |t: &str| type_.and_then(J::as_str) == Some(t);
    let truthy = |k: &str| n.get(k).is_some_and(J::truthy);
    if est("log") && truthy("log") {
        let log = n.get("log");
        let texte = texte_du_message(log.and_then(|l| l.get("message")));
        let lvl = log.and_then(|l| l.get("level")).and_then(J::as_str);
        let level = if matches!(lvl, Some("fatal" | "error")) {
            "error"
        } else if lvl == Some("warn") {
            "warning"
        } else {
            "info"
        };
        return Ok(Description { kind: "log".into(), level: level.into(), pattern: log_pattern(&texte), title: format!("{c}: {}", tranche16(&texte, 140)), sample: tranche16(&texte, 2000) });
    }
    if est("event") && truthy("event") {
        let ev = n.get("event").unwrap_or(&J::Null);
        let attr = ev.get("attributes").filter(|a| !matches!(a, J::Null));
        let code = attr.and_then(|a| a.get("exitCode")).filter(|x| !matches!(x, J::Null));
        let health = attr.and_then(|a| a.get("healthStatus")).filter(|x| !matches!(x, J::Null));
        let nom = ev.get("name");
        let nom_est = |t: &str| nom.and_then(J::as_str) == Some(t);
        let what = if nom_est("die") {
            format!("exited with code {}", code.map_or("?".to_string(), J::en_chaine))
        } else if nom_est("oom") {
            "was killed: out of memory".to_string()
        } else if let Some(h) = health.filter(|h| h.truthy()) {
            format!("became {}", h.en_chaine())
        } else {
            interpole(nom)
        };
        let code_zero = code.and_then(J::as_str) == Some("0");
        let level = if nom_est("oom") || (nom_est("die") && !code_zero) { "error" } else { "warning" };
        let motif = code.or(health).map_or(String::new(), J::en_chaine);
        return Ok(Description { kind: "event".into(), level: level.into(), pattern: format!("{}:{motif}", interpole(nom)), title: format!("{c} {what}"), sample: jsjson::chaine(ev) });
    }
    if est("metric") && truthy("stat") {
        let s = n.get("stat").unwrap_or(&J::Null);
        let plein = match s.get("mounts") {
            None | Some(J::Null) => None,
            Some(J::Arr(a)) => a.iter().find(|m| matches!(m.get("usedPercent"), Some(J::Num(p)) if *p >= 85.0)),
            Some(_) => return Err("mounts.find is not a function".into()),
        };
        let pct = |k: &str| match s.get(k) {
            Some(J::Num(x)) => Ok(jsjson::a_zero_decimale(*x)),
            _ => Err(format!("stat.{k}.toFixed is not a function")),
        };
        let title = match plein {
            Some(m) => {
                let p = match m.get("usedPercent") {
                    Some(J::Num(x)) => jsjson::a_zero_decimale(*x),
                    _ => String::new(),
                };
                format!("{c}: volume {} {p}% full", interpole(m.get("destination")))
            }
            None => format!("{c}: CPU {}% · memory {}%", pct("cpu")?, pct("memory")?),
        };
        let expr = n.get("subscription").ok_or("notification sans subscription")?.get("metricExpression");
        return Ok(Description { kind: "metric".into(), level: "warning".into(), pattern: format!("metric:{}", chaine_ou_vide(expr)), title, sample: jsjson::chaine(s) });
    }
    let kind = interpole(type_);
    let detail = match n.get("detail") {
        None | Some(J::Null) => interpole(type_),
        Some(d) => d.en_chaine(),
    };
    Ok(Description { kind: kind.clone(), level: "info".into(), pattern: kind, title: format!("{c}: {detail}"), sample: tranche16(&jsjson::chaine(n), 2000) })
}

// ---- stockage

pub const COLS: &str = "id,ts,last_ts,instance_id,source,kind,level,container_name,host,fingerprint,title,summary,status,suppressed_reason,parent_id,absorbed,event_count,sample,rating";

#[derive(Debug, Clone, PartialEq)]
pub struct AlertRow {
    pub id: i64,
    pub ts: i64,
    pub last_ts: i64,
    pub instance_id: String,
    pub source: String,
    pub kind: String,
    pub level: String,
    pub container_name: Option<String>,
    pub host: Option<String>,
    pub fingerprint: String,
    pub title: Option<String>,
    pub summary: Option<String>,
    pub status: String,
    pub suppressed_reason: Option<String>,
    pub parent_id: Option<i64>,
    pub absorbed: i64,
    pub event_count: i64,
    pub sample: Option<String>,
    pub rating: i64,
}

fn ent(v: &Val) -> i64 {
    v.entier().unwrap_or(0)
}
fn txt(v: &Val) -> String {
    v.texte().unwrap_or("").to_string()
}
fn txt_opt(v: &Val) -> Option<String> {
    v.texte().map(str::to_string)
}

impl AlertRow {
    pub fn depuis(l: &[Val]) -> Result<AlertRow, String> {
        if l.len() != 19 {
            return Err(format!("ligne d'alerte de {} colonnes, 19 attendues", l.len()));
        }
        Ok(AlertRow {
            id: ent(&l[0]),
            ts: ent(&l[1]),
            last_ts: ent(&l[2]),
            instance_id: txt(&l[3]),
            source: txt(&l[4]),
            kind: txt(&l[5]),
            level: txt(&l[6]),
            container_name: txt_opt(&l[7]),
            host: txt_opt(&l[8]),
            fingerprint: txt(&l[9]),
            title: txt_opt(&l[10]),
            summary: txt_opt(&l[11]),
            status: txt(&l[12]),
            suppressed_reason: txt_opt(&l[13]),
            parent_id: l[14].entier(),
            absorbed: ent(&l[15]),
            event_count: ent(&l[16]),
            sample: txt_opt(&l[17]),
            rating: ent(&l[18]),
        })
    }

    /// Même objet que la ligne `SELECT *` rendue par node:sqlite (comparé tel quel à l'oracle).
    pub fn en_json(&self) -> serde_json::Value {
        serde_json::json!({
            "id": self.id, "ts": self.ts, "last_ts": self.last_ts, "instance_id": self.instance_id, "source": self.source,
            "kind": self.kind, "level": self.level, "container_name": self.container_name, "host": self.host,
            "fingerprint": self.fingerprint, "title": self.title, "summary": self.summary, "status": self.status,
            "suppressed_reason": self.suppressed_reason, "parent_id": self.parent_id, "absorbed": self.absorbed,
            "event_count": self.event_count, "sample": self.sample, "rating": self.rating,
        })
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    /// Les notifications de même empreinte dans cette fenêtre fusionnent en une alerte.
    pub batch_ms: i64,
    /// Un nouveau lot dans cette fenêtre d'une alerte envoyée s'y absorbe au lieu de renotifier.
    pub incident_ms: i64,
    /// Au-delà, les alertes envoyées par conteneur et par heure sont retenues.
    pub max_per_hour: i64,
}

impl Default for Options {
    fn default() -> Options {
        Options { batch_ms: 60_000, incident_ms: 6 * 3_600_000, max_per_hour: 6 }
    }
}

fn t(s: &str) -> Val {
    Val::Text(s.into())
}
fn opt(s: &Option<String>) -> Val {
    s.as_ref().map_or(Val::Null, |x| Val::Text(x.clone()))
}

pub struct Alerts<'a> {
    db: &'a Db,
    o: Options,
}

impl<'a> Alerts<'a> {
    pub fn new(db: &'a Db, o: Options) -> Alerts<'a> {
        Alerts { db, o }
    }

    fn une(&self, sql: &str, p: &[Val]) -> Result<Option<AlertRow>, String> {
        self.db.requete(sql, p)?.first().map(|l| AlertRow::depuis(l)).transpose()
    }

    pub fn get(&self, id: i64) -> Result<Option<AlertRow>, String> {
        self.une(&format!("SELECT {COLS} FROM alerts WHERE id=?"), &[Val::Int(id)])
    }

    /// `list` du TS (outil `history_get_alerts`) : les plus récentes d'abord ; `source` est une sous-chaîne (`LIKE`).
    pub fn list(&self, de: f64, a: f64, source: Option<&str>, level: Option<&str>, status: Option<&str>, limite: i64) -> Result<Vec<AlertRow>, String> {
        let mut w = vec!["ts >= ?", "ts <= ?"];
        let mut p = vec![Val::Real(de), Val::Real(a)];
        if let Some(s) = source {
            w.push("source LIKE ?");
            p.push(Val::Text(format!("%{s}%")));
        }
        if let Some(l) = level {
            w.push("level = ?");
            p.push(Val::Text(l.to_string()));
        }
        if let Some(s) = status {
            w.push("status = ?");
            p.push(Val::Text(s.to_string()));
        }
        p.push(Val::Int(limite));
        self.db.requete(&format!("SELECT {COLS} FROM alerts WHERE {} ORDER BY ts DESC LIMIT ?", w.join(" AND ")), &p)?.iter().map(|l| AlertRow::depuis(l)).collect()
    }

    /// Enregistre une notification de Dozzle et la trie. Rend la ligne et `true` quand l'alerte part (`onSent` du TS).
    pub fn ingest(&self, instance: &str, n: &J, now: i64) -> Result<(AlertRow, bool), String> {
        let d = describe(n)?;
        let conteneur = n.get("container").ok_or("notification sans container")?;
        let nom = nom_du_conteneur(n)?;
        let sub = n.get("subscription").ok_or("notification sans subscription")?;
        let source = sub.get("name").and_then(J::as_str).ok_or("subscription.name absent")?.to_string();
        let host_id = conteneur.get("hostId").filter(|x| !matches!(x, J::Null));
        let host_name = conteneur.get("hostName").filter(|x| !matches!(x, J::Null));
        let fp = format!("{instance}|{}|{}|{nom}|{}|{}", interpole(sub.get("id")), chaine_ou_vide(host_id), d.kind, d.pattern);

        // 1. Même problème dans la fenêtre de lot → même alerte.
        let ouverte = self.une(&format!("SELECT {COLS} FROM alerts WHERE fingerprint=? AND last_ts >= ? AND status NOT IN ('resolved') ORDER BY id DESC LIMIT 1"), &[t(&fp), Val::Int(now - self.o.batch_ms)])?;
        if let Some(o) = ouverte {
            self.db.requete("UPDATE alerts SET last_ts=?, event_count=event_count+1 WHERE id=?", &[Val::Int(now), Val::Int(o.id)])?;
            let r = self.get(o.id)?.ok_or("alerte disparue")?;
            return Ok((r, false));
        }

        let host = host_name.or(host_id).map_or(Val::Null, |h| Val::Text(h.en_chaine()));
        let inserer = |statut: &str, raison: Option<&str>, parent: Option<i64>| -> Result<AlertRow, String> {
            self.db.requete(
                "INSERT INTO alerts(ts,last_ts,instance_id,source,kind,level,container_name,host,fingerprint,title,summary,status,suppressed_reason,parent_id,sample) VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
                &[Val::Int(now), Val::Int(now), t(instance), t(&source), t(&d.kind), t(&d.level), t(&nom), host.clone(), t(&fp), t(&d.title), Val::Null, t(statut), raison.map_or(Val::Null, t), parent.map_or(Val::Null, Val::Int), t(&d.sample)],
            )?;
            let id = self.db.requete("SELECT last_insert_rowid()", &[])?.first().and_then(|l| l.first()).map_or(0, ent);
            self.get(id)?.ok_or_else(|| "alerte insérée introuvable".to_string())
        };

        // 2. Sourdine ?
        if self.est_en_sourdine(&nom, &d.kind, &d.pattern)? {
            return Ok((inserer("muted", Some("mute rule"), None)?, false));
        }

        // 3. Une alerte envoyée du même problème est l'incident en cours → on s'y absorbe. Un pouce bas = fenêtre ×4.
        let bas = !self.db.requete("SELECT 1 FROM alerts WHERE fingerprint=? AND rating=-1 LIMIT 1", &[t(&fp)])?.is_empty();
        let fenetre = self.o.incident_ms * if bas { 4 } else { 1 };
        let precedente = self.une(&format!("SELECT {COLS} FROM alerts WHERE fingerprint=? AND status='sent' AND last_ts >= ? ORDER BY id DESC LIMIT 1"), &[t(&fp), Val::Int(now - fenetre)])?;
        if let Some(p) = precedente {
            self.db.requete("UPDATE alerts SET absorbed=absorbed+1, last_ts=? WHERE id=?", &[Val::Int(now), Val::Int(p.id)])?;
            return Ok((inserer("suppressed", Some("rolled into prior incident"), Some(p.id))?, false));
        }

        // 4. Trop de notifications pour ce conteneur dans l'heure → retenue.
        let recentes = self.db.requete("SELECT count(*) n FROM alerts WHERE container_name=? AND status='sent' AND ts >= ?", &[t(&nom), Val::Int(now - 3_600_000)])?.first().and_then(|l| l.first()).map_or(0, ent);
        if recentes >= self.o.max_per_hour {
            return Ok((inserer("suppressed", Some("held back"), None)?, false));
        }
        Ok((inserer("sent", None, None)?, true))
    }

    pub fn set_summary(&self, id: i64, titre: Option<&str>, resume: &str) -> Result<(), String> {
        self.db.requete("UPDATE alerts SET summary=?, title=coalesce(?, title) WHERE id=?", &[t(resume), titre.map_or(Val::Null, t), Val::Int(id)]).map(|_| ())
    }

    /// Sourdine d'une alerte : règle `mute_rules` + statut `muted`. `None` si l'alerte n'existe pas.
    pub fn mute(&self, id: i64, now: i64) -> Result<Option<(String, Option<String>, String)>, String> {
        let Some(a) = self.get(id)? else { return Ok(None) };
        let motif = a.fingerprint.split('|').skip(5).collect::<Vec<_>>().join("|");
        let patterns = jsjson::chaine(&J::Arr(vec![J::Str(motif)]));
        self.db.requete("INSERT INTO mute_rules(created,alert_id,container_name,kind,patterns,active) VALUES(?,?,?,?,?,1) ON CONFLICT(alert_id) DO UPDATE SET active=1", &[Val::Int(now), Val::Int(id), opt(&a.container_name), t(&a.kind), t(&patterns)])?;
        self.db.requete("UPDATE alerts SET status='muted' WHERE id=? AND status!='resolved'", &[Val::Int(id)])?;
        Ok(Some((a.kind, a.container_name, patterns)))
    }

    /// Pouce haut (1), bas (-1) ou effacé (0). Un pouce bas élargit la fenêtre d'incident de son motif.
    pub fn rate(&self, id: i64, note: i64) -> Result<bool, String> {
        if self.get(id)?.is_none() || ![-1, 0, 1].contains(&note) {
            return Ok(false);
        }
        self.db.requete("UPDATE alerts SET rating=? WHERE id=?", &[Val::Int(note), Val::Int(id)])?;
        Ok(true)
    }

    /// L'opérateur a marqué l'incident corrigé : il quitte l'Overview et n'absorbera plus de lots.
    pub fn resolve(&self, id: i64) -> Result<bool, String> {
        if self.get(id)?.is_none() {
            return Ok(false);
        }
        self.db.requete("UPDATE alerts SET status='resolved' WHERE id=?", &[Val::Int(id)])?;
        Ok(true)
    }

    /// Une sourdine de métrique couvre toutes les lectures du conteneur ; celles de log et d'événement comparent le motif.
    fn est_en_sourdine(&self, conteneur: &str, kind: &str, motif: &str) -> Result<bool, String> {
        let regles = self.db.requete("SELECT container_name, kind, patterns FROM mute_rules WHERE active=1 AND kind=? AND (container_name IS NULL OR container_name=?)", &[t(kind), t(conteneur)])?;
        for r in &regles {
            if kind == "metric" {
                return Ok(true);
            }
            let liste = match jsjson::lire(r.get(2).and_then(Val::texte).unwrap_or(""))? {
                J::Arr(a) => a,
                _ => return Err("mute_rules.patterns : tableau attendu".into()),
            };
            if liste.iter().any(|x| x.as_str() == Some(motif)) {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
