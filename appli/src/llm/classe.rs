//! Tri des lignes d'une revue par CLASSE D'ERREUR (écart 66, tickets 4918 et 4857) : ce que l'ancien code TypeScript ne faisait pas.
//!
//! Le finding « aborting with incomplete response » de nas-caddy et de vps-caddy est produit ICI, en amont du modèle : [`super::revue`]
//! lit les lignes warn/error de chaque conteneur et le modèle les juge. Le texte du warning ne dit rien ; c'est le champ `error` du journal
//! Caddy qui classe. Mesure sur 24 h : nas-caddy, 3022 `context canceled` sur 3102 lignes, aucun `INTERNAL_ERROR` (dont 2365 d'une seule
//! sonde Python) ; vps-caddy, 435 `reading: context canceled`, tous d'un seul scanner. Sans tri, le modèle lit « ×3000 » et lève une panne
//! de l'amont qui est, à 100 %, une coupure côté client (`faqs/aborting-with-incomplete-response-sur-nas-caddy-est-cote-client-…`).
//!
//! Deux règles, appliquées avant le dédoublonnage par forme et la coupe aux 8 premières formes :
//! 1. **classe client** : `context canceled` et `broken pipe` (et leurs variantes `reading: …`, `writing: … write: broken pipe`) = le client a
//!    raccroché. La ligne est ÉCARTÉE de la preuve et seulement COMPTÉE (le journal de la revue en rend le total).
//! 2. **une seule source** : les lignes d'une même erreur (forme sans chiffres) qui viennent d'UNE seule `remote_ip`, au moins deux fois,
//!    sont écartées aussi : une IP bavarde (vm-easm qui fuzze n8n et provoque 1241 `INTERNAL_ERROR`) ne fabrique pas un incident. Une erreur
//!    vue de plusieurs IP reste telle quelle. Les `dial tcp …` échappent à la règle : l'amont injoignable ne dépend pas de l'appelant.
//!
//! Garde-fou : une ligne n'est classée que si elle porte un champ `error` ET un champ `remote_ip` (un journal Caddy). Un autre conteneur
//! dont le message dit « broken pipe » garde le comportement d'avant. Le schéma de la base et le courriel quotidien ne bougent pas.

use super::revue::forme;
use std::collections::{HashMap, HashSet};

/// Ce que le tri a écarté.
#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub struct Bilan {
    /// Règle 1 : coupures du client.
    pub client: usize,
    /// Règle 2 : lignes d'une erreur qui ne vient que d'une IP.
    pub une_source: usize,
}

/// Valeur d'un champ texte `"<cle>":"…"` du journal (première occurrence, échappements `\"` et `\\` décodés).
fn champ(ligne: &str, cle: &str) -> Option<String> {
    let motif = format!("\"{cle}\":\"");
    let debut = ligne.find(&motif)? + motif.len();
    let mut valeur = String::new();
    let mut it = ligne[debut..].chars();
    while let Some(c) = it.next() {
        match c {
            '"' => return Some(valeur),
            '\\' => {
                if let Some(n) = it.next() {
                    valeur.push(n);
                }
            }
            _ => valeur.push(c),
        }
    }
    None
}

/// Règle 1 : le client a annulé ou raccroché (l'amont n'y est pour rien).
pub fn erreur_cote_client(erreur: &str) -> bool {
    let e = erreur.to_ascii_lowercase();
    e.contains("context canceled") || e.contains("broken pipe")
}

/// `garde[i]` vaut `false` pour une ligne écartée. `messages[i]` : le `message` de la ligne (`None` = absent, toujours gardé, c'est l'échec
/// historique de la revue).
pub fn trier(messages: &[Option<&str>]) -> (Vec<bool>, Bilan) {
    // (erreur, remote_ip) d'une ligne de journal Caddy, sinon rien : la ligne n'est pas classée.
    let evts: Vec<Option<(String, String)>> = messages
        .iter()
        .map(|m| {
            let m = (*m)?;
            Some((champ(m, "error")?, champ(m, "remote_ip")?))
        })
        .collect();
    let mut garde = vec![true; messages.len()];
    let mut bilan = Bilan::default();
    for (i, e) in evts.iter().enumerate() {
        if matches!(e, Some((erreur, _)) if erreur_cote_client(erreur)) {
            garde[i] = false;
            bilan.client += 1;
        }
    }
    // Règle 2 : par forme d'erreur, le nombre de lignes restantes et leurs IP distinctes.
    let mut groupes: HashMap<String, (usize, HashSet<&str>)> = HashMap::new();
    for (i, e) in evts.iter().enumerate() {
        if let (true, Some((erreur, ip))) = (garde[i], e) {
            if !erreur.contains("dial tcp") {
                let g = groupes.entry(forme(erreur)).or_default();
                g.0 += 1;
                g.1.insert(ip.as_str());
            }
        }
    }
    for (i, e) in evts.iter().enumerate() {
        if let (true, Some((erreur, _))) = (garde[i], e) {
            if !erreur.contains("dial tcp") && matches!(groupes.get(&forme(erreur)), Some((n, ips)) if *n >= 2 && ips.len() == 1) {
                garde[i] = false;
                bilan.une_source += 1;
            }
        }
    }
    (garde, bilan)
}

#[cfg(test)]
/// Une ligne du journal de nas-caddy / vps-caddy (forme réelle, adresses de documentation, hôtes et chemins anonymisés).
pub(super) fn ligne_caddy(ip: &str, host: &str, uri: &str, erreur: &str) -> String {
    format!(
        r#"{{"level":"warn","ts":1765810000.123456,"logger":"http.handlers.reverse_proxy","msg":"aborting with incomplete response","upstream":"192.0.2.43:443","duration":0.035412,"request":{{"remote_ip":"{ip}","remote_port":"41234","client_ip":"{ip}","proto":"HTTP/2.0","method":"GET","host":"{host}","uri":"{uri}","headers":{{"User-Agent":["Python-urllib/3.14"],"Accept-Encoding":["identity"]}},"tls":{{"resumed":false,"version":772,"cipher_suite":4865,"proto":"h2","server_name":"{host}"}}}},"error":"{erreur}"}}"#
    )
}

#[cfg(test)]
mod tests {
    use super::ligne_caddy as abort;
    use super::*;

    fn tri(lignes: &[String]) -> (Vec<bool>, Bilan) {
        let m: Vec<Option<&str>> = lignes.iter().map(|l| Some(l.as_str())).collect();
        trier(&m)
    }

    #[test]
    fn context_canceled_du_client_est_ecarte_et_compte() {
        let l = abort("198.51.100.7", "auth.example.test", "/if/flow/default-authentication-flow/?next=%2F", "reading: context canceled");
        let (garde, bilan) = tri(&[l.clone(), l]);
        assert_eq!(garde, [false, false]);
        assert_eq!(bilan, Bilan { client: 2, une_source: 0 });
    }

    #[test]
    fn broken_pipe_du_client_est_ecarte() {
        let l = abort("198.51.100.8", "wiki.example.test", "/", "writing: write tcp 192.0.2.185:443->198.51.100.8:51822: write: broken pipe");
        let (garde, bilan) = tri(&[l]);
        assert_eq!(garde, [false]);
        assert_eq!(bilan.client, 1);
    }

    #[test]
    fn une_vraie_erreur_amont_reste_une_preuve() {
        let refus = abort("198.51.100.9", "n8n.example.test", "/rest/login", "dial tcp 192.0.2.43:443: connect: connection refused");
        let interne = abort("198.51.100.10", "od.example.test", "/api/memory/events", "reading: stream error: stream ID 15; INTERNAL_ERROR; received from peer");
        // Le refus de connexion vient d'une seule IP, deux fois : l'amont injoignable ne dépend pas de l'appelant, il reste.
        let (garde, bilan) = tri(&[refus.clone(), refus, interne]);
        assert_eq!(garde, [true, true, true]);
        assert_eq!(bilan, Bilan::default());
    }

    #[test]
    fn une_seule_ip_bavarde_ne_fabrique_pas_un_incident() {
        let e = "reading: stream error: stream ID 7; INTERNAL_ERROR; received from peer";
        let bavard: Vec<String> = (0..5).map(|n| abort("203.0.113.5", "n8n.example.test", &format!("/assets/{n}.js"), e)).collect();
        let (garde, bilan) = tri(&bavard);
        assert_eq!(garde, [false; 5]);
        assert_eq!(bilan, Bilan { client: 0, une_source: 5 });
    }

    #[test]
    fn la_meme_erreur_vue_de_plusieurs_ip_reste() {
        let e = "reading: stream error: stream ID 7; INTERNAL_ERROR; received from peer";
        let l = [
            abort("203.0.113.5", "od.example.test", "/api/a", e),
            abort("203.0.113.5", "od.example.test", "/api/b", e),
            abort("203.0.113.6", "od.example.test", "/api/c", e),
        ];
        let (garde, bilan) = tri(&l);
        assert_eq!(garde, [true, true, true]);
        assert_eq!(bilan, Bilan::default());
    }

    #[test]
    fn le_bruit_client_ne_masque_pas_l_erreur_amont_d_une_autre_classe() {
        let bruit = abort("198.51.100.7", "auth.example.test", "/x", "reading: context canceled");
        let panne = abort("198.51.100.11", "od.example.test", "/y", "reading: stream error: stream ID 3; INTERNAL_ERROR; received from peer");
        let (garde, bilan) = tri(&[bruit.clone(), bruit, panne]);
        assert_eq!(garde, [false, false, true]);
        assert_eq!(bilan.client, 2);
    }

    #[test]
    fn une_ligne_qui_n_est_pas_du_caddy_garde_le_comportement_d_avant() {
        // Pas de `remote_ip` : une appli dont le message dit « broken pipe » n'est pas écartée ; `message` absent : gardé.
        let autre = r#"{"level":"error","msg":"db write failed","error":"write tcp 10.0.0.2:5432: write: broken pipe"}"#;
        let (garde, bilan) = trier(&[Some(autre), Some("texte brut : broken pipe"), None]);
        assert_eq!(garde, [true, true, true]);
        assert_eq!(bilan, Bilan::default());
    }

    #[test]
    fn champ_decode_les_echappements() {
        assert_eq!(champ(r#"{"error":"a \"b\" c","x":"y"}"#, "error").as_deref(), Some(r#"a "b" c"#));
        assert_eq!(champ(r#"{"error":"coupé"#, "error"), None);
    }
}
