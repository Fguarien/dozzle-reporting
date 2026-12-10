//! `banc-capture oidc` : oracle de la porte OIDC de l'ancien (écart 55). L'ANCIEN code TypeScript (`oidc-gate.ts`, `openid-client`) tourne dans un conteneur jetable de
//! vm-compute-01, horloge figée par libfaketime, avec `OIDC_ISSUER` pointant un faux fournisseur HTTPS de CETTE machine (`oidc_banc.rs`, le même fichier que le port) :
//! `--add-host idp.test:<IP>` et `NODE_EXTRA_CA_CERTS` (le certificat auto-signé du banc). Aucun Authentik réel, aucun secret du parc, aucun appel LLM.
//! Un conteneur par scénario (les réglages d'environnement diffèrent), DEUX passes : identiques, sinon rien n'est écrit.

use crate::oidc_banc::{jouer, Idp, Rep};
use crate::tls_essai::fabriquer;
use crate::u5::{ecrire_horloge, image_faketime};
use crate::{attendre, client, fake, faux_llm, ip_locale, ssh, Nettoyage, Opts};
use serde_json::{json, Value};
use std::process::{Command, Stdio};
use std::time::Duration;

fn texte(v: &Value, k: &str) -> String {
    v.get(k).and_then(Value::as_str).unwrap_or("").to_string()
}

fn guillemets(v: &str) -> String {
    format!("'{}'", v.replace('\'', "'\\''"))
}

fn passe(o: &Opts, etiquette: &str, n: u16, e: &Value, pem_distant: &str, cert: &crate::tls_essai::Certificat) -> Result<Vec<Value>, String> {
    let ip = ip_locale(o)?;
    let now_s = e.get("now_s").and_then(Value::as_i64).ok_or("now_s absent")?;
    let secret = texte(e, "secret_session");
    let maintenant = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let mut sortie = Vec::new();
    for (k, sc) in e.get("scenarios").and_then(Value::as_array).ok_or("scenarios absents")?.iter().enumerate() {
        let idp = Idp::demarrer("0.0.0.0:0", "idp.test", cert);
        let dz = fake::dozzle(0, maintenant, Value::Null)?;
        let llm = faux_llm::Faux::demarrer("0.0.0.0:0")?;
        llm.scenario(&[]);
        let nom = format!("dzr-oidc-{}-{n}-{k}", std::process::id());
        let ft = format!("/tmp/dzr-oidcft-{}-{n}-{k}", std::process::id());
        ecrire_horloge(o, &ft, &texte(e, "horloge"))?;
        let (hport, lport) = (19500 + n, 19600 + n);
        let mut env: Vec<(String, String)> = vec![
            ("OIDC_ISSUER".into(), idp.emetteur()),
            ("OIDC_CLIENT_ID".into(), texte(e, "client_id")),
            ("OIDC_CLIENT_SECRET".into(), texte(e, "secret_client")),
            ("SESSION_SECRET".into(), secret.clone()),
            ("PUBLIC_URL".into(), texte(e, "public_url")),
        ];
        for (c, v) in sc.get("env").and_then(Value::as_object).map(|m| m.iter().collect::<Vec<_>>()).unwrap_or_default() {
            env.push((c.clone(), v.as_str().unwrap_or("").to_string()));
        }
        let env_docker: String = env.iter().map(|(c, v)| format!(" -e {c}={}", guillemets(v))).collect();
        let run = format!(
            "docker run -d --rm --name {nom} -p 127.0.0.1:{hport}:8095 --memory 512m --pids-limit 256 -v {ft}:/ft/horloge:ro -v {pem_distant}:/ft/ca.pem:ro --add-host idp.test:{ip} \
             -e NODE_EXTRA_CA_CERTS=/ft/ca.pem -e LD_PRELOAD=/usr/lib/faketime/libfaketime.so.1 -e FAKETIME_TIMESTAMP_FILE=/ft/horloge -e FAKETIME_NO_CACHE=1 -e FAKETIME_DONT_FAKE_MONOTONIC=1 \
             -e DOZZLE_URL=http://{ip}:{dp} -e DOZZLE_INSTANCE_NAME=oracle -e LLM_BASE_URL=http://{ip}:{lp} -e LLM_MODEL=faux-modele -e LLM_SUMMARY_MODEL=faux-modele -e LLM_LANGUAGE=en \
             -e DB_PATH=/tmp/oracle.db -e BASE_PATH=/reporting -e TZ=Europe/Brussels -e REVIEW_HOUR=99 -e DOZZLE_INSTANCE_ID=main -e WEBHOOK_BASE_URL=http://{ip}:8295 -e ASSETS_DIR=/nonexistent{env_docker} {etiquette}",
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
        if !attendre(Duration::from_secs(60), || client::requete(&base, "GET", "/reporting/auth/inconnue", &[], b"").is_ok()) {
            let logs = ssh(o, &format!("docker logs --tail 30 {nom} 2>&1")).unwrap_or_default();
            return Err(format!("l'ancien n'a pas répondu en 60 s (scénario {}) ; journal du conteneur :\n{logs}", texte(sc, "id")));
        }
        let etapes = jouer(sc, &idp, now_s, &secret, &mut |methode, chemin, entetes, corps| {
            let r = client::requete(&base, methode, chemin, entetes, corps.as_bytes())?;
            Ok(Rep { code: r.code, entetes: r.entetes, corps: r.corps })
        })
        .map_err(|m| format!("scénario {} : {m}", texte(sc, "id")))?;
        sortie.push(json!({"scenario": texte(sc, "id"), "etapes": etapes}));
        let _ = ssh(o, &format!("rm -f {ft}"));
        dz.arreter();
        drop(net);
    }
    Ok(sortie)
}

pub fn lancer(o: &Opts, entrees: &str, attendus: &str) -> Result<(), String> {
    let e: Value = serde_json::from_str(&std::fs::read_to_string(entrees).map_err(|e| format!("{entrees} : {e}"))?).map_err(|e| format!("{entrees} : {e}"))?;
    let base = crate::image(o)?;
    let etiquette = image_faketime(o, &base)?;
    let cert = fabriquer(&["idp.test"]);
    let pem_distant = format!("/tmp/dzr-oidc-ca-{}.pem", std::process::id());
    ssh(o, &format!("printf '%s' {} > {pem_distant} && chmod 644 {pem_distant}", guillemets(&cert.pem())))?;
    let r = (|| -> Result<(Vec<Value>, Vec<Value>), String> { Ok((passe(o, &etiquette, 1, &e, &pem_distant, &cert)?, passe(o, &etiquette, 2, &e, &pem_distant, &cert)?)) })();
    let _ = ssh(o, &format!("rm -f {pem_distant}"));
    let (p1, p2) = r?;
    if p1 != p2 {
        let diff: Vec<String> = p1.iter().zip(&p2).filter(|(a, b)| a != b).map(|(a, _)| texte(a, "scenario")).collect();
        let d = std::path::Path::new(attendus).with_extension("passe2.json");
        let _ = std::fs::write(&d, p2.iter().map(Value::to_string).collect::<Vec<_>>().join("\n"));
        let _ = std::fs::write(std::path::Path::new(attendus).with_extension("passe1.json"), p1.iter().map(Value::to_string).collect::<Vec<_>>().join("\n"));
        return Err(format!("les deux passes de l'ancien diffèrent ({}) ; passes 1 et 2 à côté de {}", diff.join(", "), d.display()));
    }
    let lignes: Vec<String> = p1.iter().map(Value::to_string).collect();
    std::fs::write(attendus, format!("[\n{}\n]\n", lignes.join(",\n"))).map_err(|e| e.to_string())?;
    println!("{} scénarios capturés depuis {etiquette}, deux passes identiques -> {attendus}", p1.len());
    Ok(())
}
