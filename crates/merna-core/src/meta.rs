//! Scene metadata (`meta.js` / `meta.json`) produced by the scene builder.

use crate::feature::{FeatureDef, FeatureUse};
use crate::tree::TreeStyle;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub use crate::feature::{FeatureBlock, FeatureKind, WaterRule};

/// How a biome's ground mix is arranged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroundMode {
    /// Clumped value noise: patches of one block a few blocks across, blending into the next.
    Smooth,
    /// Per-column weighted randomness: a rough, speckled mix.
    Rough,
}

impl Default for GroundMode {
    fn default() -> Self {
        GroundMode::Smooth
    }
}

/// One weighted block in a biome ground mix (`name` is a scene terrain material key such as
/// `GRASS`, or a `minecraft:` block id resolved by the exporter).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GroundBlock {
    pub name: String,
    pub weight: u8,
}

impl Default for GroundBlock {
    fn default() -> Self {
        GroundBlock {
            name: "GRASS".into(),
            weight: 10,
        }
    }
}

/// A biome's surface composition.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GroundMix {
    pub mode: GroundMode,
    /// Feature size in blocks: the smooth-noise cell, or the rough-mix speckle scale.
    pub scale: u8,
    /// Weighted block list; weights are relative (0 disables a block).
    pub blocks: Vec<GroundBlock>,
}

impl Default for GroundMix {
    fn default() -> Self {
        GroundMix {
            mode: GroundMode::Smooth,
            scale: 6,
            blocks: vec![GroundBlock {
                name: "GRASS".into(),
                weight: 100,
            }],
        }
    }
}

/// Minecraft-style presentation and decoration for one biome. Colours are sRGB bytes; the feature
/// densities are percentages (0 = off) used when scattering trees and when a datapack is generated
/// from the scene.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BiomeStyle {
    pub grass: [u8; 3],
    pub foliage: [u8; 3],
    pub water: [u8; 3],
    pub water_fog: [u8; 3],
    pub fog: [u8; 3],
    pub sky: [u8; 3],
    /// Ground plants / grasses, percent.
    pub plants: u8,
    /// Flowers, percent.
    pub flowers: u8,
    /// Small (1-2 block) trees, percent.
    pub small_trees: u8,
    /// Full trees, percent.
    pub trees: u8,
    pub ground: GroundMix,
    /// Baked features scattered in this biome (catalog ids with optional overrides). Empty means
    /// no baked vegetation; the legacy densities above are presets the editor can expand into
    /// this list.
    pub features: Vec<FeatureUse>,
}

impl Default for BiomeStyle {
    fn default() -> Self {
        BiomeStyle::for_key("plains")
    }
}

impl BiomeStyle {
    /// The editor style for a vanilla 1.18.2 biome: exact vanilla colours and preview densities
    /// and ground mix derived from the biome's climate/key.
    pub fn for_vanilla(v: &crate::vanilla::VanillaBiome) -> BiomeStyle {
        let k = v.key.to_ascii_lowercase();
        // Preview-only hints for biomes whose key alone does not describe their surface.
        let hint = match v.key {
            "grove" => "snowy_grove".to_string(),
            "mushroom_fields" => "mushroom".to_string(),
            "lush_caves" => "lush_caves".to_string(),
            "dripstone_caves" => "stone_caves".to_string(),
            _ => k,
        };
        let barren = matches!(v.category, "nether" | "the_end") || v.key == "the_void";
        let mut s = BiomeStyle::heuristic(&hint, barren);
        s.grass = v.grass;
        s.foliage = v.foliage;
        s.water = v.water;
        s.water_fog = v.water_fog;
        s.fog = v.fog;
        s.sky = v.sky;
        s.features = Vec::new();
        if let Some(g) = GroundMix::for_vanilla_key(v.key) {
            s.ground = g;
        }
        s
    }

    /// True for keys that name barren dimensions (Nether, The End, the void).
    fn is_barren_key(k: &str) -> bool {
        k.contains("nether")
            || k.contains("crimson")
            || k.contains("warped")
            || k.contains("soul_sand")
            || k.contains("basalt")
            || k.contains("the_end")
            || k.starts_with("end_")
            || k.contains("void")
    }

    /// Sensible Minecraft-like defaults for a biome key (`plains`, `desert`, ...). Vanilla 1.18.2
    /// keys resolve to the exact vanilla biome definition; other keys use heuristics.
    pub fn for_key(key: &str) -> BiomeStyle {
        let k = key.to_ascii_lowercase();
        let bare = k.strip_prefix("minecraft:").unwrap_or(&k);
        if let Some(v) = crate::vanilla::vanilla_biome(bare) {
            return BiomeStyle::for_vanilla(v);
        }
        BiomeStyle::heuristic(bare, BiomeStyle::is_barren_key(bare))
    }

    fn heuristic(k: &str, barren: bool) -> BiomeStyle {
        let (grass, foliage) = if k.contains("snow") || k.contains("frozen") || k.contains("ice") {
            ([128, 180, 151], [96, 161, 123])
        } else if k.contains("desert") || k.contains("badlands") {
            ([191, 183, 85], [174, 168, 76])
        } else if k.contains("jungle") {
            ([89, 201, 60], [48, 168, 32])
        } else if k.contains("taiga") {
            ([134, 183, 131], [104, 163, 100])
        } else if k.contains("swamp") {
            ([106, 112, 57], [110, 133, 66])
        } else if k.contains("savanna") {
            ([191, 183, 85], [174, 168, 76])
        } else if k.contains("forest") || k.contains("wooded") || k.contains("dark") {
            ([121, 192, 90], [119, 171, 47])
        } else if k.contains("ocean") || k.contains("river") {
            ([142, 185, 113], [113, 166, 78])
        } else if k.contains("hills") || k.contains("stony") || k.contains("mountain") {
            ([138, 172, 120], [110, 150, 90])
        } else if k.contains("beach") || k.contains("shore") {
            ([145, 189, 89], [119, 171, 47])
        } else {
            ([145, 189, 89], [119, 171, 47])
        };
        let water = if k.contains("swamp") {
            [97, 123, 100]
        } else {
            [63, 118, 228]
        };
        let (plants, flowers, small_trees, trees) = if barren {
            (0, 0, 0, 0)
        } else if k.contains("jungle") {
            (75, 8, 12, 80)
        } else if k.contains("forest") {
            (35, 5, 8, 60)
        } else if k.contains("taiga") {
            (20, 1, 4, 55)
        } else if k.contains("swamp") {
            (45, 2, 3, 20)
        } else if k.contains("savanna") {
            (25, 3, 2, 10)
        } else if k.contains("lush_caves") {
            (35, 6, 3, 6)
        } else if k.contains("stone_caves") || k.contains("dripstone") {
            (2, 0, 0, 0)
        } else if k.contains("mushroom") {
            (6, 0, 0, 2)
        } else if k.contains("plains") || k.contains("meadow") {
            (22, 16, 3, 4)
        } else if k.contains("desert") || k.contains("badlands") || k.contains("beach") {
            (2, 0, 0, 0)
        } else if k.contains("snow") || k.contains("frozen") || k.contains("peaks") {
            (1, 0, 0, 2)
        } else {
            (15, 4, 2, 8)
        };
        let ground = GroundMix::for_key(&k, barren);
        BiomeStyle {
            grass,
            foliage,
            water,
            water_fog: [5, 5, 51],
            fog: [192, 216, 255],
            sky: [120, 167, 255],
            plants,
            flowers,
            small_trees,
            trees,
            ground,
            features: Vec::new(),
        }
    }

    /// Grass colour as normalised floats, for tinting previews.
    pub fn grass_rgb(&self) -> [f32; 3] {
        [
            self.grass[0] as f32 / 255.0,
            self.grass[1] as f32 / 255.0,
            self.grass[2] as f32 / 255.0,
        ]
    }
}

impl GroundMix {
    /// Ground for a vanilla 1.18.2 biome key, or `None` when the generic heuristic already fits.
    ///
    /// This is the block you actually see on top: vanilla's surface rule (in the
    /// `minecraft:overworld` noise settings) plus the biome's own features. Snowy biomes keep a
    /// snow layer in vanilla, so their visible surface is snow even though the surface rule
    /// places grass underneath. Podzol only appears in old-growth taiga (surface rule) and
    /// bamboo jungle (the bamboo feature); nowhere else in the overworld.
    fn for_vanilla_key(k: &str) -> Option<GroundMix> {
        let b = |name: &str, weight: u8| GroundBlock {
            name: name.into(),
            weight,
        };
        let blocks: Vec<GroundBlock> = match k {
            // Barren dimensions and the void have no real surface.
            "the_void" => vec![b("STONE", 100)],
            // Sand: desert and beaches are sand over sandstone; no gravel.
            "desert" => vec![b("SAND", 100)],
            "beach" => vec![b("SAND", 100)],
            "snowy_beach" => vec![b("SAND", 80), b("DEEP_SNOW", 20)],
            // Snow and ice.
            "snowy_plains" => vec![b("DEEP_SNOW", 100)],
            "snowy_taiga" => vec![b("DEEP_SNOW", 85), b("GRASS", 15)],
            "ice_spikes" => vec![b("DEEP_SNOW", 100)],
            "grove" => vec![b("DEEP_SNOW", 80), b("STONE", 20)],
            "snowy_slopes" => vec![b("DEEP_SNOW", 65), b("STONE", 35)],
            "frozen_peaks" => vec![b("DEEP_SNOW", 85), b("STONE", 15)],
            "jagged_peaks" => vec![b("DEEP_SNOW", 55), b("STONE", 45)],
            "frozen_ocean" | "deep_frozen_ocean" => vec![b("DEEP_SNOW", 70), b("STONE", 30)],
            // Stone.
            "dripstone_caves" => vec![b("STONE", 100)],
            "stony_peaks" => vec![b("STONE", 90), b("GRAVEL", 10)],
            "stony_shore" => vec![b("STONE", 70), b("GRAVEL", 30)],
            // Windswept hills expose stone and gravel through a grassy cover.
            "windswept_hills" => vec![b("GRASS", 55), b("STONE", 45)],
            "windswept_gravelly_hills" => vec![b("GRASS", 50), b("GRAVEL", 30), b("STONE", 20)],
            "windswept_savanna" => vec![b("GRASS", 70), b("STONE", 30)],
            // Badlands are red sand over terracotta; wooded badlands keep a grass cover.
            "badlands" | "eroded_badlands" => {
                vec![b("RED_SAND", 50), b("MESA", 35), b("GRAVEL", 15)]
            }
            "wooded_badlands" => vec![b("GRASS", 55), b("RED_SAND", 25), b("MESA", 20)],
            // Podzol appears only here (surface rule) and in bamboo jungle (the bamboo feature).
            "old_growth_pine_taiga" | "old_growth_spruce_taiga" => {
                vec![b("GRASS", 68), b("PODZOL", 32)]
            }
            "bamboo_jungle" => vec![b("GRASS", 88), b("PODZOL", 12)],
            _ => return None,
        };
        Some(GroundMix {
            mode: GroundMode::Smooth,
            scale: 6,
            blocks,
        })
    }

    /// Generic ground for a biome key (used for user-made biomes and as the vanilla fallback).
    fn for_key(k: &str, barren: bool) -> GroundMix {
        let blocks: Vec<GroundBlock> = if barren {
            vec![GroundBlock {
                name: "STONE".into(),
                weight: 100,
            }]
        } else if k.contains("snow") || k.contains("frozen") || k.contains("ice") {
            vec![GroundBlock {
                name: "DEEP_SNOW".into(),
                weight: 100,
            }]
        } else if k.contains("badlands") || k.contains("mesa") {
            vec![
                GroundBlock {
                    name: "RED_SAND".into(),
                    weight: 55,
                },
                GroundBlock {
                    name: "MESA".into(),
                    weight: 35,
                },
                GroundBlock {
                    name: "GRAVEL".into(),
                    weight: 10,
                },
            ]
        } else if k.contains("desert") {
            vec![GroundBlock {
                name: "SAND".into(),
                weight: 100,
            }]
        } else if k.contains("beach") || k.contains("shore") {
            vec![GroundBlock {
                name: "SAND".into(),
                weight: 100,
            }]
        } else if k.contains("ocean") || k.contains("river") {
            vec![
                GroundBlock {
                    name: "SAND".into(),
                    weight: 60,
                },
                GroundBlock {
                    name: "GRAVEL".into(),
                    weight: 25,
                },
                GroundBlock {
                    name: "MUD".into(),
                    weight: 15,
                },
            ]
        } else if k.contains("stony") || k.contains("peaks") || k.contains("gravelly") {
            vec![
                GroundBlock {
                    name: "STONE".into(),
                    weight: 78,
                },
                GroundBlock {
                    name: "GRAVEL".into(),
                    weight: 22,
                },
            ]
        } else if k.contains("hills") {
            vec![
                GroundBlock {
                    name: "GRASS".into(),
                    weight: 55,
                },
                GroundBlock {
                    name: "STONE".into(),
                    weight: 45,
                },
            ]
        } else if k.contains("bamboo") {
            vec![
                GroundBlock {
                    name: "GRASS".into(),
                    weight: 88,
                },
                GroundBlock {
                    name: "PODZOL".into(),
                    weight: 12,
                },
            ]
        } else {
            // Plains, forest, taiga, jungle, savanna, meadow and friends are grass over dirt in
            // vanilla; podzol is not a surface block anywhere else in the overworld.
            vec![GroundBlock {
                name: "GRASS".into(),
                weight: 100,
            }]
        };
        GroundMix {
            mode: GroundMode::Smooth,
            scale: 6,
            blocks,
        }
    }
}

#[derive(Debug, Clone, Serialize, serde::Deserialize)]
pub struct BiomeDef {
    #[serde(default)]
    pub key: String,
    pub id: u16,
    #[serde(default)]
    pub name: String,
    /// Presentation / decoration settings; absent in older scenes, where they are derived from
    /// `key` on load.
    #[serde(default)]
    pub style: Option<BiomeStyle>,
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

/// One custom block texture painted in the editor's pixel editor.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TextureDef {
    /// Logical block name, referenced from feature patches as `custom:<name>`.
    pub name: String,
    /// File relative to the scene directory, e.g. `textures/mossy_rock.png`.
    pub file: String,
    /// Average RGB colour, used to tint the block in editor previews.
    pub color: [u8; 3],
    /// Vanilla block state used when the scene is exported (custom blocks only show their
    /// painted texture in game with a resource pack). Empty means `minecraft:stone`.
    pub base: String,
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
    /// Reusable feature catalog (patches, schematic models, trees); biomes list uses in
    /// `BiomeStyle::features`.
    #[serde(default)]
    pub features: Vec<FeatureDef>,
    /// Custom block textures painted in the editor (`textures/<name>.png`).
    #[serde(default)]
    pub textures: Vec<TextureDef>,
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
        let features = value
            .get("features")
            .and_then(|v| serde_json::from_value::<Vec<FeatureDef>>(v.clone()).ok())
            .unwrap_or_default();
        let textures = value
            .get("textures")
            .and_then(|v| serde_json::from_value::<Vec<TextureDef>>(v.clone()).ok())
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
            features,
            textures,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vanilla::vanilla_biomes;

    fn weights(key: &str) -> Vec<(String, u8)> {
        BiomeStyle::for_key(key)
            .ground
            .blocks
            .iter()
            .map(|b| (b.name.clone(), b.weight))
            .collect()
    }

    fn has(key: &str, block: &str) -> bool {
        weights(key).iter().any(|(n, w)| n == block && *w > 0)
    }

    fn only(key: &str, block: &str) -> bool {
        let w = weights(key);
        w.len() == 1 && w[0].0 == block && w[0].1 > 0
    }

    /// Podzol is a vanilla surface block only in old-growth taiga (the surface rule) and bamboo
    /// jungle (the bamboo feature). Every other biome must be podzol-free.
    #[test]
    fn only_vanilla_podzol_biomes_have_podzol() {
        let expected = [
            "old_growth_pine_taiga",
            "old_growth_spruce_taiga",
            "bamboo_jungle",
        ];
        for v in vanilla_biomes() {
            let wants = expected.contains(&v.key);
            assert_eq!(
                has(v.key, "PODZOL"),
                wants,
                "{} podzol: {:?}",
                v.key,
                weights(v.key)
            );
        }
    }

    /// Grass-biome surfaces are grass over dirt; no stray stone or gravel.
    #[test]
    fn grassy_vanilla_biomes_are_plain_grass() {
        for key in [
            "plains",
            "sunflower_plains",
            "forest",
            "flower_forest",
            "birch_forest",
            "dark_forest",
            "old_growth_birch_forest",
            "taiga",
            "savanna",
            "savanna_plateau",
            "jungle",
            "sparse_jungle",
            "meadow",
            "swamp",
            "windswept_forest",
            "mushroom_fields",
        ] {
            assert!(
                only(key, "GRASS"),
                "{key} should be plain grass: {:?}",
                weights(key)
            );
        }
    }

    /// Sandy biomes are sand; no gravel or stone.
    #[test]
    fn sandy_vanilla_biomes_are_sand() {
        for key in ["desert", "beach"] {
            assert!(only(key, "SAND"), "{key}: {:?}", weights(key));
        }
        assert!(has("snowy_beach", "SAND"), "snowy beach is sand under snow");
    }

    /// Snowy biomes show snow; they must not sprinkle stone across a flat surface.
    #[test]
    fn snowy_vanilla_biomes_are_snowy() {
        for key in [
            "snowy_plains",
            "snowy_taiga",
            "ice_spikes",
            "grove",
            "snowy_slopes",
            "frozen_peaks",
            "jagged_peaks",
        ] {
            assert!(
                has(key, "DEEP_SNOW"),
                "{key} must be snowy: {:?}",
                weights(key)
            );
        }
        assert!(only("ice_spikes", "DEEP_SNOW"));
        assert!(only("snowy_plains", "DEEP_SNOW"));
    }

    /// Badlands are red sand and terracotta; wooded badlands keep a grass cover.
    #[test]
    fn badlands_vanilla_ground() {
        for key in ["badlands", "eroded_badlands"] {
            assert!(
                has(key, "RED_SAND") && has(key, "MESA"),
                "{key}: {:?}",
                weights(key)
            );
        }
        assert!(has("wooded_badlands", "GRASS"), "wooded badlands is grassy");
    }

    /// Stone biomes are stone and gravel, never grass.
    #[test]
    fn stony_vanilla_biomes_are_stone() {
        for key in ["stony_peaks", "stony_shore"] {
            assert!(has(key, "STONE"), "{key}: {:?}", weights(key));
            assert!(!has(key, "GRASS"), "{key} should not be grassy");
        }
    }

    #[test]
    fn barren_biomes_are_stone_only() {
        for key in ["nether_wastes", "the_end", "the_void"] {
            assert_eq!(weights(key), vec![("STONE".to_string(), 100)], "{key}");
        }
    }
}
