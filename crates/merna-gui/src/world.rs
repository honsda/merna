//! Editable world model for the GUI.
//!
//! A merna scene is four per-block rasters plus a small descriptor. The editor loads them into
//! memory ([`WorldMap`]), lets the user paint them, and writes them back out as a normal scene
//! directory (four grayscale PNGs + `meta.json`) that `merna-core` can export or verify.

use merna_core::feature::{builtin_features, FeatureDef};
use merna_core::meta::{
    BiomeDef, BiomeStyle, CaveSettings, GroundMix, SchematicDef, StructureDef, TextureDef,
    TreePreset,
};
use merna_core::png::{read_rgba_png, write_gray_png, write_rgba_png, RowReader};
use merna_core::schem::{self, Blueprint};
use merna_core::tree::TreeStyle;
use merna_core::SceneMeta;
use serde_json::json;
use std::path::{Path, PathBuf};

/// Terrain material indices as produced by the scene builder (`materials.png`).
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

/// A small, general-purpose biome table for new worlds (numeric ids match Minecraft 1.18.2).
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
    /// Colours, feature densities and ground composition edited in the biome panel.
    pub style: BiomeStyle,
}

impl BiomeRow {
    /// Normalised grass colour used to tint previews.
    pub fn grass_rgb(&self) -> [f32; 3] {
        self.style.grass_rgb()
    }
}

/// A custom model (schematic) loaded from the scene folder.
#[derive(Debug, Clone)]
pub struct SchematicEntry {
    pub def: SchematicDef,
    pub bp: Blueprint,
}

impl SchematicEntry {
    /// `tree` models are painted from `trees.png`; anything else is a structure.
    pub fn is_tree(&self) -> bool {
        !self.def.kind.eq_ignore_ascii_case("structure")
    }
}

/// Edge length of a custom block texture in the pixel editor (16 x 16 for now).
pub const TEXTURE_SIZE: usize = 16;

/// A custom block painted in the pixel editor: its definition plus RGBA pixels.
#[derive(Debug, Clone)]
pub struct TextureEntry {
    pub def: TextureDef,
    /// `TEXTURE_SIZE * TEXTURE_SIZE * 4` bytes, row-major RGBA.
    pub pixels: Vec<u8>,
}

impl TextureEntry {
    /// A fresh texture filled with `color`, fully opaque.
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

    /// Recompute the stored average RGB from the pixels (alpha-weighted).
    pub fn refresh_color(&mut self) {
        self.def.color = average_color(&self.pixels);
    }

    /// Average RGB as normalised floats for 3D previews.
    pub fn color_f32(&self) -> [f32; 3] {
        [
            self.def.color[0] as f32 / 255.0,
            self.def.color[1] as f32 / 255.0,
            self.def.color[2] as f32 / 255.0,
        ]
    }
}

/// Alpha-weighted average RGB of an RGBA pixel buffer.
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

/// In-memory copy of a scene. `heights` and `water` are world Y values (PNG value - `hoff`);
/// `mat` indexes the terrain material table and `biome` indexes `biomes`.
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
    /// Painted trees per column: 0 none, 1 oak, 2 birch, 3 spruce, 4 mixed,
    /// `5 + i` = the `i`-th tree model in [`WorldMap::schematics`].
    pub tree: Vec<u8>,
    /// Shape overrides for the built-in trees (0 = automatic).
    pub tree_style: TreeStyle,
    /// WorldPainter-style tree area presets referenced by `tree` codes.
    pub tree_presets: Vec<TreePreset>,
    /// Custom schematic models used as trees and structures.
    pub schematics: Vec<SchematicEntry>,
    /// Stamped structure placements (bottom-centre on the terrain).
    pub structures: Vec<StructureDef>,
    /// Reusable baked-feature catalog (patches, schematic models, trees). Biomes reference these
    /// by id through `BiomeStyle::features`.
    pub features: Vec<FeatureDef>,
    /// Custom blocks painted in the pixel editor (16 x 16 RGBA textures).
    pub textures: Vec<TextureEntry>,
    /// Deterministic cave carving settings (off by default).
    pub caves: CaveSettings,
    /// Non-destructive adjustment layers (WorldPainter-style), baked into the base map when
    /// the scene is saved or exported.
    pub layers: Option<Box<crate::ops::LayerStack>>,
    /// Directory the scene was loaded from (used to keep schematic files in place on save).
    pub source_dir: Option<PathBuf>,
}

impl WorldMap {
    /// World Y that maps to PNG value 0.
    #[inline]
    pub fn min_y(&self) -> i32 {
        -self.hoff
    }

    /// World Y that maps to PNG value 255.
    #[inline]
    pub fn max_y(&self) -> i32 {
        255 - self.hoff
    }

    #[inline]
    pub fn index(&self, x: u32, z: u32) -> usize {
        (z * self.width + x) as usize
    }

    /// A flat world: `base_y` everywhere, water level `base_y - 1` (no water until terrain is
    /// lowered below it), one material and one biome. `hoff` is 0, so world Y is 0..255.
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

    /// Load a scene directory into memory.
    pub fn load(dir: &Path) -> Result<WorldMap, String> {
        let mut rh = RowReader::open(&dir.join("height.png"))?;
        let mut rw = RowReader::open(&dir.join("water.png"))?;
        let mut rm = RowReader::open(&dir.join("materials.png"))?;
        let mut rb = RowReader::open(&dir.join("biomes.png"))?;
        // Optional painted-tree layer; scenes without one simply have no trees.
        let mut rt = if dir.join("trees.png").is_file() {
            Some(RowReader::open(&dir.join("trees.png"))?)
        } else {
            None
        };
        let width = rh.width();
        let height = rh.height();
        if width == 0 || height == 0 {
            return Err("height.png is empty".into());
        }
        for (name, w, h) in [
            ("water.png", rw.width(), rw.height()),
            ("materials.png", rm.width(), rm.height()),
            ("biomes.png", rb.width(), rb.height()),
        ] {
            if (w, h) != (width, height) {
                return Err(format!(
                    "{name} is {w}x{h} but height.png is {width}x{height} - all four maps must be the same size"
                ));
            }
        }

        let meta = match SceneMeta::load(dir) {
            Ok(m) => m,
            Err(_) => {
                // A bare folder of four PNGs is still editable: synthesize defaults.
                let id = dir
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "scene".into());
                SceneMeta {
                    id,
                    title: String::new(),
                    width,
                    height,
                    hoff: 0,
                    hmin: 0,
                    hmax: 0,
                    terrain: DEFAULT_TERRAIN.iter().map(|s| s.to_string()).collect(),
                    biomes: Vec::new(),
                    palette: Vec::new(),
                    tree_style: TreeStyle::default(),
                    tree_presets: Vec::new(),
                    schematics: Vec::new(),
                    structures: Vec::new(),
                    features: Vec::new(),
                    textures: Vec::new(),
                    caves: CaveSettings::default(),
                    extra: serde_json::Value::Null,
                }
            }
        };

        let n = width as usize * height as usize;
        let w = width as usize;
        let hoff = meta.hoff;
        let mut heights = vec![0f32; n];
        let mut water = vec![0f32; n];
        let mut mat = vec![0u8; n];
        let mut biome = vec![0u8; n];
        let mut tree = vec![0u8; n];
        let mut row_h = vec![0u8; w];
        let mut row_w = vec![0u8; w];
        let mut row_m = vec![0u8; w];
        let mut row_b = vec![0u8; w];
        let mut row_t = vec![0u8; w];
        for z in 0..height as usize {
            let o = z * w;
            if !rh.read_row_into(&mut row_h)? {
                return Err("height.png ended early".into());
            }
            if !rw.read_row_into(&mut row_w)? {
                return Err("water.png ended early".into());
            }
            if !rm.read_row_into(&mut row_m)? {
                return Err("materials.png ended early".into());
            }
            if !rb.read_row_into(&mut row_b)? {
                return Err("biomes.png ended early".into());
            }
            if let Some(rt) = rt.as_mut() {
                if !rt.read_row_into(&mut row_t)? {
                    return Err("trees.png ended early".into());
                }
            }
            for x in 0..w {
                heights[o + x] = row_h[x] as f32 - hoff as f32;
                water[o + x] = row_w[x] as f32 - hoff as f32;
                mat[o + x] = row_m[x];
                biome[o + x] = row_b[x];
                tree[o + x] = row_t[x];
            }
        }

        let terrain = if meta.terrain.is_empty() {
            DEFAULT_TERRAIN.iter().map(|s| s.to_string()).collect()
        } else {
            meta.terrain
        };
        let biomes: Vec<BiomeRow> = if meta.biomes.is_empty() {
            DEFAULT_BIOMES
                .iter()
                .map(|&(key, id, name)| BiomeRow {
                    key: key.to_string(),
                    id,
                    name: name.to_string(),
                    style: BiomeStyle::for_key(key),
                })
                .collect()
        } else {
            meta.biomes
                .into_iter()
                .map(|b| {
                    let name = if b.name.is_empty() {
                        b.key.replace('_', " ")
                    } else {
                        b.name
                    };
                    BiomeRow {
                        key: b.key.clone(),
                        id: b.id,
                        name,
                        style: b.style.unwrap_or_else(|| BiomeStyle::for_key(&b.key)),
                    }
                })
                .collect()
        };
        // Keep biome indices in range so previews and exports are always valid.
        let max_b = biomes.len().saturating_sub(1) as u8;
        if biomes.len() < 256 {
            for b in biome.iter_mut() {
                if *b > max_b {
                    *b = 0;
                }
            }
        }

        // Custom models: a file that fails to parse is kept in the list (with an empty blueprint)
        // so saving the scene never drops the reference.
        let mut schematics = Vec::with_capacity(meta.schematics.len());
        for def in &meta.schematics {
            let bp = match def.resolve(dir) {
                Ok(path) => schem::load(&path).unwrap_or_default(),
                Err(_) => Blueprint::default(),
            };
            schematics.push(SchematicEntry {
                def: def.clone(),
                bp,
            });
        }

        let mut textures = Vec::new();
        for def in &meta.textures {
            if def.name.trim().is_empty() {
                continue;
            }
            let loaded = resolve_relative(&dir, &def.file)
                .and_then(|p| read_rgba_png(&p, TEXTURE_SIZE as u32, TEXTURE_SIZE as u32));
            let pixels = match loaded {
                Ok(Some(px)) if px.len() == TEXTURE_SIZE * TEXTURE_SIZE * 4 => px,
                _ => TextureEntry::blank(&def.name, [128, 128, 128]).pixels,
            };
            let mut entry = TextureEntry {
                def: def.clone(),
                pixels,
            };
            entry.refresh_color();
            textures.push(entry);
        }

        Ok(WorldMap {
            id: meta.id,
            title: meta.title,
            width,
            height,
            hoff,
            terrain,
            biomes,
            heights,
            water,
            mat,
            biome,
            tree,
            tree_style: meta.tree_style,
            tree_presets: if meta.tree_presets.is_empty() {
                TreePreset::default_presets()
            } else {
                meta.tree_presets
            },
            schematics,
            structures: meta.structures,
            features: if meta.features.is_empty() {
                builtin_features()
            } else {
                meta.features
            },
            textures,
            caves: meta.caves,
            layers: None,
            source_dir: Some(dir.to_path_buf()),
        })
    }

    /// Write the world as a merna scene directory: `height.png`, `water.png`, `materials.png`,
    /// `biomes.png` (8-bit grayscale) and `meta.json`.
    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let (w, h) = (self.width as usize, self.height as usize);
        let n = w * h;
        let mut hbuf = vec![0u8; n];
        let mut wbuf = vec![0u8; n];
        let mut mbuf = vec![0u8; n];
        let mut bbuf = vec![0u8; n];
        let mut tbuf = vec![0u8; n];
        let max_b = self.biomes.len().saturating_sub(1) as u8;
        let mut hmin = i32::MAX;
        let mut hmax = i32::MIN;
        for i in 0..n {
            let hy = self.heights[i].round() as i32;
            hmin = hmin.min(hy);
            hmax = hmax.max(hy);
            hbuf[i] = (hy + self.hoff).clamp(0, 255) as u8;
            wbuf[i] = (self.water[i].round() as i32 + self.hoff).clamp(0, 255) as u8;
            mbuf[i] = self.mat[i];
            tbuf[i] = self.tree.get(i).copied().unwrap_or(0);
            bbuf[i] = if self.biomes.is_empty() {
                0
            } else {
                self.biome[i].min(max_b)
            };
        }
        if hmin > hmax {
            hmin = 0;
            hmax = 0;
        }

        // A scene saved in a folder that already holds a scene keeps that folder's existing map
        // files up to date in place: only rasters that actually changed are rewritten, so the
        // original bytes stay untouched when nothing was painted, and `meta.js` is kept (the
        // exporter reads `meta.json` first, so that one is always rewritten).
        for (name, buf) in [
            ("height.png", &hbuf),
            ("water.png", &wbuf),
            ("materials.png", &mbuf),
            ("biomes.png", &bbuf),
        ] {
            let path = dir.join(name);
            if same_bytes(&path, buf) {
                continue;
            }
            write_gray_png(&path, self.width.max(1), self.height.max(1), buf)?;
        }
        // `trees.png` is optional: keep it only when there are painted trees or it already exists
        // (so erasing the last tree clears the file instead of leaving a stale layer behind).
        let tree_path = dir.join("trees.png");
        if tbuf.iter().any(|&t| t != 0) || tree_path.is_file() {
            if !same_bytes(&tree_path, &tbuf) {
                write_gray_png(&tree_path, self.width.max(1), self.height.max(1), &tbuf)?;
            }
        }

        let size = if self.width == self.height {
            json!(self.width)
        } else {
            json!([self.width, self.height])
        };
        let terrain: Vec<String> = if self.terrain.is_empty() {
            DEFAULT_TERRAIN.iter().map(|s| s.to_string()).collect()
        } else {
            self.terrain.clone()
        };
        let mats: Vec<String> = terrain
            .iter()
            .enumerate()
            .map(|(i, key)| terrain_label(i, key))
            .collect();
        let biomes: Vec<serde_json::Value> = self
            .biomes
            .iter()
            .map(|b| json!({"key": b.key, "id": b.id, "name": b.name, "style": &b.style}))
            .collect();
        let schematics = self.write_schematics(dir)?;
        let textures = self.write_textures(dir)?;
        let structures: Vec<serde_json::Value> = self
            .structures
            .iter()
            .map(|s| json!({"key": s.key, "x": s.x, "z": s.z, "offset": s.offset}))
            .collect();
        let features = self.features.clone();
        let meta = json!({
            "id": self.id,
            "title": self.title,
            "size": size,
            "hoff": self.hoff,
            "hmin": hmin,
            "hmax": hmax,
            "terrain": terrain,
            "mats": mats,
            "biomes": biomes,
            "tree_style": {"trunk": self.tree_style.trunk, "canopy": self.tree_style.canopy},
            "tree_presets": self.tree_presets,
            "schematics": schematics,
            "structures": structures,
            "features": features,
            "textures": textures,
            "caves": self.caves,
        });
        let text = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("meta.json"), text)
            .map_err(|e| format!("cannot write {}: {e}", dir.join("meta.json").display()))?;
        Ok(())
    }

    /// The `SceneMeta` a save would write, built in memory. Used by the datapack emitter, which
    /// only needs the biome definitions, feature catalog and custom block textures.
    pub fn to_scene_meta(&self) -> SceneMeta {
        let heights = &self.heights;
        let mut hmin = i32::MAX;
        let mut hmax = i32::MIN;
        for &h in heights {
            let hy = h.round() as i32;
            hmin = hmin.min(hy);
            hmax = hmax.max(hy);
        }
        if heights.is_empty() {
            hmin = 0;
            hmax = 0;
        }
        let terrain = if self.terrain.is_empty() {
            DEFAULT_TERRAIN.iter().map(|s| s.to_string()).collect()
        } else {
            self.terrain.clone()
        };
        SceneMeta {
            id: self.id.clone(),
            title: self.title.clone(),
            width: self.width,
            height: self.height,
            hoff: self.hoff,
            hmin,
            hmax,
            terrain,
            biomes: self
                .biomes
                .iter()
                .map(|b| BiomeDef {
                    key: b.key.clone(),
                    id: b.id,
                    name: b.name.clone(),
                    style: Some(b.style.clone()),
                })
                .collect(),
            palette: Vec::new(),
            tree_style: self.tree_style,
            tree_presets: self.tree_presets.clone(),
            schematics: self.schematics.iter().map(|s| s.def.clone()).collect(),
            structures: self.structures.clone(),
            features: self.features.clone(),
            textures: self.textures.iter().map(|t| t.def.clone()).collect(),
            caves: self.caves,
            extra: serde_json::Value::Null,
        }
    }

    /// Painted-map summary (sea level and per-biome surface materials) used to give the generated
    /// datapack dimension closer surface rules and water level.
    pub fn fidelity(&self) -> merna_core::Fidelity {
        let meta = self.to_scene_meta();
        let palette = match merna_core::Palette::from_meta(&meta) {
            Ok(p) => p,
            Err(_) => {
                return merna_core::Fidelity {
                    sea_level: 63,
                    biomes: Default::default(),
                }
            }
        };
        let width = self.width;
        merna_core::fidelity::sample_fidelity(&meta, &palette, width, self.height, |x, z| {
            let i = z as usize * width as usize + x as usize;
            let h = self.heights[i].round() as i32;
            let w = self.water[i];
            merna_core::ColumnSample {
                mat: self.mat[i],
                biome: self.biome[i],
                height: h,
                water: if w > self.heights[i] + 0.5 {
                    Some(w.round() as i32)
                } else {
                    None
                },
            }
        })
    }

    /// Painted custom-block pixels keyed by lowercase block name, for the resource pack writer.
    pub fn texture_pixels(&self) -> std::collections::HashMap<String, Vec<u8>> {
        self.textures
            .iter()
            .map(|t| (t.def.name.trim().to_ascii_lowercase(), t.pixels.clone()))
            .collect()
    }

    /// Write each custom block texture as an RGBA PNG under `dir/textures` and return the
    /// `meta.textures` entries.
    fn write_textures(&self, dir: &Path) -> Result<Vec<serde_json::Value>, String> {
        let mut used = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(self.textures.len());
        for (i, entry) in self.textures.iter().enumerate() {
            let name = entry.def.name.trim();
            if name.is_empty() {
                continue;
            }
            // Keep an existing in-scene file path when possible; otherwise derive one from the
            // block name so repeated saves overwrite the same PNG.
            let rel = if !entry.def.file.trim().is_empty()
                && resolve_relative(dir, &entry.def.file).is_ok()
            {
                entry.def.file.clone()
            } else {
                format!("textures/{}.png", unique_slug(name, i, &mut used))
            };
            let path = dir.join(&rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            write_rgba_png(
                &path,
                TEXTURE_SIZE as u32,
                TEXTURE_SIZE as u32,
                &entry.pixels,
            )?;
            out.push(json!({
                "name": name,
                "file": rel,
                "color": entry.def.color,
                "base": entry.def.base,
            }));
        }
        Ok(out)
    }

    /// Map a feature block name (`custom:<name>`) to its texture colour, if it is a custom block.
    pub fn custom_color(&self, block_name: &str) -> Option<[f32; 3]> {
        let name = block_name
            .trim()
            .strip_prefix("custom:")
            .or_else(|| block_name.trim().strip_prefix("minecraft:custom:"))?;
        self.textures
            .iter()
            .find(|t| t.def.name.eq_ignore_ascii_case(name))
            .map(|t| t.color_f32())
    }

    /// Store the scene's custom models under `dir/schematics` and return the `meta.schematics`
    /// entries. Models imported from elsewhere are normalised to Sponge `.schem` v3 so the scene
    /// folder is self-contained; saving back into the folder the scene came from leaves the
    /// existing files untouched.
    fn write_schematics(&self, dir: &Path) -> Result<Vec<serde_json::Value>, String> {
        let same_dir = self.source_dir.as_deref() == Some(dir);
        let mut used = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(self.schematics.len());
        for (i, entry) in self.schematics.iter().enumerate() {
            let mut def = entry.def.clone();
            let rel = def.file.clone();
            let target = dir.join(&rel);
            let present = !rel.is_empty() && target.is_file();
            if !same_dir || !present {
                let stem = unique_slug(&def.label(), i, &mut used);
                let rel = format!("schematics/{stem}.schem");
                let path = dir.join(&rel);
                if entry.bp.size.iter().all(|&s| s > 0) && !entry.bp.blocks.is_empty() {
                    schem::write_sponge(&path, &entry.bp)?;
                    def.file = rel;
                } else if let Some(src) = &self.source_dir {
                    // Unparseable model: carry the original bytes instead of an empty file.
                    let from = def.resolve(src)?;
                    if from.is_file() {
                        if let Some(parent) = path.parent() {
                            std::fs::create_dir_all(parent)
                                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
                        }
                        std::fs::copy(&from, &path).map_err(|e| {
                            format!("cannot copy {} to {}: {e}", from.display(), path.display())
                        })?;
                        def.file = rel;
                    }
                }
            }
            out.push(json!({"key": def.key, "file": def.file, "kind": def.kind}));
        }
        Ok(out)
    }
}

/// Filesystem-safe unique name for a schematic file.
fn unique_slug(label: &str, index: usize, used: &mut std::collections::HashSet<String>) -> String {
    let mut slug: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    while slug.starts_with('_') {
        slug.remove(0);
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    if slug.is_empty() {
        slug = format!("model-{index}");
    }
    let mut name = slug.clone();
    let mut n = 2;
    while !used.insert(name.clone()) {
        name = format!("{slug}-{n}");
        n += 1;
    }
    name
}

/// Resolve a scene-relative path, refusing absolute paths, `..` escapes and empty names.
fn resolve_relative(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel = rel.trim();
    if rel.is_empty() {
        return Err("empty relative path".into());
    }
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(format!("relative path {rel:?} escapes the scene folder"));
    }
    Ok(dir.join(p))
}

/// True when `path` already holds exactly the pixels `want` (used to skip rewriting unchanged
/// rasters when saving into an existing scene folder).
fn same_bytes(path: &Path, want: &[u8]) -> bool {
    let Ok(mut r) = RowReader::open(path) else {
        return false;
    };
    let w = r.width() as usize;
    let h = r.height() as usize;
    if w == 0 || h == 0 || w * h != want.len() {
        return false;
    }
    let mut row = vec![0u8; w];
    for z in 0..h {
        if !matches!(r.read_row_into(&mut row), Ok(true)) {
            return false;
        }
        if &row[..] != &want[z * w..(z + 1) * w] {
            return false;
        }
    }
    true
}

/// Human label for a terrain material index.
pub fn terrain_label(idx: usize, key: &str) -> String {
    if idx < TERRAIN_LABELS.len() {
        TERRAIN_LABELS[idx].to_string()
    } else {
        let mut s = key.to_ascii_lowercase();
        if let Some(c) = s.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        s
    }
}

/// Deterministic 32-bit hash of a column and seed.
fn hash32(x: i32, z: i32, seed: u32) -> u32 {
    let mut h = seed ^ (x as u32).wrapping_mul(0x9E37_79B1) ^ (z as u32).wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    h
}

/// Smooth value noise in `0..65536` with cells `scale` blocks across.
pub(crate) fn value_noise(x: i32, z: i32, scale: i32, seed: u32) -> u32 {
    let s = scale.max(1) as f32;
    let fx = x as f32 / s;
    let fz = z as f32 / s;
    let x0 = fx.floor() as i32;
    let z0 = fz.floor() as i32;
    let tx = fx - x0 as f32;
    let tz = fz - z0 as f32;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sz = tz * tz * (3.0 - 2.0 * tz);
    let n = |i: i32, j: i32| (hash32(x0 + i, z0 + j, seed) & 0xffff) as f32;
    let a = n(0, 0) + (n(1, 0) - n(0, 0)) * sx;
    let b = n(0, 1) + (n(1, 1) - n(0, 1)) * sx;
    (a + (b - a) * sz).clamp(0.0, 65535.0) as u32
}

impl WorldMap {
    /// Resolve a ground mix to `(weight, material index)` pairs, dropping blocks the scene has no
    /// material for.
    fn ground_table(&self, mix: &GroundMix) -> Vec<(u32, u8)> {
        mix.blocks
            .iter()
            .filter(|b| b.weight > 0)
            .filter_map(|b| {
                let idx = self
                    .terrain
                    .iter()
                    .position(|k| k.eq_ignore_ascii_case(&b.name))?;
                Some((b.weight as u32, idx as u8))
            })
            .collect()
    }

    /// Repaint the surface material of every dry column of `biome` from its weighted ground mix.
    /// `Smooth` uses clumped value noise (patches), `Rough` a per-column weighted pick.
    pub fn apply_ground_mix(&mut self, biome: usize, mix: &GroundMix) -> usize {
        let table = self.ground_table(mix);
        let total: u32 = table.iter().map(|(w, _)| *w).sum();
        if total == 0 {
            return 0;
        }
        let biome = biome as u8;
        let scale = mix.scale.max(1) as i32;
        let seed = 0x51ED_2701u32 ^ (biome as u32).wrapping_mul(2654435761);
        let (w, h) = (self.width as usize, self.height as usize);
        let mut changed = 0;
        for z in 0..h {
            for x in 0..w {
                let i = z * w + x;
                if self.biome[i] != biome {
                    continue;
                }
                // Underwater columns keep their seabed.
                if self.water[i] > self.heights[i] + 0.5 {
                    continue;
                }
                let noise = match mix.mode {
                    merna_core::meta::GroundMode::Smooth => {
                        value_noise(x as i32, z as i32, scale, seed)
                    }
                    merna_core::meta::GroundMode::Rough => {
                        hash32(x as i32, z as i32, seed) & 0xffff
                    }
                };
                let mut pick = (noise as u64 * total as u64 / 65536) as u32;
                pick = pick.min(total - 1);
                let mut mat = table.last().map(|(_, m)| *m).unwrap_or(0);
                let mut acc = 0u32;
                for &(weight, m) in &table {
                    acc += weight;
                    if pick < acc {
                        mat = m;
                        break;
                    }
                }
                if self.mat[i] != mat {
                    self.mat[i] = mat;
                    changed += 1;
                }
            }
        }
        changed
    }

    /// Scatter trees over the dry columns of `biome`, skipping columns that already have one.
    /// `trees` and `small_trees` (percent) choose the kind; `density` is the accept percentage.
    /// Returns the number of trunks placed.
    pub fn scatter_biome_trees(
        &mut self,
        biome: usize,
        trees: u8,
        small_trees: u8,
        spacing: u8,
        density: u8,
    ) -> usize {
        if density == 0 || (trees == 0 && small_trees == 0) {
            return 0;
        }
        let kind = if trees > 0 { 4 } else { 2 };
        let (w, h) = (self.width as usize, self.height as usize);
        if w == 0 || h == 0 {
            return 0;
        }
        let biome = biome as u8;
        let allow: Vec<bool> = (0..w * h)
            .map(|i| {
                self.biome[i] == biome
                    && self.tree[i] == 0
                    && self.water[i] <= self.heights[i] + 0.5
            })
            .collect();
        let mut placed = 0usize;
        merna_core::tree::scatter(
            (0, 0, w as i32 - 1, h as i32 - 1),
            spacing.max(1),
            density.clamp(1, 100),
            |x, z| {
                let i = z as usize * w + x as usize;
                if allow.get(i).copied().unwrap_or(false) {
                    Some(1.0)
                } else {
                    None
                }
            },
            |x, z| {
                self.tree[z as usize * w + x as usize] = kind;
                placed += 1;
            },
        );
        placed
    }
}

/// Fresh scratch directory for writing an edited world before exporting it.
pub fn work_dir(id: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    std::env::temp_dir().join(format!("merna-edit-{safe}-{}-{stamp}", std::process::id()))
}

// ---------------------------------------------------------------------------
// Colours and preview rendering
// ---------------------------------------------------------------------------

/// Base colour for a terrain material at world height `y` (mesa strata band with height).
pub fn material_color(mat: u8, y: i32) -> [f32; 3] {
    match mat {
        0 => [0.42, 0.63, 0.27], // grass
        1 => [0.46, 0.33, 0.19], // podzol
        2 => [0.50, 0.50, 0.50], // stone
        3 => [0.82, 0.78, 0.62], // sand
        4 => [0.93, 0.96, 1.00], // deep snow
        5 => [0.53, 0.49, 0.49], // gravel
        6 => [0.24, 0.20, 0.18], // mud
        7 => [0.82, 0.75, 0.52], // desert
        8 => {
            // Mesa strata: band the terracotta colours by height, like the layered terrain.
            const MESA: [[f32; 3]; 6] = [
                [0.74, 0.40, 0.13], // red sand
                [0.60, 0.37, 0.26], // terracotta
                [0.82, 0.70, 0.63], // white terracotta
                [0.73, 0.52, 0.14], // yellow terracotta
                [0.63, 0.33, 0.15], // orange terracotta
                [0.30, 0.20, 0.14], // brown terracotta
            ];
            MESA[y.div_euclid(4).rem_euclid(6) as usize]
        }
        9 => [0.74, 0.40, 0.13], // red sand
        _ => [0.50, 0.50, 0.50],
    }
}

/// Approximate colour of a schematic block state (`minecraft:oak_log[axis=y]`, ...).
pub fn block_color(name: &str) -> [f32; 3] {
    let base = name
        .split('[')
        .next()
        .unwrap_or(name)
        .trim()
        .trim_start_matches("minecraft:");
    let n = base.to_ascii_lowercase();
    let n = n.as_str();
    if n.ends_with("_log") || n.ends_with("_wood") || n.ends_with("_stem") || n == "log" {
        let t = if n.starts_with("birch") {
            [0.78, 0.74, 0.62]
        } else if n.starts_with("spruce") || n.starts_with("dark_oak") {
            [0.30, 0.22, 0.15]
        } else if n.starts_with("jungle") {
            [0.45, 0.33, 0.20]
        } else if n.starts_with("acacia") {
            [0.55, 0.38, 0.22]
        } else {
            [0.44, 0.33, 0.20]
        };
        t
    } else if n.ends_with("_leaves") || n.ends_with("_wart_block") {
        if n.starts_with("birch") {
            [0.55, 0.68, 0.40]
        } else if n.starts_with("spruce") || n.starts_with("dark_oak") {
            [0.18, 0.36, 0.24]
        } else if n.starts_with("jungle") {
            [0.24, 0.55, 0.22]
        } else if n.starts_with("acacia") {
            [0.42, 0.55, 0.24]
        } else {
            [0.30, 0.55, 0.26]
        }
    } else if n.ends_with("_planks")
        || n.ends_with("_stairs")
        || n.ends_with("_slab")
        || n.ends_with("_fence")
        || n == "planks"
    {
        if n.starts_with("birch") {
            [0.78, 0.72, 0.55]
        } else if n.starts_with("spruce") || n.starts_with("dark_oak") {
            [0.40, 0.28, 0.16]
        } else {
            [0.62, 0.47, 0.28]
        }
    } else if n.contains("cobble") || n == "stone" || n.ends_with("stone") || n == "andesite" {
        [0.52, 0.52, 0.53]
    } else if n.contains("stone_brick") || n.contains("brick") || n == "bricks" {
        [0.58, 0.40, 0.35]
    } else if n.contains("sand") {
        [0.83, 0.78, 0.60]
    } else if n.contains("terracotta") {
        [0.66, 0.42, 0.30]
    } else if n.contains("water") || n.contains("ice") {
        [0.32, 0.52, 0.82]
    } else if n.contains("glass") {
        [0.70, 0.82, 0.88]
    } else if n.contains("snow") {
        [0.94, 0.96, 0.98]
    } else if n.contains("gold") {
        [0.92, 0.76, 0.26]
    } else if n.contains("iron") || n.contains("copper") {
        [0.74, 0.72, 0.68]
    } else if n.contains("grass") || n.contains("moss") {
        [0.42, 0.63, 0.27]
    } else if n.contains("dirt") || n.contains("podzol") || n.contains("mud") {
        [0.44, 0.32, 0.20]
    } else if n.contains("white_") {
        [0.92, 0.92, 0.92]
    } else if n.contains("black_") {
        [0.12, 0.12, 0.13]
    } else if n.contains("red_") {
        [0.64, 0.22, 0.20]
    } else if n.contains("blue_") {
        [0.22, 0.32, 0.66]
    } else if n.contains("green_") {
        [0.34, 0.52, 0.24]
    } else if n.contains("yellow_") {
        [0.86, 0.78, 0.30]
    } else {
        [0.55, 0.55, 0.57]
    }
}

/// RGBA8 preview image, row-major.
pub struct Preview {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

/// Render the shaded top-down preview (material colours tinted by biome, water depth in blue,
/// hillshading from the heights) of the block rectangle `[x0, x1) x [z0, z1)` at `stride` blocks
/// per texel. The rectangle is clipped to the map; an empty rectangle returns an empty preview.
/// Only the requested rectangle is sampled, so the 2D viewport can render just the blocks the
/// camera currently sees, at one texel per block when zoomed in.
pub fn render_preview_region(
    w: &WorldMap,
    x0: u32,
    z0: u32,
    x1: u32,
    z1: u32,
    stride: u32,
) -> Preview {
    let width = w.width.max(1) as usize;
    let height = w.height.max(1) as usize;
    let stride = stride.max(1) as usize;
    let x0 = (x0 as usize).min(width);
    let z0 = (z0 as usize).min(height);
    let x1 = (x1 as usize).clamp(x0, width);
    let z1 = (z1 as usize).clamp(z0, height);
    if x1 <= x0 || z1 <= z0 {
        return Preview {
            width: 0,
            height: 0,
            pixels: Vec::new(),
        };
    }
    let pw = (x1 - x0).div_ceil(stride);
    let ph = (z1 - z0).div_ceil(stride);
    let mut pixels = vec![0u8; pw * ph * 4];
    let tints: Vec<[f32; 3]> = w.biomes.iter().map(|b| b.grass_rgb()).collect();
    let fallback = [0.50, 0.60, 0.40];
    let sx = stride as f32;

    for pz in 0..ph {
        let z = (z0 + pz * stride + stride / 2).min(z1 - 1).min(height - 1);
        let zl = z.saturating_sub(stride);
        let zr = (z + stride).min(height - 1);
        for px in 0..pw {
            let x = (x0 + px * stride + stride / 2).min(x1 - 1).min(width - 1);
            let xl = x.saturating_sub(stride);
            let xr = (x + stride).min(width - 1);
            let i = z * width + x;
            let h = w.heights[i];
            let wl = w.water[i];
            let rgb = if wl > h {
                let depth = ((wl - h) / 24.0).clamp(0.0, 1.0);
                let shallow = [0.36, 0.60, 0.92];
                let deep = [0.05, 0.13, 0.34];
                [
                    shallow[0] + (deep[0] - shallow[0]) * depth,
                    shallow[1] + (deep[1] - shallow[1]) * depth,
                    shallow[2] + (deep[2] - shallow[2]) * depth,
                ]
            } else {
                let base = material_color(w.mat[i], h.round() as i32);
                let tint = if tints.is_empty() {
                    fallback
                } else {
                    tints[(w.biome[i] as usize).min(tints.len() - 1)]
                };
                [
                    base[0] * 0.62 + tint[0] * 0.38,
                    base[1] * 0.62 + tint[1] * 0.38,
                    base[2] * 0.62 + tint[2] * 0.38,
                ]
            };
            let rgb = if let Some(code) = w.tree.get(i).copied().filter(|&c| c != 0) {
                let c = w
                    .tree_presets
                    .iter()
                    .find(|p| p.code == code)
                    .map(|p| {
                        [
                            p.color[0] as f32 / 255.0,
                            p.color[1] as f32 / 255.0,
                            p.color[2] as f32 / 255.0,
                        ]
                    })
                    .unwrap_or([0.20, 0.46, 0.18]);
                [
                    rgb[0] * 0.45 + c[0] * 0.55,
                    rgb[1] * 0.45 + c[1] * 0.55,
                    rgb[2] * 0.45 + c[2] * 0.55,
                ]
            } else {
                rgb
            };
            let hx = (w.heights[z * width + xr] - w.heights[z * width + xl]) / (2.0 * sx);
            let hz = (w.heights[zr * width + x] - w.heights[zl * width + x]) / (2.0 * sx);
            let shade = (0.96 - hx * 0.55 - hz * 0.55).clamp(0.45, 1.30);
            let o = (pz * pw + px) * 4;
            let (r, g, b) = (
                rgb[0] * shade * 255.0,
                rgb[1] * shade * 255.0,
                rgb[2] * shade * 255.0,
            );
            pixels[o] = r.clamp(0.0, 255.0) as u8;
            pixels[o + 1] = g.clamp(0.0, 255.0) as u8;
            pixels[o + 2] = b.clamp(0.0, 255.0) as u8;
            pixels[o + 3] = 255;
        }
    }

    Preview {
        width: pw,
        height: ph,
        pixels,
    }
}

/// Render a shaded top-down preview of the whole world, at most `max_side` pixels on its longest
/// side.
#[cfg_attr(not(test), allow(dead_code))]
pub fn render_preview(w: &WorldMap, max_side: u32) -> Preview {
    let width = w.width.max(1);
    let height = w.height.max(1);
    let max_side = max_side.max(16);
    let stride = width.max(height).div_ceil(max_side).max(1);
    render_preview_region(w, 0, 0, w.width, w.height, stride)
}

#[cfg(test)]
mod tests {
    use super::*;
    use merna_core::meta::GroundBlock;

    #[test]
    fn painted_trees_roundtrip_and_clear() {
        let dir = std::env::temp_dir().join(format!("merna_world_trees_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
        let i = w.index(2, 3);
        w.tree[i] = 2;
        w.save(&dir).unwrap();
        assert!(dir.join("trees.png").is_file());
        let back = WorldMap::load(&dir).unwrap();
        assert_eq!(back.tree[w.index(2, 3)], 2);
        assert_eq!(back.tree.iter().filter(|&&t| t != 0).count(), 1);

        // Erasing every tree leaves an all-zero layer (no stale trees on reload).
        let mut cleared = back;
        cleared.tree.iter_mut().for_each(|t| *t = 0);
        cleared.save(&dir).unwrap();
        let again = WorldMap::load(&dir).unwrap();
        assert!(again.tree.iter().all(|&t| t == 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn schematics_structures_and_tree_style_roundtrip() {
        let dir = std::env::temp_dir().join(format!("merna_world_schem_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
        w.tree_style.trunk = 6;
        w.tree_style.canopy = 3;
        w.schematics.push(SchematicEntry {
            def: SchematicDef {
                key: "hut".into(),
                file: "schematics/hut.schem".into(),
                kind: "structure".into(),
            },
            bp: Blueprint {
                name: "hut".into(),
                size: [2, 2, 2],
                palette: vec![merna_core::palette::parse_block("minecraft:oak_planks").unwrap()],
                blocks: vec![schem::SchemBlock {
                    x: 0,
                    y: 0,
                    z: 0,
                    block: 0,
                }],
            },
        });
        w.structures.push(StructureDef {
            key: "hut".into(),
            x: 3,
            z: 4,
            offset: 1,
        });
        w.save(&dir).unwrap();
        assert!(dir.join("schematics").join("hut.schem").is_file());

        let back = WorldMap::load(&dir).unwrap();
        assert_eq!(back.tree_style.trunk, 6);
        assert_eq!(back.tree_style.canopy, 3);
        assert_eq!(back.schematics.len(), 1);
        assert_eq!(back.schematics[0].def.key, "hut");
        assert!(!back.schematics[0].is_tree());
        assert_eq!(back.schematics[0].bp.size, [2, 2, 2]);
        assert_eq!(back.schematics[0].bp.blocks.len(), 1);
        assert_eq!(back.structures.len(), 1);
        assert_eq!(back.structures[0].key, "hut");
        assert_eq!((back.structures[0].x, back.structures[0].z), (3, 4));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn biome_style_roundtrips_through_meta() {
        let dir = std::env::temp_dir().join(format!("merna_world_biome_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
        w.biomes[0].style.grass = [10, 200, 30];
        w.biomes[0].style.water = [1, 2, 3];
        w.biomes[0].style.trees = 42;
        w.biomes[0].style.ground.mode = merna_core::meta::GroundMode::Rough;
        w.biomes[0].style.ground.blocks = vec![GroundBlock {
            name: "STONE".into(),
            weight: 100,
        }];
        w.save(&dir).unwrap();
        let back = WorldMap::load(&dir).unwrap();
        assert_eq!(back.biomes[0].style.grass, [10, 200, 30]);
        assert_eq!(back.biomes[0].style.water, [1, 2, 3]);
        assert_eq!(back.biomes[0].style.trees, 42);
        assert_eq!(
            back.biomes[0].style.ground.mode,
            merna_core::meta::GroundMode::Rough
        );
        assert_eq!(back.biomes[0].style.ground.blocks[0].name, "STONE");
        assert_eq!(
            back.biomes[0].grass_rgb(),
            [10.0 / 255.0, 200.0 / 255.0, 30.0 / 255.0]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A biome added in the editor keeps its key, numeric id, name and style across save/load, and
    /// columns painted with it still point at it after reopening.
    #[test]
    fn new_biome_roundtrips_through_meta() {
        let dir = std::env::temp_dir().join(format!("merna_world_newbiome_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
        let idx = w.biomes.len();
        let mut style = BiomeStyle::for_key("mypack:cherry_grove");
        style.grass = [200, 120, 170];
        style.water = [20, 40, 160];
        style.trees = 17;
        w.biomes.push(BiomeRow {
            key: "mypack:cherry_grove".into(),
            id: 500,
            name: "Cherry grove".into(),
            style,
        });
        for z in 0..4 {
            for x in 0..8 {
                w.biome[z * 8 + x] = idx as u8;
            }
        }
        w.save(&dir).unwrap();

        let back = WorldMap::load(&dir).unwrap();
        assert_eq!(back.biomes.len(), idx + 1);
        let b = &back.biomes[idx];
        assert_eq!(b.key, "mypack:cherry_grove");
        assert_eq!(b.id, 500);
        assert_eq!(b.name, "Cherry grove");
        assert_eq!(b.style.grass, [200, 120, 170]);
        assert_eq!(b.style.water, [20, 40, 160]);
        assert_eq!(b.style.trees, 17);
        for z in 0..4 {
            for x in 0..8 {
                assert_eq!(back.biome[z * 8 + x] as usize, idx, "({x}, {z})");
            }
        }
        assert!(back.biome[4 * 8..].iter().all(|&b| b == 0));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn baked_features_roundtrip_through_meta() {
        use merna_core::feature::{FeatureBlock, FeatureKind, FeatureUse};
        let dir = std::env::temp_dir().join(format!("merna_world_feat_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
        // New worlds start with the built-in catalog; biome 0 gets two uses with overrides.
        assert!(w.features.iter().any(|f| f.id == "grass"));
        for f in w.features.iter_mut() {
            if f.id == "grass" {
                f.density = 30;
            }
        }
        w.features.push(FeatureDef {
            id: "boulder".into(),
            label: "Boulders".into(),
            kind: FeatureKind::Model,
            models: vec![FeatureBlock {
                name: "rock".into(),
                weight: 100,
            }],
            spacing: 8,
            offset: -2,
            rotate: true,
            surfaces: vec!["grass".into()],
            ..Default::default()
        });
        w.biomes[0].style.features = vec![
            FeatureUse {
                feature: "grass".into(),
                density: Some(12),
                ..Default::default()
            },
            FeatureUse {
                feature: "boulder".into(),
                offset: Some(-1),
                weight: Some(250),
                ..Default::default()
            },
        ];
        w.save(&dir).unwrap();
        let back = WorldMap::load(&dir).unwrap();
        assert_eq!(back.features.len(), w.features.len());
        let grass = back.features.iter().find(|f| f.id == "grass").unwrap();
        assert_eq!(grass.density, 30);
        let boulder = back.features.iter().find(|f| f.id == "boulder").unwrap();
        assert_eq!(boulder.kind, FeatureKind::Model);
        assert_eq!(boulder.offset, -2);
        assert_eq!(boulder.spacing, 8);
        assert!(boulder.rotate);
        assert_eq!(boulder.models.len(), 1);
        assert_eq!(boulder.models[0].name, "rock");
        let uses = &back.biomes[0].style.features;
        assert_eq!(uses.len(), 2);
        assert_eq!(uses[0].feature, "grass");
        assert_eq!(uses[0].density, Some(12));
        assert_eq!(uses[1].feature, "boulder");
        assert_eq!(uses[1].offset, Some(-1));
        assert_eq!(uses[1].weight, Some(250));

        // A scene whose meta has no `features` key still loads with the built-in catalog.
        let meta_path = dir.join("meta.json");
        let mut meta: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
        meta.as_object_mut().unwrap().remove("features");
        std::fs::write(&meta_path, serde_json::to_string_pretty(&meta).unwrap()).unwrap();
        let old = WorldMap::load(&dir).unwrap();
        assert!(old.features.iter().any(|f| f.id == "grass"));
        assert!(old.features.iter().any(|f| f.id == "trees"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn ground_mix_repaints_only_the_selected_biome() {
        let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
        for z in 0..8 {
            for x in 4..8 {
                let i = w.index(x, z);
                w.biome[i] = 1;
            }
        }
        let mut mix = GroundMix::default();
        mix.mode = merna_core::meta::GroundMode::Rough;
        mix.blocks = vec![GroundBlock {
            name: "STONE".into(),
            weight: 100,
        }];
        let n = w.apply_ground_mix(0, &mix);
        assert_eq!(n, 4 * 8);
        for z in 0..8 {
            for x in 0..4 {
                assert_eq!(w.mat[w.index(x, z)], 2, "left half should be stone");
            }
            for x in 4..8 {
                assert_eq!(w.mat[w.index(x, z)], 0, "right half keeps grass");
            }
        }
    }

    #[test]
    fn biome_tree_scatter_stays_inside_its_biome() {
        let mut w = WorldMap::new_flat("t", "Test", 16, 16, 64, 0, 0);
        for z in 0..16 {
            for x in 8..16 {
                let i = w.index(x, z);
                w.biome[i] = 1;
            }
        }
        let placed = w.scatter_biome_trees(0, 100, 0, 2, 100);
        assert!(placed > 0);
        for z in 0..16 {
            for x in 0..16 {
                let i = w.index(x, z);
                if w.tree[i] != 0 {
                    assert_eq!(w.biome[i], 0, "tree planted outside the biome at {x},{z}");
                }
            }
        }
    }

    #[test]
    fn textures_roundtrip_through_scene_folder() {
        let dir = std::env::temp_dir().join(format!("merna_world_tex_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
        let mut entry = TextureEntry::blank("mossy_rock", [10, 20, 30]);
        // Paint a recognisable 2x2 corner and give the block a non-default base.
        for (x, z, rgba) in [
            (0u8, 0u8, [255u8, 0u8, 0u8, 255u8]),
            (1, 0, [0, 255, 0, 255]),
            (0, 1, [0, 0, 255, 255]),
            (1, 1, [255, 255, 255, 0]),
        ] {
            let i = ((z as usize * TEXTURE_SIZE + x as usize) * 4) as usize;
            entry.pixels[i..i + 4].copy_from_slice(&rgba);
        }
        entry.refresh_color();
        entry.def.base = "minecraft:moss_block".into();
        w.textures.push(entry);
        w.save(&dir).unwrap();

        // The PNG is stored under textures/ and referenced from meta.textures.
        let png = dir.join("textures/mossy_rock.png");
        assert!(png.is_file(), "texture PNG should be written");
        let meta: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).unwrap()).unwrap();
        assert_eq!(meta["textures"][0]["name"], "mossy_rock");
        assert_eq!(meta["textures"][0]["file"], "textures/mossy_rock.png");
        assert_eq!(meta["textures"][0]["base"], "minecraft:moss_block");

        let back = WorldMap::load(&dir).unwrap();
        assert_eq!(back.textures.len(), 1);
        let t = &back.textures[0];
        assert_eq!(t.def.name, "mossy_rock");
        assert_eq!(t.def.base, "minecraft:moss_block");
        assert_eq!(t.def.file, "textures/mossy_rock.png");
        assert_eq!(
            t.pixels, w.textures[0].pixels,
            "pixels must survive the roundtrip"
        );
        assert_eq!(t.def.color, w.textures[0].def.color);
        assert_eq!(back.custom_color("custom:mossy_rock"), Some(t.color_f32()));

        // Saving again into the same folder keeps the same PNG path (no duplicate files).
        back.save(&dir).unwrap();
        let again = WorldMap::load(&dir).unwrap();
        assert_eq!(again.textures.len(), 1);
        assert_eq!(again.textures[0].def.file, "textures/mossy_rock.png");
        let count = std::fs::read_dir(dir.join("textures")).unwrap().count();
        assert_eq!(count, 1, "re-saving must not leave stale or duplicate PNGs");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn scene_meta_carries_biomes_features_and_textures() {
        let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
        w.biomes[0].key = "mypack:grove".into();
        w.textures.push(TextureEntry::blank("glow", [1, 2, 3]));
        let meta = w.to_scene_meta();
        assert_eq!(meta.biomes.len(), w.biomes.len());
        assert_eq!(meta.biomes[0].key, "mypack:grove");
        assert_eq!(meta.features.len(), w.features.len());
        assert_eq!(meta.textures.len(), 1);
        assert_eq!(meta.textures[0].name, "glow");
        assert_eq!(meta.width, 8);
    }

    fn varied_world() -> WorldMap {
        let mut w = WorldMap::new_flat("t", "Test", 12, 10, 64, 0, 0);
        for z in 0..10u32 {
            for x in 0..12u32 {
                let i = w.index(x, z);
                w.heights[i] = 60.0 + ((x * 3 + z * 5) % 9) as f32;
                w.mat[i] = ((x + z) % 4) as u8;
                w.biome[i] = ((x * 2 + z) % 2) as u8;
                if x >= 4 && x < 9 && z >= 3 && z < 7 {
                    w.water[i] = 72.0;
                }
                if (x + z) % 7 == 0 {
                    w.tree[i] = 1;
                }
            }
        }
        w
    }

    #[test]
    fn preview_region_matches_the_same_blocks_of_the_full_preview() {
        let w = varied_world();
        let full = render_preview(&w, 64);
        assert_eq!((full.width, full.height), (12, 10));

        // stride 1: every texel is one block, sampled at its own coordinates.
        let (x0, z0, x1, z1) = (3u32, 2u32, 9u32, 8u32);
        let part = render_preview_region(&w, x0, z0, x1, z1, 1);
        assert_eq!((part.width, part.height), (6, 6));
        for pz in 0..part.height {
            for px in 0..part.width {
                let a = (pz * part.width + px) * 4;
                let b = ((pz + z0 as usize) * full.width + px + x0 as usize) * 4;
                assert_eq!(
                    &part.pixels[a..a + 4],
                    &full.pixels[b..b + 4],
                    "region texel ({px},{pz}) must match the full preview block ({},{})",
                    px + x0 as usize,
                    pz + z0 as usize
                );
            }
        }
    }

    #[test]
    fn preview_region_stride_samples_centres_and_clips_to_the_map() {
        // Constant heights make the hillshade independent of stride, so a stride-2 texel can be
        // compared directly with the single block at its centre.
        let mut w = WorldMap::new_flat("t", "Test", 12, 10, 64, 0, 0);
        for z in 0..10u32 {
            for x in 0..12u32 {
                let i = w.index(x, z);
                w.mat[i] = ((x + z) % 4) as u8;
                w.biome[i] = ((x * 2 + z) % 2) as u8;
                if x >= 4 && x < 9 && z >= 3 && z < 7 {
                    w.water[i] = 72.0;
                }
                if (x + z) % 7 == 0 {
                    w.tree[i] = 1;
                }
            }
        }
        let part = render_preview_region(&w, 3, 2, 9, 8, 2);
        assert_eq!((part.width, part.height), (3, 3));
        for pz in 0..part.height {
            for px in 0..part.width {
                let wx = 3 + (px as u32) * 2 + 1; // centre of the stride-2 cell
                let wz = 2 + (pz as u32) * 2 + 1;
                let one = render_preview_region(&w, wx, wz, wx + 1, wz + 1, 1);
                let a = (pz * part.width + px) * 4;
                assert_eq!(
                    &part.pixels[a..a + 4],
                    &one.pixels[..4],
                    "texel ({px},{pz}) must sample the centre block ({wx},{wz})"
                );
            }
        }

        let clipped = render_preview_region(&w, 10, 8, 100, 100, 1);
        assert_eq!((clipped.width, clipped.height), (2, 2));
        let empty = render_preview_region(&w, 50, 50, 60, 60, 1);
        assert_eq!((empty.width, empty.height), (0, 0));
        assert!(empty.pixels.is_empty());
        let inverted = render_preview_region(&w, 5, 5, 3, 3, 1);
        assert_eq!((inverted.width, inverted.height), (0, 0));
    }
}
