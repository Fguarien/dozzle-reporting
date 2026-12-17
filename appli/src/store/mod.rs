//! Stockage SQLite (port de `src/store/db.ts`) — U0. Moteur : amalgame SQLite 3.54.1 versionné (`appli/vendor`,
//! voie C de D1), lié statiquement par `build.rs`. Même fichier de base que l'appli TS (WAL) pour le rejeu sur copie.
//! Schéma : `appli/sql/schema.sql` (repris du TS) + migrations `addColumn` de `openDb` (findings.reopened,
//! alerts.rating, findings.rating), jouées dans le même ordre.
//!
//! Les seuls `unsafe` du dépôt sont ici : l'interface C de SQLite. Chaque bloc dit pourquoi il est sain.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::ptr;

#[repr(C)]
struct Sqlite3 {
    _p: [u8; 0],
}
#[repr(C)]
struct Stmt {
    _p: [u8; 0],
}

extern "C" {
    fn sqlite3_open_v2(f: *const c_char, db: *mut *mut Sqlite3, flags: c_int, vfs: *const c_char) -> c_int;
    fn sqlite3_close(db: *mut Sqlite3) -> c_int;
    fn sqlite3_errmsg(db: *mut Sqlite3) -> *const c_char;
    fn sqlite3_changes(db: *mut Sqlite3) -> c_int;
    fn sqlite3_busy_timeout(db: *mut Sqlite3, ms: c_int) -> c_int;
    fn sqlite3_prepare_v2(db: *mut Sqlite3, sql: *const c_char, n: c_int, st: *mut *mut Stmt, tail: *mut *const c_char) -> c_int;
    fn sqlite3_step(st: *mut Stmt) -> c_int;
    fn sqlite3_finalize(st: *mut Stmt) -> c_int;
    fn sqlite3_bind_null(st: *mut Stmt, i: c_int) -> c_int;
    fn sqlite3_bind_int64(st: *mut Stmt, i: c_int, v: i64) -> c_int;
    fn sqlite3_bind_double(st: *mut Stmt, i: c_int, v: f64) -> c_int;
    fn sqlite3_bind_text(st: *mut Stmt, i: c_int, p: *const c_char, n: c_int, d: isize) -> c_int;
    fn sqlite3_column_count(st: *mut Stmt) -> c_int;
    fn sqlite3_column_type(st: *mut Stmt, i: c_int) -> c_int;
    fn sqlite3_column_int64(st: *mut Stmt, i: c_int) -> i64;
    fn sqlite3_column_double(st: *mut Stmt, i: c_int) -> f64;
    fn sqlite3_column_text(st: *mut Stmt, i: c_int) -> *const u8;
    fn sqlite3_column_bytes(st: *mut Stmt, i: c_int) -> c_int;
    fn sqlite3_column_blob(st: *mut Stmt, i: c_int) -> *const c_void;
}

const SQLITE_ROW: c_int = 100;
const SQLITE_DONE: c_int = 101;
const OPEN_READWRITE_CREATE: c_int = 0x2 | 0x4; // SQLITE_OPEN_READWRITE | SQLITE_OPEN_CREATE
const TRANSIENT: isize = -1; // SQLITE_TRANSIENT : SQLite copie le texte

/// Valeur SQL (les cinq classes de stockage).
#[derive(Debug, Clone, PartialEq)]
pub enum Val {
    Null,
    Int(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Val {
    pub fn texte(&self) -> Option<&str> {
        if let Val::Text(s) = self {
            Some(s)
        } else {
            None
        }
    }
    pub fn entier(&self) -> Option<i64> {
        if let Val::Int(n) = self {
            Some(*n)
        } else {
            None
        }
    }
}

pub struct Db {
    raw: *mut Sqlite3,
}

// SAFETY: la connexion est ouverte avec SQLITE_THREADSAFE=1 (mode sérialisé) : SQLite verrouille lui-même
// chaque appel, la poignée peut donc passer d'un fil à l'autre.
unsafe impl Send for Db {}

impl Drop for Db {
    fn drop(&mut self) {
        // SAFETY: `raw` vient de sqlite3_open_v2 et n'est fermée qu'ici ; les requêtes préparées sont finalisées
        // avant la fin de chaque appel de `requete`.
        unsafe {
            sqlite3_close(self.raw);
        }
    }
}

fn c(s: &str) -> Result<CString, String> {
    CString::new(s).map_err(|_| "octet nul dans une chaîne SQL".to_string())
}

impl Db {
    /// Ouvre (ou crée) la base. Aucune migration : voir [`open_db`].
    pub fn ouvrir(chemin: &str) -> Result<Db, String> {
        let f = c(chemin)?;
        let mut raw: *mut Sqlite3 = ptr::null_mut();
        // SAFETY: `f` est une chaîne C valide qui vit pendant l'appel ; `raw` est une sortie valide.
        let rc = unsafe { sqlite3_open_v2(f.as_ptr(), &mut raw, OPEN_READWRITE_CREATE, ptr::null()) };
        let db = Db { raw };
        if rc != 0 || raw.is_null() {
            return Err(format!("ouverture de {chemin} : {}", db.message()));
        }
        // SAFETY: `raw` est une connexion ouverte.
        unsafe { sqlite3_busy_timeout(raw, 5000) };
        Ok(db)
    }

    fn message(&self) -> String {
        if self.raw.is_null() {
            return "mémoire insuffisante".into();
        }
        // SAFETY: sqlite3_errmsg rend une chaîne C valide jusqu'au prochain appel sur cette connexion ; copiée ici.
        unsafe { CStr::from_ptr(sqlite3_errmsg(self.raw)).to_string_lossy().into_owned() }
    }

    /// Une requête (une seule instruction), paramètres positionnels `?`. Rend toutes les lignes.
    pub fn requete(&self, sql: &str, params: &[Val]) -> Result<Vec<Vec<Val>>, String> {
        let (st, reste) = self.preparer(sql)?;
        let r = self.executer(st, params);
        // SAFETY: `st` vient de sqlite3_prepare_v2 et n'est finalisée qu'ici, une fois.
        unsafe { sqlite3_finalize(st) };
        let _ = reste;
        r
    }

    fn preparer(&self, sql: &str) -> Result<(*mut Stmt, usize), String> {
        let q = c(sql)?;
        let mut st: *mut Stmt = ptr::null_mut();
        let mut tail: *const c_char = ptr::null();
        // SAFETY: `q` est une chaîne C valide ; -1 = jusqu'à l'octet nul ; `st` et `tail` sont des sorties valides.
        let rc = unsafe { sqlite3_prepare_v2(self.raw, q.as_ptr(), -1, &mut st, &mut tail) };
        if rc != 0 {
            return Err(format!("{} (SQL : {})", self.message(), sql.chars().take(80).collect::<String>()));
        }
        let consomme = if tail.is_null() { 0 } else { (tail as usize).saturating_sub(q.as_ptr() as usize) };
        Ok((st, sql.len().saturating_sub(consomme)))
    }

    fn executer(&self, st: *mut Stmt, params: &[Val]) -> Result<Vec<Vec<Val>>, String> {
        for (i, p) in params.iter().enumerate() {
            let idx = c_int::try_from(i + 1).map_err(|_| "trop de paramètres".to_string())?;
            // SAFETY: `st` est une requête préparée valide ; le texte est copié (TRANSIENT) ; la longueur est celle du tampon.
            let rc = unsafe {
                match p {
                    Val::Null => sqlite3_bind_null(st, idx),
                    Val::Int(n) => sqlite3_bind_int64(st, idx, *n),
                    Val::Real(x) => sqlite3_bind_double(st, idx, *x),
                    Val::Text(s) => {
                        let n = c_int::try_from(s.len()).map_err(|_| "texte trop long".to_string())?;
                        sqlite3_bind_text(st, idx, s.as_ptr().cast(), n, TRANSIENT)
                    }
                    Val::Blob(_) => return Err("blob non pris en charge en entrée (U0)".into()),
                }
            };
            if rc != 0 {
                return Err(self.message());
            }
        }
        let mut lignes = Vec::new();
        loop {
            // SAFETY: `st` est valide.
            let rc = unsafe { sqlite3_step(st) };
            if rc == SQLITE_DONE {
                return Ok(lignes);
            }
            if rc != SQLITE_ROW {
                return Err(self.message());
            }
            // SAFETY: `st` est valide et positionnée sur une ligne.
            let n = unsafe { sqlite3_column_count(st) };
            let mut l = Vec::with_capacity(usize::try_from(n).unwrap_or(0));
            for i in 0..n {
                // SAFETY: `i` < nombre de colonnes ; les pointeurs rendus valent jusqu'au prochain step et sont copiés aussitôt ;
                // column_bytes est appelée APRÈS column_text/blob (ordre exigé par SQLite).
                let v = unsafe {
                    match sqlite3_column_type(st, i) {
                        1 => Val::Int(sqlite3_column_int64(st, i)),
                        2 => Val::Real(sqlite3_column_double(st, i)),
                        3 => {
                            let p = sqlite3_column_text(st, i);
                            let len = usize::try_from(sqlite3_column_bytes(st, i)).unwrap_or(0);
                            Val::Text(String::from_utf8_lossy(std::slice::from_raw_parts(p, len)).into_owned())
                        }
                        4 => {
                            let p = sqlite3_column_blob(st, i);
                            let len = usize::try_from(sqlite3_column_bytes(st, i)).unwrap_or(0);
                            if p.is_null() || len == 0 {
                                Val::Blob(Vec::new())
                            } else {
                                Val::Blob(std::slice::from_raw_parts(p.cast::<u8>(), len).to_vec())
                            }
                        }
                        _ => Val::Null,
                    }
                };
                l.push(v);
            }
            lignes.push(l);
        }
    }

    /// Lignes touchées par la dernière instruction INSERT/UPDATE/DELETE (`info.changes` de node:sqlite).
    pub fn changes(&self) -> i64 {
        // SAFETY: `raw` est une connexion ouverte.
        i64::from(unsafe { sqlite3_changes(self.raw) })
    }

    /// Plusieurs instructions sans paramètre (équivalent de `db.exec` de node:sqlite).
    pub fn exec(&self, sql: &str) -> Result<(), String> {
        let mut reste = sql.to_string();
        loop {
            if reste.trim().is_empty() {
                return Ok(());
            }
            let (st, longueur_reste) = self.preparer(&reste)?;
            if st.is_null() {
                // que des commentaires ou des blancs
                return Ok(());
            }
            let r = self.executer(st, &[]);
            // SAFETY: `st` vient de sqlite3_prepare_v2 et n'est finalisée qu'ici, une fois.
            unsafe { sqlite3_finalize(st) };
            r?;
            let coupe = reste.len() - longueur_reste;
            reste = reste.split_off(coupe);
        }
    }
}

pub const SCHEMA: &str = include_str!("../../sql/schema.sql");

/// `PRAGMA table_info` : ajoute la colonne si elle manque (port de `addColumn`, db.ts).
fn add_column(db: &Db, table: &str, colonne: &str, decl: &str) -> Result<(), String> {
    let cols = db.requete(&format!("PRAGMA table_info({table})"), &[])?;
    if !cols.iter().any(|l| l.get(1).and_then(Val::texte) == Some(colonne)) {
        db.exec(&format!("ALTER TABLE {table} ADD COLUMN {colonne} {decl}"))?;
    }
    Ok(())
}

/// Port d'`openDb` : mêmes PRAGMA, même schéma, mêmes migrations dans le même ordre.
pub fn open_db(chemin: &str) -> Result<Db, String> {
    let db = Db::ouvrir(chemin)?;
    db.exec("PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL; PRAGMA busy_timeout=5000;")?;
    db.exec(SCHEMA)?;
    add_column(&db, "findings", "reopened", "INTEGER NOT NULL DEFAULT 0")?;
    add_column(&db, "alerts", "rating", "INTEGER NOT NULL DEFAULT 0")?;
    add_column(&db, "findings", "rating", "INTEGER NOT NULL DEFAULT 0")?;
    Ok(db)
}

pub fn kv_get(db: &Db, k: &str) -> Result<Option<String>, String> {
    let r = db.requete("SELECT v FROM kv WHERE k=?", &[Val::Text(k.into())])?;
    Ok(r.first().and_then(|l| l.first()).and_then(Val::texte).map(str::to_string))
}

pub fn kv_set(db: &Db, k: &str, v: &str) -> Result<(), String> {
    db.requete(
        "INSERT INTO kv(k,v) VALUES(?,?) ON CONFLICT(k) DO UPDATE SET v=excluded.v",
        &[Val::Text(k.into()), Val::Text(v.into())],
    )
    .map(|_| ())
}

pub mod logindex;

/// Port de `prune` (db.ts) : purge hors rétention. Mêmes tables, mêmes bornes, même ordre.
pub fn prune(db: &Db, retention_jours: i64, logs_retention_jours: i64, now: i64) -> Result<(), String> {
    let cut = now - retention_jours * 86_400_000;
    let p = [Val::Int(cut)];
    for sql in [
        "DELETE FROM metrics WHERE ts < ?",
        "DELETE FROM events WHERE ts < ?",
        "DELETE FROM changes WHERE ts < ?",
        "DELETE FROM alerts WHERE last_ts < ?",
        "DELETE FROM findings WHERE status='resolved' AND resolved_at < ?",
        "DELETE FROM metric_roll WHERE ts < ?",
    ] {
        db.requete(sql, &p)?;
    }
    db.requete("DELETE FROM mcp_calls WHERE ts < ?", &[Val::Int(now - 7 * 86_400_000)])?;
    db.requete("DELETE FROM log_lines WHERE ts < ?", &[Val::Int(now - logs_retention_jours * 86_400_000)])?;
    db.requete("DELETE FROM log_volume WHERE bucket < ?", &p)?;
    Ok(())
}

#[cfg(test)]
mod tests;
