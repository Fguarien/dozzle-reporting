//! Les 12 tests TS du collecteur, repris UN À UN (`test/collector.test.ts` : 7 `it` + `parseSse` ; `test/ghosts.test.ts` : 4 `it`),
//! sur le port, mêmes entrées et mêmes attendus. En plus de l'oracle `handle()` (collecteur_identique_a_l_ancien_ts) : ces tests
//! disent CE QUE chaque comportement doit faire, l'oracle dit que le port fait comme l'ancien sur 25 messages.
//! `parseSse` : sans objet (le flux SSE de Dozzle n'est jamais ouvert) ; son rôle, lire des `data:` JSON, est tenu par
//! `source::dozzle::tests::mcp_flux_sse_erreur_d_outil_et_reinitialisation_sur_404`. Écart 15.
//! Quatrième test de ghosts.test.ts (ingestion de logs, 404) : `source::logs::tests::un_404_retire_le_conteneur_et_ne_boucle_pas`.

use super::*;
use crate::store::open_db;

const T0: i64 = 1_794_830_400_000; // 2026-11-16T12:00:00Z

fn c(id: &str, name: &str, host: &str, image: &str, hash: &str) -> Value {
    json!({"id": id, "name": name, "host": host, "image": image, "state": "running", "labels": {"com.docker.compose.config-hash": hash}})
}
fn liste(v: &[Value]) -> String {
    Value::Array(v.to_vec()).to_string()
}
fn un_entier(db: &Db, sql: &str) -> i64 {
    db.requete(sql, &[]).unwrap_or_default()[0][0].entier().unwrap_or(-1)
}
fn etat(db: &Db, id: &str) -> Option<String> {
    db.requete("SELECT state FROM containers WHERE id=?", &[Val::Text(id.into())]).unwrap_or_default().first().and_then(|l| l[0].texte().map(str::to_string))
}
fn mise_en_place() -> (Db, Collecteur) {
    (open_db(":memory:").unwrap_or_else(|e| panic!("{e}")), Collecteur::new("main", 30, T0))
}
fn h(col: &mut Collecteur, db: &Db, now: i64, ev: &str, d: &str) {
    col.handle(db, now, ev, d).unwrap_or_else(|e| panic!("{e}"));
}

#[test]
fn ts_homonymes_sur_deux_hotes_ne_sont_pas_un_changement() {
    let (db, mut col) = mise_en_place();
    h(&mut col, &db, T0, "containers-changed", &liste(&[c("a", "cadvisor", "h1", "img:1", "h1"), c("b", "cadvisor", "h2", "img:2", "h2")]));
    assert_eq!(un_entier(&db, "SELECT count(*) FROM changes"), 0);
}

#[test]
fn ts_changement_d_image_quand_un_conteneur_est_recree_sur_le_meme_hote() {
    let (db, mut col) = mise_en_place();
    h(&mut col, &db, T0, "containers-changed", &liste(&[c("a", "web", "h1", "img:1", "h1")]));
    h(&mut col, &db, T0 + 60_000, "containers-changed", &liste(&[c("a2", "web", "h1", "img:2", "h1")]));
    let l = db.requete("SELECT kind, before, after FROM changes", &[]).unwrap_or_default();
    let l: Vec<Vec<Option<&str>>> = l.iter().map(|r| r.iter().map(Val::texte).collect()).collect();
    assert_eq!(l, vec![vec![Some("image"), Some("img:1"), Some("img:2")]]);
}

#[test]
fn ts_dix_stats_font_un_bucket_moyenne_pic_et_debits() {
    let (db, mut col) = mise_en_place();
    h(&mut col, &db, T0, "containers-changed", &liste(&[c("a", "web", "h1", "img:1", "h1")]));
    for i in 0..10i64 {
        let cpu = if i == 5 { 90 } else { 10 };
        h(&mut col, &db, T0 + i * 1000, "container-stat", &json!({"id":"a","cpu":cpu,"memory":20,"memoryUsage":1000,"networkRxTotal":1000 * i,"networkTxTotal":0}).to_string());
    }
    col.flush(&db, T0 + 10_000, true).unwrap_or_else(|e| panic!("{e}"));
    let m = db.requete("SELECT cpu_avg, cpu_max, mem_avg, net_rx_bps, samples FROM metrics", &[]).unwrap_or_default();
    let x = |i: usize| match &m[0][i] {
        Val::Real(r) => *r,
        Val::Int(n) => *n as f64,
        _ => f64::NAN,
    };
    assert_eq!(m[0][4].entier(), Some(10));
    assert_eq!(x(1), 90.0);
    assert!((x(0) - 18.0).abs() < 1e-9 && (x(3) - 1000.0).abs() < 1e-9, "{m:?}");
}

#[test]
fn ts_retire_les_ids_absents_d_un_hote_et_laisse_l_autre() {
    let (db, mut col) = mise_en_place();
    h(&mut col, &db, T0, "containers-changed", &liste(&[c("a", "web", "h1", "img:1", "h1"), c("b", "db", "h2", "img:1", "h1")]));
    h(&mut col, &db, T0 + 1, "containers-changed", &liste(&[c("a2", "web", "h1", "img:2", "h1")]));
    assert_eq!((etat(&db, "a").as_deref(), etat(&db, "a2").as_deref(), etat(&db, "b").as_deref()), (Some("exited"), Some("running"), Some("running")));
}

#[test]
fn ts_une_liste_vide_ne_retire_pas_la_flotte() {
    let (db, mut col) = mise_en_place();
    h(&mut col, &db, T0, "containers-changed", &liste(&[c("a", "web", "h1", "img:1", "h1")]));
    h(&mut col, &db, T0 + 1, "containers-changed", "[]");
    assert_eq!(etat(&db, "a").as_deref(), Some("running"));
}

#[test]
fn ts_ligne_live_et_cumul_horaire_a_cote_du_bucket_brut() {
    let (db, mut col) = mise_en_place();
    h(&mut col, &db, T0, "containers-changed", &liste(&[c("a", "web", "h1", "img:1", "h1")]));
    h(&mut col, &db, T0, "container-stat", r#"{"id":"a","cpu":40,"memory":10,"memoryUsage":1000}"#);
    col.flush(&db, T0, true).unwrap_or_else(|e| panic!("{e}"));
    let live = db.requete("SELECT cpu, container_name FROM live_metrics", &[]).unwrap_or_default();
    assert_eq!((live[0][0].clone(), live[0][1].texte()), (Val::Real(40.0), Some("web")));
    assert_eq!(un_entier(&db, "SELECT count(*) FROM metric_roll"), 1);
}

#[test]
fn ts_sortie_non_nulle_en_erreur_et_repliee_dans_changes() {
    let (db, mut col) = mise_en_place();
    h(&mut col, &db, T0, "containers-changed", &liste(&[c("a", "web", "h1", "img:1", "h1")]));
    h(&mut col, &db, T0, "container-event", r#"{"name":"die","host":"h1","actorId":"a","actorAttributes":{"exitCode":"1"}}"#);
    let e = db.requete("SELECT name, level, container_name FROM events", &[]).unwrap_or_default();
    assert_eq!((e[0][0].texte(), e[0][1].texte(), e[0][2].texte()), (Some("die"), Some("error"), Some("web")));
    assert_eq!(db.requete("SELECT kind FROM changes", &[]).unwrap_or_default()[0][0].texte(), Some("exit"));
}

fn fantomes() -> (Db, Collecteur) {
    let (db, mut col) = mise_en_place();
    h(&mut col, &db, T0, "containers-changed", &liste(&[c("keep", "web", "h1", "img:1", "x"), c("eph", "cranky_curie", "h1", "img:1", "x")]));
    (db, col)
}

#[test]
fn ts_ghosts_die_retire_sans_attendre_l_instantane_suivant() {
    let (db, mut col) = fantomes();
    h(&mut col, &db, T0, "container-event", r#"{"name":"die","host":"h1","actorId":"eph","actorAttributes":{"exitCode":"0"}}"#);
    assert_eq!((etat(&db, "eph").as_deref(), etat(&db, "keep").as_deref()), (Some("exited"), Some("running")));
}

#[test]
fn ts_ghosts_destroy_retire() {
    let (db, mut col) = fantomes();
    h(&mut col, &db, T0, "container-event", r#"{"name":"destroy","host":"h1","actorId":"eph"}"#);
    assert_eq!(etat(&db, "eph").as_deref(), Some("exited"));
}

#[test]
fn ts_ghosts_start_ramene_un_conteneur_redemarre_a_running() {
    let (db, mut col) = fantomes();
    h(&mut col, &db, T0, "container-event", r#"{"name":"die","host":"h1","actorId":"eph","actorAttributes":{"exitCode":"1"}}"#);
    h(&mut col, &db, T0, "container-event", r#"{"name":"start","host":"h1","actorId":"eph"}"#);
    assert_eq!(etat(&db, "eph").as_deref(), Some("running"));
}
