//! Schémas d'entrée des outils, à la manière de zod 4 (celui du SDK MCP de l'ancien TS) : sortie JSON Schema du `tools/list`
//! (ordre des clés d'un `zodToJsonSchema`), validation des arguments avec les mêmes messages, valeurs par défaut.

use crate::jsjson::{self, J};

pub const SAFE_MAX: f64 = 9_007_199_254_740_991.0;

#[derive(Clone)]
pub enum Ty {
    Str,
    Num,
    Int,
    Bool,
    Enum(&'static [&'static str]),
    Arr(Box<Ty>),
}

#[derive(Clone)]
pub struct Param {
    pub nom: &'static str,
    pub ty: Ty,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub opt: bool,
    pub defaut: Option<J>,
    pub desc: Option<&'static str>,
    /// `.describe()` posé sur le type nu (`z.string().describe(..)`) : « type » puis « description » ; sinon (posé après `.optional()`) l'inverse.
    pub desc_interne: bool,
}

impl Param {
    pub fn new(nom: &'static str, ty: Ty) -> Param {
        Param { nom, ty, min: None, max: None, opt: false, defaut: None, desc: None, desc_interne: false }
    }
    pub fn opt(mut self) -> Param {
        self.opt = true;
        self
    }
    pub fn defaut(mut self, v: J) -> Param {
        self.defaut = Some(v);
        self
    }
    pub fn desc(mut self, d: &'static str) -> Param {
        self.desc = Some(d);
        self
    }
    pub fn desc_in(mut self, d: &'static str) -> Param {
        self.desc = Some(d);
        self.desc_interne = true;
        self
    }
    pub fn bornes(mut self, min: f64, max: f64) -> Param {
        self.min = min.is_finite().then_some(min);
        self.max = max.is_finite().then_some(max);
        self
    }
    pub fn requis(&self) -> bool {
        !self.opt && self.defaut.is_none()
    }
}

pub struct Outil {
    pub nom: &'static str,
    pub desc: &'static str,
    pub destructif: bool,
    pub params: Vec<Param>,
}

fn s(x: &str) -> J {
    J::Str(x.to_string())
}

fn champs_type(ty: &Ty, min: Option<f64>, max: Option<f64>, o: &mut Vec<(String, J)>) {
    let mut p = |k: &str, v: J| o.push((k.to_string(), v));
    match ty {
        Ty::Str => p("type", s("string")),
        Ty::Bool => p("type", s("boolean")),
        Ty::Num => {
            p("type", s("number"));
            if let Some(m) = min {
                p("minimum", J::Num(m));
            }
            if let Some(m) = max {
                p("maximum", J::Num(m));
            }
        }
        Ty::Int => {
            p("type", s("integer"));
            p("minimum", J::Num(min.unwrap_or(-SAFE_MAX)));
            p("maximum", J::Num(max.unwrap_or(SAFE_MAX)));
        }
        Ty::Enum(v) => {
            p("type", s("string"));
            p("enum", J::Arr(v.iter().map(|x| s(x)).collect()));
        }
        Ty::Arr(i) => {
            p("type", s("array"));
            let mut inner = Vec::new();
            champs_type(i, None, None, &mut inner);
            p("items", J::Obj(inner));
        }
    }
}

impl Param {
    fn schema(&self) -> J {
        let mut o: Vec<(String, J)> = Vec::new();
        if let Some(d) = &self.defaut {
            o.push(("default".into(), d.clone()));
        }
        if let (Some(d), false) = (self.desc, self.desc_interne) {
            o.push(("description".into(), s(d)));
        }
        champs_type(&self.ty, self.min, self.max, &mut o);
        if let (Some(d), true) = (self.desc, self.desc_interne) {
            o.push(("description".into(), s(d)));
        }
        J::Obj(o)
    }
}

impl Outil {
    /// Un élément de `tools/list` (`name`, `description`, `inputSchema`, `annotations`, `execution`).
    pub fn en_json(&self) -> J {
        let props = J::Obj(self.params.iter().map(|p| (p.nom.to_string(), p.schema())).collect());
        let mut schema = vec![("$schema".to_string(), s("http://json-schema.org/draft-07/schema#")), ("type".into(), s("object")), ("properties".into(), props)];
        let requis: Vec<J> = self.params.iter().filter(|p| p.requis()).map(|p| s(p.nom)).collect();
        if !requis.is_empty() {
            schema.push(("required".into(), J::Arr(requis)));
        }
        J::Obj(vec![
            ("name".into(), s(self.nom)),
            ("description".into(), s(self.desc)),
            ("inputSchema".into(), J::Obj(schema)),
            ("annotations".into(), J::Obj(vec![("readOnlyHint".into(), J::Bool(!self.destructif)), ("destructiveHint".into(), J::Bool(self.destructif))])),
            ("execution".into(), J::Obj(vec![("taskSupport".into(), s("forbidden"))])),
        ])
    }
}

/// Type JavaScript d'une valeur, comme le « received » de zod.
pub fn recu(v: Option<&J>) -> &'static str {
    match v {
        None => "undefined",
        Some(J::Null) => "null",
        Some(J::Bool(_)) => "boolean",
        Some(J::Num(_)) => "number",
        Some(J::Str(_)) => "string",
        Some(J::Arr(_)) => "array",
        Some(J::Obj(_)) => "object",
    }
}

fn nom_attendu(ty: &Ty) -> &'static str {
    match ty {
        Ty::Str => "string",
        Ty::Num | Ty::Int => "number",
        Ty::Bool => "boolean",
        Ty::Enum(_) => "string",
        Ty::Arr(_) => "array",
    }
}

fn invalide_type(ty: &Ty, v: Option<&J>) -> String {
    format!("Invalid input: expected {}, received {}", nom_attendu(ty), recu(v))
}

fn option_invalide(vals: &[&str]) -> String {
    format!("Invalid option: expected one of {}", vals.iter().map(|x| jsjson::chaine(&s(x))).collect::<Vec<_>>().join("|"))
}

/// Valide une valeur contre un type ; ajoute les messages (sans le « at <chemin> ») dans `m`.
fn valider_type(ty: &Ty, min: Option<f64>, max: Option<f64>, v: Option<&J>, chemin: &str, m: &mut Vec<String>) {
    let mut ajoute = |t: String| m.push(format!("{t} at {chemin}"));
    match (ty, v) {
        (Ty::Str, Some(J::Str(_))) | (Ty::Bool, Some(J::Bool(_))) => {}
        (Ty::Enum(vals), Some(J::Str(x))) => {
            if !vals.contains(&x.as_str()) {
                ajoute(option_invalide(vals));
            }
        }
        (Ty::Enum(vals), _) => ajoute(option_invalide(vals)),
        (Ty::Num, Some(J::Num(x))) if x.is_finite() => {
            if let Some(lo) = min {
                if *x < lo {
                    ajoute(format!("Too small: expected number to be >={}", jsjson::nombre(lo)));
                }
            }
            if let Some(hi) = max {
                if *x > hi {
                    ajoute(format!("Too big: expected number to be <={}", jsjson::nombre(hi)));
                }
            }
        }
        (Ty::Int, Some(J::Num(x))) if x.is_finite() => {
            if x.fract() != 0.0 {
                ajoute("Invalid input: expected int, received number".to_string());
                return;
            }
            if *x < -SAFE_MAX {
                ajoute(format!("Too small: expected int to be >={}", jsjson::nombre(-SAFE_MAX)));
            }
            if *x > SAFE_MAX {
                ajoute(format!("Too big: expected int to be <={}", jsjson::nombre(SAFE_MAX)));
            }
            if let Some(lo) = min {
                if *x < lo {
                    ajoute(format!("Too small: expected number to be >={}", jsjson::nombre(lo)));
                }
            }
            if let Some(hi) = max {
                if *x > hi {
                    ajoute(format!("Too big: expected number to be <={}", jsjson::nombre(hi)));
                }
            }
        }
        (Ty::Arr(inner), Some(J::Arr(items))) => {
            for (i, it) in items.iter().enumerate() {
                valider_type(inner, None, None, Some(it), &format!("{chemin}[{i}]"), m);
            }
        }
        _ => ajoute(invalide_type(ty, v)),
    }
}

/// Valide les arguments d'un outil. `Ok` : les valeurs retenues (défauts posés, clés inconnues écartées) dans l'ordre du schéma ;
/// `Err` : les messages, un par problème, dans l'ordre des paramètres.
pub fn valider(params: &[Param], args: &J) -> Result<Vec<(String, J)>, Vec<String>> {
    let mut sortie = Vec::new();
    let mut m = Vec::new();
    for p in params {
        let v = args.get(p.nom);
        match v {
            None => {
                if let Some(d) = &p.defaut {
                    sortie.push((p.nom.to_string(), d.clone()));
                } else if !p.opt {
                    m.push(format!("{} at {}", invalide_type(&p.ty, None), p.nom));
                }
            }
            Some(x) => {
                let avant = m.len();
                valider_type(&p.ty, p.min, p.max, Some(x), p.nom, &mut m);
                if m.len() == avant {
                    sortie.push((p.nom.to_string(), x.clone()));
                }
            }
        }
    }
    if m.is_empty() {
        Ok(sortie)
    } else {
        Err(m)
    }
}

/// Arguments validés.
pub struct Args(pub Vec<(String, J)>);

impl Args {
    pub fn get(&self, k: &str) -> Option<&J> {
        self.0.iter().find(|(c, _)| c == k).map(|(_, v)| v)
    }
    pub fn str_(&self, k: &str) -> Option<&str> {
        self.get(k).and_then(J::as_str)
    }
    pub fn num(&self, k: &str) -> Option<f64> {
        match self.get(k) {
            Some(J::Num(n)) => Some(*n),
            _ => None,
        }
    }
    pub fn entier(&self, k: &str) -> i64 {
        self.num(k).map_or(0, |n| n as i64)
    }
    pub fn bool_(&self, k: &str) -> bool {
        matches!(self.get(k), Some(J::Bool(true)))
    }
    pub fn liste(&self, k: &str) -> Option<Vec<String>> {
        match self.get(k) {
            Some(J::Arr(a)) => Some(a.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p_limit() -> Param {
        Param::new("limit", Ty::Int).bornes(1.0, 500.0).defaut(J::Num(100.0))
    }

    #[test]
    fn defaut_pose_et_inconnue_ecartee() {
        let a = jsjson::lire(r#"{"zzz":1}"#).unwrap_or(J::Null);
        let r = valider(&[p_limit()], &a).unwrap_or_default();
        assert_eq!(r, vec![("limit".to_string(), J::Num(100.0))]);
    }

    #[test]
    fn deux_problemes_de_bornes_pour_un_entier_enorme() {
        let a = jsjson::lire(r#"{"limit":1e20}"#).unwrap_or(J::Null);
        let e = valider(&[p_limit()], &a).err().unwrap_or_default();
        assert_eq!(e, vec!["Too big: expected int to be <=9007199254740991 at limit", "Too big: expected number to be <=500 at limit"]);
    }

    #[test]
    fn flottant_pour_un_entier_un_seul_message() {
        let a = jsjson::lire(r#"{"limit":0.5}"#).unwrap_or(J::Null);
        assert_eq!(valider(&[p_limit()], &a).err().unwrap_or_default(), vec!["Invalid input: expected int, received number at limit"]);
    }

    #[test]
    fn enum_dans_un_tableau_chemin_indexe() {
        let p = Param::new("level", Ty::Arr(Box::new(Ty::Enum(&["a", "b"])))).opt();
        let a = jsjson::lire(r#"{"level":["a","z"]}"#).unwrap_or(J::Null);
        assert_eq!(valider(&[p], &a).err().unwrap_or_default(), vec![r#"Invalid option: expected one of "a"|"b" at level[1]"#]);
    }
}
