use super::*;

fn chemin(nom: &str) -> String {
    let p = std::env::temp_dir().join(format!("dozzle-rs-{}-{nom}.db", std::process::id()));
    nettoyer(&p.to_string_lossy());
    p.to_string_lossy().into_owned()
}

fn nettoyer(p: &str) {
    for suf in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{p}{suf}"));
    }
}

fn s(v: &Val) -> String {
    match v {
        Val::Null => String::new(),
        Val::Int(n) => n.to_string(),
        Val::Real(x) => x.to_string(),
        Val::Text(t) => t.clone(),
        Val::Blob(_) => "<blob>".into(),
    }
}

/// Même vidage que `oracle/schema/dump.mjs` (exécuté sur l'ancien TS, `openDb` de dist/store/db.js).
fn vider(db: &Db) -> Vec<String> {
    let mut out = Vec::new();
    let master = db
        .requete("SELECT type,name,tbl_name,sql FROM sqlite_master WHERE name NOT LIKE 'sqlite_%' ORDER BY type,name", &[])
        .unwrap();
    for l in &master {
        let sql = s(&l[3]).split_whitespace().collect::<Vec<_>>().join(" ");
        out.push(format!("M\t{}\t{}\t{}\t{}", s(&l[0]), s(&l[1]), s(&l[2]), sql));
    }
    for l in master.iter().filter(|l| s(&l[0]) == "table") {
        let t = s(&l[1]);
        for c in db.requete(&format!("PRAGMA table_info({t})"), &[]).unwrap() {
            out.push(format!("C\t{t}\t{}\t{}\t{}\t{}\t{}\t{}", s(&c[0]), s(&c[1]), s(&c[2]), s(&c[3]), s(&c[4]), s(&c[5])));
        }
    }
    let j = db.requete("PRAGMA journal_mode", &[]).unwrap();
    out.push(format!("P\t{}", s(&j[0][0])));
    out
}

#[test]
fn le_schema_du_port_est_celui_de_l_ancien_ts() {
    let p = chemin("schema");
    let db = open_db(&p).unwrap();
    let port = vider(&db);
    drop(db);
    nettoyer(&p);
    let oracle: Vec<String> = include_str!("../../../oracle/schema/schema-ts.tsv").lines().map(str::to_string).collect();
    assert!(oracle.len() > 100, "oracle vide ou tronqué : {} lignes", oracle.len());
    assert_eq!(port, oracle);
}

#[test]
fn migration_d_une_ancienne_base_sans_reopened_ni_rating() {
    let p = chemin("migration");
    let ancien = Db::ouvrir(&p).unwrap();
    // base d'une version antérieure : findings et alerts SANS les colonnes ajoutées par addColumn
    let sans = SCHEMA;
    ancien.exec(sans).unwrap();
    let avant = ancien.requete("PRAGMA table_info(findings)", &[]).unwrap();
    assert!(!avant.iter().any(|l| l[1].texte() == Some("reopened")), "le schéma de base ne doit pas porter reopened");
    drop(ancien);
    let db = open_db(&p).unwrap();
    for (t, col) in [("findings", "reopened"), ("findings", "rating"), ("alerts", "rating")] {
        let cols = db.requete(&format!("PRAGMA table_info({t})"), &[]).unwrap();
        assert!(cols.iter().any(|l| l[1].texte() == Some(col)), "{t}.{col} absente après migration");
    }
    // rejouer ne change rien (no-op)
    drop(db);
    let db = open_db(&p).unwrap();
    assert_eq!(db.requete("PRAGMA table_info(findings)", &[]).unwrap().iter().filter(|l| l[1].texte() == Some("reopened")).count(), 1);
    drop(db);
    nettoyer(&p);
}

#[test]
fn kv_aller_retour_et_remplacement() {
    let p = chemin("kv");
    let db = open_db(&p).unwrap();
    assert_eq!(kv_get(&db, "review:last_ok").unwrap(), None);
    kv_set(&db, "review:last_ok", "1").unwrap();
    kv_set(&db, "review:last_ok", "é😀2").unwrap();
    assert_eq!(kv_get(&db, "review:last_ok").unwrap().as_deref(), Some("é😀2"));
    drop(db);
    nettoyer(&p);
}

#[test]
fn erreur_sql_rendue_pas_de_panique() {
    let p = chemin("erreur");
    let db = open_db(&p).unwrap();
    assert!(db.requete("SELECT * FROM table_inconnue", &[]).is_err());
    assert!(db.exec("CREATE TABLE x(").is_err());
    drop(db);
    nettoyer(&p);
}

// Requêtes de la sonde `dozzle-findings` (parc-tools, dozzle-findings/src/main.rs, ticket 4318), copiées telles quelles.
const SQL_CONSTATS: &str = "SELECT f.id,f.fingerprint,f.severity,f.status,f.containers,f.headline,COALESCE(f.why,'') AS why,COALESCE(f.fix,'') AS fix,f.created,f.last_seen,f.resolved_at,f.ignored,f.reopened,\
(SELECT group_concat(DISTINCT h.name) FROM json_each(f.containers) j JOIN containers c ON c.name=j.value AND c.state='running' AND c.last_seen>(strftime('%s','now')-7200)*1000 LEFT JOIN hosts h ON h.id=c.host AND h.instance_id=c.instance_id) AS hotes \
FROM findings f";
const SQL_KV: &str = "SELECT k,v FROM kv WHERE k LIKE 'review:%'";

#[test]
fn contrat_4318_la_sonde_lit_une_base_creee_par_le_port() {
    let p = chemin("contrat");
    let db = open_db(&p).unwrap();
    let now = 1_800_000_000_000_i64;
    db.requete("INSERT INTO hosts(instance_id,id,name,last_seen) VALUES('i','h1','vm-docker',?)", &[Val::Int(now)]).unwrap();
    db.exec(&format!(
        "INSERT INTO findings(created,updated,last_seen,instance_id,fingerprint,severity,status,containers,headline,reopened,ignored) \
         VALUES({now},{now},{now},'i','fp1','high','open','[\"web\"]','titre',2,0);"
    ))
    .unwrap();
    kv_set(&db, "review:last_ok", "123").unwrap();
    kv_set(&db, "review:last_error", "1/3 chunks failed").unwrap();
    kv_set(&db, "autre", "x").unwrap();
    let l = db.requete(SQL_CONSTATS, &[]).unwrap();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0][1].texte(), Some("fp1"));
    assert_eq!(l[0][12].entier(), Some(2), "reopened");
    let kv = db.requete(SQL_KV, &[]).unwrap();
    assert_eq!(kv.len(), 2, "seules les clés review:* sont lues");
    drop(db);
    nettoyer(&p);
}
