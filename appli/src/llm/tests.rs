//! Tests de l'unité 4 repris de l'ancien code (`test/review.test.ts` : 7, `test/surface.test.ts` : « ensureFix » et « rich Ask about this » : 3),
//! un par un, contre le faux LiteLLM en processus (jamais un appel réel) ; plus la lecture de l'environnement.

use super::classe::ligne_caddy;
use super::faux::Faux;
use super::revue::{review_health, review_logs, Outils};
use super::{ask_result, ensure_fix, investigate, Constat, Llm};
use crate::store::{kv_get, open_db, Db, Val};
use serde_json::{json, Value};
use std::cell::RefCell;

const NOW: i64 = 10_000_000_000;

fn llm_de(f: &Faux, langue: &str) -> Llm {
    let env = |k: &str| match k {
        "LLM_BASE_URL" => Some(f.url()),
        "LLM_API_KEY" => Some("k".into()),
        "LLM_MODEL" => Some("big-paid".into()),
        "LLM_SUMMARY_MODEL" => Some("small-local".into()),
        "LLM_LANGUAGE" => Some(langue.into()),
        _ => None,
    };
    Llm::depuis(&env).unwrap_or_else(|| panic!("LLM_BASE_URL posée"))
}

fn ok(content: &str) -> String {
    json!({"choices": [{"message": {"content": content}}]}).to_string()
}
fn ok_findings(f: Value) -> String {
    ok(&json!({"findings": f}).to_string())
}
fn budget() -> String {
    r#"{"error":{"message":"Budget has been exceeded!"}}"#.into()
}

/// Les modèles demandés, dans l'ordre, lus dans le journal du faux serveur.
fn modeles(f: &Faux) -> Vec<String> {
    f.journal().iter().map(|r| serde_json::from_str::<Value>(r.split("\r\n\r\n").nth(1).unwrap_or("")).map(|v| v["model"].as_str().unwrap_or("").to_string()).unwrap_or_default()).collect()
}

struct Un(&'static str);
impl Outils for Un {
    fn outil(&mut self, _n: &str, args: &str) -> Result<String, String> {
        let id = serde_json::from_str::<Value>(args).map(|v| v["container_id"].as_str().unwrap_or("").to_string()).unwrap_or_default();
        Ok(format!("{{\"timestamp\":\"2027-01-15T07:00:00.000Z\",\"level\":\"error\",\"message\":\"{}\"}}", if self.0.is_empty() { format!("{id} boom") } else { self.0.to_string() }))
    }
}

fn ctn(db: &Db, id: &str, nom: &str) {
    db.requete("INSERT INTO containers(instance_id,id,host,name,state,first_seen,last_seen) VALUES('main',?,'h1',?,'running',?,?)", &[Val::Text(id.into()), Val::Text(nom.into()), Val::Int(NOW), Val::Int(NOW)]).unwrap_or_else(|e| panic!("{e}"));
}
fn constat(db: &Db, fp: &str, containers: &str) {
    db.requete(
        "INSERT INTO findings(created,updated,last_seen,instance_id,fingerprint,severity,status,containers,headline) VALUES(1,1,1,'main',?,'high','ongoing',?,?)",
        &[Val::Text(fp.into()), Val::Text(containers.into()), Val::Text(format!("head {fp}"))],
    )
    .unwrap_or_else(|e| panic!("{e}"));
}
fn statuts(db: &Db) -> Vec<(String, String)> {
    db.requete("SELECT fingerprint, status FROM findings ORDER BY fingerprint", &[]).unwrap_or_default().iter().map(|l| (l[0].texte().unwrap_or("").to_string(), l[1].texte().unwrap_or("").to_string())).collect()
}
fn faux() -> Faux {
    Faux::demarrer("127.0.0.1:0").unwrap_or_else(|e| panic!("{e}"))
}
fn rien(_: &str) {}
fn t0() -> i64 {
    0
}

// ---- review.test.ts : reviewLogs fallback (3530)

#[test]
fn revue_repli_sur_le_modele_de_resume_les_statuts_bougent() {
    let f = faux();
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    ctn(&db, "c1", "api");
    constat(&db, "old-gone", "[]");
    f.scenario(&[json!({"modele": "big-paid", "statut": 422, "corps": budget()}), json!({"modele": "small-local", "corps": ok_findings(json!([{"key": "pg-refused", "severity": "high", "containers": ["api"], "headline": "pg refused"}]))})]);
    let r = review_logs(&db, &llm_de(&f, "en"), "main", &mut Un("dial tcp 10.0.0.1:5432: connection refused"), &rien, NOW).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(modeles(&f), ["big-paid", "small-local"]);
    assert_eq!(r.1, 1);
    assert_eq!(statuts(&db), [("old-gone".into(), "resolved".into()), ("pg-refused".into(), "open".into())]);
    assert_eq!(review_health(&db).unwrap_or_default(), (NOW, NOW, String::new()));
}

#[test]
fn revue_deux_modeles_en_echec_note_l_echec_et_ne_resout_rien() {
    let f = faux();
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    ctn(&db, "c1", "api");
    constat(&db, "old-gone", "[]");
    f.scenario(&[json!({"statut": 422, "corps": budget()})]);
    let r = review_logs(&db, &llm_de(&f, "en"), "main", &mut Un("x"), &rien, NOW).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.1, 0);
    let (ok_ts, run, err) = review_health(&db).unwrap_or_default();
    assert_eq!((ok_ts, run), (0, NOW));
    assert!(err.starts_with("1/1 chunks failed — big-paid: LLM 422: ") && err.contains("Budget") && err.contains(" / small-local: LLM 422: "), "{err}");
}

#[test]
fn revue_un_bloc_en_echec_ne_protege_que_ses_conteneurs() {
    let f = faux();
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    ctn(&db, "api", "api");
    ctn(&db, "worker", "worker");
    constat(&db, "api-gone", r#"["api"]"#);
    constat(&db, "worker-unknown", r#"["worker"]"#);
    constat(&db, "no-containers", "[]");
    // Un conteneur par bloc (`LLM_CHUNK_CHARS=10`).
    let env = |k: &str| match k {
        "LLM_BASE_URL" => Some(f.url()),
        "LLM_MODEL" => Some("big-paid".into()),
        "LLM_SUMMARY_MODEL" => Some("small-local".into()),
        "LLM_CHUNK_CHARS" => Some("10".into()),
        _ => None,
    };
    let llm = Llm::depuis(&env).unwrap_or_else(|| panic!("llm"));
    f.scenario(&[json!({"contient": "## worker", "statut": 422, "corps": budget()}), json!({"corps": ok_findings(json!([]))})]);
    let r = review_logs(&db, &llm, "main", &mut Un(""), &rien, NOW).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.1, 1);
    assert_eq!(statuts(&db), [("api-gone".into(), "resolved".into()), ("no-containers".into(), "ongoing".into()), ("worker-unknown".into(), "ongoing".into())]);
}

// ---- review.test.ts : ask, un modèle qui ne rend rien ne doit pas ressembler à un clic sans effet

#[test]
fn ask_contenu_vide_se_replie_sur_reasoning_content() {
    let f = faux();
    f.scenario(&[json!({"corps": json!({"choices": [{"message": {"content": "", "reasoning_content": "Le conteneur a ete tue par OOM."}}]}).to_string()})]);
    let r = ask_result(&llm_de(&f, "en"), "t", "e", "", &t0, &rien);
    assert!(r.ask.unwrap_or_default().contains("OOM"));
    assert!(r.notice.is_none());
}

#[test]
fn ask_vide_partout_donne_un_avis_explicite() {
    let f = faux();
    f.scenario(&[json!({"corps": ok("")})]);
    let r = ask_result(&llm_de(&f, "fr"), "t", "e", "", &t0, &rien);
    assert!(r.ask.is_none());
    assert!(r.notice.unwrap_or_default().contains("rien rendu"));
}

#[test]
fn ask_journalise_modele_duree_et_taille() {
    let f = faux();
    f.scenario(&[json!({"corps": ok("ok reponse")})]);
    let lignes = RefCell::new(vec![]);
    ask_result(&llm_de(&f, "en"), "t", "e", "", &t0, &|l| lignes.borrow_mut().push(l.to_string()));
    assert_eq!(lignes.borrow()[0], "ask: model=small-local ms=0 chars=10");
}

#[test]
fn ask_une_erreur_du_llm_devient_un_avis() {
    let f = faux();
    f.scenario(&[json!({"statut": 500, "corps": "boom"})]);
    let r = ask_result(&llm_de(&f, "en"), "t", "e", "", &t0, &rien);
    assert!(r.notice.unwrap_or_default().contains("LLM 500"));
}

// ---- surface.test.ts : ensureFix et « Ask about this » riche (4310)

#[test]
fn ensure_fix_genere_le_correctif_manquant_avec_le_modele_local_et_le_stocke() {
    let f = faux();
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    db.exec("INSERT INTO findings(id,created,updated,last_seen,instance_id,fingerprint,severity,status,containers,headline) VALUES(1,1,1,1,'main','fp','high','open','[]','h')").unwrap_or_else(|e| panic!("{e}"));
    f.scenario(&[json!({"modele": "small-local", "corps": ok("Restart the ML service.")})]);
    let out = ensure_fix(&db, &llm_de(&f, "en"), &Constat { id: 1, headline: "h", why: Some("w"), fix: None, containers: "[]" }, "x", &rien);
    assert_eq!(out, "Restart the ML service.");
    assert_eq!(db.requete("SELECT fix FROM findings WHERE id=1", &[]).unwrap_or_default()[0][0].texte(), Some("Restart the ML service."));
}

#[test]
fn investigate_se_replie_sur_le_modele_de_resume_avec_l_invite_dediee() {
    let f = faux();
    f.scenario(&[json!({"modele": "big-paid", "corps": ok("")}), json!({"corps": ok("Cause: ML down.")})]);
    let r = investigate(&llm_de(&f, "en"), "topic", "evidence", "", &t0, &rien);
    assert_eq!(r.ask.as_deref(), Some("Cause: ML down."));
    assert_eq!(modeles(&f), ["big-paid", "small-local"]);
    assert!(f.journal()[0].contains("do not ask for it"));
}

#[test]
fn investigate_ne_rend_jamais_une_reponse_vide() {
    let f = faux();
    f.scenario(&[json!({"corps": ok("")})]);
    let r = investigate(&llm_de(&f, "en"), "t", "e", "", &t0, &rien);
    assert!(r.ask.is_none());
    assert!(r.notice.unwrap_or_default().contains("No model answered"));
    f.scenario(&[json!({"statut": 500, "corps": "boom"})]);
    assert!(investigate(&llm_de(&f, "en"), "t", "e", "", &t0, &rien).notice.unwrap_or_default().contains("500"));
}

// ---- environnement (loadConfig) et état écrit

#[test]
fn environnement_comme_load_config() {
    let e = |paires: &'static [(&'static str, &'static str)]| move |k: &str| paires.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
    assert!(Llm::depuis(&e(&[("LLM_BASE_URL", "")])).is_none());
    let l = Llm::depuis(&e(&[("LLM_BASE_URL", "http://llm:4000/v1/"), ("LLM_API_KEY", "k")])).unwrap_or_else(|| panic!("llm"));
    assert_eq!((l.base_url.as_str(), l.model.as_str(), l.summary_model.as_str(), l.language.as_str(), l.timeout_ms), ("http://llm:4000/v1", "gpt-4o-mini", "gpt-4o-mini", "en", 300_000));
    assert_eq!(format!("{:?}", l.api_key), "Some(Secret(***))");
    let m = Llm::depuis(&e(&[("LLM_BASE_URL", "http://x"), ("LLM_MODEL", "gros"), ("LLM_LANGUAGE", "fr"), ("LLM_CHUNK_CHARS", ""), ("LLM_TIMEOUT_MS", "abc")])).unwrap_or_else(|| panic!("llm"));
    assert_eq!((m.summary_model.as_str(), m.language.as_str(), m.chunk_chars, m.timeout_ms), ("gros", "fr", 0.0, 300_000));
}

#[test]
fn la_revue_ecrit_ses_cles_kv_et_un_constat_repris_se_rouvre() {
    let f = faux();
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    ctn(&db, "c1", "api");
    f.scenario(&[json!({"fois": 1, "corps": ok_findings(json!([{"key": "p", "containers": ["api"], "headline": "p"}]))}), json!({"fois": 1, "corps": ok_findings(json!([]))}), json!({"corps": ok_findings(json!([{"key": "p", "containers": ["api"], "headline": "p"}]))})]);
    let llm = llm_de(&f, "en");
    for dt in 0..3 {
        review_logs(&db, &llm, "main", &mut Un("x"), &rien, NOW + dt).unwrap_or_else(|e| panic!("{e}"));
    }
    let l = db.requete("SELECT status, reopened FROM findings", &[]).unwrap_or_default();
    assert_eq!((l[0][0].texte(), l[0][1].entier()), (Some("open"), Some(1)));
    assert_eq!(kv_get(&db, "review:last_run").unwrap_or_default().as_deref(), Some((NOW + 2).to_string().as_str()));
}

#[test]
fn la_revue_est_due_une_fois_par_jour_a_l_heure_de_revue() {
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    let z = crate::tz::Fuseau::utc();
    let t = |s: &str| crate::horloge::parse_iso(s).unwrap_or(0);
    let due = |s: &str| crate::notify::planif::revue_due(&db, &z, 21, t(s)).unwrap_or_else(|e| panic!("{e}"));
    assert!(!due("2026-12-07T20:59:00Z"), "avant l'heure");
    assert!(due("2026-12-07T21:00:00Z"));
    assert!(!due("2026-12-07T21:30:00Z"), "déjà lancée aujourd'hui");
    assert!(!due("2026-12-07T22:00:00Z"));
    assert!(due("2026-12-08T21:10:00Z"), "le lendemain");
    assert_eq!(kv_get(&db, "review:last").unwrap_or_default().as_deref(), Some("2026-12-08"));
}

// ---- écart 66 : un journal Caddy trié par classe d'erreur avant le modèle (tickets 4918 / 4857)

/// Un conteneur dont chaque appel de `get_container_logs` rend ces messages, un par ligne JSON.
struct Caddy(Vec<String>);
impl Outils for Caddy {
    fn outil(&mut self, _n: &str, _args: &str) -> Result<String, String> {
        Ok(self.0.iter().map(|m| json!({"timestamp": "2027-01-15T07:00:00.000Z", "level": "warn", "message": m}).to_string()).collect::<Vec<_>>().join("\n"))
    }
}

#[test]
fn revue_caddy_coupures_du_client_et_ip_bavarde_ne_levent_aucun_finding() {
    let f = faux();
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    ctn(&db, "c1", "nas-caddy");
    let sonde = ligne_caddy("198.51.100.7", "auth.example.test", "/if/flow/default-authentication-flow/", "reading: context canceled");
    let pipe = ligne_caddy("198.51.100.8", "wiki.example.test", "/", "writing: write tcp 192.0.2.185:443->198.51.100.8:51822: write: broken pipe");
    let fuzz = ligne_caddy("203.0.113.5", "n8n.example.test", "/assets/a.js", "reading: stream error: stream ID 7; INTERNAL_ERROR; received from peer");
    let mut lignes = vec![sonde; 40];
    lignes.extend(std::iter::repeat_n(pipe, 5));
    lignes.extend(std::iter::repeat_n(fuzz, 12));
    let journal = RefCell::new(vec![]);
    let log = |m: &str| journal.borrow_mut().push(m.to_string());
    let r = review_logs(&db, &llm_de(&f, "en"), "main", &mut Caddy(lignes), &log, NOW).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r, (0, 0));
    // Rien à juger : le modèle n'est même pas appelé.
    assert!(f.journal().is_empty(), "{:?}", f.journal());
    assert!(journal.borrow().iter().any(|m| m.contains("45 client-side aborts and 12 single-source events set aside")), "{:?}", journal.borrow());
}

#[test]
fn revue_caddy_une_vraie_panne_amont_arrive_au_modele_sans_le_bruit() {
    let f = faux();
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    ctn(&db, "c1", "nas-caddy");
    f.scenario(&[json!({"corps": ok_findings(json!([{"key": "upstream-down", "severity": "high", "containers": ["nas-caddy"], "headline": "upstream refuses connections"}]))})]);
    let bruit = ligne_caddy("198.51.100.7", "auth.example.test", "/if/flow/default-authentication-flow/", "reading: context canceled");
    let panne = ligne_caddy("198.51.100.20", "od.example.test", "/api/x", "dial tcp 192.0.2.43:443: connect: connection refused");
    let autre = ligne_caddy("198.51.100.21", "od.example.test", "/api/y", "dial tcp 192.0.2.43:443: connect: connection refused");
    let mut lignes = vec![bruit; 30];
    lignes.extend([panne, autre]);
    let r = review_logs(&db, &llm_de(&f, "en"), "main", &mut Caddy(lignes), &rien, NOW).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(r.0, 1);
    let requetes = f.journal();
    assert_eq!(requetes.len(), 1);
    // La cause est en tête de la preuve (écart 67) : on reconnaît la panne à son IP et à son erreur.
    assert!(requetes[0].contains("IP-") && requetes[0].contains("connection refused") && requetes[0].contains("[warn ×2]"), "{requetes:?}");
    assert!(!requetes[0].contains("198.51.100.") && !requetes[0].contains("192.0.2."), "{requetes:?}");
    assert!(!requetes[0].contains("198.51.100.7"), "{requetes:?}");
    assert_eq!(statuts(&db), [("upstream-down".into(), "open".into())]);
}

// ---- écart 67 : la cause d'une ligne Caddy longue survit à la coupe à 400 caractères (ticket 5113)

#[test]
fn revue_caddy_la_cause_survit_a_la_coupe_a_400() {
    let f = faux();
    let db = open_db(":memory:").unwrap_or_else(|e| panic!("{e}"));
    ctn(&db, "c1", "nas-caddy");
    f.scenario(&[json!({"corps": ok_findings(json!([]))})]);
    let panne = ligne_caddy("198.51.100.20", "od.example.test", "/api/x", "dial tcp 192.0.2.43:443: connect: connection refused");
    // Le défaut : `error` commence après le 400e caractère.
    assert!(panne.find("\"error\":").is_some_and(|i| i > 400), "{panne}");
    review_logs(&db, &llm_de(&f, "en"), "main", &mut Caddy(vec![panne]), &rien, NOW).unwrap_or_else(|e| panic!("{e}"));
    let requetes = f.journal();
    assert_eq!(requetes.len(), 1);
    assert!(requetes[0].contains("connect: connection refused"), "{requetes:?}");
    assert!(requetes[0].contains("IP-") && !requetes[0].contains("198.51.100.20"), "{requetes:?}");
}

// ---- masquage (ticket 6373) : ce que reçoit le fournisseur, et rien s'il échoue

#[test]
fn rien_de_personnel_n_arrive_au_modele() {
    let f = faux();
    f.scenario(&[json!({"corps": ok("r")})]);
    let preuve = "user=marcel.fictif from 192.0.2.77 Authorization: Bearer FictifOpaque123456";
    let r = ask_result(&llm_de(&f, "en"), "mail jeanne@exemple.test", preuve, "pourquoi 192.0.2.77 ?", &t0, &rien);
    assert_eq!(r.ask.as_deref(), Some("r"));
    let envoi = f.journal()[0].clone();
    for interdit in ["marcel.fictif", "192.0.2.77", "FictifOpaque", "jeanne@"] {
        assert!(!envoi.contains(interdit), "{interdit} : {envoi}");
    }
    assert_eq!(envoi.matches("IP-1").count(), 2, "{envoi}");
}

#[test]
fn si_le_masquage_echoue_aucune_requete_ne_part() {
    let f = faux();
    let enorme = "x".repeat(crate::masque::LIMITE + 1);
    let e = super::chat(&llm_de(&f, "en"), "m", "s", &enorme, false);
    assert!(e.is_err_and(|e| e.contains("masking failed")));
    assert!(f.journal().is_empty());
}
