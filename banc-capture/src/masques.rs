//! Masques NOMMÉS de l'aléatoire et classement du bruit entre deux passes de l'ancien.
//!
//! Règle du parc : le bruit se normalise DANS LE CAS (ici), jamais dans le port. Chaque masque a un
//! nom ; une valeur qui varie entre deux passes sans masque est rendue comme bruit classé
//! (`valeurs`, `ordre`, `lignes`), jamais avalée.

use regex::bytes::Regex;

pub struct Masque {
    pub nom: &'static str,
    re: Regex,
    remplacement: &'static [u8],
}

/// Les masques, dans l'ordre d'application (ISO avant les heures nues).
pub fn masques() -> Result<Vec<Masque>, String> {
    let defs: [(&str, &str, &[u8]); 6] = [
        ("ISO", r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z", b"<ISO>"),
        ("EPOCH_MS", r"\b1\d{12}\b", b"<EPOCH_MS>"),
        ("URL_FAUX_SERVEUR", r"http://\d{1,3}\.\d{1,3}\.\d{1,3}\.\d{1,3}:\d{2,5}", b"<FAUX_SERVEUR>"),
        ("HORLOGE", r"\b\d{1,2}:\d{2}(?::\d{2}(?:\.\d{1,3})?)?(?: ?[AP]M)?\b", b"<HORLOGE>"),
        ("DUREE_MS", r"\bin \d+ms\b", b"in <DUREE_MS>"),
        ("SERIE_COOKIE", r"dzr_flow=[^;]+", b"dzr_flow=<FLUX>"),
    ];
    defs.iter().map(|(nom, re, rempl)| Regex::new(re).map(|re| Masque { nom, re, remplacement: rempl }).map_err(|e| format!("masque {nom} : {e}"))).collect()
}

/// Applique les masques ; rend le texte masqué et, par masque, combien de fois il a servi.
pub fn appliquer(ms: &[Masque], brut: &[u8]) -> (Vec<u8>, Vec<(&'static str, usize)>) {
    let mut cur = brut.to_vec();
    let mut compte = Vec::new();
    for m in ms {
        let n = m.re.find_iter(&cur).count();
        if n > 0 {
            cur = m.re.replace_all(&cur, m.remplacement).into_owned();
            compte.push((m.nom, n));
        }
    }
    (cur, compte)
}

#[derive(Debug, PartialEq)]
pub enum Bruit {
    Propre,
    /// Mêmes éléments, mêmes positions, valeurs différentes : n éléments changés.
    Valeurs(usize),
    /// Mêmes éléments dans un autre ordre.
    Ordre,
    /// Nombre d'éléments différent (passe 1, passe 2).
    Lignes(usize, usize),
}

fn elements(t: &[u8]) -> Vec<Vec<u8>> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    for ligne in t.split(|&c| c == b'\n') {
        let mut cur: Vec<u8> = Vec::new();
        for &c in ligne {
            if c == b'<' && !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            cur.push(c);
        }
        if !cur.is_empty() {
            out.push(cur);
        }
    }
    out
}

/// Classe l'écart entre deux captures masquées de la MÊME requête (éléments = lignes et balises).
pub fn classer(a: &[u8], b: &[u8]) -> Bruit {
    if a == b {
        return Bruit::Propre;
    }
    let (ea, eb) = (elements(a), elements(b));
    if ea.len() != eb.len() {
        return Bruit::Lignes(ea.len(), eb.len());
    }
    let (mut sa, mut sb) = (ea.clone(), eb.clone());
    sa.sort();
    sb.sort();
    if sa == sb {
        return Bruit::Ordre;
    }
    Bruit::Valeurs(ea.iter().zip(&eb).filter(|(x, y)| x != y).count())
}


fn trouver(h: &[u8], aiguille: &[u8]) -> Option<usize> {
    h.windows(aiguille.len()).position(|w| w == aiguille)
}

/// Écart 65 (ticket 4914) : la coquille (de `<body>` à l'ouverture de `<main`, et après le dernier `</main>`) est celle de Carbon, plus celle de
/// l'ancienne interface ; les captures de l'ancien (`oracle/captures`) ne sont pas réécrites. Des deux côtés, la coquille devient `<COQUILLE>` :
/// le contenu de `<main>` reste comparé à l'octet. Sans `<body>` ni `<main` (réponse brute), le texte est rendu tel quel.
pub fn sans_coquille(brut: &[u8]) -> Vec<u8> {
    let (Some(corps), Some(main)) = (trouver(brut, b"<body>"), trouver(brut, b"<main")) else { return brut.to_vec() };
    let Some(fin) = brut.windows(b"</main>".len()).rposition(|w| w == b"</main>") else { return brut.to_vec() };
    let Some(ouvrante) = brut[main..].iter().position(|&c| c == b'>') else { return brut.to_vec() };
    let contenu = main + ouvrante + 1;
    if corps > main || contenu > fin {
        return brut.to_vec();
    }
    let mut s = brut[..corps].to_vec();
    s.extend_from_slice(b"<body><COQUILLE>");
    s.extend_from_slice(&brut[contenu..fin]);
    s.extend_from_slice(b"</main><COQUILLE>");
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masque_iso_epoch_serveur_et_horloge() -> Result<(), String> {
        let ms = masques()?;
        let (t, c) = appliquer(&ms, b"a 2026-12-08T18:33:21.123Z b 1796755001234 c http://10.234.1.134:41234/x d 6:33 PM e 18:33:21");
        assert_eq!(String::from_utf8_lossy(&t), "a <ISO> b <EPOCH_MS> c <FAUX_SERVEUR>/x d <HORLOGE> e <HORLOGE>");
        assert_eq!(c.iter().map(|(n, _)| *n).collect::<Vec<_>>(), vec!["ISO", "EPOCH_MS", "URL_FAUX_SERVEUR", "HORLOGE"]);
        Ok(())
    }

    #[test]
    fn un_nombre_ordinaire_n_est_pas_masque() -> Result<(), String> {
        let ms = masques()?;
        let (t, c) = appliquer(&ms, b"42 alerts 1234567890123456 ids");
        assert_eq!(t, b"42 alerts 1234567890123456 ids");
        assert!(c.is_empty());
        Ok(())
    }

    #[test]
    fn classement_du_bruit() {
        assert_eq!(classer(b"<p>a</p>\n<p>b</p>", b"<p>a</p>\n<p>b</p>"), Bruit::Propre);
        assert_eq!(classer(b"<p>a</p><p>b</p>", b"<p>b</p><p>a</p>"), Bruit::Ordre);
        assert_eq!(classer(b"<p>a</p><p>b</p>", b"<p>a</p><p>c</p>"), Bruit::Valeurs(1));
        assert_eq!(classer(b"<p>a</p>", b"<p>a</p><p>b</p>"), Bruit::Lignes(2, 4));
    }

    #[test]
    fn la_coquille_est_neutralisee_et_le_contenu_de_main_reste_vu() {
        let ancien = b"HTTP 200\n\n<body><div class=\"shell\"><aside>x</aside><header class=\"top\">y</header>\n<main><p>un</p></main></div></div></body></html>";
        let neuf = b"HTTP 200\n\n<body><header class=\"hdr\">z</header><nav>n</nav><main><p>un</p></main><footer>f</footer></body></html>";
        assert_eq!(sans_coquille(ancien), sans_coquille(neuf));
        let autre = b"HTTP 200\n\n<body><header class=\"hdr\">z</header><main><p>deux</p></main><footer>f</footer></body></html>";
        assert_ne!(sans_coquille(ancien), sans_coquille(autre));
        assert_eq!(sans_coquille(b"HTTP 404\n\nnot found"), b"HTTP 404\n\nnot found");
    }
}
