//! S'assure que chaque Dozzle a un dispatcher webhook qui pointe vers nous (port de `src/notify/dispatcher.ts`, ticket 3460).
//! Un dispatcher existant est RÉALIGNÉ sur l'URL attendue : les agents Dozzle envoient eux-mêmes les webhooks, depuis leur hôte.

use crate::jsjson::{self, J};
use crate::source::dozzle::{Dozzle, ErrDozzle};
use crate::store::{kv_get, kv_set, Db};

/// `encodeURIComponent` (tout sauf `A-Za-z0-9 - _ . ! ~ * ' ( )`).
pub fn encoder_composant(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')') {
            o.push(char::from(b));
        } else {
            o.push_str(&format!("%{b:02X}"));
        }
    }
    o
}

fn erreur(e: ErrDozzle) -> String {
    e.message
}

/// Rend l'identifiant du dispatcher. `instance` est l'identifiant de l'instance Dozzle (`client.id` du TS).
pub fn ensure(db: &Db, secret: Option<&str>, dz: &mut Dozzle, instance: &str, webhook_url: &str, log: &dyn Fn(&str)) -> Result<i64, String> {
    let cle = format!("dispatcher:{instance}");
    let url = format!("{webhook_url}/hooks/dozzle/{}", encoder_composant(instance));
    let mut spec = vec![("name".to_string(), J::Str("dozzle-reporting".into())), ("type".into(), J::Str("webhook".into())), ("url".into(), J::Str(url.clone()))];
    if let Some(s) = secret.filter(|s| !s.is_empty()) {
        spec.push(("headers".into(), J::Obj(vec![("Authorization".into(), J::Str(format!("Bearer {s}")))])));
    }
    let corps = jsjson::chaine(&J::Obj(spec));
    let en_cache = kv_get(db, &cle)?.filter(|c| !c.is_empty());
    let liste = match dz.json("GET", "/api/notifications/dispatchers", None).map_err(erreur)? {
        Some(J::Arr(a)) => a,
        _ => return Err("list.find is not a function".into()),
    };
    let id_de = |d: &J| d.get("id").map(J::en_chaine).unwrap_or_default();
    let trouve = en_cache
        .as_ref()
        .and_then(|c| liste.iter().find(|d| id_de(d) == *c))
        .or_else(|| liste.iter().find(|d| d.get("type").and_then(J::as_str) == Some("webhook") && d.get("name").and_then(J::as_str) == Some("dozzle-reporting")));
    if let Some(f) = trouve {
        let id = id_de(f);
        let actuelle = f.get("url").and_then(J::as_str);
        if actuelle != Some(url.as_str()) {
            dz.json("PUT", &format!("/api/notifications/dispatchers/{id}"), Some(&corps)).map_err(erreur)?;
            log(&format!("webhook dispatcher #{id} in {instance} realigned: {} -> {url}", actuelle.unwrap_or("?")));
        }
        kv_set(db, &cle, &id)?;
        return Ok(id.parse::<f64>().map_or(0, |n| n as i64));
    }
    let cree = dz.json("POST", "/api/notifications/dispatchers", Some(&corps)).map_err(erreur)?;
    let id = cree.as_ref().and_then(|c| c.get("id")).map(J::en_chaine).unwrap_or_else(|| "undefined".into());
    kv_set(db, &cle, &id)?;
    log(&format!("created webhook dispatcher #{id} in {instance}"));
    Ok(id.parse::<f64>().map_or(0, |n| n as i64))
}
