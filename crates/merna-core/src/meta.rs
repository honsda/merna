use crate::feature::{FeatureDef, FeatureUse};
use crate::tree::TreeStyle;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

pub use crate::feature::{FeatureBlock, FeatureKind, WaterRule};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GroundMode {
    Smooth,
    Rough,
}

impl Default for GroundMode {
    fn default() -> Self {
        GroundMode::Smooth
    }
}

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

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GroundMix {
    pub mode: GroundMode,
    pub scale: u8,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaveStyle {
    Cheese,
    Spaghetti,
    Noodle,
    Mix,
}

impl Default for CaveStyle {
    fn default() -> Self {
        CaveStyle::Mix
    }
}

impl CaveStyle {
    pub const ALL: [CaveStyle; 4] = [
        CaveStyle::Mix,
        CaveStyle::Cheese,
        CaveStyle::Spaghetti,
        CaveStyle::Noodle,
    ];

    pub fn label(self) -> &'static str {
        match self {
            CaveStyle::Mix => "Mix (cheese + tunnels)",
            CaveStyle::Cheese => "Cheese (wide chambers)",
            CaveStyle::Spaghetti => "Spaghetti (tunnels)",
            CaveStyle::Noodle => "Noodle (thin tubes)",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CaveSettings {
    pub enabled: bool,
    pub style: CaveStyle,
    pub density: u8,
    pub min_y: i32,
    pub max_y: i32,
    pub lava_level: i32,
}

impl CaveSettings {
    pub const NO_LAVA: i32 = i32::MIN;

    pub fn active(&self) -> bool {
        self.enabled
            && self.max_y > self.min_y
            && self.density > 0
            && self.min_y < crate::terrain::MAX_Y
    }
}

impl Default for CaveSettings {
    fn default() -> Self {
        CaveSettings {
            enabled: false,
            style: CaveStyle::Mix,
            density: 45,
            min_y: -60,
            max_y: 200,
            lava_level: -54,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UndergroundStyle {
    pub enabled: bool,
    pub min_y: i32,
    pub max_y: i32,
    pub floor: String,
    pub coverage: u8,
    pub above: String,
}

impl Default for UndergroundStyle {
    fn default() -> Self {
        UndergroundStyle {
            enabled: false,
            min_y: -64,
            max_y: 32,
            floor: String::new(),
            coverage: 0,
            above: String::new(),
        }
    }
}

impl UndergroundStyle {
    pub fn for_key(key: &str) -> UndergroundStyle {
        let k = key.to_ascii_lowercase();
        let k = k.strip_prefix("minecraft:").unwrap_or(&k);
        let mut u = UndergroundStyle {
            enabled: true,
            ..UndergroundStyle::default()
        };
        match k {
            "lush_caves" => {
                u.max_y = 32;
                u.floor = "MOSS_BLOCK".into();
                u.coverage = 65;
            }
            "dripstone_caves" => {
                u.max_y = 40;
                u.floor = "DRIPSTONE_BLOCK".into();
                u.coverage = 45;
            }
            "deep_dark" => {
                u.min_y = -64;
                u.max_y = -8;
                u.floor = String::new();
                u.coverage = 0;
            }
            k if k.contains("cave") || k.contains("underground") || k.contains("deepslate") => {
                u.floor = "STONE".into();
                u.coverage = 20;
            }
            _ => return UndergroundStyle::default(),
        }
        u
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BiomeStyle {
    pub grass: [u8; 3],
    pub foliage: [u8; 3],
    pub water: [u8; 3],
    pub water_fog: [u8; 3],
    pub fog: [u8; 3],
    pub sky: [u8; 3],
    pub plants: u8,
    pub flowers: u8,
    pub small_trees: u8,
    pub trees: u8,
    pub ground: GroundMix,
    pub features: Vec<FeatureUse>,
    pub under: UndergroundStyle,
}

impl Default for BiomeStyle {
    fn default() -> Self {
        BiomeStyle::for_key("plains")
    }
}

impl BiomeStyle {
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
        s.under = UndergroundStyle::for_key(v.key);
        if let Some(g) = GroundMix::for_vanilla_key(v.key) {
            s.ground = g;
        }
        s
    }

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

    pub fn for_key(key: &str) -> BiomeStyle {
        let k = key.to_ascii_lowercase();
        let bare = k.strip_prefix("minecraft:").unwrap_or(&k);
        if let Some(v) = crate::vanilla::vanilla_biome(bare) {
            return BiomeStyle::for_vanilla(v);
        }
        if bare == "deep_dark" {
            return BiomeStyle::deep_dark();
        }
        let mut s = BiomeStyle::heuristic(bare, BiomeStyle::is_barren_key(bare));
        s.under = UndergroundStyle::for_key(bare);
        s
    }

    pub fn deep_dark() -> BiomeStyle {
        let mut s = BiomeStyle::heuristic("deep_dark_caves", false);
        s.grass = [84, 110, 92];
        s.foliage = [76, 100, 84];
        s.water = [63, 118, 228];
        s.water_fog = [5, 5, 51];
        s.fog = [12, 12, 16];
        s.sky = [12, 12, 16];
        s.plants = 0;
        s.flowers = 0;
        s.small_trees = 0;
        s.trees = 0;
        s.ground = GroundMix {
            mode: GroundMode::Rough,
            scale: 8,
            blocks: vec![
                GroundBlock {
                    name: "SCULK".into(),
                    weight: 70,
                },
                GroundBlock {
                    name: "DEEPSLATE".into(),
                    weight: 30,
                },
            ],
        };
        s.under = UndergroundStyle::for_key("deep_dark");
        s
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
            under: UndergroundStyle::default(),
        }
    }

    pub fn grass_rgb(&self) -> [f32; 3] {
        [
            self.grass[0] as f32 / 255.0,
            self.grass[1] as f32 / 255.0,
            self.grass[2] as f32 / 255.0,
        ]
    }
}

impl GroundMix {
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
    #[serde(default)]
    pub style: Option<BiomeStyle>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize, Default)]
pub struct PaletteDef {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub top: String,
    #[serde(default)]
    pub sub: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize, Default)]
pub struct SchematicDef {
    #[serde(default)]
    pub key: String,
    pub file: String,
    #[serde(default)]
    pub kind: String,
}

impl SchematicDef {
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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TextureDef {
    pub name: String,
    pub file: String,
    pub color: [u8; 3],
    pub base: String,
}

#[derive(Debug, Clone, Serialize, serde::Deserialize, Default)]
pub struct StructureDef {
    pub key: String,
    pub x: i32,
    pub z: i32,
    #[serde(default)]
    pub offset: i32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreePresetEntry {
    pub kind: String,
    #[serde(default = "default_preset_weight")]
    pub weight: u16,
}

fn default_preset_weight() -> u16 {
    1
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TreePreset {
    pub code: u8,
    pub name: String,
    #[serde(default = "default_preset_color")]
    pub color: [u8; 3],
    #[serde(default = "default_preset_spacing")]
    pub spacing: u8,
    #[serde(default = "default_preset_density")]
    pub density: u8,
    #[serde(default)]
    pub trunk: u8,
    #[serde(default)]
    pub canopy: u8,
    #[serde(default)]
    pub entries: Vec<TreePresetEntry>,
}

fn default_preset_color() -> [u8; 3] {
    [72, 145, 58]
}

fn default_preset_spacing() -> u8 {
    4
}

fn default_preset_density() -> u8 {
    70
}

impl TreePreset {
    pub fn default_presets() -> Vec<TreePreset> {
        vec![
            TreePreset {
                code: 1,
                name: "Oak Forest".into(),
                color: [72, 134, 56],
                spacing: 4,
                density: 70,
                trunk: 0,
                canopy: 0,
                entries: vec![TreePresetEntry {
                    kind: "oak".into(),
                    weight: 1,
                }],
            },
            TreePreset {
                code: 2,
                name: "Birch Woods".into(),
                color: [158, 184, 108],
                spacing: 4,
                density: 70,
                trunk: 0,
                canopy: 0,
                entries: vec![TreePresetEntry {
                    kind: "birch".into(),
                    weight: 1,
                }],
            },
            TreePreset {
                code: 3,
                name: "Spruce Taiga".into(),
                color: [41, 92, 61],
                spacing: 4,
                density: 70,
                trunk: 0,
                canopy: 0,
                entries: vec![TreePresetEntry {
                    kind: "spruce".into(),
                    weight: 1,
                }],
            },
            TreePreset {
                code: 4,
                name: "Mixed Forest".into(),
                color: [82, 140, 77],
                spacing: 4,
                density: 70,
                trunk: 0,
                canopy: 0,
                entries: vec![
                    TreePresetEntry {
                        kind: "oak".into(),
                        weight: 2,
                    },
                    TreePresetEntry {
                        kind: "birch".into(),
                        weight: 1,
                    },
                    TreePresetEntry {
                        kind: "spruce".into(),
                        weight: 1,
                    },
                ],
            },
        ]
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct SceneMeta {
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub hoff: i32,
    #[serde(default)]
    pub hmin: i32,
    #[serde(default)]
    pub hmax: i32,
    #[serde(default)]
    pub terrain: Vec<String>,
    #[serde(default)]
    pub biomes: Vec<BiomeDef>,
    #[serde(default)]
    pub palette: Vec<PaletteDef>,
    #[serde(default)]
    pub tree_style: TreeStyle,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tree_presets: Vec<TreePreset>,
    #[serde(default)]
    pub schematics: Vec<SchematicDef>,
    #[serde(default)]
    pub structures: Vec<StructureDef>,
    #[serde(default)]
    pub features: Vec<FeatureDef>,
    #[serde(default)]
    pub textures: Vec<TextureDef>,
    #[serde(default)]
    pub caves: CaveSettings,
    #[serde(skip)]
    pub extra: serde_json::Value,
}

impl SceneMeta {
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
        let tree_presets = value
            .get("tree_presets")
            .and_then(|v| serde_json::from_value::<Vec<TreePreset>>(v.clone()).ok())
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
        let caves = value
            .get("caves")
            .and_then(|v| serde_json::from_value::<CaveSettings>(v.clone()).ok())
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
            tree_presets,
            schematics,
            structures,
            features,
            textures,
            caves,
            extra: value,
        })
    }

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

    #[test]
    fn sandy_vanilla_biomes_are_sand() {
        for key in ["desert", "beach"] {
            assert!(only(key, "SAND"), "{key}: {:?}", weights(key));
        }
        assert!(has("snowy_beach", "SAND"), "snowy beach is sand under snow");
    }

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
