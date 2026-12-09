//! Index des logs (port de `src/store/logindex.ts`, partie requêtes de la page Logs) — U0.
//! Les constats (`findingGroups`, `findingEvidence`, `findingContext`) viennent avec les pages (U5).

use super::{Db, Val};

/// 15 minutes : le graphique fusionne ces seaux dans ses barres.
pub const LOG_BUCKET_MS: i64 = 900_000;
const LEVELS: [&str; 5] = ["debug", "info", "log", "warn", "error"];

pub fn bucket_level(level: &str) -> &'static str {
    // JS `toLowerCase` : minuscules Unicode complètes ; les noms comparés sont ASCII.
    match level.to_lowercase().as_str() {
        "error" | "err" | "fatal" => "error",
        "warn" | "warning" => "warn",
        "info" => "info",
        "debug" | "trace" => "debug",
        _ => "log",
    }
}

pub struct StoredLine {
    pub instance_id: String,
    pub host: String,
    pub container_id: String,
    pub container_name: String,
    pub ts: i64,
    pub level: String,
    pub message: String,
}

#[derive(Default)]
pub struct LogQuery {
    pub container: Option<String>,
    pub levels: Vec<String>,
    pub text: Option<String>,
    pub from: Option<i64>,
    pub to: Option<i64>,
    pub now: i64,
    pub limit: i64,
}

#[derive(Debug, PartialEq)]
pub struct LogRow {
    pub ts: i64,
    pub level: String,
    pub container: String,
    pub message: String,
}

#[derive(Debug, PartialEq)]
pub struct LogQueryResult {
    pub rows: Vec<LogRow>,
    pub total: i64,
    pub from: i64,
    pub to: i64,
    pub bars: Vec<Vec<i64>>,
}

/// `String.prototype.slice(0, n)` : n unités UTF-16, pas n points de code. Une paire de substitution coupée
/// en deux donne U+FFFD (JS garde un substitut seul, que node:sqlite écrit en U+FFFD à l'encodage UTF-8).
fn slice_utf16(s: &str, n: usize) -> String {
    if s.encode_utf16().count() <= n {
        return s.to_string();
    }
    let u: Vec<u16> = s.encode_utf16().take(n).collect();
    String::from_utf16_lossy(&u)
}

/// Insère, ignore les doublons exacts, ajoute 1 au seau de volume par ligne nouvelle.
pub fn insert_lines(db: &Db, lines: &[StoredLine]) -> Result<i64, String> {
    let mut n = 0;
    db.exec("BEGIN")?;
    let r = (|| -> Result<(), String> {
        for l in lines {
            if l.ts == 0 || l.message.is_empty() {
                continue;
            }
            let level = bucket_level(&l.level);
            let message = slice_utf16(&l.message, 500);
            db.requete(
                "INSERT OR IGNORE INTO log_lines(ts,instance_id,host,container_id,container_name,level,message) VALUES(?,?,?,?,?,?,?)",
                &[
                    Val::Int(l.ts),
                    Val::Text(l.instance_id.clone()),
                    Val::Text(l.host.clone()),
                    Val::Text(l.container_id.clone()),
                    Val::Text(l.container_name.clone()),
                    Val::Text(level.into()),
                    Val::Text(message),
                ],
            )?;
            if db.changes() == 0 {
                continue;
            }
            db.requete(
                "INSERT INTO log_volume(bucket,container_name,level,n) VALUES(?,?,?,1) ON CONFLICT(bucket,container_name,level) DO UPDATE SET n=n+1",
                &[Val::Int(l.ts.div_euclid(LOG_BUCKET_MS) * LOG_BUCKET_MS), Val::Text(l.container_name.clone()), Val::Text(level.into())],
            )?;
            n += 1;
        }
        Ok(())
    })();
    match r {
        Ok(()) => db.exec("COMMIT").map(|()| n),
        Err(e) => {
            let _ = db.exec("ROLLBACK");
            Err(e)
        }
    }
}

pub fn set_cursor(db: &Db, instance: &str, id: &str, ts: i64) -> Result<(), String> {
    db.requete(
        "INSERT INTO log_cursor(instance_id,container_id,ts) VALUES(?,?,?) ON CONFLICT(instance_id,container_id) DO UPDATE SET ts=excluded.ts",
        &[Val::Text(instance.into()), Val::Text(id.into()), Val::Int(ts)],
    )
    .map(|_| ())
}

/// Fusionne les comptes de 15 min en `n` barres d'affichage.
pub fn bars_from_volume(rows: &[(i64, String, i64)], from: i64, to: i64, n: usize) -> Vec<Vec<i64>> {
    let span = (to - from).max(1);
    let mut bars = vec![vec![0_i64; 5]; n];
    let n_i = i64::try_from(n).unwrap_or(48);
    for (bucket, level, count) in rows {
        // JS : Math.floor(((bucket-from)/span)*n) en flottant.
        let f = (((*bucket - from) as f64 / span as f64) * n_i as f64).floor();
        let i = if f < 0.0 { 0 } else { (f as usize).min(n - 1) };
        let li = LEVELS.iter().position(|l| *l == bucket_level(level)).unwrap_or(2);
        bars[i][li] += count;
    }
    bars
}

fn like(text: &str) -> String {
    let mut o = String::from("%");
    for c in text.chars() {
        if matches!(c, '\\' | '%' | '_') {
            o.push('\\');
        }
        o.push(c);
    }
    o.push('%');
    o
}

fn grouper(db: &Db, sql: &str, args: &[Val]) -> Result<Vec<(i64, String, i64)>, String> {
    Ok(db
        .requete(sql, args)?
        .into_iter()
        .map(|l| (l[0].entier().unwrap_or(0), l[1].texte().unwrap_or("").to_string(), l[2].entier().unwrap_or(0)))
        .collect())
}

fn latest(db: &Db, wh: &[String], args: &[Val], limit: i64) -> Result<Vec<LogRow>, String> {
    let mut a = args.to_vec();
    a.push(Val::Int(limit));
    let sql = format!("SELECT ts, level, container_name AS container, message FROM log_lines WHERE {} ORDER BY ts DESC LIMIT ?", wh.join(" AND "));
    Ok(db
        .requete(&sql, &a)?
        .into_iter()
        .map(|l| LogRow {
            ts: l[0].entier().unwrap_or(0),
            level: l[1].texte().unwrap_or("").into(),
            container: l[2].texte().unwrap_or("").into(),
            message: l[3].texte().unwrap_or("").into(),
        })
        .collect())
}

/// La page Logs : graphique et total viennent de `log_volume` ; une recherche texte compte `log_lines`.
pub fn query_logs(db: &Db, o: &LogQuery) -> Result<LogQueryResult, String> {
    let to = o.to.filter(|t| *t > 0).unwrap_or(o.now);
    let mut from = o.from.filter(|f| *f > 0).unwrap_or(0);
    if from == 0 {
        let m = db.requete("SELECT min(bucket) b FROM log_volume", &[])?;
        from = m.first().and_then(|l| l[0].entier()).unwrap_or(to - 14 * 86_400_000);
    }
    if from > to {
        from = to - 60_000;
    }
    let mut levels: Vec<&str> = Vec::new();
    for l in &o.levels {
        let b = bucket_level(l);
        if !levels.contains(&b) {
            levels.push(b);
        }
    }
    let range = |col: &str, wh: &mut Vec<String>, args: &mut Vec<Val>| {
        wh.push(format!("{col}>=?"));
        wh.push(format!("{col}<?"));
        args.push(Val::Int(from));
        args.push(Val::Int(to));
    };
    let filtres = |wh: &mut Vec<String>, args: &mut Vec<Val>| {
        if let Some(c) = o.container.as_deref().filter(|c| !c.is_empty()) {
            wh.push("container_name=?".into());
            args.push(Val::Text(c.into()));
        }
        if !levels.is_empty() {
            wh.push(format!("level IN ({})", vec!["?"; levels.len()].join(",")));
            args.extend(levels.iter().map(|l| Val::Text((*l).into())));
        }
    };
    let (mut wh, mut args) = (vec!["1=1".to_string()], Vec::new());
    if let Some(t) = o.text.as_deref().filter(|t| !t.is_empty()) {
        range("ts", &mut wh, &mut args);
        filtres(&mut wh, &mut args);
        wh.push("message LIKE ? ESCAPE '\\'".into());
        args.push(Val::Text(like(t)));
        let g = grouper(
            db,
            &format!("SELECT (ts / {LOG_BUCKET_MS}) * {LOG_BUCKET_MS} AS bucket, level, count(*) n FROM log_lines WHERE {} GROUP BY bucket, level", wh.join(" AND ")),
            &args,
        )?;
        let total = g.iter().map(|r| r.2).sum();
        return Ok(LogQueryResult { rows: latest(db, &wh, &args, o.limit)?, total, from, to, bars: bars_from_volume(&g, from, to, 48) });
    }
    range("bucket", &mut wh, &mut args);
    filtres(&mut wh, &mut args);
    let g = grouper(db, &format!("SELECT bucket, level, SUM(n) n FROM log_volume WHERE {} GROUP BY bucket, level", wh.join(" AND ")), &args)?;
    let total = g.iter().map(|r| r.2).sum();
    let (mut lw, mut la) = (Vec::new(), Vec::new());
    range("ts", &mut lw, &mut la);
    filtres(&mut lw, &mut la);
    Ok(LogQueryResult { rows: latest(db, &lw, &la, o.limit)?, total, from, to, bars: bars_from_volume(&g, from, to, 48) })
}
