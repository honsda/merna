//! Scene metadata (`meta.js` / `meta.json`) produced by the scene builder.

use crate::tree::TreeStyle;
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct BiomeDef {
    #[serde(default)]
    pub key: String,
    pub id: u16,
    #[serde(default)]
    pub name: String,
}

/// One `meta.palette` entry: a material override or an extra material.
#[derive(Debug, Clone, Serialize, serde::Deserialize, Default)]
pub struct PaletteDef {
    /// Material name (`GRASS`, `MESA`, or a new name).
    #[serde(default)]
    pub name: String,
    /// Top block id, e.g. `minecraft:moss_block` (empty = keep the built-in one).
    #[serde(default)]
    pub top: String,
    /// Layer block under the top (empty = same as `top`).
    #[serde(default)]
    pub sub: Option<String>,
    /// Profile hint: `grass`, `stone`/`bare`, `sand`, `snow`, `gravel`, `mud`, `mesa`.
    #[serde(default)]
    pub profile: Option<String>,
}

/// One custom model the scene can plant: a schematic used as a tree or as a structure.
#[derive(Debug, Clone, Serialize, serde::Deserialize, Default)]
pub struct SchematicDef {
    /// Display name (falls back to the file stem).
    #[serde(default)]
    pub key: String,
    /// Path relative to the scene directory, e.g. `schematics/hut.schem`.
    pub file: String,
    /// `tree` (painted from `trees.png`) or `structure` (placed from `meta.structures`).
    #[serde(default)]
    pub kind: String,
}

impl SchematicDef {
    /// Resolve `file` inside `dir`, refusing absolute paths and `..` escapes.
    pub fn resolve(&self, dir: &Path) -> Result<PathBuf, String> {
        let p = Path::new(&self.file);
        if p.is_absolute() {
            return Err(format!(
                "schematic {:?}: absolute paths are not allowed",
                self.file
            ));
        }
        if p.components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err(format!("schematic {:?}: '..' is not allowed", self.file));
        }
        Ok(dir.join(p))
    }

    pub fn label(&self) -> String {
        if !self.key.trim().is_empty() {
            self.key.clone()
        } else {
            Path::new(&self.file)
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| self.file.clone())
        }
    }
}

/// One stamped structure placement (bottom-centre at `x, z` on the surface).
#[derive(Debug, Clone, Serialize, serde::Deserialize, Default)]
pub struct StructureDef {
    /// References [`SchematicDef::key`].
    pub key: String,
    pub x: i32,
    pub z: i32,
    /// Extra vertical offset in blocks (negative sinks the model into the ground).
    #[serde(default)]
    pub offset: i32,
}

#[derive(Debug, Clone, Serialize)]
pub struct SceneMeta {
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// Map width in blocks (pixels).
    pub width: u32,
    /// Map height in blocks (pixels).
    pub height: u32,
    /// Offset that keeps the 8-bit map values positive: `worldY = png - hoff`.
    pub hoff: i32,
    #[serde(default)]
    pub hmin: i32,
    #[serde(default)]
    pub hmax: i32,
    #[serde(default)]
    pub terrain: Vec<String>,
    #[serde(default)]
    pub biomes: Vec<BiomeDef>,
    /// Optional material/block overrides (gap 7): resolved by `palette::Palette`.
    #[serde(default)]
    pub palette: Vec<PaletteDef>,
    /// Trunk/canopy overrides for the built-in trees (0 = automatic).
    #[serde(default)]
    pub tree_style: TreeStyle,
    /// Custom schematic models usable as trees and structures.
    #[serde(default)]
    pub schematics: Vec<SchematicDef>,
    /// Stamped structure placements.
    #[serde(default)]
    pub structures: Vec<StructureDef>,
    /// `waterCells` etc. are kept out of the struct on purpose.
    #[serde(skip)]
    pub extra: serde_json::Value,
}

impl SceneMeta {
    /// Parse the JSON object inside `meta.js` (`var WP_SCENE = {...};`) or `meta.json`.
    pub fn parse(text: &str) -> Result<SceneMeta, String> {
        let start = text
            .find('{')
            .ok_or_else(|| "meta: no JSON object found".to_string())?;
        let end = text
            .rfind('}')
            .ok_or_else(|| "meta: no closing brace found".to_string())?;
        if end <= start {
            return Err("meta: malformed JSON object".into());
        }
        let value: serde_json::Value = serde_json::from_str(&text[start..=end])
            .map_err(|e| format!("meta: invalid JSON: {e}"))?;

        let id = value
            .get("id")
            .and_then(|v| v.as_str())
            .unwrap_or("scene")
            .to_string();
        let title = value
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        // `size` is a single number in the current scenes; accept [w, h] as well, and fall back to
        // explicit `width` / `height` keys for non-square scenes written by newer builders.
        let wh = |key: &str| value.get(key).and_then(|v| v.as_u64()).map(|v| v as u32);
        let (width, height) = match value.get("size") {
            Some(serde_json::Value::Number(n)) => {
                let s = n.as_u64().unwrap_or(256) as u32;
                (s, s)
            }
            Some(serde_json::Value::Array(a)) if a.len() >= 2 => (
                a[0].as_u64().unwrap_or(256) as u32,
                a[1].as_u64().unwrap_or(256) as u32,
            ),
            _ => match (wh("width"), wh("height")) {
                (Some(w), Some(h)) => (w, h),
                _ => (256, 256),
            },
        };
        let hoff = value.get("hoff").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let hmin = value.get("hmin").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let hmax = value.get("hmax").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
        let terrain = value
            .get("terrain")
            .and_then(|v| serde_json::from_value::<Vec<String>>(v.clone()).ok())
            .unwrap_or_default();
        let biomes = value
            .get("biomes")
            .and_then(|v| serde_json::from_value::<Vec<BiomeDef>>(v.clone()).ok())
            .unwrap_or_default();
        let palette = value
            .get("palette")
            .and_then(|v| serde_json::from_value::<Vec<PaletteDef>>(v.clone()).ok())
            .unwrap_or_default();
        let tree_style = value
            .get("tree_style")
            .and_then(|v| serde_json::from_value::<TreeStyle>(v.clone()).ok())
            .unwrap_or_default();
        let schematics = value
            .get("schematics")
            .and_then(|v| serde_json::from_value::<Vec<SchematicDef>>(v.clone()).ok())
            .unwrap_or_default();
        let structures = value
            .get("structures")
            .and_then(|v| serde_json::from_value::<Vec<StructureDef>>(v.clone()).ok())
            .unwrap_or_default();
        Ok(SceneMeta {
            id,
            title,
            width,
            height,
            hoff,
            hmin,
            hmax,
            terrain,
            biomes,
            palette,
            tree_style,
            schematics,
            structures,
            extra: value,
        })
    }

    /// Load `meta.json` or `meta.js` from a maps directory.
    pub fn load(dir: &Path) -> Result<SceneMeta, String> {
        for name in ["meta.json", "meta.js"] {
            let p = dir.join(name);
            if p.is_file() {
                let text = std::fs::read_to_string(&p)
                    .map_err(|e| format!("meta: cannot read {}: {e}", p.display()))?;
                let mut m = SceneMeta::parse(&text)?;
                if m.id == "scene" {
                    // fall back to the directory name
                    if let Some(n) = dir.file_name().and_then(|s| s.to_str()) {
                        m.id = n.to_string();
                    }
                }
                return Ok(m);
            }
        }
        Err(format!(
            "meta: neither meta.json nor meta.js found in {}",
            dir.display()
        ))
    }
}
