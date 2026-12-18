//! Revue quotidienne des journaux par blocs (`reviewLogs`, `reviewHealth` de `src/llm/review.ts`).
//!
//! Lit 24 h de lignes warn/error/fatal de chaque conteneur `running`, les dédoublonne par forme, découpe les preuves en blocs de
//! `LLM_CHUNK_CHARS`, demande au modèle quels problèmes valent le temps de l'opérateur, puis réconcilie les `findings` : nouveau → `open`,
//! revu → `ongoing`, absent → `resolved`, `resolved` revu → `open` + `reopened+1`. Ticket 3530 : chaque bloc retente sur
//! `LLM_SUMMARY_MODEL` avant d'être compté en échec ; un bloc en échec ne protège que les constats de SES conteneurs.
//!
//! **Écart 66 (voulu, tickets 4918 et 4857)** : l ancien code TypeScript passait toutes les lignes warn/error au modèle ; celui-ci écarte d abord les
//! coupures du client (`context canceled`, `broken pipe`) et les erreurs d une seule `remote_ip` des journaux Caddy ([`super::classe`]). Seule la
//! revue des conteneurs Caddy change : le banc de parité (`oracle/u4`, 0 ligne de ce genre) reste identique, le schéma et le courriel aussi.
//!
//! **Écart 67 (voulu, ticket 5113)** : une ligne Caddy de plus de 400 caractères commence par `error`, `status` et `remote_ip`, que la coupe
//! perdait ([`super::classe::preuve`]). Les autres lignes gardent la coupe d'avant.

use super::classe;
use super::{chat, long16, Llm};
use crate::alerts::tranche16;
use crate::auth::espace_js;
use crate::horloge;
use crate::jsjson::{self, J};
use crate::source::dozzle::Dozzle;
use crate::store::{kv_get, kv_set, Db, Val};
use std::collections::{HashMap, HashSet};

/// Ce que la revue demande à la source des journaux : un outil du MCP natif de Dozzle, arguments déjà écrits.
pub trait Outils {
    fn outil(&mut self, nom: &str, args: &str) -> Result<String, String>;
}

impl Outils for Dozzle {
    fn outil(&mut self, nom: &str, args: &str) -> Result<String, String> {
        self.outil_ordonne(nom, args).map_err(|e| e.message)
    }
}

struct Ligne {
    niveau: String,
    /// `None` : `message` absent (`undefined` en JavaScript).
    message: Option<String>,
}

/// `containerLines` du TS (sans `query`) : `get_container_logs`, puis les lignes JSON dont le niveau est demandé.
fn lignes_du_conteneur(o: &mut dyn Outils, hote: &str, id: &str, depuis: i64, niveaux: &[&str], limite: i64) -> Result<Vec<Ligne>, String> {
    // Même ordre de clés que le TS : host, container_id, limit, start (`level` seulement pour un niveau unique).
    let mut args = vec![("host", J::Str(hote.into())), ("container_id", J::Str(id.into())), ("limit", J::Num(limite as f64)), ("start", J::Str(horloge::iso(depuis)))];
    if let [un] = niveaux {
        args.push(("level", J::Str((*un).into())));
    }
    let args = jsjson::chaine(&J::Obj(args.into_iter().map(|(k, v)| (k.to_string(), v)).collect()));
    let texte = o.outil("get_container_logs", &args)?;
    let mut sortie = vec![];
    for l in texte.split('\n') {
        if !l.trim_start_matches(espace_js).starts_with('{') {
            continue;
        }
        let Ok(j) = jsjson::lire(l) else { continue };
        let niveau_brut = j.get("level");
        if !niveaux.is_empty() && !niveaux.contains(&jsjson::interpole(niveau_brut).as_str()) {
            continue;
        }
        let niveau = match niveau_brut {
            None | Some(J::Null) => "unknown".to_string(),
            Some(x) => x.en_chaine(),
        };
        // Un `message` absent est `undefined` : le TS lève au `.replace` suivant (message de V8 reproduit par `lire_ligne`).
        let message = match j.get("message") {
            Some(J::Str(s)) => Some(s.clone()),
            Some(x) => Some(jsjson::chaine(x)),
            None => None,
        };
        sortie.push(Ligne { niveau, message });
    }
    Ok(sortie)
}

/// Remplace chaque suite de chiffres ASCII par `#` (`/\d+/g`).
pub(super) fn forme(m: &str) -> String {
    let mut o = String::new();
    let mut dans = false;
    for c in m.chars() {
        if c.is_ascii_digit() {
            if !dans {
                o.push('#');
            }
            dans = true;
        } else {
            dans = false;
            o.push(c);
        }
    }
    o
}

struct Vue {
    n: i64,
    msg: String,
    niveau: String,
}

fn invite(llm: &Llm, connus: &str) -> String {
    format!(
        "You review 24 hours of Docker container warning/error logs and report only problems worth an operator's time. Answer in {}. \
Return JSON {{\"findings\":[{{\"key\":string,\"severity\":\"low\"|\"medium\"|\"high\"|\"critical\",\"containers\":[string],\"headline\":string,\"why\":string,\"fix\":string}}]}}. \
key: a stable kebab-case id for the underlying problem (reuse a known key when it is the same problem). \
Report a problem ONLY if the evidence shows it repeating (×2 or more) or a fatal/panic, AND it plausibly breaks or degrades the service (failed connections, auth failures, crashes, data errors, full disks). \
NEVER report: startup/configuration advisories (Redis vm.overcommit_memory, transparent huge pages, \"no password set\"), deprecation notices, single retries that recovered, debug chatter, or warnings a healthy service emits by design. \
When unsure, leave it out: an empty list is a good answer. Severity: critical = service down or data loss; high = a feature is broken for users; medium = degraded or failing in the background; low = worth a look. \
Write every headline, why and fix in the requested language, quoting the exact error text. \
Known open findings (reuse their key if still present): {connus}",
        llm.langue()
    )
}

/// Revue complète. `instance` : l'unique instance (écart 23) ; `now` : l'horloge de la revue (ms). Rend `(trouvés, résolus)`.
pub fn review_logs(db: &Db, llm: &Llm, instance: &str, outils: &mut dyn Outils, log: &dyn Fn(&str), now: i64) -> Result<(i64, i64), String> {
    let en_cours = db.requete("SELECT instance_id, id, host, name FROM containers WHERE state='running' AND last_seen > ?", &[Val::Int(now - 3_600_000)])?;
    let mut preuves: Vec<String> = vec![];
    // Écart 32 : lecture séquentielle (le TS : 8 à la fois) ; l'ordre des preuves est celui des lignes de `containers`.
    for l in &en_cours {
        let t = |i: usize| l[i].texte().unwrap_or("").to_string();
        let (inst, id, hote, nom) = (t(0), t(1), t(2), t(3));
        if inst != instance {
            continue;
        }
        let lues = match lignes_du_conteneur(outils, &hote, &id, now - 86_400_000, &["warn", "error", "fatal"], 300) {
            Ok(v) => v,
            Err(e) => {
                // Un conteneur éphémère disparaît entre l'instantané et la lecture : pas une ligne de journal.
                if !e.to_ascii_lowercase().contains("not found") {
                    log(&format!("review: {nom}: {e}"));
                }
                continue;
            }
        };
        if lues.is_empty() {
            continue;
        }
        // Écart 66 (tickets 4918, 4857) : les coupures du client et les erreurs d une seule IP ne sont pas une preuve (`classe.rs`).
        let messages: Vec<Option<&str>> = lues.iter().map(|x| x.message.as_deref()).collect();
        let (gardees, bilan) = classe::trier(&messages);
        if bilan.client + bilan.une_source > 0 {
            log(&format!("review: {nom}: {} client-side aborts and {} single-source events set aside", bilan.client, bilan.une_source));
        }
        let retenues: Vec<&Ligne> = lues.iter().zip(gardees).filter(|(_, g)| *g).map(|(x, _)| x).collect();
        if retenues.is_empty() {
            continue;
        }
        // Dédoublonnage par forme : une boucle bruyante n'écrase pas le reste.
        let mut ordre: Vec<String> = vec![];
        let mut vues: HashMap<String, Vue> = HashMap::new();
        let mut echec = None;
        for x in &retenues {
            let Some(msg) = x.message.as_ref() else {
                echec = Some("Cannot read properties of undefined (reading 'replace')");
                break;
            };
            let k = tranche16(&forme(msg), 160);
            if let Some(e) = vues.get_mut(&k) {
                e.n += 1;
            } else {
                ordre.push(k.clone());
                vues.insert(k, Vue { n: 1, msg: classe::preuve(msg, 400), niveau: x.niveau.clone() });
            }
        }
        if let Some(m) = echec {
            if !m.to_ascii_lowercase().contains("not found") {
                log(&format!("review: {nom}: {m}"));
            }
            continue;
        }
        let mut haut: Vec<&Vue> = ordre.iter().filter_map(|k| vues.get(k)).collect();
        haut.sort_by_key(|v| std::cmp::Reverse(v.n));
        haut.truncate(8);
        preuves.push(format!("## {nom}\n{}", haut.iter().map(|t| format!("- [{} ×{}] {}", t.niveau, t.n, t.msg)).collect::<Vec<_>>().join("\n")));
    }
    let connus = db.requete("SELECT fingerprint, headline, containers FROM findings WHERE status IN ('open','ongoing')", &[])?;
    let connus_json = jsjson::chaine(&J::Arr(connus.iter().map(|k| J::Obj(vec![("key".into(), J::Str(k[0].texte().unwrap_or("").into())), ("headline".into(), J::Str(k[1].texte().unwrap_or("").into()))])).collect()));
    let mut trouves: Vec<J> = vec![];
    // Blocs : un gros parc reste dans le contexte du modèle. Ticket 3530 : les noms par bloc, pour qu'un bloc en échec ne protège que les siens.
    let mut blocs: Vec<String> = vec![];
    let mut noms_blocs: Vec<Vec<String>> = vec![];
    let (mut cur, mut cur_noms) = (String::new(), Vec::<String>::new());
    for e in &preuves {
        if (long16(&cur) + long16(e)) as f64 > llm.chunk_chars {
            blocs.push(std::mem::take(&mut cur));
            noms_blocs.push(std::mem::take(&mut cur_noms));
        }
        cur.push_str(e);
        cur.push_str("\n\n");
        cur_noms.push(e[3..e.find('\n').unwrap_or(e.len())].to_string());
    }
    if !cur.is_empty() {
        blocs.push(cur);
        noms_blocs.push(cur_noms);
    }
    let (mut echecs, mut derniere_erreur) = (0usize, String::new());
    let mut non_revus: HashSet<String> = HashSet::new();
    let systeme = invite(llm, &connus_json);
    for (ci, ch) in blocs.iter().enumerate() {
        let sortie = match chat(llm, &llm.model, &systeme, ch, true) {
            Ok(s) => s,
            Err(premiere) => {
                if !llm.summary_model.is_empty() && llm.summary_model != llm.model {
                    match chat(llm, &llm.summary_model, &systeme, ch, true) {
                        Ok(s) => {
                            log(&format!("review: {} failed ({}), chunk answered by {}", llm.model, tranche16(&premiere, 120), llm.summary_model));
                            s
                        }
                        Err(e2) => {
                            echecs += 1;
                            non_revus.extend(noms_blocs[ci].iter().cloned());
                            derniere_erreur = format!("{}: {} / {}: {}", llm.model, tranche16(&premiere, 160), llm.summary_model, tranche16(&e2, 160));
                            log(&format!("review: chunk failed: {derniere_erreur}"));
                            continue;
                        }
                    }
                } else {
                    // Un bloc lent ou en échec ne perd pas toute la revue.
                    echecs += 1;
                    non_revus.extend(noms_blocs[ci].iter().cloned());
                    derniere_erreur = tranche16(&premiere, 300);
                    log(&format!("review: chunk failed: {premiere}"));
                    continue;
                }
            }
        };
        match jsjson::lire(&sortie) {
            Ok(J::Null) | Err(_) => log("review: unparsable LLM answer, chunk skipped"),
            Ok(j) => match j.get("findings") {
                None | Some(J::Null) => {}
                // `concat` d'un tableau ajoute ses éléments ; d'une autre valeur, la valeur elle-même.
                Some(J::Arr(v)) => trouves.extend(v.iter().cloned()),
                Some(x) => trouves.push(x.clone()),
            },
        }
    }
    let mut cles_vues: HashSet<String> = HashSet::new();
    for f in &trouves {
        if matches!(f, J::Null) {
            return Err("Cannot read properties of null (reading 'key')".into());
        }
        // Écart 33 : `key`, `headline`, `severity`, `why`, `fix` qui ne sont pas des chaînes sont traités comme absents.
        let chaine = |n: &str| match f.get(n) {
            Some(J::Str(s)) if !s.is_empty() => Some(s.clone()),
            _ => None,
        };
        let (Some(cle), Some(titre)) = (chaine("key"), chaine("headline")) else { continue };
        cles_vues.insert(cle.clone());
        let gravite = match f.get("severity") {
            Some(J::Null) | None => "medium".to_string(),
            Some(x) => x.en_chaine(),
        };
        let conteneurs = match f.get("containers") {
            None | Some(J::Null) => "[]".to_string(),
            Some(x) => jsjson::chaine(x),
        };
        let texte_ou_null = |n: &str| match f.get(n) {
            Some(J::Str(s)) => Val::Text(s.clone()),
            _ => Val::Null,
        };
        db.requete(
            "INSERT INTO findings(created,updated,last_seen,instance_id,fingerprint,severity,status,containers,headline,why,fix)
       VALUES(?,?,?,?,?,?,'open',?,?,?,?)
       ON CONFLICT(fingerprint) DO UPDATE SET updated=excluded.updated,last_seen=excluded.last_seen,severity=excluded.severity,
         status=CASE WHEN findings.status='resolved' THEN 'open' ELSE 'ongoing' END, resolved_at=NULL,
         reopened=findings.reopened + CASE WHEN findings.status='resolved' THEN 1 ELSE 0 END,
         containers=excluded.containers,headline=excluded.headline,why=excluded.why,fix=excluded.fix",
            &[Val::Int(now), Val::Int(now), Val::Int(now), Val::Text(instance.into()), Val::Text(cle), Val::Text(gravite), Val::Text(conteneurs), Val::Text(titre), texte_ou_null("why"), texte_ou_null("fix")],
        )?;
    }
    let mut resolus = 0;
    // Un bloc en échec = des conteneurs non revus : LEURS constats ne sont pas « partis ». Les autres se résolvent (3530). Un constat sans
    // liste de conteneurs ne peut pas être placé : il attend une revue complète.
    for k in &connus {
        let empreinte = k[0].texte().unwrap_or("").to_string();
        let noms: Vec<String> = match jsjson::lire(k[2].texte().unwrap_or("[]"))? {
            J::Arr(v) => v.into_iter().filter_map(|x| if let J::Str(s) = x { Some(s) } else { None }).collect(),
            _ => vec![],
        };
        if echecs > 0 && (noms.is_empty() || noms.iter().any(|n| non_revus.contains(n))) {
            continue;
        }
        if !cles_vues.contains(&empreinte) {
            db.requete("UPDATE findings SET status='resolved', resolved_at=?, updated=? WHERE fingerprint=?", &[Val::Int(now), Val::Int(now), Val::Text(empreinte)])?;
            resolus += 1;
        }
    }
    // Ticket 3530 : se souvenir si la revue était complète, pour distinguer les statuts figés.
    kv_set(db, "review:last_run", &now.to_string())?;
    if echecs > 0 {
        kv_set(db, "review:last_error", &format!("{echecs}/{} chunks failed — {derniere_erreur}", blocs.len()))?;
    } else {
        kv_set(db, "review:last_ok", &now.to_string())?;
        kv_set(db, "review:last_error", "")?;
    }
    log(&format!("review: {} containers with warnings, {} chunks ({echecs} failed), {} findings, {resolus} resolved", preuves.len(), blocs.len(), trouves.len()));
    Ok((trouves.len() as i64, resolus))
}

/// Ticket 3530 : dernière revue complète, et pourquoi la dernière n'était pas complète (vide = elle l'était).
pub fn review_health(db: &Db) -> Result<(i64, i64, String), String> {
    let n = |k: &str| -> Result<i64, String> { Ok(kv_get(db, k)?.and_then(|v| v.parse::<i64>().ok()).unwrap_or(0)) };
    Ok((n("review:last_ok")?, n("review:last_run")?, kv_get(db, "review:last_error")?.unwrap_or_default()))
}
