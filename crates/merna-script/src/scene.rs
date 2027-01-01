//! An in-memory scene: the four map rasters, the optional tree layer and `meta.json`.
//!
//! A script works on the whole scene at once, so the rasters are held in memory instead of being
//! streamed. That is fine for the sizes a script is meant for (a few thousand blocks a side) and
//! the limit is enforced, so a runaway script cannot exhaust memory.

use merna_core::meta::{BiomeDef, SceneMeta};
use merna_core::palette::{Palette, DEFAULT_MATERIAL_NAMES};
use merna_core::png::{write_gray_png, write_rgba_png, RowReader};
use std::fs;
use std::path::{Path, PathBuf};

/// Refuse scenes wider or taller than this many blocks (each layer is one byte per block).
pub const MAX_SIDE: u32 = 8192;

/// The five maps of a scene plus everything `meta.json` carries.
#[derive(Debug, Clone)]
pub struct Scene {
    pub meta: SceneMeta,
    pub palette: Palette,
    /// `height.png`: `world_y + meta.hoff`.
    pub height: Vec<u8>,
    /// `water.png`: `water_level + meta.hoff`, or 0 for a dry column.
    pub water: Vec<u8>,
    /// `materials.png`: index into the material table.
    pub materials: Vec<u8>,
    /// `biomes.png`: index into `meta.biomes`.
    pub biomes: Vec<u8>,
    /// `trees.png`: 0 = none, 1..=4 built-in kinds, `5 + i` = the `i`-th schematic.
    pub trees: Vec<u8>,
    /// Directory the scene was loaded from or last saved to.
    pub dir: Option<PathBuf>,
}

impl Scene {
    /// A flat scene: `base` world height everywhere, grass, no water, plains.
    pub fn new(
        id: &str,
        title: &str,
        width: u32,
        height: u32,
        hoff: i32,
        base: i32,
    ) -> Result<Scene, String> {
        if width == 0 || height == 0 {
            return Err("scene: width and height must be positive".into());
        }
        if width > MAX_SIDE || height > MAX_SIDE {
            return Err(format!(
                "scene: {width}x{height} exceeds the {MAX_SIDE} block script limit"
            ));
        }
        let n = width as usize * height as usize;
        let meta = SceneMeta {
            id: if id.trim().is_empty() {
                "scene".into()
            } else {
                id.into()
            },
            title: title.into(),
            width,
            height,
            hoff,
            hmin: base,
            hmax: base,
            terrain: DEFAULT_MATERIAL_NAMES
                .iter()
                .map(|s| s.to_string())
                .collect(),
            biomes: vec![BiomeDef {
                key: "plains".into(),
                id: 1,
                name: "plains".into(),
                style: None,
            }],
            palette: Vec::new(),
            tree_style: Default::default(),
            tree_presets: Vec::new(),
            schematics: Vec::new(),
            structures: Vec::new(),
            features: Vec::new(),
            textures: Vec::new(),
            caves: Default::default(),
            extra: serde_json::Value::Null,
        };
        let palette = Palette::from_meta(&meta)?;
        let stored = clamp_u8(base + hoff);
        Ok(Scene {
            meta,
            palette,
            height: vec![stored; n],
            water: vec![0; n],
            materials: vec![0; n],
            biomes: vec![0; n],
            trees: vec![0; n],
            dir: None,
        })
    }

    /// Load a scene folder (the same layout `merna build` and the GUI write).
    pub fn load(dir: &Path) -> Result<Scene, String> {
        let meta_path = ["meta.json", "meta.js"]
            .iter()
            .map(|n| dir.join(n))
            .find(|p| p.is_file())
            .ok_or_else(|| format!("scene: {} has no meta.json or meta.js", dir.display()))?;
        let text = fs::read_to_string(&meta_path)
            .map_err(|e| format!("scene: cannot read {}: {e}", meta_path.display()))?;
        let meta = SceneMeta::parse(&text)?;
        if meta.width == 0 || meta.height == 0 {
            return Err(format!("scene: {}: zero-sized maps", dir.display()));
        }
        if meta.width > MAX_SIDE || meta.height > MAX_SIDE {
            return Err(format!(
                "scene: {} is {}x{}, above the {MAX_SIDE} block script limit",
                dir.display(),
                meta.width,
                meta.height
            ));
        }
        let n = meta.width as usize * meta.height as usize;
        let read = |name: &str| -> Result<Vec<u8>, String> {
            let path = dir.join(name);
            let mut r = RowReader::open(&path)?;
            if r.width() != meta.width || r.height() != meta.height {
                return Err(format!(
                    "scene: {name} is {}x{} but meta says {}x{}",
                    r.width(),
                    r.height(),
                    meta.width,
                    meta.height
                ));
            }
            let mut out = vec![0u8; n];
            for row in 0..meta.height as usize {
                let dst = &mut out[row * meta.width as usize..(row + 1) * meta.width as usize];
                if !r.read_row_into(dst)? {
                    return Err(format!("scene: {name} ended early"));
                }
            }
            Ok(out)
        };
        let height = read("height.png")?;
        let water = read("water.png")?;
        let materials = read("materials.png")?;
        let biomes = read("biomes.png")?;
        let trees = if dir.join("trees.png").is_file() {
            read("trees.png")?
        } else {
            vec![0; n]
        };
        let palette = Palette::from_meta(&meta)?;
        Ok(Scene {
            meta,
            palette,
            height,
            water,
            materials,
            biomes,
            trees,
            dir: Some(dir.to_path_buf()),
        })
    }

    /// Write the maps and `meta.json` into `dir` (created if needed).
    pub fn save(&mut self, dir: &Path) -> Result<(), String> {
        fs::create_dir_all(dir)
            .map_err(|e| format!("scene: cannot create {}: {e}", dir.display()))?;
        let (w, h) = (self.meta.width, self.meta.height);
        write_gray_png(&dir.join("height.png"), w, h, &self.height)?;
        write_gray_png(&dir.join("water.png"), w, h, &self.water)?;
        write_gray_png(&dir.join("materials.png"), w, h, &self.materials)?;
        write_gray_png(&dir.join("biomes.png"), w, h, &self.biomes)?;
        let trees = dir.join("trees.png");
        if self.trees.iter().any(|&v| v != 0) {
            write_gray_png(&trees, w, h, &self.trees)?;
        } else if trees.is_file() {
            // A cleared tree layer must not leave the previous painting behind.
            let _ = fs::remove_file(&trees);
        }
        self.write_textures(dir)?;
        // Keep the height summary honest after the script moved things around.
        let (mut lo, mut hi) = (i32::MAX, i32::MIN);
        for &v in &self.height {
            let y = v as i32 - self.meta.hoff;
            lo = lo.min(y);
            hi = hi.max(y);
        }
        if lo <= hi {
            self.meta.hmin = lo;
            self.meta.hmax = hi;
        }
        let mut value =
            serde_json::to_value(&self.meta).map_err(|e| format!("scene: meta: {e}"))?;
        // Unknown fields the exporter understands are kept verbatim.
        if let (Some(obj), Some(extra)) = (value.as_object_mut(), self.meta.extra.as_object()) {
            for (k, v) in extra {
                obj.entry(k.clone()).or_insert_with(|| v.clone());
            }
        }
        let text = serde_json::to_string_pretty(&value).map_err(|e| format!("scene: meta: {e}"))?;
        fs::write(dir.join("meta.json"), text)
            .map_err(|e| format!("scene: cannot write meta.json: {e}"))?;
        self.dir = Some(dir.to_path_buf());
        Ok(())
    }

    /// Keep the scene self-contained for custom block textures: a texture with no usable PNG
    /// gets a solid 16x16 PNG from its colour, and a PNG stored elsewhere is copied into
    /// `textures/`. Both end up referenced relative to the scene folder.
    fn write_textures(&mut self, dir: &Path) -> Result<(), String> {
        if self.meta.textures.is_empty() {
            return Ok(());
        }
        let tex_dir = dir.join("textures");
        fs::create_dir_all(&tex_dir)
            .map_err(|e| format!("scene: cannot create {}: {e}", tex_dir.display()))?;
        for tex in &mut self.meta.textures {
            let name = tex.name.trim();
            if name.is_empty() {
                continue;
            }
            let rel = format!("textures/{}.png", texture_slug(name));
            let target = dir.join(&rel);
            if let Some(src) = texture_source(dir, &tex.file) {
                if src.is_file() {
                    if src != target {
                        fs::copy(&src, &target).map_err(|e| {
                            format!(
                                "scene: cannot copy texture {} to {}: {e}",
                                src.display(),
                                target.display()
                            )
                        })?;
                        tex.file = rel;
                    }
                    continue;
                }
            }
            let mut pixels = Vec::with_capacity(16 * 16 * 4);
            for _ in 0..16 * 16 {
                pixels.extend_from_slice(&[tex.color[0], tex.color[1], tex.color[2], 255]);
            }
            write_rgba_png(&target, 16, 16, &pixels)?;
            tex.file = rel;
        }
        Ok(())
    }

    #[inline]
    pub fn index(&self, x: i32, z: i32) -> usize {
        z as usize * self.meta.width as usize + x as usize
    }

    #[inline]
    pub fn in_bounds(&self, x: i32, z: i32) -> bool {
        x >= 0 && z >= 0 && x < self.meta.width as i32 && z < self.meta.height as i32
    }

    /// The world height at a column (`height.png` minus `hoff`).
    #[inline]
    pub fn world_height(&self, x: i32, z: i32) -> i32 {
        self.height[self.index(x, z)] as i32 - self.meta.hoff
    }

    /// Resolve a material by name: a material name (`SAND`, `grass`) or a top block
    /// (`minecraft:sand`). Returns the `materials.png` index.
    pub fn material_index(&self, name: &str) -> Result<u8, String> {
        let want = norm(name);
        if want.is_empty() {
            return Err("scene: empty material name".into());
        }
        for i in 0..=u8::MAX {
            let Some(m) = self.palette.material(i) else {
                break;
            };
            if norm(&m.name) == want || same_block(self.palette.name(m.top), &want) {
                return Ok(i);
            }
        }
        Err(format!(
            "scene: unknown material {name:?} (known: {})",
            self.material_names()
        ))
    }

    /// Every material name the palette offers, in `materials.png` index order.
    pub fn material_names(&self) -> String {
        let mut names = Vec::new();
        for i in 0..=u8::MAX {
            match self.palette.material(i) {
                Some(m) => names.push(m.name.clone()),
                None => break,
            }
        }
        names.join(", ")
    }

    /// Resolve a biome by key/name, or by index when the argument is a number.
    pub fn biome_index(&self, name: &str) -> Result<u8, String> {
        if let Ok(i) = name.parse::<u8>() {
            return Ok(i.min(self.meta.biomes.len().saturating_sub(1) as u8));
        }
        let want = norm(name);
        for (i, b) in self.meta.biomes.iter().enumerate() {
            if norm(&b.key) == want || norm(&b.name) == want {
                return Ok(i as u8);
            }
        }
        let known = self
            .meta
            .biomes
            .iter()
            .map(|b| b.key.clone())
            .collect::<Vec<_>>()
            .join(", ");
        Err(format!("scene: unknown biome {name:?} (known: {known})"))
    }
}

/// Lowercase, strip a namespace, and treat spaces, dashes and underscores alike.
pub fn norm(s: &str) -> String {
    s.trim()
        .trim_start_matches("minecraft:")
        .to_ascii_lowercase()
        .replace([' ', '-'], "_")
}

/// Where an existing texture file lives: absolute paths as-is, else relative to the scene dir.
fn texture_source(dir: &Path, file: &str) -> Option<PathBuf> {
    let file = file.trim();
    if file.is_empty() {
        return None;
    }
    let p = Path::new(file);
    Some(if p.is_absolute() {
        p.to_path_buf()
    } else {
        dir.join(p)
    })
}

/// File stem for a texture name: lowercase ASCII letters, digits, underscores and dashes only.
fn texture_slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().to_ascii_lowercase().chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            out.push(ch);
        } else if !out.ends_with('_') {
            out.push('_');
        }
    }
    let out = out.trim_matches('_').to_string();
    if out.is_empty() {
        "texture".into()
    } else {
        out
    }
}

/// Block names differ by an optional `_block` suffix (`sand` / `sand_block`, `snow` / `snow_block`).
fn same_block(block: &str, want: &str) -> bool {
    let strip = |s: &str| norm(s).trim_end_matches("_block").to_string();
    strip(block) == strip(want)
}

#[inline]
pub fn clamp_u8(v: i32) -> u8 {
    v.clamp(0, 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_scene_encodes_the_offset() {
        let s = Scene::new("t", "T", 4, 3, 64, 70).unwrap();
        assert_eq!(s.height.len(), 12);
        assert_eq!(s.world_height(2, 1), 70);
        assert_eq!(s.height[0], 134);
    }

    #[test]
    fn materials_resolve_by_name_and_block() {
        let s = Scene::new("t", "T", 2, 2, 64, 64).unwrap();
        let sand = s.material_index("sand").unwrap();
        assert_eq!(s.palette.material(sand).unwrap().name, "SAND");
        assert_eq!(s.material_index("minecraft:sand_block").unwrap(), sand);
        assert!(s.material_index("unobtainium").is_err());
    }

    #[test]
    fn oversized_scenes_are_rejected() {
        assert!(Scene::new("t", "T", MAX_SIDE + 1, 4, 64, 64).is_err());
    }
}
