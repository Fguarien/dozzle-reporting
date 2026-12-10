//! `banc-capture u5` : oracle de l'interface (U5a). L'ANCIEN code TypeScript tourne dans un conteneur jetable sur vm-compute-01,
//! HORLOGE FIGÉE par libfaketime (image dérivée de `dzr-oracle:<sha>` : un `FROM`, un `RUN apk add libfaketime`), faux Dozzle SANS flux
//! d'événements (le collecteur de l'ancien n'écrit rien), faux LiteLLM scripté (le même fichier que les tests de l'appli).
//! Les données sont semées par les webhooks d'`oracle/u5/entrees.json`, chacun posé à son heure (fichier d'horloge relu à chaque appel :
//! `FAKETIME_TIMESTAMP_FILE`, sans cache), puis les cas HTTP sont rejoués à l'heure `horloge_cas`.
//! Pour chaque cas : statut, en-têtes de la liste ci-dessous, corps À PARTIR DE `<body>` (la tête est celle du socle, écart 37) et les requêtes
//! reçues par le faux LiteLLM pendant ce cas, À L'OCTET. DEUX passes sur deux conteneurs neufs : identiques, sinon rien n'est écrit.

use crate::{attendre, client, fake, faux_llm, ip_locale, ssh, Nettoyage, Opts};
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use std::time::Duration;

/// Masque nommé `JETON_MCP` (écart 51) : le secret d'un jeton MCP frappé par l'ancien (`dz_` + 43 caractères base64url) est aléatoire ; il devient
/// `<JETON_MCP>` et son préfixe de 11 caractères `<PREFIXE_JETON_MCP>`. Même fonction que `appli/src/pages/oracle.rs` (`masque_jeton`).
fn masque_jeton(corps: &str) -> String {
    let octets = corps.as_bytes();
    let mut i = 0;
    while let Some(d) = corps[i..].find("dz_") {
        let debut = i + d;
        let fin = debut + 3 + 43;
        let base64url = |c: &u8| c.is_ascii_alphanumeric() || *c == b'-' || *c == b'_';
        if fin <= octets.len() && octets[debut + 3..fin].iter().all(base64url) && !octets.get(fin).is_some_and(base64url) {
            let (secret, prefixe) = (&corps[debut..fin], &corps[debut..debut + 11]);
            return corps.replace(secret, "<JETON_MCP>").replace(prefixe, "<PREFIXE_JETON_MCP>");
        }
        i = debut + 3;
    }
    corps.to_string()
}

/// En-têtes comparés. Le reste est du transport : `Date`, `Connection`, `Keep-Alive`, et le cadrage du corps (l'ancien répond en `Transfer-Encoding: chunked`, le port en `Content-Length` : écart 41).
const ENTETES: [&str; 7] = ["content-type", "cache-control", "location", "x-frame-options", "referrer-policy", "x-content-type-options", "allow"];

pub(crate) fn image_faketime(o: &Opts, base: &str) -> Result<String, String> {
    let etiquette = base.replacen("dzr-oracle:", "dzr-oracle-ft2:", 1);
    if ssh(o, &format!("docker image inspect {etiquette} >/dev/null 2>&1 && echo oui")).map(|s| s.trim() == "oui").unwrap_or(false) {
        return Ok(etiquette);
    }
    ssh(o, &format!("printf 'FROM %s\\nUSER root\\nRUN apk add --no-cache libfaketime sqlite\\nUSER node\\n' {base} | docker build -q -t {etiquette} -"))?;
    Ok(etiquette)
}

pub(crate) fn ecrire_horloge(o: &Opts, fichier: &str, quand: &str) -> Result<(), String> {
    ssh(o, &format!("printf '%s\\n' '{quand}' > {fichier} && chmod 644 {fichier}")).map(|_| ())
}

fn texte(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

/// Semis : les MÊMES instructions SQL que le port (`semis` / `semis_apres` d'entrees.json), appliquées à la base de l'ancien par le CLI sqlite3 du conteneur.
fn semer(o: &Opts, nom: &str, sql: Option<&Value>) -> Result<(), String> {
    let Some(sql) = sql.and_then(Value::as_array) else { return Ok(()) };
    // Par paquets : un argument de commande ne dépasse pas 128 Ko.
    let mut paquet = String::from("PRAGMA busy_timeout=5000;\n");
    let sql: Vec<&str> = sql.iter().filter_map(Value::as_str).collect();
    for (i, instruction) in sql.iter().enumerate() {
        paquet.push_str(instruction);
        paquet.push('\n');
        if paquet.len() > 50_000 || i + 1 == sql.len() {
            ssh(o, &format!("printf '%s' '{}' | docker exec -i {nom} sqlite3 /tmp/oracle.db", paquet.replace('\'', "'\\''")))?;
            paquet = String::from("PRAGMA busy_timeout=5000;\n");
        }
    }
    Ok(())
}

fn passe(o: &Opts, etiquette: &str, n: u16, e: &Value) -> Result<Vec<Value>, String> {
    let maintenant = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let dz = fake::dozzle(0, maintenant, e.get("dozzle_logs").cloned().unwrap_or(Value::Null))?;
    let llm = faux_llm::Faux::demarrer("0.0.0.0:0")?;
    llm.scenario(e.get("llm").and_then(Value::as_array).map(Vec::as_slice).unwrap_or(&[]));
    let ip = ip_locale(o)?;
    let nom = format!("dzr-u5-{}-{n}", std::process::id());
    let ft = format!("/tmp/dzr-ft-{}-{n}", std::process::id());
    let webhooks = e.get("webhooks").and_then(Value::as_array).ok_or("entrees.json : webhooks absents")?;
    ecrire_horloge(o, &ft, &texte(&webhooks[0], "at"))?;
    let (hport, lport) = (19300 + n, 19400 + n);
    let run = format!(
        "docker run -d --rm --name {nom} -p 127.0.0.1:{hport}:8095 --memory 512m --pids-limit 256 -v {ft}:/ft/horloge:ro \
         -e LD_PRELOAD=/usr/lib/faketime/libfaketime.so.1 -e FAKETIME_TIMESTAMP_FILE=/ft/horloge -e FAKETIME_NO_CACHE=1 -e FAKETIME_DONT_FAKE_MONOTONIC=1 \
         -e DOZZLE_URL=http://{ip}:{dp} -e DOZZLE_INSTANCE_NAME=oracle -e LLM_BASE_URL=http://{ip}:{lp} -e LLM_MODEL=faux-modele -e LLM_SUMMARY_MODEL=faux-modele -e LLM_LANGUAGE=en \
         -e DB_PATH=/tmp/oracle.db -e UI_AUTH=none -e BASE_PATH=/reporting -e PUBLIC_URL=http://localhost:8095 -e TZ=Europe/Brussels -e REVIEW_HOUR=99 \
         -e DOZZLE_INSTANCE_ID=main -e WEBHOOK_BASE_URL=http://{ip}:8295 -e ASSETS_DIR=/nonexistent {etiquette}",
        dp = dz.port,
        lp = llm.port
    );
    let mut net = Nettoyage { o, nom: nom.clone(), tunnel: None };
    ssh(o, &run)?;
    net.tunnel = Some(
        Command::new("ssh")
            .args(["-p", &o.port_ssh.to_string(), "-o", "BatchMode=yes", "-o", "ExitOnForwardFailure=yes", "-N", "-L", &format!("127.0.0.1:{lport}:127.0.0.1:{hport}"), &o.hote])
            .stdin(Stdio::null())
            .spawn()
            .map_err(|e| format!("tunnel : {e}"))?,
    );
    let base = format!("127.0.0.1:{lport}");
    // Pas de `/healthz` : sans flux d'événements le collecteur n'est jamais « connecté » (503). La page `/ask` suffit.
    let pret = attendre(Duration::from_secs(60), || client::requete(&base, "GET", "/reporting/ask", &[], b"").map(|r| r.code == 200).unwrap_or(false));
    if !pret {
        let logs = ssh(o, &format!("docker logs --tail 30 {nom} 2>&1")).unwrap_or_default();
        return Err(format!("l'ancien n'a pas répondu en 60 s ; journal du conteneur :\n{logs}"));
    }
    semer(o, &nom, e.get("semis"))?;
    let json = [("Content-Type".to_string(), "application/json".to_string())];
    for w in webhooks {
        ecrire_horloge(o, &ft, &texte(w, "at"))?;
        std::thread::sleep(Duration::from_millis(1200));
        let r = client::requete(&base, "POST", "/reporting/hooks/dozzle/main", &json, texte(w, "corps").as_bytes())?;
        if r.code != 202 {
            return Err(format!("webhook de semis refusé : {} {}", r.code, String::from_utf8_lossy(&r.corps)));
        }
        // Laisse le résumé LLM (asynchrone dans l'ancien) revenir avant le webhook suivant.
        std::thread::sleep(Duration::from_millis(1500));
    }
    semer(o, &nom, e.get("semis_apres"))?;
    ecrire_horloge(o, &ft, &texte(e, "horloge_cas"))?;
    std::thread::sleep(Duration::from_millis(1200));
    let mut sortie = Vec::new();
    for c in e.get("cas").and_then(Value::as_array).ok_or("entrees.json : cas absents")? {
        let entetes: Vec<(String, String)> = c.get("entetes").and_then(Value::as_object).map(|m| m.iter().map(|(k, v)| (k.clone(), v.as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
        let avant = llm.journal().len();
        let r = client::requete(&base, &texte(c, "methode"), &texte(c, "chemin"), &entetes, texte(c, "corps").as_bytes())?;
        let journal: Vec<String> = llm.journal().into_iter().skip(avant).collect();
        // Masque nommé (adresse du faux Dozzle, port aléatoire à chaque passe) : le port affiche `DOZZLE_URL=http://dozzle:8080`.
        let corps = String::from_utf8_lossy(&r.corps).replace(&format!("http://{}:{}", ip, dz.port), "http://dozzle:8080");
        let corps = corps.find("<body>").map(|i| corps[i..].to_string()).unwrap_or(corps);
        let corps = masque_jeton(&corps);
        let hdr: Vec<Value> = ENTETES.iter().filter_map(|k| r.entete(k).map(|v| json!([k, v]))).collect();
        sortie.push(json!({"id": texte(c, "id"), "statut": r.code, "entetes": hdr, "corps": corps, "llm": journal}));
    }
    let _ = ssh(o, &format!("rm -f {ft}"));
    dz.arreter();
    drop(net);
    Ok(sortie)
}

pub fn lancer(o: &Opts, entrees: &str, attendus: &str) -> Result<(), String> {
    let e: Value = serde_json::from_str(&std::fs::read_to_string(entrees).map_err(|e| format!("{entrees} : {e}"))?).map_err(|e| format!("{entrees} : {e}"))?;
    let base = crate::image(o)?;
    let etiquette = image_faketime(o, &base)?;
    let (p1, p2) = (passe(o, &etiquette, 1, &e)?, passe(o, &etiquette, 2, &e)?);
    let diff: Vec<String> = p1.iter().zip(&p2).filter(|(a, b)| a != b).map(|(a, _)| texte(a, "id")).collect();
    if !diff.is_empty() || p1.len() != p2.len() {
        let d = std::path::Path::new(attendus).with_extension("passe2.json");
        let _ = std::fs::write(&d, p2.iter().map(Value::to_string).collect::<Vec<_>>().join("\n"));
        return Err(format!("les deux passes de l'ancien diffèrent ({} cas : {}) ; passe 2 dans {}", diff.len(), diff.join(", "), d.display()));
    }
    let lignes: Vec<String> = p1.iter().map(Value::to_string).collect();
    std::fs::write(attendus, format!("[\n{}\n]\n", lignes.join(",\n"))).map_err(|e| e.to_string())?;
    println!("{} cas capturés depuis {etiquette}, deux passes identiques -> {attendus}", p1.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::masque_jeton;

    #[test]
    fn masque_le_secret_et_son_prefixe_seulement() {
        let secret = format!("dz_{}Z", "AbC-_9".repeat(7));
        let page = format!("<b>{secret}</b><i>{}…</i><i>dz_aaaaaaaa…</i>", &secret[..11]);
        assert_eq!(masque_jeton(&page), "<b><JETON_MCP></b><i><PREFIXE_JETON_MCP>…</i><i>dz_aaaaaaaa…</i>");
        assert_eq!(masque_jeton("dz_court"), "dz_court");
    }
}
