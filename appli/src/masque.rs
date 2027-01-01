//! Masquage des données personnelles et des secrets avant toute sortie de l'appli (RGPD, ticket 6373) : l'appel au modèle (`llm::chat`) et les
//! notifications (`notify::notifier`). Aucune dépendance et aucune expression régulière : chaque famille de règles est UNE passe linéaire sur
//! les octets, qui rend des portées ; les portées qui se chevauchent sont fusionnées, puis remplacées par un repère stable dans l'envoi
//! (`IP-1`, `COURRIEL-2`). La taille totale d'un envoi est bornée ([`LIMITE`]) : au-delà, le masquage échoue et rien ne part.

use std::collections::HashMap;
use std::net::Ipv6Addr;

/// Octets qu'un envoi (un `Masque`) accepte au total.
pub const LIMITE: usize = 400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Genre {
    Courriel,
    Ip,
    Tel,
    Secret,
    Utilisateur,
    Requete,
}

impl Genre {
    fn nom(self) -> &'static str {
        match self {
            Genre::Courriel => "COURRIEL",
            Genre::Ip => "IP",
            Genre::Tel => "TEL",
            Genre::Secret => "SECRET",
            Genre::Utilisateur => "UTILISATEUR",
            Genre::Requete => "REQUETE",
        }
    }
}

type Portee = (usize, usize, Genre);
type Detecteur = fn(&[u8], &mut Vec<Portee>);

/// Les familles de règles. Le test `chaque_famille_est_necessaire` en retire une à la fois.
const FAMILLES: &[(&str, Detecteur)] = &[
    ("courriel", courriels),
    ("ipv4", ipv4),
    ("ipv6", ipv6),
    ("telephone", telephones),
    ("entete", entetes),
    ("bearer", bearer),
    ("jwt", jwt),
    ("prefixe", prefixes),
    ("url", identifiants_url),
    ("secret", cles_secretes),
    ("requete", requetes),
    ("utilisateur", utilisateurs),
];

#[cfg(test)]
thread_local! {
    static NEUTRE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Pour les SEULS tests qui comparent à l'octet avec l'ancien code TypeScript (oracles), qui ne masquait rien. N'existe pas en production.
#[cfg(test)]
pub fn neutraliser_pour_oracle() {
    NEUTRE.with(|n| n.set(true));
}

/// La table des repères d'un envoi : la même valeur y donne le même repère.
#[derive(Default)]
pub struct Masque {
    reperes: HashMap<(Genre, String), String>,
    compteurs: HashMap<Genre, usize>,
    total: usize,
}

impl Masque {
    pub fn texte(&mut self, t: &str) -> Result<String, String> {
        #[cfg(test)]
        if NEUTRE.with(std::cell::Cell::get) {
            return Ok(t.to_string());
        }
        self.avec(t, FAMILLES)
    }

    fn avec(&mut self, t: &str, familles: &[(&str, Detecteur)]) -> Result<String, String> {
        self.total = self.total.saturating_add(t.len());
        if self.total > LIMITE {
            return Err(format!("masking failed: input over {LIMITE} bytes"));
        }
        let mut portees = vec![];
        for (_, f) in familles {
            f(t.as_bytes(), &mut portees);
        }
        portees.sort_by_key(|p| (p.0, std::cmp::Reverse(p.1)));
        let mut fusion: Vec<Portee> = vec![];
        for p in portees {
            match fusion.last_mut() {
                Some(d) if p.0 < d.1 => d.1 = d.1.max(p.1),
                _ => fusion.push(p),
            }
        }
        let mut sortie = String::with_capacity(t.len());
        let mut fait = 0;
        for (debut, fin, genre) in fusion {
            // Une portée qui ne tombe pas sur des frontières de caractères est une erreur : on n'envoie rien.
            let (Some(avant), Some(valeur)) = (t.get(fait..debut), t.get(debut..fin)) else {
                return Err("masking failed: invalid span".into());
            };
            sortie.push_str(avant);
            let compteurs = &mut self.compteurs;
            let repere = self.reperes.entry((genre, valeur.to_string())).or_insert_with(|| {
                let n = compteurs.entry(genre).or_insert(0);
                *n += 1;
                format!("{}-{n}", genre.nom())
            });
            sortie.push_str(repere);
            fait = fin;
        }
        sortie.push_str(t.get(fait..).ok_or("masking failed: invalid span")?);
        Ok(sortie)
    }
}

// ---- aides

/// Lettre, chiffre, ou octet d'un caractère accentué.
fn mot(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c >= 0x80
}

/// Fin de la suite d'octets qui vérifient `f` à partir de `i`.
fn tant_que(b: &[u8], mut i: usize, f: impl Fn(u8) -> bool) -> usize {
    while b.get(i).is_some_and(|&c| f(c)) {
        i += 1;
    }
    i
}

fn jeton(c: u8) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.')
}

// ---- courriels

fn courriels(b: &[u8], out: &mut Vec<Portee>) {
    let local = |c: u8| mot(c) || matches!(c, b'.' | b'_' | b'%' | b'+' | b'-');
    let mut i = 0;
    while i < b.len() {
        // `@`, ou `%40` dans une URL.
        let apres = if b[i] == b'@' {
            i + 1
        } else if b[i..].starts_with(b"%40") {
            i + 3
        } else {
            i += 1;
            continue;
        };
        let mut debut = i;
        while debut > 0 && local(b[debut - 1]) && !b[..debut].ends_with(b"%40") {
            debut -= 1;
        }
        let mut fin = tant_que(b, apres, |c| mot(c) || c == b'.' || c == b'-');
        while fin > apres && matches!(b[fin - 1], b'.' | b'-') {
            fin -= 1;
        }
        if debut < i {
            let domaine = &b[apres..fin];
            if domaine.is_empty() {
                // Adresse coupée juste après l'arobase par une troncature.
                if matches!(b.get(apres), None | Some(b'\n')) {
                    out.push((debut, apres, Genre::Courriel));
                }
            } else if domaine.iter().all(|c| c.is_ascii_digit() || *c == b'.') {
                // `compte@192.0.2.1` : le compte ; `paquet@7.0.6` : une version.
                if std::str::from_utf8(domaine).is_ok_and(|d| d.parse::<std::net::Ipv4Addr>().is_ok()) {
                    out.push((debut, i, Genre::Utilisateur));
                }
            } else {
                out.push((debut, fin, Genre::Courriel));
            }
        }
        i = apres;
    }
}

// ---- adresses IP

fn ipv4(b: &[u8], out: &mut Vec<Portee>) {
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_digit() || (i > 0 && (b[i - 1].is_ascii_digit() || b[i - 1] == b'.')) {
            i += 1;
            continue;
        }
        let (mut j, mut octets) = (i, 0);
        loop {
            let f = tant_que(b, j, |c| c.is_ascii_digit());
            if f == j || f - j > 3 || std::str::from_utf8(&b[j..f]).ok().and_then(|s| s.parse::<u8>().ok()).is_none() {
                break;
            }
            octets += 1;
            j = f;
            if octets == 4 || b.get(j) != Some(&b'.') {
                break;
            }
            j += 1;
        }
        let suite = b.get(j).is_some_and(u8::is_ascii_digit) || (b.get(j) == Some(&b'.') && b.get(j + 1).is_some_and(u8::is_ascii_digit));
        // La boucle locale et l'adresse nulle ne désignent personne et aident à lire une panne.
        if octets == 4 && !suite && !matches!(&b[i..j], b"127.0.0.1" | b"0.0.0.0") {
            out.push((i, j, Genre::Ip));
        }
        i = tant_que(b, i, |c| c.is_ascii_digit());
    }
}

fn ipv6(b: &[u8], out: &mut Vec<Portee>) {
    let dans = |c: u8| c.is_ascii_hexdigit() || c == b':' || c == b'.';
    let mut i = 0;
    while i < b.len() {
        if !dans(b[i]) {
            i += 1;
            continue;
        }
        let fin_suite = tant_que(b, i, dans);
        let (mut debut, mut fin) = (i, fin_suite);
        i = fin_suite;
        // `ip:2001:db8::1` : le deux-points seul en tête sépare le libellé de l'adresse.
        if b[debut] == b':' && b.get(debut + 1) != Some(&b':') {
            debut += 1;
        }
        while fin > debut && (b[fin - 1] == b'.' || (b[fin - 1] == b':' && !b[debut..fin].ends_with(b"::"))) {
            fin -= 1;
        }
        if b[debut..fin].iter().filter(|c| **c == b':').count() < 2 || (debut > 0 && mot(b[debut - 1])) || b.get(fin_suite).is_some_and(|&c| mot(c)) {
            continue;
        }
        let Ok(s) = std::str::from_utf8(&b[debut..fin]) else { continue };
        if matches!(s, "::" | "::1") {
            continue;
        }
        // Avec ou sans port collé (`…:0:1:443`).
        if s.parse::<Ipv6Addr>().is_ok() || s.rsplit_once(':').is_some_and(|(a, p)| p.parse::<u16>().is_ok() && a.parse::<Ipv6Addr>().is_ok()) {
            out.push((debut, fin, Genre::Ip));
        }
    }
}

// ---- téléphones : `+…`, `00…`, ou national `0…` ; les dates et les identifiants nus ne passent pas.

fn telephones(b: &[u8], out: &mut Vec<Portee>) {
    let sep = |c: u8| matches!(c, b' ' | b'.' | b'-' | b'/' | b'(' | b')');
    let mut i = 0;
    while i < b.len() {
        let plus = b[i] == b'+';
        let colle = i > 0 && (mot(b[i - 1]) || (!plus && (matches!(b[i - 1], b'.' | b'-' | b'_' | b'+' | b'#' | b'/') || (b[i - 1] == b':' && i > 1 && b[i - 2].is_ascii_digit()))));
        if !(plus || b[i] == b'0') || colle {
            i += 1;
            continue;
        }
        let mut j = i + usize::from(plus);
        let (mut fin, mut groupes, mut courant, mut seps, mut chiffres) = (j, Vec::<usize>::new(), 0, 0, 0);
        while let Some(&c) = b.get(j) {
            if c.is_ascii_digit() {
                courant += 1;
                chiffres += 1;
                seps = 0;
                fin = j + 1;
            } else if sep(c) && seps < 2 {
                if courant > 0 {
                    groupes.push(courant);
                    courant = 0;
                }
                seps += 1;
            } else {
                break;
            }
            j += 1;
            if chiffres > 16 {
                break;
            }
        }
        if courant > 0 {
            groupes.push(courant);
        }
        let t = &b[i..fin];
        let suite = b.get(fin).is_some_and(|&c| mot(c) || c == b'_' || (c == b':' && b.get(fin + 1).is_some_and(u8::is_ascii_digit)));
        let date = groupes.len() >= 3 && groupes[..3] == [2, 2, 4];
        let valide = if plus {
            (8..=15).contains(&chiffres)
        } else if t.starts_with(b"00") {
            (10..=15).contains(&chiffres) && t.get(2).is_some_and(|c| (b'1'..=b'9').contains(c))
        } else {
            t.get(1).is_some_and(|c| (b'1'..=b'9').contains(c)) && (9..=10).contains(&chiffres) && !date && ((chiffres == 10 && matches!(t[1], b'4' | b'6' | b'7')) || groupes.len() >= 3)
        };
        if valide && !suite {
            out.push((i, fin, Genre::Tel));
        }
        i = j.max(i + 1);
    }
}

// ---- champs « nom : valeur » (en-têtes, clés secrètes, noms d'utilisateur)

/// Appelle `f(nom en minuscules, fin du nom, nom précédent)` pour chaque identifiant ; `f` rend la position d'où reprendre.
fn identifiants(b: &[u8], mut f: impl FnMut(&str, usize, &str) -> Option<usize>) {
    let mut i = 0;
    let mut avant = String::new();
    while i < b.len() {
        if !jeton(b[i]) {
            i += 1;
            continue;
        }
        let fin = tant_que(b, i, jeton);
        let nom = String::from_utf8_lossy(&b[i..fin]).to_ascii_lowercase();
        i = f(&nom, fin, &avant).unwrap_or(fin).max(fin);
        avant = nom;
    }
}

/// Fin d'une valeur sans guillemets.
#[derive(Clone, Copy)]
enum Nue {
    /// En-tête : jusqu'à la fin de ligne.
    Ligne,
    /// Secret : un mot de passe peut contenir des parenthèses, des chevrons, des barres.
    Secret,
    /// Nom de compte.
    Compte,
}

/// La valeur qui suit un nom : `=x`, `: x`, `":"x"`, `\":\"x\"`, `":["x"]`. `libre` : l'espace seul sépare (`--password x`, `user "x"`).
/// Rend la portée de la valeur.
fn valeur(b: &[u8], mut p: usize, libre: bool, nue: Nue) -> Option<(usize, usize)> {
    let espace = |c: u8| c == b' ' || c == b'\t';
    // Guillemet fermant du nom.
    p = tant_que(b, p, |c| c == b'\\');
    if matches!(b.get(p), Some(b'"' | b'\'')) {
        p += 1;
    }
    let colle = p;
    p = tant_que(b, p, espace);
    if matches!(b.get(p), Some(b':' | b'=')) {
        p = tant_que(b, p + 1, |c| c == b'=' || c == b'>');
        p = tant_que(b, p, espace);
    } else if !(libre && p > colle) {
        return None;
    }
    let liste = b.get(p) == Some(&b'[');
    if liste {
        p = tant_que(b, p + 1, espace);
    }
    let q = tant_que(b, p, |c| c == b'\\');
    let echappe = q > p;
    let guillemet = b.get(q).copied().filter(|c| matches!(c, b'"' | b'\''));
    if guillemet.is_some() {
        p = q + 1;
    }
    let fin = if liste {
        tant_que(b, p, |c| c != b']' && c != b'\n')
    } else if let Some(g) = guillemet {
        let mut j = p;
        let mut barres = 0;
        while let Some(&c) = b.get(j) {
            let ferme = c == g && ((echappe && barres > 0) || (!echappe && barres % 2 == 0));
            if c == b'\n' || ferme {
                break;
            }
            barres = if c == b'\\' { barres + 1 } else { 0 };
            j += 1;
        }
        if echappe {
            j -= barres.min(j - p);
        }
        j
    } else if b.get(p) == Some(&b'{') {
        return None;
    } else {
        let mut j = p;
        while let Some(&c) = b.get(j) {
            let stop = match nue {
                Nue::Ligne => matches!(c, b'\r' | b'\n'),
                Nue::Secret => matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b',' | b';' | b'&' | b'"' | b'\'' | b'}' | b']'),
                Nue::Compte => matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b',' | b';' | b'&' | b'"' | b'\'' | b'}' | b']' | b')' | b'(' | b'|' | b'<' | b'>'),
            };
            if stop || (c == b'\\' && b.get(j + 1) == Some(&b'"')) {
                break;
            }
            j += 1;
        }
        j
    };
    let vide = matches!(b.get(p..fin)?, b"" | b"-" | b"null" | b"nil" | b"<nil>" | b"none" | b"undefined" | b"true" | b"false");
    (!vide).then_some((p, fin))
}

fn champ(out: &mut Vec<Portee>, v: Option<(usize, usize)>, genre: Genre) -> Option<usize> {
    let (d, f) = v?;
    out.push((d, f, genre));
    Some(f)
}

fn entetes(b: &[u8], out: &mut Vec<Portee>) {
    identifiants(b, |nom, fin, _| {
        if !(nom.ends_with("authorization") || nom.ends_with("cookie")) {
            return None;
        }
        champ(out, valeur(b, fin, false, Nue::Ligne), Genre::Secret)
    });
}

fn cles_secretes(b: &[u8], out: &mut Vec<Portee>) {
    const NOMS: &[&str] = &["password", "passwd", "pwd", "passphrase", "secret", "token", "apikey", "api_key", "api-key", "accesskey", "access_key", "access-key", "privatekey", "private_key", "private-key", "credential", "signature", "sessionid", "session_id", "session-id"];
    identifiants(b, |nom, fin, _| {
        // `max_tokens=4000` compte des jetons de modèle, ce n'est pas un secret.
        if nom.ends_with("tokens") || !(nom == "pass" || NOMS.iter().any(|n| nom.contains(n))) {
            return None;
        }
        champ(out, valeur(b, fin, nom.starts_with("--"), Nue::Secret), Genre::Secret)
    });
}

fn utilisateurs(b: &[u8], out: &mut Vec<Portee>) {
    identifiants(b, |nom, fin, avant| {
        const NOMS: &[&str] = &["user", "username", "user_name", "user_id", "userid", "login", "email", "e-mail", "mail", "sub"];
        const SUFFIXES: &[&str] = &["user", "username", "user_name", "user_id", "login", "email", "sub"];
        let champ_usuel = NOMS.contains(&nom) || SUFFIXES.iter().any(|s| nom.strip_suffix(s).is_some_and(|p| p.ends_with(['_', '-', '.'])));
        // sshd : `Failed password for x`, `Accepted publickey for x`.
        let sshd = nom == "for" && matches!(avant, "password" | "publickey");
        if !(champ_usuel || sshd) {
            return None;
        }
        // En prose, l'espace ne sépare que `user "x"`, `for user x`, `invalid user x`.
        let q = tant_que(b, fin, |c| c == b' ');
        let libre = sshd || nom.starts_with("--") || (nom == "user" && (matches!(avant, "for" | "invalid") || matches!(b.get(q), Some(b'"' | b'\''))));
        let v = valeur(b, fin, libre, Nue::Compte).filter(|&(d, f)| !(sshd && matches!(&b[d..f], b"user" | b"invalid")));
        champ(out, v, Genre::Utilisateur)
    });
}

// ---- jetons reconnaissables à leur forme

fn bearer(b: &[u8], out: &mut Vec<Portee>) {
    let dans = |c: u8| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-');
    for mot_cle in [&b"bearer "[..], &b"basic "[..]] {
        for (i, fenetre) in b.windows(mot_cle.len()).enumerate() {
            if fenetre.eq_ignore_ascii_case(mot_cle) {
                let d = i + mot_cle.len();
                let f = tant_que(b, d, dans);
                // `basic authentication` n'est pas un jeton.
                if f - d >= 8 && !b[d..f].iter().all(u8::is_ascii_lowercase) {
                    out.push((d, f, Genre::Secret));
                }
            }
        }
    }
}

fn jwt(b: &[u8], out: &mut Vec<Portee>) {
    let mut i = 0;
    while i < b.len() {
        if b[i..].starts_with(b"eyJ") && (i == 0 || !b[i - 1].is_ascii_alphanumeric()) {
            let f = tant_que(b, i, jeton);
            if f - i >= 12 {
                out.push((i, f, Genre::Secret));
            }
            i = f;
        } else {
            i += 1;
        }
    }
}

fn prefixes(b: &[u8], out: &mut Vec<Portee>) {
    const PREFIXES: &[(&str, usize)] = &[
        ("sk-", 12), ("sk_live_", 8), ("sk_test_", 8), ("rk_live_", 8), ("pk_live_", 8), ("whsec_", 16), ("ghp_", 16), ("gho_", 16), ("ghu_", 16), ("ghs_", 16), ("ghr_", 16),
        ("github_pat_", 16), ("glpat-", 12), ("xoxb-", 10), ("xoxp-", 10), ("xoxa-", 10), ("AKIA", 16), ("ASIA", 16), ("AIza", 20), ("hf_", 20), ("npm_", 20), ("tvly-", 12),
        ("pplx-", 20), ("hvs.", 16), ("hvb.", 16), ("SG.", 20), ("dz_", 20),
    ];
    let mut i = 0;
    while i < b.len() {
        // Clé privée PEM : jusqu'à la ligne de fin, ou la fin du texte si elle est coupée.
        if b[i..].starts_with(b"-----BEGIN ") && b[i..b.len().min(i + 60)].windows(11).any(|w| w == b"PRIVATE KEY") {
            let f = b[i + 11..].windows(9).position(|w| w == b"-----END ").map_or(b.len(), |p| tant_que(b, i + 11 + p + 9, |c| c != b'\n' && c != b'"'));
            out.push((i, f, Genre::Secret));
            i = f;
            continue;
        }
        // Jeton de robot Telegram : `123456789:AA…`.
        if b[i] == b':' {
            let chiffres = b[..i].iter().rev().take(11).take_while(|c| c.is_ascii_digit()).count();
            let f = tant_que(b, i + 1, |c| c.is_ascii_alphanumeric() || c == b'_' || c == b'-');
            if (8..=10).contains(&chiffres) && f - i > 30 {
                out.push((i - chiffres, f, Genre::Secret));
            }
        }
        if i == 0 || !(b[i - 1].is_ascii_alphanumeric() || b[i - 1] == b'_' || b[i - 1] == b'-') {
            if let Some((p, min)) = PREFIXES.iter().find(|(p, _)| b[i..].starts_with(p.as_bytes())) {
                let f = tant_que(b, i + p.len(), jeton);
                if f - i - p.len() >= *min {
                    out.push((i, f, Genre::Secret));
                    i = f;
                    continue;
                }
            }
        }
        i += 1;
    }
}

// ---- URL

/// `schéma://compte:motdepasse@hôte`.
fn identifiants_url(b: &[u8], out: &mut Vec<Portee>) {
    let mut i = 0;
    while i + 3 <= b.len() {
        if &b[i..i + 3] != b"://" {
            i += 1;
            continue;
        }
        let d = i + 3;
        let f = tant_que(b, d, |c| !matches!(c, b'/' | b'?' | b'#' | b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\''));
        if let Some(a) = b[d..f].iter().rposition(|c| *c == b'@').filter(|a| *a > 0) {
            out.push((d, d + a, Genre::Secret));
        }
        i = f.max(i + 1);
    }
}

/// Tout ce qui suit le `?` d'une URL.
fn requetes(b: &[u8], out: &mut Vec<Portee>) {
    let (mut i, mut chemin) = (0, false);
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' => chemin = false,
            b'/' => chemin = true,
            b'?' => {
                let d = i + 1;
                let n = tant_que(b, d, |c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'%' | b'.' | b'[' | b']' | b'-'));
                if chemin || (n > d && b.get(n) == Some(&b'=')) {
                    let mut f = d;
                    while let Some(&c) = b.get(f) {
                        if matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b'"' | b'\'' | b'<' | b'>' | b'`') || (c == b'\\' && b.get(f + 1) == Some(&b'"')) {
                            break;
                        }
                        f += 1;
                    }
                    if f > d {
                        out.push((d, f, Genre::Requete));
                        i = f;
                        continue;
                    }
                }
            }
            _ => {}
        }
        i += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Données FICTIVES : (famille, texte, fragment qui ne doit pas sortir). Chaque fragment n'est pris que par sa famille.
    const CAS: &[(&str, &str, &str)] = &[
        ("courriel", "bounce vers jeanne.fictive@exemple.test refusé", "jeanne.fictive"),
        ("ipv4", "dial tcp 192.0.2.17:5432: connection refused", "192.0.2.17"),
        ("ipv6", "from [2001:db8::42]:443 reset", "2001:db8::42"),
        ("telephone", "rappeler le 0470 12 34 56 svp", "0470 12 34 56"),
        ("entete", "upstream got Cookie: sess=fictif123; autre=9", "fictif123"),
        ("bearer", "envoi avec Bearer FictifOpaque123456 refusé", "FictifOpaque123456"),
        ("jwt", concat!("reçu ", "eyJ", "hbGciOiJub25lIn0.", "eyJ", "maWN0aWYiOjF9.sig invalide"), "hbGciOiJub25lIn0"),
        ("prefixe", concat!("clé ", "ghp_", "FICTIFfictifFICTIFfictif1234 rejetée"), "FICTIFfictif"),
        ("url", concat!("connect postgres:", "//appli:mot!fictif", "@db:5432/x failed"), "appli:mot!"),
        ("secret", "DB_PASSWORD=Fictif!2027 au démarrage", "Fictif!2027"),
        ("requete", "GET /rappel?code=FICTIFCODE&page=2 500", "FICTIFCODE"),
        ("utilisateur", "auth failed user=marcel.fictif", "marcel.fictif"),
    ];

    fn m(t: &str) -> String {
        Masque::default().texte(t).unwrap_or_else(|e| panic!("{e}"))
    }

    #[test]
    fn chaque_famille_est_necessaire() {
        assert_eq!(CAS.len(), FAMILLES.len());
        for (famille, texte, fragment) in CAS {
            assert!(!m(texte).contains(fragment), "{famille} : {}", m(texte));
            let sans: Vec<(&str, Detecteur)> = FAMILLES.iter().copied().filter(|(n, _)| n != famille).collect();
            assert_eq!(sans.len(), FAMILLES.len() - 1, "famille inconnue : {famille}");
            let reste = Masque::default().avec(texte, &sans).unwrap_or_else(|e| panic!("{e}"));
            assert!(reste.contains(fragment), "sans la famille {famille}, le fragment devait rester : {reste}");
        }
    }

    #[test]
    fn la_meme_valeur_donne_le_meme_repere_sur_tout_l_envoi() {
        let mut masque = Masque::default();
        assert_eq!(masque.texte("192.0.2.1 puis 192.0.2.2").unwrap_or_default(), "IP-1 puis IP-2");
        assert_eq!(masque.texte("encore 192.0.2.1, a@exemple.test et 192.0.2.2").unwrap_or_default(), "encore IP-1, COURRIEL-1 et IP-2");
    }

    #[test]
    fn formes_de_journaux() {
        let json = r#"{"remote_ip":"198.51.100.7","uri":"/cb?code=FICTIF1&state=FICTIF2","headers":{"Authorization":["Basic RmljdGlmOmZpY3RpZg=="],"Cookie":["s=FICTIF3; t=FICTIF4"],"X-Authentik-Username":["marcel"]},"email":"m@exemple.test","password":"FICTIF 5","sub":"FICTIF6"}"#;
        let echappe = r#"body={\"password\":\"FICTIF7\",\"username\":\"FICTIF8\"}"#;
        for (texte, interdits) in [
            (json, &["198.51.100.7", "FICTIF", "RmljdGlm", "marcel", "m@exemple"][..]),
            (echappe, &["FICTIF"][..]),
            ("FATAL: password authentication failed for user \"marcel\"", &["marcel"][..]),
            ("Failed password for invalid user marcel from 203.0.113.9 port 22", &["marcel", "203.0.113.9"][..]),
            ("Accepted publickey for marcel from fe80::1c2d%eth0", &["marcel", "fe80::1c2d"][..]),
            ("ssh marcel@192.0.2.4 ; ip:2001:db8:0:0:0:0:0:9:443", &["marcel", "192.0.2.4", "2001:db8"][..]),
            ("GET /u/jeanne%40exemple.test 404", &["jeanne"][..]),
            ("tronqué jeanne.fictive@", &["jeanne"][..]),
            ("tél +32 (0)2 123.45.67 ou 0032470123456", &["123.45", "470123"][..]),
            (concat!("POST https://api.telegram.org/bot123456789:", "AAFICTIFfictifFICTIFfictifFICTIFfictif/send"), &["AAFICTIF"][..]),
            ("run --password FICTIF(9) --api-key=FICTIF10", &["FICTIF", "(9)"][..]),
        ] {
            let sorti = m(texte);
            for i in interdits {
                assert!(!sorti.contains(i), "{i} dans {sorti}");
            }
        }
    }

    #[test]
    fn ce_qui_sert_a_l_analyse_reste() {
        for t in [
            "2027-01-01T10:00:00.047012345+01:00 error",
            "le 01.01.2027 10 erreurs, id 1735689600000",
            "cross-spawn@7.0.6 et image caddy:2.11.9",
            "thread panicked at std::io::Error, dial 127.0.0.1:80 via ::1",
            "max_tokens=4000 user not found, basic authentication disabled",
            "mac aa:bb:cc:dd:ee:ff, code 502, 12345 bytes, why? rien",
        ] {
            assert_eq!(m(t), t);
        }
    }

    #[test]
    fn trop_gros_echoue_et_une_longue_ligne_reste_lineaire() {
        assert!(Masque::default().texte(&"a".repeat(LIMITE + 1)).is_err());
        for motif in ["@", "a.", ":", "0 ", "user=\"", "token:\\", "?/", "eyJ", "Bearer ", "-----BEGIN "] {
            let ligne = motif.repeat(100_000 / motif.len());
            let t0 = std::time::Instant::now();
            assert!(Masque::default().texte(&ligne).is_ok(), "{motif}");
            assert!(t0.elapsed() < std::time::Duration::from_secs(20), "{motif} : {:?}", t0.elapsed());
        }
    }
}
