use crate::descriptor::SceneFile;
use crate::expr::{Env, Expr, Value};
use std::collections::HashMap;

#[derive(Debug, Clone)]
pub struct CompiledRule {
    pub when: Expr,
    pub material: Option<u8>,
    pub biome: Option<u8>,
    pub water: Option<bool>,
    pub cont: bool,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct RuleSet {
    pub rules: Vec<CompiledRule>,
    pub blanket_material: u8,
    pub blanket_biome: u8,
}

pub struct CellEnv<'a> {
    pub x: f64,
    pub z: f64,
    pub lon: f64,
    pub lat: f64,
    pub elev_m: f64,
    pub terrain_m: f64,
    pub y: f64,
    pub slope: f64,
    pub water: bool,
    pub sea: bool,
    pub river: bool,
    pub lake: bool,
    pub depth: f64,
    pub nodata: bool,
    pub shore: bool,
    pub bank: bool,
    pub noise: f64,
    pub relief: f64,
    pub dd: f64,
    pub wwi: f64,
    pub material: u8,
    pub biome: u8,
    pub masks: &'a HashMap<String, Vec<u8>>,
    pub cell: usize,
}

impl CellEnv<'_> {
    fn mask(&self, name: &str) -> Value {
        if let Some(v) = self.masks.get(name).and_then(|m| m.get(self.cell)) {
            return Value::Bool(*v != 0);
        }
        let stripped = name
            .strip_prefix("mask_")
            .or_else(|| name.strip_prefix("has_"))
            .unwrap_or(name);
        match self.masks.get(stripped).and_then(|m| m.get(self.cell)) {
            Some(v) => Value::Bool(*v != 0),
            None => Value::Null,
        }
    }
}

impl Env for CellEnv<'_> {
    fn get(&self, name: &str) -> Value {
        match name {
            "x" => Value::Num(self.x),
            "z" => Value::Num(self.z),
            "lon" | "longitude" => Value::Num(self.lon),
            "lat" | "latitude" => Value::Num(self.lat),
            "elev" | "elev_m" | "height_m" => Value::Num(self.elev_m),
            "terrain" | "terrain_m" => Value::Num(self.terrain_m),
            "y" | "height" => Value::Num(self.y),
            "slope" => Value::Num(self.slope),
            "water" => Value::Bool(self.water),
            "sea" | "ocean" => Value::Bool(self.sea),
            "river" | "channel" => Value::Bool(self.river),
            "lake" | "pool" => Value::Bool(self.lake),
            "depth" => Value::Num(self.depth),
            "nodata" => Value::Bool(self.nodata),
            "shore" | "beach" => Value::Bool(self.shore),
            "bank" => Value::Bool(self.bank),
            "noise" => Value::Num(self.noise),
            "relief" => Value::Num(self.relief),
            "dd" => Value::Num(self.dd),
            "wwi" => Value::Num(self.wwi),
            "material" => Value::Num(self.material as f64),
            "biome" => Value::Num(self.biome as f64),
            other => self.mask(other),
        }
    }
}

impl RuleSet {
    pub fn compile(scene: &SceneFile) -> Result<RuleSet, String> {
        let blanket_material = match &scene.scene.blanket_material {
            Some(name) => scene.material_index(name).ok_or_else(|| {
                format!("rule: blanket_material {name:?} is not a known material")
            })?,
            None => scene.material_index("GRASS").unwrap(),
        };
        let blanket_biome = match &scene.scene.blanket_biome {
            Some(name) => scene
                .biome_index(name)
                .ok_or_else(|| format!("rule: blanket_biome {name:?} is not a known biome"))?,
            None => scene.biome_index("plains").unwrap_or(4),
        };
        let mut rules = Vec::with_capacity(scene.rule.len());
        for r in &scene.rule {
            let when_src = substitute_names(&r.when, scene);
            let when = Expr::parse(&when_src).map_err(|e| format!("rule {:?}: {e}", r.when))?;
            let material = match &r.material {
                Some(name) => Some(
                    scene
                        .material_index(name)
                        .ok_or_else(|| format!("rule {:?}: unknown material {name:?}", r.when))?,
                ),
                None => None,
            };
            let biome = match &r.biome {
                Some(name) => Some(
                    scene
                        .biome_index(name)
                        .ok_or_else(|| format!("rule {:?}: unknown biome {name:?}", r.when))?,
                ),
                None => None,
            };
            rules.push(CompiledRule {
                when,
                material,
                biome,
                water: r.water,
                cont: r.r#continue,
                text: r.when.clone(),
            });
        }
        Ok(RuleSet {
            rules,
            blanket_material,
            blanket_biome,
        })
    }

    #[inline]
    pub fn apply(&self, env: &mut CellEnv<'_>, water: &mut bool) {
        for r in &self.rules {
            if r.material.is_none() && r.water.is_none() {
                continue;
            }
            if !r.when.truthy(env) {
                continue;
            }
            if let Some(m) = r.material {
                env.material = m;
            }
            if let Some(w) = r.water {
                *water = w;
                env.water = w;
            }
            if !r.cont {
                break;
            }
        }
        for r in &self.rules {
            if r.biome.is_none() {
                continue;
            }
            if !r.when.truthy(env) {
                continue;
            }
            if let Some(b) = r.biome {
                env.biome = b;
            }
            if !r.cont {
                break;
            }
        }
    }
}

const RULE_VARS: [&str; 36] = [
    "x",
    "z",
    "lon",
    "longitude",
    "lat",
    "latitude",
    "elev",
    "elev_m",
    "height_m",
    "y",
    "height",
    "slope",
    "water",
    "sea",
    "ocean",
    "river",
    "channel",
    "lake",
    "pool",
    "depth",
    "nodata",
    "noise",
    "relief",
    "dd",
    "wwi",
    "material",
    "biome",
    "bank",
    "shore",
    "beach",
    "terrain",
    "terrain_m",
    "true",
    "false",
    "and",
    "or",
];

fn substitute_names(src: &str, scene: &SceneFile) -> String {
    let mut out = String::with_capacity(src.len() + 8);
    let bytes = src.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let ch = src[i..].chars().next().unwrap();
        if ch.is_ascii_alphabetic() || ch == '_' {
            let start = i;
            while i < bytes.len() {
                let c = bytes[i];
                if c.is_ascii_alphanumeric() || c == b'_' {
                    i += 1;
                } else {
                    break;
                }
            }
            let word = &src[start..i];
            let lower = word.to_ascii_lowercase();
            let is_call = src[i..].trim_start().starts_with('(');
            if !is_call && !RULE_VARS.contains(&lower.as_str()) {
                if let Some(idx) = scene.material_index(word) {
                    out.push_str(&idx.to_string());
                    continue;
                }
                if let Some(idx) = scene.biome_index(word) {
                    out.push_str(&idx.to_string());
                    continue;
                }
            }
            out.push_str(word);
        } else {
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    out
}
