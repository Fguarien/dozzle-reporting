//! Rendu des pages : gabarits HTML en FICHIERS RÉELS (`web/templates/*.html`), jamais en chaînes
//! Rust (règle 13). Moteur de substitution minimal `{{clé}}` ; les valeurs sont échappées sauf
//! les clés finissant par `_html` (fragments déjà sûrs, produits par un autre gabarit).
//! Phase 1 : le moteur et le gabarit de socle (`layout.html`) ; les 14 pages viennent avec l'unité UI.

pub fn echapper(v: &str) -> String {
    let mut s = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '&' => s.push_str("&amp;"),
            '<' => s.push_str("&lt;"),
            '>' => s.push_str("&gt;"),
            '"' => s.push_str("&quot;"),
            '\'' => s.push_str("&#39;"),
            _ => s.push(c),
        }
    }
    s
}

/// Remplace chaque `{{clé}}` ; une clé inconnue reste vide (jamais le texte du gabarit).
pub fn rendre(gabarit: &str, vars: &[(&str, &str)]) -> String {
    let mut sortie = String::with_capacity(gabarit.len());
    let mut reste = gabarit;
    while let Some(debut) = reste.find("{{") {
        sortie.push_str(&reste[..debut]);
        let apres = &reste[debut + 2..];
        match apres.find("}}") {
            Some(fin) => {
                let cle = apres[..fin].trim();
                let valeur = vars.iter().find(|(k, _)| *k == cle).map(|(_, v)| *v).unwrap_or("");
                if cle.ends_with("_html") {
                    sortie.push_str(valeur);
                } else {
                    sortie.push_str(&echapper(valeur));
                }
                reste = &apres[fin + 2..];
            }
            None => {
                sortie.push_str(&reste[debut..]);
                reste = "";
            }
        }
    }
    sortie.push_str(reste);
    sortie
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn echappe_sauf_fragment_html() {
        let g = "<p>{{titre}}</p>{{corps_html}}{{inconnue}}";
        assert_eq!(rendre(g, &[("titre", "<b>&\"'"), ("corps_html", "<i>ok</i>")]), "<p>&lt;b&gt;&amp;&quot;&#39;</p><i>ok</i>");
    }

    #[test]
    fn accolade_non_fermee_reste_telle_quelle() {
        assert_eq!(rendre("a {{b", &[]), "a {{b");
    }

    #[test]
    fn le_gabarit_de_socle_porte_ses_pieces() {
        let g = format!("{}{}", include_str!("../../web/templates/layout.html"), include_str!("../../web/templates/shell.html"));
        for piece in ["theme.js", "i18n.js", "cookieconsent.umd.js", "cmp-config.js", "CMP_SITE", "cycleLang", "cycleTheme"] {
            assert!(g.contains(piece), "le gabarit de socle n'a plus {piece}");
        }
    }
}
