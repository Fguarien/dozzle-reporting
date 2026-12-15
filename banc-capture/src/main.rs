//! banc-capture — harnais d'enregistrement de l'oracle de dozzle-reporting (ticket 4216, phase 1).
//!
//! Lance l'appli TypeScript EN CONTENEUR JETABLE sur vm-compute-01 (jamais l'instance de prod, jamais
//! en écriture sur un vrai service, aucun secret : faux Dozzle, faux LLM, `UI_AUTH=none`), la nourrit
//! de données fixes (flux SSE du faux Dozzle, webhooks d'alertes), rejoue une liste de cas HTTP
//! (`oracle/cas.tsv`) et enregistre chaque réponse à l'octet, masques nommés appliqués.
//! DEUX passes sur deux conteneurs neufs : ce qui diffère entre elles est du BRUIT, classé
//! (valeurs / ordre / lignes) et jamais normalisé dans le port.
//!
//! Sous-commandes :
//!   reseau                 le conteneur joint-il le faux serveur de cette machine ? (diagnostic)
//!   image                  construit l'image oracle sur vm-compute-01 depuis le dépôt TS (git ls-files)
//!   comparer A B           compare deux dossiers de captures (oracle contre port), rc≠0 au premier écart
//!   capture [--cas F] [--sortie D]   deux passes, écrit D/<cas>/reponse.txt, D/bruit.tsv, D/journal-*.txt
//! Options communes : --ts-src DIR (défaut : le clone TS du vault), --hote user@ip, --port-ssh N.

mod client;
mod fake;
// Le MÊME fichier que les tests de l'appli : un seul faux LiteLLM pour l'ancien code (ici) et pour le port (là-bas).
#[path = "../../appli/src/llm/faux.rs"]
mod faux_llm;
#[path = "../../appli/src/source/faux_mcp.rs"]
mod faux_mcp;
mod masques;
mod oidc;
// Le MÊME fichier que les tests de l'appli : le faux fournisseur OIDC en HTTPS et le déroulé des scénarios (écart 55). `crate::tls_essai` est le chemin que le fichier partagé
// utilise aussi dans l'appli.
#[allow(dead_code)]
#[path = "../../appli/src/source/tls_essai.rs"]
mod tls_essai;
#[path = "../../appli/src/auth/oidc_banc.rs"]
mod oidc_banc;
mod u5;

use std::net::UdpSocket;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const NODE_IMAGE: &str = "node:24-alpine@sha256:06d7adf3e0ef61a13f1d28682726366f97a15aa1888c934d3ecec86c33918b53";

struct Opts {
    ts_src: PathBuf,
    hote: String,
    port_ssh: u16,
    cas: PathBuf,
    sortie: PathBuf,
}

struct Cas {
    id: String,
    methode: String,
    chemin: String,
    entetes: Vec<(String, String)>,
    corps: String,
}

fn ssh(o: &Opts, cmd: &str) -> Result<String, String> {
    let sortie = Command::new("ssh")
        .args(["-p", &o.port_ssh.to_string(), "-o", "BatchMode=yes", "-o", "ConnectTimeout=10", &o.hote, cmd])
        .output()
        .map_err(|e| format!("ssh : {e}"))?;
    let texte = String::from_utf8_lossy(&sortie.stdout).to_string();
    if sortie.status.success() {
        Ok(texte)
    } else {
        Err(format!("ssh `{cmd}` rc={:?} : {}", sortie.status.code(), String::from_utf8_lossy(&sortie.stderr).trim()))
    }
}

/// Adresse LAN de cette machine, telle que vm-compute-01 la voit (aucun paquet envoyé).
fn ip_locale(o: &Opts) -> Result<String, String> {
    let ip_hote = o.hote.rsplit('@').next().unwrap_or("");
    let s = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    s.connect((ip_hote, 9)).map_err(|e| e.to_string())?;
    Ok(s.local_addr().map_err(|e| e.to_string())?.ip().to_string())
}

fn sha_ts(o: &Opts) -> Result<String, String> {
    let sortie = Command::new("git").arg("-C").arg(&o.ts_src).args(["rev-parse", "--short=12", "HEAD"]).output().map_err(|e| e.to_string())?;
    let sha = String::from_utf8_lossy(&sortie.stdout).trim().to_string();
    if sha.is_empty() { Err("git rev-parse HEAD vide".into()) } else { Ok(sha) }
}

fn image(o: &Opts) -> Result<String, String> {
    let sha = sha_ts(o)?;
    let etiquette = format!("dzr-oracle:{sha}");
    if ssh(o, &format!("docker image inspect {etiquette} >/dev/null 2>&1 && echo oui")).map(|s| s.trim() == "oui").unwrap_or(false) {
        println!("image {etiquette} déjà présente");
        return Ok(etiquette);
    }
    let liste = Command::new("git").arg("-C").arg(&o.ts_src).args(["ls-files", "-z"]).output().map_err(|e| e.to_string())?;
    let mut tar = Command::new("tar").current_dir(&o.ts_src).args(["--null", "-T", "-", "-cf", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().map_err(|e| format!("tar : {e}"))?;
    if let Some(mut e) = tar.stdin.take() {
        use std::io::Write;
        e.write_all(&liste.stdout).map_err(|e| e.to_string())?;
    }
    let tar_out = tar.stdout.take().ok_or("tar sans sortie")?;
    let distant = format!("rm -rf ~/oracle-ts/ctx && mkdir -p ~/oracle-ts/ctx && tar -xf - -C ~/oracle-ts/ctx && docker build -q -t {etiquette} ~/oracle-ts/ctx");
    let sortie = Command::new("ssh")
        .args(["-p", &o.port_ssh.to_string(), "-o", "BatchMode=yes", &o.hote, &distant])
        .stdin(tar_out)
        .output()
        .map_err(|e| format!("ssh : {e}"))?;
    let _ = tar.wait();
    if !sortie.status.success() {
        return Err(format!("docker build : {}", String::from_utf8_lossy(&sortie.stderr).chars().rev().take(600).collect::<String>().chars().rev().collect::<String>()));
    }
    println!("image {etiquette} construite : {}", String::from_utf8_lossy(&sortie.stdout).trim());
    Ok(etiquette)
}

fn reseau(o: &Opts) -> Result<(), String> {
    let ip = ip_locale(o)?;
    let f = fake::llm()?;
    let cmd = format!("docker run --rm --entrypoint wget {NODE_IMAGE} -qO- -T4 http://{ip}:{}/chat/completions --post-data='{{}}'", f.port);
    let r = ssh(o, &cmd);
    f.arreter();
    println!("conteneur sur {} -> {ip}:{} : {}", o.hote, f.port, match &r { Ok(s) => format!("joint, réponse {} octets", s.len()), Err(e) => format!("ÉCHEC {e}") });
    r.map(|_| ())
}

fn lire_cas(chemin: &Path) -> Result<Vec<Cas>, String> {
    let texte = std::fs::read_to_string(chemin).map_err(|e| format!("{} : {e}", chemin.display()))?;
    let mut cas = Vec::new();
    for ligne in texte.lines().filter(|l| !l.starts_with('#') && !l.trim().is_empty()) {
        let c: Vec<&str> = ligne.split('\t').collect();
        if c.len() < 3 {
            return Err(format!("cas illisible : {ligne}"));
        }
        let entetes = c.get(3).unwrap_or(&"").split(';').filter_map(|kv| kv.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect();
        cas.push(Cas { id: c[0].into(), methode: c[1].into(), chemin: c[2].into(), entetes, corps: c.get(4).unwrap_or(&"").to_string() });
    }
    Ok(cas)
}

/// Supprime le conteneur jetable et ferme le tunnel, quoi qu'il arrive.
struct Nettoyage<'a> {
    o: &'a Opts,
    nom: String,
    tunnel: Option<Child>,
}

impl Drop for Nettoyage<'_> {
    fn drop(&mut self) {
        if let Some(t) = self.tunnel.as_mut() {
            let _ = t.kill();
            let _ = t.wait();
        }
        let _ = ssh(self.o, &format!("docker rm -f {} >/dev/null 2>&1; true", self.nom));
    }
}

const WEBHOOKS: [&str; 5] = [
    r#"{"id":"n1","type":"log","container":{"id":"c1aaaaaaaaaa","name":"web-1","hostId":"h1","hostName":"vm-a"},"log":{"message":"connection refused to 10.0.0.5:5432","timestamp":1796000000000,"level":"error"},"subscription":{"id":9,"name":"[reporting] errors"},"timestamp":"2026-12-08T10:00:00Z"}"#,
    r#"{"id":"n2","type":"log","container":{"id":"c1aaaaaaaaaa","name":"web-1","hostId":"h1","hostName":"vm-a"},"log":{"message":"connection refused to 10.0.0.9:5432","timestamp":1796000001000,"level":"error"},"subscription":{"id":9,"name":"[reporting] errors"},"timestamp":"2026-12-08T10:00:01Z"}"#,
    r#"{"id":"n3","type":"event","container":{"id":"c2bbbbbbbbbb","name":"db-1","hostId":"h1","hostName":"vm-a"},"event":{"name":"die","actorId":"c2bbbbbbbbbb","attributes":{"exitCode":"137"}},"subscription":{"id":10,"name":"[reporting] die"},"timestamp":"2026-12-08T10:00:02Z"}"#,
    r#"{"id":"n4","type":"metric","container":{"id":"c3cccccccccc","name":"web-2","hostId":"h2","hostName":"vm-b"},"stat":{"cpu":95.2,"memory":40.1,"memoryUsage":80000000},"subscription":{"id":11,"name":"[reporting] cpu","metricExpression":"cpu >= 90"},"timestamp":"2026-12-08T10:00:03Z"}"#,
    r#"{"id":"n5","type":"log","container":{"id":"c3cccccccccc","name":"web-2","hostId":"h2","hostName":"vm-b"},"log":{"message":"slow request 4821 ms","timestamp":1796000004000,"level":"warn"},"subscription":{"id":9,"name":"[reporting] errors"},"timestamp":"2026-12-08T10:00:04Z"}"#,
];

type Rep = (String, Vec<u8>, Vec<(&'static str, usize)>);

struct Passe {
    reponses: Vec<Rep>,
    journal_dozzle: String,
    journal_llm: String,
}

fn attendre<F: FnMut() -> bool>(max: Duration, mut ok: F) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < max {
        if ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    false
}

fn passe(o: &Opts, etiquette: &str, n: u16, cas: &[Cas]) -> Result<Passe, String> {
    let ms = masques::masques()?;
    let maintenant = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let dz = fake::dozzle(90, maintenant, serde_json::Value::Null)?;
    let llm = fake::llm()?;
    let ip = ip_locale(o)?;
    let nom = format!("dzr-oracle-{}-{n}", std::process::id());
    let (hport, lport) = (19100 + n, 19200 + n);
    let run = format!(
        "docker run -d --rm --name {nom} -p 127.0.0.1:{hport}:8095 --memory 512m --pids-limit 256 \
         -e DOZZLE_URL=http://{ip}:{dp} -e LLM_BASE_URL=http://{ip}:{lp} -e LLM_MODEL=faux-modele -e LLM_SUMMARY_MODEL=faux-modele -e LLM_LANGUAGE=en \
         -e UI_AUTH=none -e BASE_PATH=/reporting -e PUBLIC_URL=http://localhost:8095 -e TZ=Europe/Brussels -e BUCKET_SECONDS=2 -e REVIEW_HOUR=99 \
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
    let pret = attendre(Duration::from_secs(60), || client::requete(&base, "GET", "/healthz", &[], b"").map(|r| r.code == 200).unwrap_or(false));
    if !pret {
        let logs = ssh(o, &format!("docker logs --tail 30 {nom} 2>&1")).unwrap_or_default();
        return Err(format!("healthz jamais 200 en 60 s (collecteur non connecté ?) ; journal du conteneur :\n{logs}"));
    }
    let json = [("Content-Type".to_string(), "application/json".to_string())];
    for w in WEBHOOKS {
        let r = client::requete(&base, "POST", "/reporting/hooks/dozzle/main", &json, w.as_bytes())?;
        if r.code != 202 {
            return Err(format!("webhook de semis refusé : {} {}", r.code, String::from_utf8_lossy(&r.corps)));
        }
    }
    // Laisse le collecteur remplir les tampons (BUCKET_SECONDS=2), l'ingestion des logs passer et le faux LLM répondre.
    std::thread::sleep(Duration::from_secs(14));
    let mut reponses = Vec::new();
    for c in cas {
        let r = client::requete(&base, &c.methode, &c.chemin, &c.entetes, c.corps.as_bytes())?;
        let mut brut = format!("HTTP {}\n", r.code).into_bytes();
        for nom in ["content-type", "cache-control", "location", "set-cookie", "x-frame-options", "referrer-policy", "x-content-type-options", "www-authenticate", "mcp-session-id", "allow"] {
            if let Some(v) = r.entete(nom) {
                brut.extend_from_slice(format!("{nom}: {v}\n").as_bytes());
            }
        }
        brut.extend_from_slice(format!("transfert: {}\n\n", if r.chunked { "chunked" } else { "content-length" }).as_bytes());
        brut.extend_from_slice(&r.corps);
        let (masque, compte) = masques::appliquer(&ms, &brut);
        reponses.push((c.id.clone(), masque, compte));
    }
    let (jd, jl) = (dz.journal_texte(), llm.journal_texte());
    dz.arreter();
    llm.arreter();
    drop(net);
    Ok(Passe { reponses, journal_dozzle: jd, journal_llm: jl })
}

fn capture(o: &Opts) -> Result<(), String> {
    let cas = lire_cas(&o.cas)?;
    let etiquette = image(o)?;
    let (p1, p2) = (passe(o, &etiquette, 1, &cas)?, passe(o, &etiquette, 2, &cas)?);
    std::fs::create_dir_all(&o.sortie).map_err(|e| e.to_string())?;
    let mut bruit = String::from("# cas\tstatut\tbruit entre les deux passes (après masques)\tmasques utilisés\n");
    let (mut propres, mut autres) = (0, 0);
    for ((id, a, comptes), (_, b, _)) in p1.reponses.iter().zip(&p2.reponses) {
        let classe = masques::classer(a, b);
        if classe == masques::Bruit::Propre { propres += 1 } else { autres += 1 }
        let dossier = o.sortie.join(id);
        std::fs::create_dir_all(&dossier).map_err(|e| e.to_string())?;
        std::fs::write(dossier.join("reponse.txt"), a).map_err(|e| e.to_string())?;
        if classe != masques::Bruit::Propre {
            std::fs::write(dossier.join("reponse-passe2.txt"), b).map_err(|e| e.to_string())?;
        }
        let statut = String::from_utf8_lossy(a).lines().next().unwrap_or("").to_string();
        let utilises: Vec<String> = comptes.iter().map(|(n, k)| format!("{n}x{k}")).collect();
        bruit.push_str(&format!("{id}\t{statut}\t{classe:?}\t{}\n", utilises.join(",")));
    }
    std::fs::write(o.sortie.join("bruit.tsv"), bruit).map_err(|e| e.to_string())?;
    std::fs::write(o.sortie.join("journal-dozzle-passe1.txt"), &p1.journal_dozzle).map_err(|e| e.to_string())?;
    std::fs::write(o.sortie.join("journal-llm-passe1.txt"), &p1.journal_llm).map_err(|e| e.to_string())?;
    std::fs::write(o.sortie.join("meta.txt"), format!("image={etiquette}\ncas={}\n", cas.len())).map_err(|e| e.to_string())?;
    println!("{} cas capturés depuis {etiquette} : {propres} identiques entre les deux passes, {autres} avec bruit (voir bruit.tsv)", cas.len());
    Ok(())
}

/// `banc-capture llm-faux --port N` : le faux LiteLLM de l'unité 4, au premier plan (interrompu par l'appelant).
fn faux_llm_servir(port: u16) -> Result<(), String> {
    let f = faux_llm::Faux::demarrer(&format!("0.0.0.0:{port}"))?;
    println!("faux LiteLLM sur :{}", f.port);
    loop {
        std::thread::sleep(Duration::from_secs(3600));
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let valeur = |nom: &str| args.iter().position(|a| a == nom).and_then(|i| args.get(i + 1)).cloned();
    let o = Opts {
        ts_src: PathBuf::from(valeur("--ts-src").unwrap_or_else(|| "/home/parallels/homelab-vault/10-stacks/dozzle-reporting/src".into())),
        hote: valeur("--hote").unwrap_or_else(|| "vm-compute-01@10.234.1.121".into()),
        port_ssh: valeur("--port-ssh").and_then(|p| p.parse().ok()).unwrap_or(2522),
        cas: PathBuf::from(valeur("--cas").unwrap_or_else(|| "oracle/cas.tsv".into())),
        sortie: PathBuf::from(valeur("--sortie").unwrap_or_else(|| "oracle/captures".into())),
    };
    let r = match args.first().map(String::as_str) {
        Some("reseau") => reseau(&o),
        Some("image") => image(&o).map(|_| ()),
        Some("llm-faux") => faux_llm_servir(valeur("--port").and_then(|p| p.parse().ok()).unwrap_or(18_099)),
        Some("capture") => capture(&o),
        Some("u5") => u5::lancer(&o, valeur("--entrees").unwrap_or_else(|| "oracle/u5/entrees.json".into()).as_str(), valeur("--attendus").unwrap_or_else(|| "oracle/u5/attendus.json".into()).as_str()),
        Some("oidc") => oidc::lancer(&o, valeur("--entrees").unwrap_or_else(|| "oracle/auth/oidc-entrees.json".into()).as_str(), valeur("--attendus").unwrap_or_else(|| "oracle/auth/oidc-attendus.json".into()).as_str()),
        Some("comparer") => match (args.get(1), args.get(2)) {
            (Some(a), Some(b)) => comparer(Path::new(a), Path::new(b)).map(|r| print!("{r}")).map_err(|r| r.trim_end().to_string()),
            _ => Err("usage : banc-capture comparer <dossier-a> <dossier-b>".into()),
        },
        _ => Err("usage : banc-capture reseau | image | capture [--cas F] | u5 [--entrees F --attendus F] | oidc [--entrees F --attendus F] | comparer A B [--cas F] [--sortie D] [--ts-src D] [--hote user@ip] [--port-ssh N]".into()),
    };
    if let Err(e) = r {
        eprintln!("banc-capture : {e}");
        std::process::exit(1);
    }
}

/// Compare deux dossiers de captures (`<cas>/reponse.txt`) : l'oracle contre le port, ou deux passes.
/// rc≠0 dès qu'un cas diffère ou manque : un comparateur qui ne peut pas échouer ne prouve rien.
fn comparer(a: &Path, b: &Path) -> Result<String, String> {
    let mut ids: Vec<String> = std::fs::read_dir(a)
        .map_err(|e| format!("{} : {e}", a.display()))?
        .flatten()
        .filter(|e| e.path().join("reponse.txt").is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    ids.sort();
    let mut rapport = String::new();
    let mut differents = 0;
    for id in &ids {
        let x = masques::sans_coquille(&std::fs::read(a.join(id).join("reponse.txt")).map_err(|e| e.to_string())?);
        match std::fs::read(b.join(id).join("reponse.txt")) {
            Ok(y) if x == masques::sans_coquille(&y) => {}
            Ok(y) => {
                let y = masques::sans_coquille(&y);
                differents += 1;
                rapport.push_str(&format!("DIFFÉRENT {id} : {:?}\n", masques::classer(&x, &y)));
            }
            Err(_) => {
                differents += 1;
                rapport.push_str(&format!("ABSENT {id}\n"));
            }
        }
    }
    rapport.push_str(&format!("{} cas comparés, {differents} différents ou absents\n", ids.len()));
    if differents == 0 { Ok(rapport) } else { Err(rapport) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dossier(nom: &str, cas: &[(&str, &str)]) -> Result<PathBuf, String> {
        let d = std::env::temp_dir().join(format!("banc-capture-test-{}-{nom}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        for (id, texte) in cas {
            std::fs::create_dir_all(d.join(id)).map_err(|e| e.to_string())?;
            std::fs::write(d.join(id).join("reponse.txt"), texte).map_err(|e| e.to_string())?;
        }
        Ok(d)
    }

    #[test]
    fn comparer_identiques_puis_un_octet_change_puis_un_cas_absent() -> Result<(), String> {
        let a = dossier("a", &[("x", "HTTP 200\n\n<p>un</p>"), ("y", "HTTP 404\n\nnot found")])?;
        let b = dossier("b", &[("x", "HTTP 200\n\n<p>un</p>"), ("y", "HTTP 404\n\nnot found")])?;
        assert!(comparer(&a, &b).is_ok());
        let c = dossier("c", &[("x", "HTTP 200\n\n<p>un</p>"), ("y", "HTTP 404\n\nnot found!")])?;
        let e = comparer(&a, &c).err().ok_or("un octet changé doit faire échouer le comparateur")?;
        assert!(e.contains("DIFFÉRENT y"), "{e}");
        let d = dossier("d", &[("x", "HTTP 200\n\n<p>un</p>")])?;
        assert!(comparer(&a, &d).err().ok_or("un cas absent doit échouer")?.contains("ABSENT y"));
        Ok(())
    }
}
