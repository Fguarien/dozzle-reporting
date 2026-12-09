//! JSON « à la JavaScript » : `JSON.parse` qui GARDE L'ORDRE des clés, `JSON.stringify` compact, `Number#toString`, `toFixed(0)`.
//!
//! Pourquoi : les `sample` d'alerte sont `JSON.stringify(n.event)`, `JSON.stringify(n.stat)`, `JSON.stringify(n).slice(0, 2000)` —
//! leur forme exacte (ordre des clés de Dozzle, nombres) fait partie des octets stockés et envoyés ; `serde_json` trie les clés
//! (écart 6) et formate les nombres autrement. Aucune crate : une vingtaine de règles de la spécification ECMAScript.
//! Écart 4 (rappel) : un substitut UTF-16 isolé (`\ud800` seul) devient U+FFFD.

#[derive(Debug, Clone, PartialEq)]
pub enum J {
    Null,
    Bool(bool),
    Num(f64),
    Str(String),
    Arr(Vec<J>),
    Obj(Vec<(String, J)>),
}

impl J {
    /// `o[k]` d'un objet ; `None` pour tout le reste (JS rendrait `undefined`, ou lèverait pour null).
    pub fn get(&self, k: &str) -> Option<&J> {
        match self {
            J::Obj(v) => v.iter().find(|(c, _)| c == k).map(|(_, x)| x),
            _ => None,
        }
    }
    pub fn as_str(&self) -> Option<&str> {
        if let J::Str(s) = self {
            Some(s)
        } else {
            None
        }
    }
    /// Vrai si la valeur est « truthy » en JS.
    pub fn truthy(&self) -> bool {
        match self {
            J::Null => false,
            J::Bool(b) => *b,
            J::Num(n) => *n != 0.0 && !n.is_nan(),
            J::Str(s) => !s.is_empty(),
            J::Arr(_) | J::Obj(_) => true,
        }
    }
    /// `String(v)` de JavaScript.
    pub fn en_chaine(&self) -> String {
        match self {
            J::Null => "null".into(),
            J::Bool(b) => b.to_string(),
            J::Num(n) => nombre(*n),
            J::Str(s) => s.clone(),
            J::Arr(a) => a.iter().map(|x| if matches!(x, J::Null) { String::new() } else { x.en_chaine() }).collect::<Vec<_>>().join(","),
            J::Obj(_) => "[object Object]".into(),
        }
    }
}

/// `String(v ?? "")` pour un champ éventuellement absent.
pub fn chaine_ou_vide(v: Option<&J>) -> String {
    match v {
        None | Some(J::Null) => String::new(),
        Some(x) => x.en_chaine(),
    }
}

/// `${v}` d'un champ éventuellement absent : `undefined` s'écrit « undefined ».
pub fn interpole(v: Option<&J>) -> String {
    match v {
        None => "undefined".into(),
        Some(x) => x.en_chaine(),
    }
}

// ---- Number#toString

/// `Number.prototype.toString()` (ECMAScript 6.1.6.1.20).
pub fn nombre(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f == 0.0 {
        return "0".into();
    }
    if f.is_infinite() {
        return if f < 0.0 { "-Infinity".into() } else { "Infinity".into() };
    }
    if f < 0.0 {
        return format!("-{}", nombre(-f));
    }
    // `{:e}` rend les chiffres les plus courts qui reviennent au même f64 : « d.ddde±x ».
    let e = format!("{f:e}");
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let chiffres: String = mant.chars().filter(char::is_ascii_digit).collect();
    let exp: i32 = exp.parse().unwrap_or(0);
    let k = i32::try_from(chiffres.len()).unwrap_or(1);
    let n = exp + 1;
    if k <= n && n <= 21 {
        format!("{chiffres}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &chiffres[..n as usize], &chiffres[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{chiffres}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let signe = if e < 0 { '-' } else { '+' };
        if k == 1 {
            format!("{chiffres}e{signe}{}", e.abs())
        } else {
            format!("{}.{}e{signe}{}", &chiffres[..1], &chiffres[1..], e.abs())
        }
    }
}

/// `x.toFixed(0)` : la moitié s'arrondit VERS L'HAUT en valeur absolue (« 2.5 » → « 3 », « 0.5 » → « 1 », « -0.4 » → « -0 »).
pub fn a_zero_decimale(x: f64) -> String {
    if x.is_nan() {
        return "NaN".into();
    }
    if x.abs() >= 1e21 || x.is_infinite() {
        return nombre(x);
    }
    if x < 0.0 {
        return format!("-{}", a_zero_decimale(-x));
    }
    let f = x.floor();
    // `x - f` est exact : pas d'erreur d'arrondi qui ferait basculer 0,49999999999999994.
    let r = if x - f >= 0.5 { f + 1.0 } else { f };
    format!("{r:.0}")
}

// ---- JSON.stringify

fn cle_indice(k: &str) -> Option<u64> {
    let b = k.as_bytes();
    if b.is_empty() || b.len() > 10 || !b.iter().all(u8::is_ascii_digit) || (b[0] == b'0' && b.len() > 1) {
        return None;
    }
    k.parse::<u64>().ok().filter(|n| *n < 4_294_967_295)
}

fn guillemets(s: &str, o: &mut String) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\u{8}' => o.push_str("\\b"),
            '\u{c}' => o.push_str("\\f"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            c if (c as u32) < 0x20 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
}

fn ecrire(v: &J, o: &mut String) {
    match v {
        J::Null => o.push_str("null"),
        J::Bool(b) => o.push_str(if *b { "true" } else { "false" }),
        J::Num(n) => o.push_str(&if n.is_finite() { nombre(*n) } else { "null".into() }),
        J::Str(s) => guillemets(s, o),
        J::Arr(a) => {
            o.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    o.push(',');
                }
                ecrire(x, o);
            }
            o.push(']');
        }
        J::Obj(champs) => {
            // Ordre des propriétés d'un objet JS : les clés « indice de tableau » d'abord, croissantes ; puis l'ordre d'insertion.
            let mut indices: Vec<(u64, &(String, J))> = champs.iter().filter_map(|c| cle_indice(&c.0).map(|n| (n, c))).collect();
            indices.sort_by_key(|(n, _)| *n);
            let autres = champs.iter().filter(|c| cle_indice(&c.0).is_none());
            o.push('{');
            let mut premier = true;
            for (k, x) in indices.into_iter().map(|(_, c)| c).chain(autres).map(|c| (&c.0, &c.1)) {
                if !premier {
                    o.push(',');
                }
                premier = false;
                guillemets(k, o);
                o.push(':');
                ecrire(x, o);
            }
            o.push('}');
        }
    }
}

fn champs_ordonnes(champs: &[(String, J)]) -> Vec<&(String, J)> {
    let mut indices: Vec<(u64, &(String, J))> = champs.iter().filter_map(|c| cle_indice(&c.0).map(|n| (n, c))).collect();
    indices.sort_by_key(|(n, _)| *n);
    indices.into_iter().map(|(_, c)| c).chain(champs.iter().filter(|c| cle_indice(&c.0).is_none())).collect()
}

fn ecrire_indente(v: &J, pas: usize, niveau: usize, o: &mut String) {
    let marge = |n: usize, o: &mut String| {
        o.push('\n');
        o.push_str(&" ".repeat(pas * n));
    };
    match v {
        J::Arr(a) if !a.is_empty() => {
            o.push('[');
            for (i, x) in a.iter().enumerate() {
                if i > 0 {
                    o.push(',');
                }
                marge(niveau + 1, o);
                ecrire_indente(x, pas, niveau + 1, o);
            }
            marge(niveau, o);
            o.push(']');
        }
        J::Obj(c) if !c.is_empty() => {
            o.push('{');
            for (i, (k, x)) in champs_ordonnes(c).into_iter().map(|c| (&c.0, &c.1)).enumerate() {
                if i > 0 {
                    o.push(',');
                }
                marge(niveau + 1, o);
                guillemets(k, o);
                o.push_str(": ");
                ecrire_indente(x, pas, niveau + 1, o);
            }
            marge(niveau, o);
            o.push('}');
        }
        autre => ecrire(autre, o),
    }
}

/// `JSON.stringify(v, null, pas)`.
pub fn indente(v: &J, pas: usize) -> String {
    let mut o = String::new();
    ecrire_indente(v, pas, 0, &mut o);
    o
}

/// `JSON.stringify(v)`.
pub fn chaine(v: &J) -> String {
    let mut o = String::new();
    ecrire(v, &mut o);
    o
}

// ---- JSON.parse

struct Lecteur<'a> {
    b: &'a [u8],
    i: usize,
}

const PROFONDEUR_MAX: usize = 512;

impl Lecteur<'_> {
    fn blancs(&mut self) {
        while self.i < self.b.len() && matches!(self.b[self.i], b' ' | b'\t' | b'\n' | b'\r') {
            self.i += 1;
        }
    }
    fn erreur<T>(&self, m: &str) -> Result<T, String> {
        Err(format!("JSON : {m} à l'octet {}", self.i))
    }
    fn valeur(&mut self, prof: usize) -> Result<J, String> {
        if prof > PROFONDEUR_MAX {
            return self.erreur("imbrication trop profonde");
        }
        self.blancs();
        match self.b.get(self.i) {
            None => self.erreur("fin inattendue"),
            Some(b'{') => {
                self.i += 1;
                let mut champs: Vec<(String, J)> = Vec::new();
                self.blancs();
                if self.b.get(self.i) == Some(&b'}') {
                    self.i += 1;
                    return Ok(J::Obj(champs));
                }
                loop {
                    self.blancs();
                    if self.b.get(self.i) != Some(&b'"') {
                        return self.erreur("clé attendue");
                    }
                    let k = self.chaine()?;
                    self.blancs();
                    if self.b.get(self.i) != Some(&b':') {
                        return self.erreur("« : » attendu");
                    }
                    self.i += 1;
                    let v = self.valeur(prof + 1)?;
                    // Clé répétée : la dernière valeur gagne, à la place de la première (comportement d'un objet JS).
                    match champs.iter_mut().find(|(c, _)| *c == k) {
                        Some(c) => c.1 = v,
                        None => champs.push((k, v)),
                    }
                    self.blancs();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b'}') => {
                            self.i += 1;
                            return Ok(J::Obj(champs));
                        }
                        _ => return self.erreur("« , » ou « } » attendu"),
                    }
                }
            }
            Some(b'[') => {
                self.i += 1;
                let mut v = Vec::new();
                self.blancs();
                if self.b.get(self.i) == Some(&b']') {
                    self.i += 1;
                    return Ok(J::Arr(v));
                }
                loop {
                    v.push(self.valeur(prof + 1)?);
                    self.blancs();
                    match self.b.get(self.i) {
                        Some(b',') => self.i += 1,
                        Some(b']') => {
                            self.i += 1;
                            return Ok(J::Arr(v));
                        }
                        _ => return self.erreur("« , » ou « ] » attendu"),
                    }
                }
            }
            Some(b'"') => Ok(J::Str(self.chaine()?)),
            Some(b't') => self.mot("true", J::Bool(true)),
            Some(b'f') => self.mot("false", J::Bool(false)),
            Some(b'n') => self.mot("null", J::Null),
            Some(b'-' | b'0'..=b'9') => self.nombre(),
            Some(_) => self.erreur("caractère inattendu"),
        }
    }
    fn mot(&mut self, m: &str, v: J) -> Result<J, String> {
        if self.b[self.i..].starts_with(m.as_bytes()) {
            self.i += m.len();
            Ok(v)
        } else {
            self.erreur("mot inconnu")
        }
    }
    fn nombre(&mut self) -> Result<J, String> {
        let debut = self.i;
        let chiffres = |s: &mut Self| {
            let d = s.i;
            while s.i < s.b.len() && s.b[s.i].is_ascii_digit() {
                s.i += 1;
            }
            s.i > d
        };
        if self.b[self.i] == b'-' {
            self.i += 1;
        }
        match self.b.get(self.i) {
            Some(b'0') => self.i += 1,
            Some(b'1'..=b'9') => {
                chiffres(self);
            }
            _ => return self.erreur("chiffre attendu"),
        }
        if self.b.get(self.i) == Some(&b'.') {
            self.i += 1;
            if !chiffres(self) {
                return self.erreur("décimales attendues");
            }
        }
        if matches!(self.b.get(self.i), Some(b'e' | b'E')) {
            self.i += 1;
            if matches!(self.b.get(self.i), Some(b'+' | b'-')) {
                self.i += 1;
            }
            if !chiffres(self) {
                return self.erreur("exposant attendu");
            }
        }
        let t = std::str::from_utf8(&self.b[debut..self.i]).map_err(|_| "JSON : nombre illisible".to_string())?;
        t.parse::<f64>().map(J::Num).map_err(|_| "JSON : nombre illisible".to_string())
    }
    fn hex4(&mut self) -> Result<u32, String> {
        let h = self.b.get(self.i..self.i + 4).ok_or("JSON : \\u tronqué")?;
        let t = std::str::from_utf8(h).map_err(|_| "JSON : \\u illisible".to_string())?;
        if !h.iter().all(u8::is_ascii_hexdigit) {
            return self.erreur("\\u illisible");
        }
        self.i += 4;
        u32::from_str_radix(t, 16).map_err(|_| "JSON : \\u illisible".to_string())
    }
    fn chaine(&mut self) -> Result<String, String> {
        self.i += 1;
        let mut o: Vec<u8> = Vec::new();
        loop {
            let Some(&c) = self.b.get(self.i) else { return self.erreur("chaîne non fermée") };
            self.i += 1;
            match c {
                b'"' => return String::from_utf8(o).or_else(|e| Ok(String::from_utf8_lossy(e.as_bytes()).into_owned())),
                b'\\' => {
                    let Some(&e) = self.b.get(self.i) else { return self.erreur("échappement tronqué") };
                    self.i += 1;
                    let mut tampon = [0u8; 4];
                    let car: char = match e {
                        b'"' => '"',
                        b'\\' => '\\',
                        b'/' => '/',
                        b'b' => '\u{8}',
                        b'f' => '\u{c}',
                        b'n' => '\n',
                        b'r' => '\r',
                        b't' => '\t',
                        b'u' => {
                            let u = self.hex4()?;
                            if (0xd800..0xdc00).contains(&u) && self.b.get(self.i..self.i + 2) == Some(b"\\u") {
                                let sauve = self.i;
                                self.i += 2;
                                let bas = self.hex4()?;
                                if (0xdc00..0xe000).contains(&bas) {
                                    char::from_u32(0x10000 + ((u - 0xd800) << 10) + (bas - 0xdc00)).unwrap_or('\u{fffd}')
                                } else {
                                    self.i = sauve;
                                    '\u{fffd}'
                                }
                            } else {
                                char::from_u32(u).unwrap_or('\u{fffd}')
                            }
                        }
                        _ => return self.erreur("échappement inconnu"),
                    };
                    o.extend_from_slice(car.encode_utf8(&mut tampon).as_bytes());
                }
                c if c < 0x20 => return self.erreur("caractère de contrôle dans une chaîne"),
                c => o.push(c),
            }
        }
    }
}

/// `JSON.parse(texte)`.
pub fn lire(texte: &str) -> Result<J, String> {
    let mut l = Lecteur { b: texte.as_bytes(), i: 0 };
    let v = l.valeur(0)?;
    l.blancs();
    if l.i != l.b.len() {
        return l.erreur("texte après la valeur");
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nombres_comme_number_to_string() {
        for (f, s) in [(0.0, "0"), (-0.0, "0"), (1.0, "1"), (93.456, "93.456"), (1e21, "1e+21"), (1e-7, "1e-7"), (123456789012345680000.0, "123456789012345680000"), (0.000001, "0.000001"), (1.5e300, "1.5e+300"), (-2.5, "-2.5"), (84.99, "84.99")] {
            assert_eq!(nombre(f), s, "{f}");
        }
    }

    #[test]
    fn to_fixed_zero_arrondit_la_moitie_vers_le_haut() {
        for (f, s) in [(93.456, "93"), (12.5, "13"), (2.5, "3"), (3.5, "4"), (0.5, "1"), (0.49999999999999994, "0"), (-0.4, "-0"), (-0.5, "-1"), (99.5, "100"), (0.0, "0"), (85.5, "86")] {
            assert_eq!(a_zero_decimale(f), s, "{f}");
        }
    }

    #[test]
    fn ordre_des_cles_et_aller_retour() {
        let j = lire(r#"{"cpu":93.456,"memory":12.5,"b":1,"2":"x","1":null,"mounts":[{"destination":"/a","usedPercent":85}]}"#).unwrap_or(J::Null);
        assert_eq!(chaine(&j), r#"{"1":null,"2":"x","cpu":93.456,"memory":12.5,"b":1,"mounts":[{"destination":"/a","usedPercent":85}]}"#);
        let d = lire(r#"{"a":1,"b":2,"a":3}"#).unwrap_or(J::Null);
        assert_eq!(chaine(&d), r#"{"a":3,"b":2}"#);
    }

    #[test]
    fn chaines_echappees_comme_json_stringify() {
        let j = lire(r#""é\u0001\n\"\\   😀""#).unwrap_or(J::Null);
        assert_eq!(chaine(&j), "\"é\\u0001\\n\\\"\\\\ \u{2028} 😀\"");
        assert_eq!(lire(r#""\ud800x""#).ok(), Some(J::Str("\u{fffd}x".into())));
    }

    #[test]
    fn refus_comme_json_parse() {
        for t in ["", "{", "[1,]", "{\"a\":}", "01", "1.", "-", "\"a", "nul", "{'a':1}", "[1] 2", "\"\t\""] {
            assert!(lire(t).is_err(), "{t:?}");
        }
        assert_eq!(lire(" [1 , 2e2 ,true,null] ").ok(), Some(J::Arr(vec![J::Num(1.0), J::Num(200.0), J::Bool(true), J::Null])));
    }

    #[test]
    fn en_chaine_comme_string() {
        assert_eq!(J::Arr(vec![J::Num(1.0), J::Null, J::Str("a".into())]).en_chaine(), "1,,a");
        assert_eq!(J::Obj(vec![]).en_chaine(), "[object Object]");
        assert_eq!(interpole(None), "undefined");
        assert_eq!(chaine_ou_vide(Some(&J::Null)), "");
    }
}
