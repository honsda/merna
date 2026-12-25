//! Ordered material / biome rules.
//!
//! A rule is `when = "<expression>"` plus any of `material`, `biome`, `water`.
//! Rules run in file order; the first match wins unless `continue = true` is
//! set, so the file reads like a decision list. Expressions use the same
//! language as vector filters (see [`crate::expr`]) and see the per-cell
//! variables below plus every named mask.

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

/// Per-cell inputs available to rules.
pub struct CellEnv<'a> {
    pub x: f64,
    pub z: f64,
    pub lon: f64,
    pub lat: f64,
    /// Terrain elevation in metres (after the DEM scale/offset).
    pub elev_m: f64,
    /// DEM terrain elevation in metres *before* carving (Python's `terrain`).
    pub terrain_m: f64,
    /// Encoded grid Y (before `hoff`).
    pub y: f64,
    /// Slope in metres per block (horizontal).
    pub slope: f64,
    pub water: bool,
    pub sea: bool,
    pub river: bool,
    pub lake: bool,
    /// Water depth in blocks (0 on dry cells).
    pub depth: f64,
    pub nodata: bool,
    /// Dry cell of the shore ring around the sea.
    pub shore: bool,
    /// Dry bank shelf of a river channel (walkable terrace at the water level).
    pub bank: bool,
    /// Deterministic 0..1 value noise (the builder's terrain noise).
    pub noise: f64,
    /// Relief: max-min encoded height in a 7x7 window.
    pub relief: f64,
    /// Steps to the nearest water cell (0 = water, capped at 3).
    pub dd: f64,
    /// Encoded water surface of the nearest water cell (NaN when none).
    pub wwi: f64,
    pub material: u8,
    pub biome: u8,
    /// Mask rasters, sampled at `cell`.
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

    /// Apply the rule stack to one cell. Returns the final water flag.
    ///
    /// Two passes, as in the Python builder: materials and water are settled
    /// first, then biomes are chosen against the final material. Each pass is
    /// first-match-wins unless the rule sets `continue = true`.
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

/// Named per-cell variables (and keywords) that must never be replaced by the
/// material / biome constants.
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

/// Replace bare material / biome names with their numeric indices, so a rule can
/// read `material == MESA` or `biome == badlands`. Unknown identifiers are left
/// alone: they are masks (or a typo the expression parser will report).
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
