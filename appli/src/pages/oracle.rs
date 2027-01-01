//! Oracle de l'unité 5a : les cas de `oracle/u5/entrees.json` ont été rejoués sur l'ANCIEN code TypeScript (image `dzr-oracle:<sha>` + libfaketime,
//! horloge figée, faux Dozzle sans flux, faux LiteLLM scripté) et leur sortie est `oracle/u5/attendus.json` (deux passes identiques, produite par
//! l'ancien, jamais écrite à la main). Le port rejoue les MÊMES webhooks (à leur heure : `traiter` reçoit `now`) puis les MÊMES cas contre le MÊME
//! faux LiteLLM : statut, en-têtes de la liste, corps À PARTIR DE `<body>`, requêtes reçues par le faux LiteLLM, tous à l'octet.
//! Procédure de recapture : `docs/recapture-oracle.md` § U5.

use super::{servir, Env, Logos};
use crate::alerts::{AlertRow, Alerts, Options};
use crate::config::Config;
use crate::http::{Reponse, Requete};
use crate::llm::faux::Faux;
use crate::store::open_db;
use crate::tz::Fuseau;
use crate::webhook::{self, Etat};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};

const ENTETES: [&str; 7] = ["content-type", "cache-control", "location", "x-frame-options", "referrer-policy", "x-content-type-options", "allow"];

fn ms(quand: &str) -> i64 {
    crate::horloge::parse_iso(&format!("{}Z", quand.replace(' ', "T"))).unwrap_or_else(|| panic!("heure illisible : {quand}"))
}

fn chaine(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or("").to_string()
}

/// Faux MCP de Dozzle (les mêmes lignes que celui du banc : `source::faux_mcp`) ; rend son adresse. Le fil s'arrête avec le processus de test.
fn faux_dozzle(logs: Value) -> String {
    use std::io::{BufRead, BufReader, Read, Write};
    let ecoute = std::net::TcpListener::bind("127.0.0.1:0").unwrap_or_else(|e| panic!("faux Dozzle : {e}"));
    let adresse = format!("http://{}", ecoute.local_addr().map_or_else(|_| String::new(), |a| a.to_string()));
    std::thread::spawn(move || {
        for flux in ecoute.incoming().flatten() {
            let mut lecteur = BufReader::new(&flux);
            let mut longueur = 0usize;
            let mut ligne1 = String::new();
            let _ = lecteur.read_line(&mut ligne1);
            loop {
                let mut l = String::new();
                if lecteur.read_line(&mut l).unwrap_or(0) == 0 || l.trim().is_empty() {
                    break;
                }
                if let Some(v) = l.to_ascii_lowercase().strip_prefix("content-length:") {
                    longueur = v.trim().parse().unwrap_or(0);
                }
            }
            let mut corps = vec![0u8; longueur];
            let _ = lecteur.read_exact(&mut corps);
            let texte = String::from_utf8_lossy(&corps).into_owned();
            let r = if ligne1.starts_with("GET /api/version ") {
                crate::source::faux_mcp::Rep { code: 200, ctype: "text/plain", corps: "v11.6.0".into(), extra: None }
            } else if ligne1.starts_with("POST /api/containers/logs ") {
                crate::source::faux_mcp::Rep { code: 200, ctype: "application/x-ndjson", corps: crate::source::faux_mcp::journal_http(&texte, &logs), extra: None }
            } else {
                crate::source::faux_mcp::repondre(&texte, &logs)
            };
            let extra = r.extra.map(|e| format!("{e}\r\n")).unwrap_or_default();
            let _ = (&flux).write_all(format!("HTTP/1.1 {} X\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n{extra}\r\n{}", r.code, r.ctype, r.corps.len(), r.corps).as_bytes());
        }
    });
    adresse
}

/// Rejoue les semis et les cas ; rend une entrée de `attendus.json` par cas. `mutant` : octet modifié à la sortie (vérification inverse).
pub fn rejouer(entrees: &str) -> Vec<Value> {
    crate::masque::neutraliser_pour_oracle();
    let e: Value = serde_json::from_str(entrees).unwrap_or_else(|e| panic!("entrees.json : {e}"));
    let faux = Faux::demarrer("127.0.0.1:0").unwrap_or_else(|e| panic!("faux LiteLLM : {e}"));
    faux.scenario(e["llm"].as_array().map(Vec::as_slice).unwrap_or(&[]));
    let url = faux.url();
    let env: Vec<(&str, String)> = vec![
        ("DOZZLE_URL", "http://dozzle:8080".into()),
        ("DOZZLE_INSTANCE_NAME", "oracle".into()),
        ("LLM_BASE_URL", url),
        ("LLM_MODEL", "faux-modele".into()),
        ("LLM_SUMMARY_MODEL", "faux-modele".into()),
        ("LLM_LANGUAGE", "en".into()),
        ("BASE_PATH", "/reporting".into()),
        ("REVIEW_HOUR", "99".into()),
        ("PUBLIC_URL", "http://localhost:8095".into()),
        ("TZ", "Europe/Brussels".into()),
    ];
    let cfg = Config::depuis(&|k| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone())).unwrap_or_else(|e| panic!("{e}"));
    let envoyees: Arc<Mutex<Vec<AlertRow>>> = Arc::new(Mutex::new(vec![]));
    let file = envoyees.clone();
    let etat = Etat {
        db: Mutex::new(open_db(":memory:").unwrap_or_else(|e| panic!("{e}"))),
        secret: None,
        instance: "main".into(),
        options: Options::default(),
        envoi: Box::new(move |a| file.lock().unwrap_or_else(|p| p.into_inner()).push(a.clone())),
    };
    let fz = Fuseau::charger("Europe/Brussels", "/usr/share/zoneinfo").unwrap_or_else(|e| panic!("fuseau : {e}"));
    // Semis : les MÊMES instructions SQL que celles que le banc applique à la base de l'ancien (hôtes, conteneurs, événements, lignes de journal, métriques).
    for sql in e["semis"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        etat.db.lock().unwrap_or_else(|p| p.into_inner()).exec(sql.as_str().unwrap_or("")).unwrap_or_else(|e| panic!("semis : {e} : {sql}"));
    }
    for w in e["webhooks"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let r = Requete { methode: "POST".into(), chemin: "/reporting/hooks/dozzle/main".into(), requete: String::new(), entetes: vec![], corps: chaine(w, "corps").into_bytes() };
        let rep = webhook::traiter(&etat, &r, ms(&chaine(w, "at")), &|_| {}).unwrap_or_else(|| panic!("webhook non servi"));
        assert_eq!(rep.code, 202, "semis refusé : {}", String::from_utf8_lossy(&rep.corps));
        // `onSent` de main.rs : résumé LLM, puis titre et résumé de l'alerte.
        let a_traiter: Vec<AlertRow> = std::mem::take(&mut *envoyees.lock().unwrap_or_else(|p| p.into_inner()));
        for a in a_traiter {
            if let Some(l) = &cfg.llm {
                if let Ok((t, s)) = crate::llm::summarize_alert(l, &a) {
                    let db = etat.db.lock().unwrap_or_else(|p| p.into_inner());
                    let _ = Alerts::new(&db, Options::default()).set_summary(a.id, Some(t.as_str()).filter(|t| !t.is_empty()), &s);
                }
            }
        }
    }
    for sql in e["semis_apres"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        etat.db.lock().unwrap_or_else(|p| p.into_inner()).exec(sql.as_str().unwrap_or("")).unwrap_or_else(|e| panic!("semis_apres : {e} : {sql}"));
    }
    let now = ms(&chaine(&e, "horloge_cas"));
    let mut client = crate::source::dozzle::Dozzle::new(&faux_dozzle(e["dozzle_logs"].clone()), crate::source::dozzle::Auth::Aucune, None, std::time::Duration::from_secs(20));
    client.undici = true;
    let mcp = crate::mcp::Mcp::new(
        crate::mcp::Rt {
            fuseau: fz.clone(),
            instance: cfg.instance_id.clone(),
            instance_nom: cfg.instance_nom.clone(),
            instance_url: cfg.dozzle_url.clone(),
            allow_actions: cfg.allow_actions,
            llm: cfg.llm.is_some(),
            webhook_secret: None,
            webhook_base: cfg.webhook_base_url.clone(),
            mcp_token: None,
            base_path: cfg.base_path.clone(),
        },
        client,
    );
    let mut sortie = Vec::new();
    for c in e["cas"].as_array().map(Vec::as_slice).unwrap_or(&[]) {
        let chemin_complet = chaine(c, "chemin");
        let (chemin, requete) = chemin_complet.split_once('?').map_or((chemin_complet.clone(), String::new()), |(a, b)| (a.to_string(), b.to_string()));
        let entetes: Vec<(String, String)> = c["entetes"].as_object().map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
        let r = Requete { methode: chaine(c, "methode"), chemin, requete, entetes, corps: chaine(c, "corps").into_bytes() };
        let avant = faux.journal().len();
        let env = Env { cfg: &cfg, etat: &etat, fz: &fz, logos: &Logos::new(), now, horloge: None, log: &|_| {}, dz: Some(&mcp.dz), mcp: Some(&mcp), sans_auth: true, porte: None, en_tete_confiance: None };
        let rep: Reponse = servir(&env, &r).unwrap_or_else(|| Reponse::texte(404, "not found"));
        let corps = String::from_utf8_lossy(&rep.corps).to_string();
        let corps = corps.find("<body>").map(|i| corps[i..].to_string()).unwrap_or(corps);
        let corps = masque_jeton(&corps);
        let hdr: Vec<Value> = ENTETES.iter().filter_map(|k| rep.entetes.iter().find(|(n, _)| n.eq_ignore_ascii_case(k)).map(|(_, v)| json!([k, v]))).collect();
        let journal: Vec<String> = faux.journal().into_iter().skip(avant).collect();
        sortie.push(json!({"id": chaine(c, "id"), "statut": rep.code, "entetes": hdr, "corps": corps, "llm": journal}));
    }
    sortie
}

/// Masque nommé `JETON_MCP` (écart 51) : le secret d'un jeton MCP frappé (`dz_` + 43 caractères base64url) est ALÉATOIRE, il ne peut pas être comparé à l'octet.
/// Il devient `<JETON_MCP>`, et son préfixe de 11 caractères (affiché dans la liste des jetons) `<PREFIXE_JETON_MCP>`. Rien d'autre n'est masqué ;
/// le même masque est appliqué par `banc-capture u5` aux pages de l'ancien (`masque_jeton`).
pub fn masque_jeton(corps: &str) -> String {
    let octets = corps.as_bytes();
    let mut i = 0;
    while let Some(d) = corps[i..].find("dz_") {
        let debut = i + d;
        let fin = debut + 3 + 43;
        let valide = fin <= octets.len() && octets[debut + 3..fin].iter().all(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_') && !octets.get(fin).is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_');
        if valide {
            let (secret, prefixe) = (&corps[debut..fin], &corps[debut..debut + 11]);
            return corps.replace(secret, "<JETON_MCP>").replace(prefixe, "<PREFIXE_JETON_MCP>");
        }
        i = debut + 3;
    }
    corps.to_string()
}

/// Compare le port à l'oracle ; rend la liste des écarts (« id : champ »).
pub fn ecarts(port: &[Value], oracle: &[Value]) -> Vec<String> {
    let mut o = Vec::new();
    if port.len() != oracle.len() {
        o.push(format!("nombre de cas : port {} contre oracle {}", port.len(), oracle.len()));
    }
    for (p, a) in port.iter().zip(oracle) {
        for champ in ["id", "statut", "entetes", "corps", "llm"] {
            if p[champ] != a[champ] {
                let (x, y) = (p[champ].to_string(), a[champ].to_string());
                let i = x.chars().zip(y.chars()).position(|(c, d)| c != d).unwrap_or(0);
                let debut = i.saturating_sub(60);
                o.push(format!("{} : {champ} diffère vers l'octet {i}\n   port   …{}\n   oracle …{}", chaine(a, "id"), x.chars().skip(debut).take(160).collect::<String>(), y.chars().skip(debut).take(160).collect::<String>()));
                break;
            }
        }
    }
    o
}

/// Écart 47 : le bouton FR/EN de l'ancien (`<button … onclick="cycleLang()">`, un script de page) est, dans le port, un lien vers `GET /lang?l=` (aucun JavaScript).
/// Seul cet élément est réécrit, dans les attendus, avant la comparaison ; le reste du corps reste comparé à l'octet. Rend aussi le nombre de pages concernées.
fn bouton_langue_en_lien(mut attendus: Vec<Value>) -> (Vec<Value>, usize) {
    const DEBUT: &str = "<button class=\"iconbtn\" type=\"button\" onclick=\"cycleLang()\" title=\"";
    let mut n = 0;
    for a in attendus.iter_mut() {
        let corps = a["corps"].as_str().unwrap_or("").to_string();
        let Some(i) = corps.find(DEBUT) else { continue };
        let reste = &corps[i + DEBUT.len()..];
        let (Some((titre, apres)), Some(fin)) = (reste.split_once("\">"), reste.find("</button>")) else { continue };
        let vers = if titre == "English" { "en" } else { "fr" };
        let maj = &apres[..fin - titre.len() - 2];
        a["corps"] = json!(format!("{}<a class=\"iconbtn\" href=\"/reporting/lang?l={vers}\" title=\"{titre}\">{maj}</a>{}", &corps[..i], &reste[fin + "</button>".len()..]));
        n += 1;
    }
    (attendus, n)
}

/// Écart 65 (ticket 4914) : la COQUILLE (de `<body>` à l'ouverture de `<main>`, et après `</main>`) est celle de Carbon, plus celle de l'ancienne interface.
/// Les attendus restent ceux de l'ancien code, jamais réécrits (recapturer exigerait de relancer l'image TypeScript, interdit sur vm-claude ; et ce serait
/// effacer l'oracle). Des deux côtés, la coquille devient un marqueur fixe ; le CONTENU de `<main>` reste comparé à l'octet.
/// Une page sans `<main` (réponse brute) est rendue telle quelle.
pub fn sans_coquille(corps: &str) -> String {
    let (Some(corps_debut), Some(main), Some(fin)) = (corps.find("<body>"), corps.find("<main"), corps.rfind("</main>")) else { return corps.to_string() };
    let Some(ouvrante) = corps[main..].find('>') else { return corps.to_string() };
    let debut_contenu = main + ouvrante + 1;
    if corps_debut > main || debut_contenu > fin {
        return corps.to_string();
    }
    format!("{}<body><COQUILLE>{}</main><COQUILLE>", &corps[..corps_debut], &corps[debut_contenu..fin])
}

fn sans_coquille_tous(mut v: Vec<Value>) -> Vec<Value> {
    for c in v.iter_mut() {
        if let Some(s) = c["corps"].as_str() {
            c["corps"] = json!(sans_coquille(s));
        }
    }
    v
}

#[test]
fn la_coquille_est_neutralisee_des_deux_cotes_et_le_contenu_reste_compare() {
    let ancien = "<body><div class=\"shell\"><aside>x</aside><div><header class=\"top\">y</header>\n<main><p>un</p></main></div></div></body></html>";
    let neuf = "<body><header class=\"hdr\">z</header><nav>n</nav><main><p>un</p></main><footer>f</footer></body></html>";
    assert_eq!(sans_coquille(ancien), sans_coquille(neuf));
    assert_ne!(sans_coquille(ancien), sans_coquille(&neuf.replace("<p>un</p>", "<p>deux</p>")), "un octet du contenu de main doit rester vu");
    assert_eq!(sans_coquille("not found"), "not found");
}

#[test]
fn les_cas_de_l_ancien_sont_rejoues_a_l_octet() {
    let entrees = include_str!("../../../oracle/u5/entrees.json");
    let attendus: Vec<Value> = serde_json::from_str(include_str!("../../../oracle/u5/attendus.json")).unwrap_or_else(|e| panic!("attendus.json : {e}"));
    assert!(attendus.len() >= 90, "le nombre de cas ne baisse jamais");
    let (attendus, remplaces) = bouton_langue_en_lien(attendus);
    let attendus = sans_coquille_tous(attendus);
    assert!(remplaces >= 90, "le bouton FR/EN de l'ancien doit se retrouver dans les pages : {remplaces}");
    let port = sans_coquille_tous(rejouer(entrees));
    let e = ecarts(&port, &attendus);
    assert!(e.is_empty(), "{} écarts sur {} cas :\n{}", e.len(), attendus.len(), e.iter().take(6).cloned().collect::<Vec<_>>().join("\n"));
}

#[test]
fn le_comparateur_voit_un_octet_de_difference() {
    let attendus: Vec<Value> = serde_json::from_str(include_str!("../../../oracle/u5/attendus.json")).unwrap_or_else(|e| panic!("attendus.json : {e}"));
    let mut copie = attendus.clone();
    let corps = copie[0]["corps"].as_str().unwrap_or("").replacen("<div", "<dip", 1);
    copie[0]["corps"] = json!(corps);
    assert_eq!(ecarts(&copie, &attendus).len(), 1);
    assert!(ecarts(&attendus, &attendus).is_empty());
}

#[test]
fn le_masque_de_jeton_ne_touche_que_le_secret_et_son_prefixe() {
    let secret = format!("dz_{}", "AbC-_9".repeat(7) + "Z");
    assert_eq!(secret.len(), 46);
    let page = format!("<div class=\"notice secret\">{secret}</div><td>{}…</td><td>dz_aaaaaaaa…</td>", &secret[..11]);
    assert_eq!(masque_jeton(&page), "<div class=\"notice secret\"><JETON_MCP></div><td><PREFIXE_JETON_MCP>…</td><td>dz_aaaaaaaa…</td>");
    let court = "<td>dz_aaaaaaaa…</td> dz_ dz_xx";
    assert_eq!(masque_jeton(court), court);
    let trop_long = format!("{secret}Q");
    assert_eq!(masque_jeton(&trop_long), trop_long, "43 caractères exactement");
}
