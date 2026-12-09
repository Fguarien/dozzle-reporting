//! Envoi vers le hub `NOTIFY_URL` (partie finale de `notify()` dans `src/index.ts`) : POST JSON `{channel,title,message}` quand
//! `NOTIFY_FORMAT=json`, sinon ntfy (en-tête `Title` en ASCII imprimable, corps texte). Les requêtes sont écrites comme le `fetch`
//! de Node (`requete_undici`).

use crate::alerts::tranche16;
use crate::jsjson::{self, J};
use crate::source::client;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct Hub {
    pub url: String,
    pub jeton: Option<String>,
    pub json: bool,
    pub canal: String,
}

/// Rend le code HTTP, ou le message que le TS journalise (`notify failed: <message>`).
pub fn poster(h: &Hub, titre: &str, corps: &str) -> Result<u16, String> {
    let mut entetes: Vec<(String, String)> = vec![];
    if let Some(j) = h.jeton.as_ref().filter(|j| !j.is_empty()) {
        entetes.push(("Authorization".into(), format!("Bearer {j}")));
    }
    let titre = tranche16(titre, 200);
    let corps = tranche16(corps, 4000);
    let charge = if h.json {
        entetes.push(("Content-Type".into(), "application/json".into()));
        jsjson::chaine(&J::Obj(vec![("channel".into(), J::Str(h.canal.clone())), ("title".into(), J::Str(titre)), ("message".into(), J::Str(corps))]))
    } else {
        // `replace(/[^\x20-\x7e]/g, "?")` agit sur des unités UTF-16 : un emoji donne deux « ? ».
        let t: String = titre.encode_utf16().map(|u| if (0x20..=0x7e).contains(&u) { char::from(u as u8) } else { '?' }).collect();
        entetes.push(("Title".into(), t));
        corps
    };
    match client::requete_undici("POST", &h.url, &entetes, Some(charge.as_bytes()), Duration::from_secs(10)) {
        Ok(r) => Ok(r.code),
        Err(m) if m.contains("timed out") || m.contains("(os error 11)") => Err("The operation was aborted due to timeout".into()),
        Err(_) => Err("fetch failed".into()),
    }
}
