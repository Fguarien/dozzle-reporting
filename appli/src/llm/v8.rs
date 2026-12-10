//! Messages d'erreur de `JSON.parse` de V8 (Node 24), pour les erreurs que l'ancien code laisse remonter dans un journal ou un avis :
//! `summary of alert #N failed: <message>`, `ask: … error=<message>`, avis de « Ask about this ». Un validateur JSON strict qui trouve la
//! PREMIÈRE erreur comme V8 (position en unités UTF-16, ligne et colonne) et choisit le gabarit de message de `json-parser.cc`.
//! Le texte exact est vérifié contre l'ancien code par l'oracle de l'unité 4 (cas `json-*`).

struct P {
    u: Vec<u16>,
    i: usize,
}

type R<T> = Result<T, String>;

impl P {
    fn at(&self, i: usize) -> Option<u16> {
        self.u.get(i).copied()
    }
    fn blancs(&mut self) {
        while matches!(self.at(self.i), Some(0x20 | 0x09 | 0x0a | 0x0d)) {
            self.i += 1;
        }
    }
    fn lc(&self, pos: usize) -> (usize, usize) {
        let mut ligne = 1;
        let mut debut = 0;
        for (k, c) in self.u.iter().enumerate().take(pos) {
            if *c == 0x0a {
                ligne += 1;
                debut = k + 1;
            }
        }
        (ligne, pos - debut + 1)
    }
    /// Gabarit imposé par l'appelant (`errorMessage` de V8) : « <texte> in JSON at position N (line L column C) ».
    fn avec(&self, texte: &str, pos: usize) -> String {
        let (l, c) = self.lc(pos);
        format!("{texte} in JSON at position {pos} (line {l} column {c})")
    }
    /// Jeton inattendu sans gabarit imposé.
    fn inattendu(&self, pos: usize) -> String {
        match self.at(pos) {
            None => "Unexpected end of JSON input".into(),
            Some(c @ (0x30..=0x39 | 0x2d)) => {
                let _ = c;
                self.avec("Unexpected number", pos)
            }
            Some(0x22) => self.avec("Unexpected string", pos),
            Some(_) => {
                let source = String::from_utf16_lossy(&self.u);
                if matches!(source.as_str(), "NaN" | "Infinity" | "undefined" | "[object Object]") {
                    return format!("\"{source}\" is not valid JSON");
                }
                let jeton = String::from_utf16_lossy(&self.u[pos..pos + 1]);
                let n = self.u.len();
                const C: usize = 10;
                if n <= C * 2 + 1 {
                    return format!("Unexpected token '{jeton}', \"{source}\" is not valid JSON");
                }
                let (d, f) = (pos.saturating_sub(C), (pos + C).min(n));
                let morceau = String::from_utf16_lossy(&self.u[d..f]);
                if pos < C {
                    format!("Unexpected token '{jeton}', \"{morceau}\"... is not valid JSON")
                } else if pos >= n - C {
                    format!("Unexpected token '{jeton}', ...\"{morceau}\" is not valid JSON")
                } else {
                    format!("Unexpected token '{jeton}', ...\"{morceau}\"... is not valid JSON")
                }
            }
        }
    }

    fn valeur(&mut self) -> R<()> {
        self.blancs();
        match self.at(self.i) {
            Some(0x7b) => self.objet(),
            Some(0x5b) => self.tableau(),
            Some(0x22) => self.chaine(),
            Some(0x2d | 0x30..=0x39) => self.nombre(),
            Some(0x74) => self.litteral("true"),
            Some(0x66) => self.litteral("false"),
            Some(0x6e) => self.litteral("null"),
            _ => Err(self.inattendu(self.i)),
        }
    }

    fn litteral(&mut self, mot: &str) -> R<()> {
        for c in mot.encode_utf16() {
            if self.at(self.i) != Some(c) {
                return Err(self.inattendu(self.i));
            }
            self.i += 1;
        }
        Ok(())
    }

    fn objet(&mut self) -> R<()> {
        self.i += 1;
        self.blancs();
        if self.at(self.i) == Some(0x7d) {
            self.i += 1;
            return Ok(());
        }
        let mut premier = true;
        loop {
            if self.at(self.i) != Some(0x22) {
                return Err(self.avec(if premier { "Expected property name or '}'" } else { "Expected double-quoted property name" }, self.i));
            }
            premier = false;
            self.chaine()?;
            self.blancs();
            if self.at(self.i) != Some(0x3a) {
                return Err(self.avec("Expected ':' after property name", self.i));
            }
            self.i += 1;
            self.valeur()?;
            self.blancs();
            match self.at(self.i) {
                Some(0x2c) => {
                    self.i += 1;
                    self.blancs();
                }
                Some(0x7d) => {
                    self.i += 1;
                    return Ok(());
                }
                _ => return Err(self.avec("Expected ',' or '}' after property value", self.i)),
            }
        }
    }

    fn tableau(&mut self) -> R<()> {
        self.i += 1;
        self.blancs();
        if self.at(self.i) == Some(0x5d) {
            self.i += 1;
            return Ok(());
        }
        loop {
            self.valeur()?;
            self.blancs();
            match self.at(self.i) {
                Some(0x2c) => self.i += 1,
                Some(0x5d) => {
                    self.i += 1;
                    return Ok(());
                }
                _ => return Err(self.avec("Expected ',' or ']' after array element", self.i)),
            }
        }
    }

    fn chaine(&mut self) -> R<()> {
        self.i += 1;
        loop {
            match self.at(self.i) {
                None => return Err(self.avec("Unterminated string", self.i)),
                Some(0x22) => {
                    self.i += 1;
                    return Ok(());
                }
                Some(c) if c < 0x20 => return Err(self.avec("Bad control character in string literal", self.i)),
                Some(0x5c) => {
                    self.i += 1;
                    match self.at(self.i) {
                        Some(0x22 | 0x5c | 0x2f | 0x62 | 0x66 | 0x6e | 0x72 | 0x74) => self.i += 1,
                        Some(0x75) => {
                            self.i += 1;
                            for _ in 0..4 {
                                if !matches!(self.at(self.i), Some(0x30..=0x39 | 0x41..=0x46 | 0x61..=0x66)) {
                                    return Err(self.avec("Bad Unicode escape", self.i));
                                }
                                self.i += 1;
                            }
                        }
                        None => return Err(self.avec("Unterminated string", self.i)),
                        Some(_) => return Err(self.avec("Bad escaped character", self.i)),
                    }
                }
                Some(_) => self.i += 1,
            }
        }
    }

    fn chiffres(&mut self) -> usize {
        let d = self.i;
        while matches!(self.at(self.i), Some(0x30..=0x39)) {
            self.i += 1;
        }
        self.i - d
    }

    fn nombre(&mut self) -> R<()> {
        if self.at(self.i) == Some(0x2d) {
            self.i += 1;
            if !matches!(self.at(self.i), Some(0x30..=0x39)) {
                return Err(self.avec("No number after minus sign", self.i));
            }
        }
        if self.at(self.i) == Some(0x30) {
            self.i += 1;
            if matches!(self.at(self.i), Some(0x30..=0x39)) {
                return Err(self.avec("Unexpected number", self.i));
            }
        } else {
            self.chiffres();
        }
        if self.at(self.i) == Some(0x2e) {
            self.i += 1;
            if self.chiffres() == 0 {
                return Err(self.avec("Unterminated fractional number", self.i));
            }
        }
        if matches!(self.at(self.i), Some(0x65 | 0x45)) {
            self.i += 1;
            if matches!(self.at(self.i), Some(0x2b | 0x2d)) {
                self.i += 1;
            }
            if self.chiffres() == 0 {
                return Err(self.avec("Exponent part is missing a number", self.i));
            }
        }
        Ok(())
    }
}

/// Le message de `JSON.parse(texte)` pour un texte invalide (« Unexpected end of JSON input » si, contre toute attente, il est valide).
pub fn message_json(texte: &str) -> String {
    let mut p = P { u: texte.encode_utf16().collect(), i: 0 };
    match p.valeur() {
        Err(m) => m,
        Ok(()) => {
            p.blancs();
            if p.i < p.u.len() {
                {
                let (l, c) = p.lc(p.i);
                format!("Unexpected non-whitespace character after JSON at position {} (line {l} column {c})", p.i)
            }
            } else {
                "Unexpected end of JSON input".into()
            }
        }
    }
}
