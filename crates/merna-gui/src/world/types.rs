use merna_core::feature::{builtin_features, FeatureDef};
use merna_core::meta::{
    BiomeStyle, CaveSettings, SchematicDef, StructureDef, TextureDef, TreePreset,
};
use merna_core::schem::Blueprint;
use merna_core::tree::TreeStyle;
use std::path::PathBuf;

pub const DEFAULT_TERRAIN: [&str; 10] = [
    "GRASS",
    "PODZOL",
    "STONE",
    "SAND",
    "DEEP_SNOW",
    "GRAVEL",
    "MUD",
    "DESERT",
    "MESA",
    "RED_SAND",
];

pub const TERRAIN_LABELS: [&str; 10] = [
    "Grass",
    "Forest floor (podzol)",
    "Stone",
    "Sand",
    "Snow",
    "Gravel / cobble",
    "Mud / silt",
    "Desert scrub",
    "Red rock (mesa)",
    "Red sand",
];

pub const DEFAULT_BIOMES: [(&str, u16, &str); 16] = [
    ("plains", 1, "Plains"),
    ("forest", 7, "Forest"),
    ("taiga", 14, "Taiga"),
    ("snowy_plains", 3, "Snowy Plains"),
    ("desert", 5, "Desert"),
    ("savanna", 16, "Savanna"),
    ("jungle", 22, "Jungle"),
    ("swamp", 6, "Swamp"),
    ("badlands", 25, "Badlands"),
    ("windswept_hills", 18, "Windswept Hills"),
    ("meadow", 28, "Meadow"),
    ("beach", 36, "Beach"),
    ("river", 34, "River"),
    ("ocean", 42, "Ocean"),
    ("frozen_peaks", 31, "Frozen Peaks"),
    ("stony_peaks", 33, "Stony Peaks"),
];

#[derive(Debug, Clone)]
pub struct BiomeRow {
    pub key: String,
    pub id: u16,
    pub name: String,
    pub style: BiomeStyle,
}

impl BiomeRow {
    pub fn grass_rgb(&self) -> [f32; 3] {
        self.style.grass_rgb()
    }
}

#[derive(Debug, Clone)]
pub struct SchematicEntry {
    pub def: SchematicDef,
    pub bp: Blueprint,
}

impl SchematicEntry {
    pub fn is_tree(&self) -> bool {
        !self.def.kind.eq_ignore_ascii_case("structure")
    }
}

pub const TEXTURE_SIZE: usize = 16;

#[derive(Debug, Clone)]
pub struct TextureEntry {
    pub def: TextureDef,
    pub pixels: Vec<u8>,
}

impl TextureEntry {
    pub fn blank(name: &str, color: [u8; 3]) -> TextureEntry {
        let mut pixels = Vec::with_capacity(TEXTURE_SIZE * TEXTURE_SIZE * 4);
        for _ in 0..TEXTURE_SIZE * TEXTURE_SIZE {
            pixels.extend_from_slice(&[color[0], color[1], color[2], 255]);
        }
        let mut entry = TextureEntry {
            def: TextureDef {
                name: name.to_string(),
                file: String::new(),
                color,
                base: "minecraft:stone".into(),
            },
            pixels,
        };
        entry.refresh_color();
        entry
    }

    pub fn refresh_color(&mut self) {
        self.def.color = average_color(&self.pixels);
    }

    pub fn color_f32(&self) -> [f32; 3] {
        [
            self.def.color[0] as f32 / 255.0,
            self.def.color[1] as f32 / 255.0,
            self.def.color[2] as f32 / 255.0,
        ]
    }
}

pub fn average_color(pixels: &[u8]) -> [u8; 3] {
    let mut sum = [0u64; 3];
    let mut wsum = 0u64;
    for px in pixels.chunks_exact(4) {
        let a = px[3] as u64;
        if a == 0 {
            continue;
        }
        sum[0] += px[0] as u64 * a;
        sum[1] += px[1] as u64 * a;
        sum[2] += px[2] as u64 * a;
        wsum += a;
    }
    if wsum == 0 {
        return [0, 0, 0];
    }
    [
        (sum[0] / wsum) as u8,
        (sum[1] / wsum) as u8,
        (sum[2] / wsum) as u8,
    ]
}

#[derive(Debug, Clone)]
pub struct WorldMap {
    pub id: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub hoff: i32,
    pub terrain: Vec<String>,
    pub biomes: Vec<BiomeRow>,
    pub heights: Vec<f32>,
    pub water: Vec<f32>,
    pub mat: Vec<u8>,
    pub biome: Vec<u8>,
    pub tree: Vec<u8>,
    pub tree_style: TreeStyle,
    pub tree_presets: Vec<TreePreset>,
    pub schematics: Vec<SchematicEntry>,
    pub structures: Vec<StructureDef>,
    pub features: Vec<FeatureDef>,
    pub textures: Vec<TextureEntry>,
    pub caves: CaveSettings,
    pub layers: Option<Box<crate::ops::LayerStack>>,
    pub source_dir: Option<PathBuf>,
}

impl WorldMap {
    #[inline]
    pub fn min_y(&self) -> i32 {
        -self.hoff
    }

    #[inline]
    pub fn max_y(&self) -> i32 {
        255 - self.hoff
    }

    #[inline]
    pub fn index(&self, x: u32, z: u32) -> usize {
        (z * self.width + x) as usize
    }

    pub fn new_flat(
        id: &str,
        title: &str,
        width: u32,
        height: u32,
        base_y: i32,
        mat: u8,
        biome: u8,
    ) -> WorldMap {
        let n = width as usize * height as usize;
        let base = base_y.clamp(0, 255) as f32;
        WorldMap {
            id: id.to_string(),
            title: title.to_string(),
            width,
            height,
            hoff: 0,
            terrain: DEFAULT_TERRAIN.iter().map(|s| s.to_string()).collect(),
            biomes: DEFAULT_BIOMES
                .iter()
                .map(|&(key, id, name)| BiomeRow {
                    key: key.to_string(),
                    id,
                    name: name.to_string(),
                    style: BiomeStyle::for_key(key),
                })
                .collect(),
            heights: vec![base; n],
            water: vec![(base - 1.0).max(0.0); n],
            mat: vec![mat; n],
            biome: vec![biome; n],
            tree: vec![0; n],
            tree_style: TreeStyle::default(),
            tree_presets: TreePreset::default_presets(),
            schematics: Vec::new(),
            structures: Vec::new(),
            features: builtin_features(),
            textures: Vec::new(),
            caves: CaveSettings::default(),
            layers: None,
            source_dir: None,
        }
    }
}
