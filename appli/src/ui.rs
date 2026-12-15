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
        for piece in ["theme.js", "i18n.js", "cookieconsent.umd.js", "cmp-config.js", "CMP_SITE", "/lang?l=", "cycleTheme"] {
            assert!(g.contains(piece), "le gabarit de socle n'a plus {piece}");
        }
    }

    /// Recette iPhone (pièce 8 du socle) : le bloc mobile est dans la feuille de style, la meta viewport couvre l encoche.
    #[test]
    fn piece_8_mobile_presente() {
        let css = include_str!("../../web/static/app.css");
        let layout = include_str!("../../web/templates/layout.html");
        for piece in ["Pièce 8 — mobile", "font-size:16px!important", ":is(button,select,input:not([type=checkbox]):not([type=radio]),summary){min-height:44px!important}", "main :is(.card,.kv,.fgh,.hostbar,.pagehead,h2) a.link", ":not([type=\"range\"])", ".find>div,.find .meta", "min-width:0", "overflow-wrap:anywhere", "min-height:44px", "env(safe-area-inset-left)", "pointer:coarse", "main h2 a.link{display:inline-flex;align-items:center;min-height:44px!important}", ".daychart a:hover .pin{stroke:transparent;stroke-width:24px}"] {
            assert!(css.contains(piece), "app.css n a plus {piece}");
        }
        // Recette iPhone 0.1.4 : le header ne déborde plus sous 480 px, et la règle vise des classes qui existent dans la coquille.
        let regle = "@media (max-width:480px){ .hdr .brand{padding:0 8px;min-width:0;overflow:hidden;white-space:nowrap} .hdr .iconbtn,.hdr #themebtn{padding:0 8px;min-width:44px} }";
        assert!(css.contains(regle), "app.css : règle du header sous 480 px absente");
        assert!(css.find(regle) > css.find("Pièce 8 — mobile"), "app.css : la règle 480 px doit suivre le bloc Pièce 8");
        let shell = include_str!("../../web/templates/shell.html");
        for marque in ["class=\"hdr\"", "class=\"brand\"", "class=\"iconbtn\"", "id=\"themebtn\""] {
            assert!(shell.contains(marque), "shell.html n a plus {marque}");
        }
        // `:where` a une spécificité nulle : la feuille de l appli gagnerait partout (recette série 2).
        assert!(!css.contains("main :where("), "app.css : main :where( annule la règle tactile");
        assert!(layout.contains("viewport-fit=cover"), "layout.html : viewport-fit=cover absent");
    }

    /// Ticket 4914 : le rendu remplace TOUTES les occurrences d'un marqueur, commentaires compris
    /// (faqs/un-marqueur-de-gabarit-cite-en-commentaire-est-remplace-aussi.md). Chaque marqueur de contenu n'apparaît donc qu'une fois.
    #[test]
    fn marqueurs_du_layout_et_du_shell_uniques() {
        let layout = include_str!("../../web/templates/layout.html");
        let shell = include_str!("../../web/templates/shell.html");
        for m in ["{{lang}}", "{{titre}}", "{{dict_html}}", "{{umami_site}}", "{{refresh_html}}", "{{shell_html}}"] {
            assert_eq!(layout.matches(m).count(), 1, "layout.html : {m} doit apparaître exactement une fois");
        }
        for m in ["{{corps_html}}", "{{secours_html}}", "{{avatar_html}}", "{{drapeau_html}}", "{{pied_html}}", "{{sub_integ_html}}"] {
            assert_eq!(shell.matches(m).count(), 1, "shell.html : {m} doit apparaître exactement une fois");
        }
        for (nom, src) in [("layout.html", layout), ("shell.html", shell)] {
            let mut reste = src;
            while let Some(i) = reste.find("<!--") {
                let apres = &reste[i + 4..];
                let fin = apres.find("-->").unwrap_or(apres.len());
                assert!(!apres[..fin].contains("{{"), "{nom} : un marqueur cité dans un commentaire est remplacé aussi");
                reste = &apres[fin..];
            }
        }
    }

    /// Coquille Carbon (écart 65) : en-tête, index latéral, pied de page AVANT le pied légal du CMP (ajouté en fin de corps par cmp-config.js).
    #[test]
    fn la_coquille_porte_entete_index_et_pied_de_page() {
        let s = include_str!("../../web/templates/shell.html");
        for piece in ["<header class=\"hdr\">", "data-session", "class=\"iconbtn langbtn\"", "id=\"themebtn\"", "<nav class=\"idx\"", "<main>", "<footer class=\"appfoot\">"] {
            assert!(s.contains(piece), "la coquille n'a plus {piece}");
        }
        let (h, n, m, f) = (s.find("<header").unwrap_or(0), s.find("<nav class=\"idx\"").unwrap_or(0), s.find("<main>").unwrap_or(0), s.find("<footer").unwrap_or(0));
        assert!(h < n && n < m && m < f, "ordre : en-tête, index, main, pied de page");
        assert!(s.matches("data-umami-event=").count() >= 3, "les boutons d'action portent data-umami-event");
        assert!(!s.contains("style="), "aucun style en ligne dans la coquille");
    }
}
