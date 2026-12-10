//! Cookies signés (`sign`, `unsign`, `cookie`, `setCookie` de `oidc-gate.ts`) : HMAC-SHA256 sur le corps JSON en base64url, jamais de jeton dedans.

use super::octets::{b64u, b64u_decode, egaux_temps_constant, hmac_sha256};
use crate::jsjson::{self, J};

pub const COOKIE: &str = "dzr_session";
pub const FLOW: &str = "dzr_flow";

pub fn signer(secret: &str, charge: &J) -> String {
    let corps = b64u(jsjson::chaine(charge).as_bytes());
    let mac = b64u(&hmac_sha256(secret.as_bytes(), corps.as_bytes()));
    format!("{corps}.{mac}")
}

/// `unsign` : le contenu si le MAC est bon, sinon `None`. Comme `v.split(".")` : seuls les deux premiers morceaux comptent.
pub fn verifier(secret: &str, v: Option<&str>) -> Option<J> {
    let v = v.filter(|v| !v.is_empty())?;
    let mut it = v.split('.');
    let (corps, mac) = (it.next().filter(|c| !c.is_empty())?, it.next().filter(|c| !c.is_empty())?);
    let attendu = hmac_sha256(secret.as_bytes(), corps.as_bytes());
    let recu = b64u_decode(mac)?;
    if !egaux_temps_constant(&recu, &attendu) {
        return None;
    }
    let texte = String::from_utf8(b64u_decode(corps)?).ok()?;
    jsjson::lire(&texte).ok()
}

/// `cookie(req, nom)` : la première occurrence `(?:^|;\s*)nom=([^;]+)`, décodée (`decodeURIComponent` ; illisible : absente, écart 54).
pub fn lire_cookie(entete: Option<&str>, nom: &str) -> Option<String> {
    let entete = entete?;
    let debut = format!("{nom}=");
    for (i, seg) in entete.split(';').enumerate() {
        let seg = if i == 0 { seg } else { seg.trim_start_matches(super::espace_js) };
        if let Some(v) = seg.strip_prefix(&debut).filter(|v| !v.is_empty()) {
            return crate::pages::decoder_uri(v);
        }
    }
    None
}

/// Valeur d'un `Set-Cookie` de la porte.
pub fn poser(nom: &str, valeur: &str, base_path: &str, duree: f64) -> String {
    format!(
        "{nom}={}; Path={}; HttpOnly; Secure; SameSite=Lax; Max-Age={}",
        crate::pages::encoder_composant(valeur),
        if base_path.is_empty() { "/" } else { base_path },
        jsjson::nombre(duree)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn signe_puis_verifie_et_refuse_toute_alteration() {
        let c = J::Obj(vec![("sub".into(), J::Str("u1".into())), ("exp".into(), J::Num(1.5))]);
        let v = signer(S, &c);
        assert_eq!(verifier(S, Some(&v)), Some(c.clone()));
        assert_eq!(verifier("0123456789abcdef0123456789abcdeg", Some(&v)), None, "autre secret");
        let (corps, mac) = v.split_once('.').unwrap_or_default();
        assert_eq!(verifier(S, Some(&format!("{}.{mac}", b64u(br#"{"sub":"u2","exp":1.5}"#)))), None, "corps changé, MAC gardé");
        assert_eq!(verifier(S, Some(&format!("{corps}.{}", b64u(&[0u8; 32])))), None);
        assert_eq!(verifier(S, Some(corps)), None);
        assert_eq!(verifier(S, Some("")), None);
        assert_eq!(verifier(S, None), None);
        assert_eq!(verifier(S, Some(&format!("{v}.extra"))), Some(c), "seuls les deux premiers morceaux comptent, comme split(\".\")");
    }

    #[test]
    fn lecture_et_ecriture_des_cookies() {
        let h = "a=1; dzr_flow=x%20y; dzr_session=abc%2Edef;  z=2";
        assert_eq!(lire_cookie(Some(h), "dzr_flow"), Some("x y".into()));
        assert_eq!(lire_cookie(Some(h), "dzr_session"), Some("abc.def".into()));
        assert_eq!(lire_cookie(Some(h), "session"), None);
        assert_eq!(lire_cookie(Some("dzr_session=; dzr_session=ok"), "dzr_session"), Some("ok".into()), "valeur vide : le regex passe à la suivante");
        assert_eq!(lire_cookie(Some("xdzr_session=1"), "dzr_session"), None);
        assert_eq!(lire_cookie(Some("dzr_session=%zz"), "dzr_session"), None);
        assert_eq!(lire_cookie(None, "a"), None);
        assert_eq!(poser("dzr_session", "a b.c", "/reporting", 28800.0), "dzr_session=a%20b.c; Path=/reporting; HttpOnly; Secure; SameSite=Lax; Max-Age=28800");
        assert_eq!(poser("dzr_flow", "", "", 0.0), "dzr_flow=; Path=/; HttpOnly; Secure; SameSite=Lax; Max-Age=0");
    }
}
