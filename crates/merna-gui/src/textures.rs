//! Minecraft resource-pack textures for the 3D preview.
//!
//! A pack is a folder or a `.zip` (the usual resource-pack format) holding
//! `assets/minecraft/textures/block/*.png`. We decode every block texture once, average its colour
//! and pack the images into one atlas; the model viewer then samples the atlas with per-face UVs,
//! so a build is drawn with the pack's real textures instead of flat colours.
//!
//! Block states are mapped to textures heuristically ([`TexturePack::face`]): logs get a `_top`
//! texture on their top face, stairs/slabs/walls fall back to their base material, grass uses
//! `grass_block_top` on top and `grass_block_side` on the sides. Anything the pack does not contain
//! falls back to the flat colour from [`crate::world::block_color`], so a partial pack still works.

use egui::{Color32, ColorImage, Pos2, Rect};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Which texture a voxel face uses.
#[derive(Clone, Copy)]
pub struct FaceTex {
    /// Atlas slot for the top/bottom faces (`u32::MAX` = draw flat).
    pub top: u32,
    /// Atlas slot for the four side faces.
    pub side: u32,
    /// Flat colour to use when the pack has no texture for the block.
    pub avg: [u8; 3],
}

impl FaceTex {
    /// Atlas slot for a face whose outward normal is `normal` (`up` if `normal.y != 0`).
    pub fn slot(&self, up: bool) -> Option<u32> {
        let s = if up { self.top } else { self.side };
        (s != u32::MAX).then_some(s)
    }
}

/// A loaded resource pack: an atlas plus the block-name → face cache.
pub struct TexturePack {
    pub name: String,
    /// Tiles per atlas row.
    pub per_row: usize,
    /// The packed atlas (RGBA).
    pub atlas: ColorImage,
    /// Texture name (file stem, no `minecraft:`) → atlas slot.
    by_name: HashMap<String, u32>,
    /// Average colour of each slot (flat fallback).
    avg_by_slot: Vec<[u8; 3]>,
    /// Cached block → face mapping (strategies are tried once per block name).
    cache: RefCell<HashMap<String, FaceTex>>,
}

impl TexturePack {
    /// Normalised atlas rectangle for one slot, inset by a hair so nearest sampling cannot bleed
    /// a neighbouring tile into the edge.
    pub fn tile_rect(&self, slot: u32) -> Rect {
        let per = self.per_row.max(1) as f32;
        let (cx, cy) = (
            (slot as usize % self.per_row),
            (slot as usize / self.per_row),
        );
        let inset = 0.02 / per;
        let x0 = cx as f32 / per + inset;
        let x1 = (cx + 1) as f32 / per - inset;
        let y0 = cy as f32 / per + inset;
        let y1 = (cy + 1) as f32 / per - inset;
        Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
    }

    /// Resolve a block state name (e.g. `minecraft:oak_stairs[facing=north]`) to its textures.
    pub fn face(&self, name: &str) -> FaceTex {
        if let Some(f) = self.cache.borrow().get(name) {
            return *f;
        }
        let f = self.compute_face(name);
        self.cache.borrow_mut().insert(name.to_string(), f);
        f
    }

    fn compute_face(&self, name: &str) -> FaceTex {
        let base = base_name(name);
        let flat = |c: [f32; 3]| FaceTex {
            top: u32::MAX,
            side: u32::MAX,
            avg: [
                (c[0] * 255.0) as u8,
                (c[1] * 255.0) as u8,
                (c[2] * 255.0) as u8,
            ],
        };
        // The explicit (side, top) texture pair, best first.
        for (side_tex, top_tex) in texture_candidates(&base) {
            let side = self.by_name.get(&side_tex).copied();
            let top = self.by_name.get(&top_tex).copied().or(side);
            if let Some(side) = side {
                let avg = self
                    .avg_by_slot
                    .get(side as usize)
                    .copied()
                    .unwrap_or([150, 150, 150]);
                return FaceTex {
                    top: top.unwrap_or(side),
                    side,
                    avg,
                };
            }
        }
        flat(crate::world::block_color(&base))
    }
}

/// Strip `minecraft:` and any block-state properties.
fn base_name(name: &str) -> String {
    name.split('[')
        .next()
        .unwrap_or(name)
        .trim()
        .trim_start_matches("minecraft:")
        .to_ascii_lowercase()
}

/// Ordered `(side, top)` texture-name pairs to try for a block. The first side texture present in
/// the pack wins; the top falls back to the side when absent.
fn texture_candidates(base: &str) -> Vec<(String, String)> {
    // Blocks whose top and side need different textures.
    let grass: &[(&str, &str, &str)] = &[
        ("grass_block", "grass_block_side", "grass_block_top"),
        ("podzol", "podzol_side", "podzol_top"),
        ("mycelium", "mycelium_side", "mycelium_top"),
        ("dirt_path", "dirt_path_side", "dirt_path_top"),
        ("grass_path", "dirt_path_side", "dirt_path_top"),
        ("farmland", "dirt", "farmland"),
        ("crimson_nylium", "crimson_nylium_side", "crimson_nylium"),
        ("warped_nylium", "warped_nylium_side", "warped_nylium"),
    ];
    for &(block, side, top) in grass {
        if base == block {
            return vec![(side.to_string(), top.to_string())];
        }
    }
    // Logs / woods / stems: `_top` on the top face.
    for suffix in ["_log", "_wood", "_stem", "_hyphae"] {
        if base.ends_with(suffix) {
            let (s, t) = if suffix == "_wood" || suffix == "_hyphae" {
                (base.to_string(), base.to_string())
            } else {
                (base.to_string(), format!("{base}_top"))
            };
            return vec![(s, t)];
        }
    }
    // Shape blocks: try to fall back to the base material's texture.
    let mut out: Vec<(String, String)> = vec![(base.to_string(), base.to_string())];
    const SHAPES: &[&str] = &[
        "_stairs",
        "_slab",
        "_wall",
        "_fence_gate",
        "_fence",
        "_trapdoor",
        "_door",
        "_button",
        "_pressure_plate",
        "_sign",
        "_banner",
        "_carpet",
        "_pane",
        "_bars",
    ];
    for &shape in SHAPES {
        if let Some(stem) = base.strip_suffix(shape) {
            let stem = stem.to_string();
            let wood = matches!(
                stem.as_str(),
                "oak"
                    | "spruce"
                    | "birch"
                    | "jungle"
                    | "acacia"
                    | "dark_oak"
                    | "mangrove"
                    | "cherry"
                    | "bamboo"
                    | "crimson"
                    | "warped"
            );
            let mut push = |s: String| {
                let t = s.clone();
                let pair = (s, t);
                if !out.contains(&pair) {
                    out.push(pair);
                }
            };
            // Trapdoors, doors, signs and banners have their own texture.
            if shape == "_trapdoor" || shape == "_door" || shape == "_sign" || shape == "_banner" {
                push(base.to_string());
            }
            push(stem.clone());
            if stem.contains("brick") {
                push(format!("{stem}s"));
            }
            if wood {
                push(format!("{stem}_planks"));
            }
            break;
        }
    }
    out
}

/// Load a resource pack from a folder or a `.zip`.
pub fn load_pack(path: &Path) -> Result<TexturePack, String> {
    let name = path
        .file_stem()
        .or_else(|| path.file_name())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "resource pack".into());

    // texture-name (file stem) -> PNG bytes
    let mut files: HashMap<String, Vec<u8>> = HashMap::new();
    let is_zip = path
        .extension()
        .map(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("jar"))
        .unwrap_or(false);
    if is_zip {
        let f = std::fs::File::open(path)
            .map_err(|e| format!("pack: cannot open {}: {e}", path.display()))?;
        let mut zip = zip::ZipArchive::new(f)
            .map_err(|e| format!("pack: {} is not a readable zip: {e}", path.display()))?;
        for i in 0..zip.len() {
            let mut entry = match zip.by_index(i) {
                Ok(e) => e,
                Err(_) => continue,
            };
            let entry_name = entry.name().to_string();
            if let Some(stem) = block_texture_stem(&entry_name) {
                let mut bytes = Vec::new();
                if entry.read_to_end(&mut bytes).is_ok() {
                    files.insert(stem, bytes);
                }
            }
        }
    } else {
        let dir = find_block_dir(path)
            .ok_or_else(|| format!("pack: no textures/block folder under {}", path.display()))?;
        let rd = std::fs::read_dir(&dir)
            .map_err(|e| format!("pack: cannot read {}: {e}", dir.display()))?;
        for entry in rd.flatten() {
            let p = entry.path();
            if p.extension()
                .map(|e| e.eq_ignore_ascii_case("png"))
                .unwrap_or(false)
            {
                if let (Some(stem), Ok(bytes)) = (
                    p.file_stem().map(|s| s.to_string_lossy().to_string()),
                    std::fs::read(&p),
                ) {
                    files.insert(stem.to_ascii_lowercase(), bytes);
                }
            }
        }
    }
    if files.is_empty() {
        return Err(format!(
            "pack: no block textures found in {}",
            path.display()
        ));
    }

    // Decode every PNG, note its pixel size, and keep the RGBA buffer.
    let mut decoded: Vec<(String, usize, usize, Vec<u8>)> = Vec::new();
    let mut max_dim = 16usize;
    for (stem, bytes) in files {
        if let Some((w, h, rgba)) = decode_png_rgba(&bytes) {
            // Size tiles from the frame width, so an animated vertical strip (e.g. water,
            // 16x512) does not blow the atlas up to 64 px tiles.
            max_dim = max_dim.max(w.min(64));
            decoded.push((stem, w, h, rgba));
        }
    }
    if decoded.is_empty() {
        return Err("pack: none of the block textures could be decoded".into());
    }
    let tile = max_dim.clamp(16, 64);
    let per_row = (decoded.len() as f64).sqrt().ceil() as usize;
    let atlas_side = (per_row * tile).max(tile);
    let mut atlas = vec![0u8; atlas_side * atlas_side * 4];

    // Slot order is arbitrary but stable within a load.
    decoded.sort_by(|a, b| a.0.cmp(&b.0));
    let mut by_name = HashMap::new();
    let mut avg_by_slot = Vec::with_capacity(decoded.len());
    for (slot, (stem, w, h, rgba)) in decoded.iter().enumerate() {
        let (w, h) = (*w, *h);
        let (cx, cy) = (slot % per_row, slot / per_row);
        let ox = cx * tile;
        let oy = cy * tile;
        let mut sum = [0u64; 3];
        let mut n = 0u64;
        for ty in 0..tile {
            let sy = ((ty * h) / tile).min(h.saturating_sub(1));
            for tx in 0..tile {
                let sx = ((tx * w) / tile).min(w.saturating_sub(1));
                // Animated textures are a vertical strip; the top square is frame 0.
                let sy = if h > w && h % w == 0 { sy % w } else { sy };
                let si = (sy * w + sx) * 4;
                let px = [rgba[si], rgba[si + 1], rgba[si + 2], rgba[si + 3]];
                let oi = ((oy + ty) * atlas_side + (ox + tx)) * 4;
                atlas[oi..oi + 4].copy_from_slice(&px);
                if px[3] > 8 {
                    sum[0] += px[0] as u64;
                    sum[1] += px[1] as u64;
                    sum[2] += px[2] as u64;
                    n += 1;
                }
            }
        }
        let avg = if n > 0 {
            [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
        } else {
            [140, 140, 140]
        };
        by_name.insert(stem.clone(), slot as u32);
        avg_by_slot.push(avg);
    }

    let image = ColorImage::from_rgba_unmultiplied([atlas_side, atlas_side], &atlas);
    Ok(TexturePack {
        name,
        per_row,
        atlas: image,
        by_name,
        avg_by_slot,
        cache: RefCell::new(HashMap::new()),
    })
}

/// Load the user's vanilla Minecraft block textures from the newest installed client jar.
///
/// Looks for `%APPDATA%\.minecraft` (Windows), `~/.minecraft` (Linux) or
/// `~/Library/Application Support/minecraft` (macOS), then opens the newest release version jar
/// whose `assets/minecraft/textures/block` folder has PNGs. Returns a pack named
/// `vanilla <version>` so the UI can show where the textures came from.
pub fn load_vanilla() -> Result<TexturePack, String> {
    let root = minecraft_dir()
        .ok_or_else(|| "no Minecraft folder found; load a resource pack instead".to_string())?;
    load_vanilla_from(&root)
}

/// `load_vanilla` against an explicit Minecraft folder (also used by the tests).
pub fn load_vanilla_from(root: &Path) -> Result<TexturePack, String> {
    let jars = vanilla_jars(root);
    if jars.is_empty() {
        return Err("no release Minecraft version jars found; load a resource pack instead".into());
    }
    let mut last = String::new();
    for jar in jars {
        if !jar_has_block_textures(&jar) {
            continue;
        }
        match load_pack(&jar) {
            Ok(mut pack) => {
                pack.name = format!("vanilla {}", pack.name);
                return Ok(pack);
            }
            Err(e) => last = e,
        }
    }
    if last.is_empty() {
        Err("no Minecraft client jar with vanilla block textures found".into())
    } else {
        Err(last)
    }
}

/// The platform Minecraft folder, if it exists.
fn minecraft_dir() -> Option<PathBuf> {
    let candidates = [
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join(".minecraft")),
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".minecraft")),
        std::env::var_os("USERPROFILE").map(|p| PathBuf::from(p).join(".minecraft")),
        std::env::var_os("HOME")
            .map(|p| PathBuf::from(p).join("Library/Application Support/minecraft")),
    ];
    candidates.into_iter().flatten().find(|p| p.is_dir())
}

/// Release version jars under `<root>/versions`, newest first. Snapshots and modded loaders are
/// skipped, since their jars are not plain vanilla.
fn vanilla_jars(root: &Path) -> Vec<PathBuf> {
    let Ok(rd) = std::fs::read_dir(root.join("versions")) else {
        return Vec::new();
    };
    let mut found: Vec<((u32, u32, u32), PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        let lower = name.to_ascii_lowercase();
        if [
            "snapshot",
            "pre",
            "rc",
            "forge",
            "fabric",
            "quilt",
            "optifine",
            "liteloader",
            "neoforge",
        ]
        .iter()
        .any(|k| lower.contains(k))
        {
            continue;
        }
        let Some(key) = version_key(&name) else {
            continue;
        };
        let jar = entry.path().join(format!("{name}.jar"));
        if jar.is_file() {
            found.push((key, jar));
        }
    }
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, jar)| jar).collect()
}

/// `1.21.11` -> `(1, 21, 11)`, `26.3` -> `(26, 3, 0)`; `None` for a non-numeric name.
fn version_key(name: &str) -> Option<(u32, u32, u32)> {
    let mut parts = name.split('.').map(|p| p.parse::<u32>().ok());
    let a = parts.next()??;
    let b = parts.next().unwrap_or(Some(0))?;
    let c = parts.next().unwrap_or(Some(0))?;
    Some((a, b, c))
}

/// True if the jar has at least one `textures/block/*.png` entry.
fn jar_has_block_textures(path: &Path) -> bool {
    let Ok(f) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(mut zip) = zip::ZipArchive::new(f) else {
        return false;
    };
    (0..zip.len()).any(|i| {
        zip.by_index(i)
            .map(|e| block_texture_stem(e.name()).is_some())
            .unwrap_or(false)
    })
}

/// `assets/minecraft/textures/block/oak_planks.png` → `oak_planks`, for zip entries.
fn block_texture_stem(name: &str) -> Option<String> {
    let lower = name.replace('\\', "/").to_ascii_lowercase();
    if !lower.ends_with(".png") || !lower.contains("/textures/block/") {
        return None;
    }
    let file = lower.rsplit('/').next()?;
    Some(file.trim_end_matches(".png").to_string())
}

/// Locate the `textures/block` folder inside a pack directory (handles `assets/minecraft/...` too).
fn find_block_dir(path: &Path) -> Option<std::path::PathBuf> {
    for rel in [
        "assets/minecraft/textures/block",
        "textures/block",
        "assets/minecraft/textures/blocks",
        "textures/blocks",
    ] {
        let d = path.join(rel);
        if d.is_dir() {
            return Some(d);
        }
    }
    // A folder that directly holds PNGs is treated as a block-texture folder.
    if path.is_dir()
        && std::fs::read_dir(path)
            .map(|mut it| {
                it.any(|e| {
                    e.map(|e| {
                        e.path()
                            .extension()
                            .map(|x| x.eq_ignore_ascii_case("png"))
                            .unwrap_or(false)
                    })
                    .unwrap_or(false)
                })
            })
            .unwrap_or(false)
    {
        return Some(path.to_path_buf());
    }
    None
}

/// Decode a PNG to RGBA8, returning `(w, h, pixels)`.
fn decode_png_rgba(bytes: &[u8]) -> Option<(usize, usize, Vec<u8>)> {
    let mut dec = png::Decoder::new(std::io::Cursor::new(bytes));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let (w, h) = (info.width as usize, info.height as usize);
    let src = &buf[..info.buffer_size()];
    let mut out = vec![255u8; w * h * 4];
    match info.color_type {
        png::ColorType::Rgba => {
            for i in 0..w * h * 4 {
                if let Some(&v) = src.get(i) {
                    out[i] = v;
                }
            }
        }
        png::ColorType::Rgb => {
            for i in 0..w * h {
                out[i * 4] = src[i * 3];
                out[i * 4 + 1] = src[i * 3 + 1];
                out[i * 4 + 2] = src[i * 3 + 2];
            }
        }
        png::ColorType::Grayscale => {
            for i in 0..w * h {
                let g = src[i];
                out[i * 4] = g;
                out[i * 4 + 1] = g;
                out[i * 4 + 2] = g;
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for i in 0..w * h {
                let g = src[i * 2];
                out[i * 4] = g;
                out[i * 4 + 1] = g;
                out[i * 4 + 2] = g;
                out[i * 4 + 3] = src[i * 2 + 1];
            }
        }
        png::ColorType::Indexed => return None,
    }
    Some((w, h, out))
}

/// Colour of a `FaceTex` for a normal, as a flat fallback when the pack has no texture.
pub fn flat_color(f: &FaceTex, shade: f32) -> Color32 {
    let c = |v: u8| (v as f32 * shade).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(c(f.avg[0]), c(f.avg[1]), c(f.avg[2]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn png_bytes(rgba: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 16, 16);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            let mut data = Vec::with_capacity(16 * 16 * 4);
            for _ in 0..16 * 16 {
                data.extend_from_slice(&rgba);
            }
            w.write_image_data(&data).unwrap();
        }
        out
    }

    #[test]
    fn heuristics_pick_the_right_faces() {
        let log = texture_candidates("oak_log");
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("oak_log", "oak_log_top")
        );
        let grass = texture_candidates("grass_block");
        assert_eq!(
            (grass[0].0.as_str(), grass[0].1.as_str()),
            ("grass_block_side", "grass_block_top")
        );
        // Stairs fall back to the base material's planks.
        assert!(texture_candidates("oak_stairs")
            .iter()
            .any(|(s, _)| s == "oak_planks"));
        assert_eq!(
            base_name("minecraft:oak_stairs[facing=north]"),
            "oak_stairs"
        );
    }

    #[test]
    fn loads_a_pack_folder_and_resolves_blocks() {
        let dir = std::env::temp_dir().join(format!("merna_pack_{}", std::process::id()));
        let block = dir.join("assets/minecraft/textures/block");
        std::fs::create_dir_all(&block).unwrap();
        std::fs::write(block.join("oak_planks.png"), png_bytes([200, 150, 90, 255])).unwrap();
        std::fs::write(block.join("oak_log.png"), png_bytes([110, 80, 50, 255])).unwrap();
        std::fs::write(
            block.join("oak_log_top.png"),
            png_bytes([160, 130, 80, 255]),
        )
        .unwrap();

        let pack = load_pack(&dir).unwrap();
        let planks = pack.face("minecraft:oak_planks");
        assert_ne!(planks.side, u32::MAX);
        assert_eq!(planks.avg, [200, 150, 90]);
        // Logs get a distinct top texture.
        let log = pack.face("minecraft:oak_log");
        assert_ne!(log.top, log.side);
        assert_eq!(log.top, pack.face("minecraft:oak_log_top").side);
        let rect = pack.tile_rect(log.side);
        assert!(rect.min.x >= 0.0 && rect.max.x <= 1.0);
        // Unknown blocks fall back to a flat colour, never a missing slot.
        assert_eq!(pack.face("minecraft:bedrock").side, u32::MAX);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn loads_a_pack_zip() {
        let path = std::env::temp_dir().join(format!("merna_pack_{}.zip", std::process::id()));
        let f = std::fs::File::create(&path).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("assets/minecraft/textures/block/stone.png", opts)
            .unwrap();
        zw.write_all(&png_bytes([120, 120, 120, 255])).unwrap();
        zw.finish().unwrap();

        let pack = load_pack(&path).unwrap();
        let stone = pack.face("minecraft:stone");
        assert_ne!(stone.side, u32::MAX);
        assert_eq!(stone.avg, [120, 120, 120]);
        let _ = std::fs::remove_file(&path);
    }

    fn version_jar(root: &Path, version: &str, rgba: [u8; 4]) {
        let dir = root.join("versions").join(version);
        std::fs::create_dir_all(&dir).unwrap();
        let f = std::fs::File::create(dir.join(format!("{version}.jar"))).unwrap();
        let mut zw = zip::ZipWriter::new(f);
        let opts = zip::write::SimpleFileOptions::default();
        zw.start_file("assets/minecraft/textures/block/stone.png", opts)
            .unwrap();
        zw.write_all(&png_bytes(rgba)).unwrap();
        zw.finish().unwrap();
    }

    #[test]
    fn versions_sort_numerically_and_skip_snapshots() {
        assert!(version_key("26.3") > version_key("1.21.11"));
        assert!(version_key("1.21.11") > version_key("1.21.5"));
        assert_eq!(version_key("1.7.10"), Some((1, 7, 10)));
        assert_eq!(version_key("snapshot"), None);
    }

    #[test]
    fn loads_vanilla_from_the_newest_release_jar() {
        let root = std::env::temp_dir().join(format!("merna_mc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        version_jar(&root, "1.20.1", [10, 20, 30, 255]);
        version_jar(&root, "1.21.11", [200, 120, 60, 255]);
        // A newer snapshot must be ignored even though it sorts higher.
        version_jar(&root, "26.4-snapshot-10", [1, 2, 3, 255]);

        let pack = load_vanilla_from(&root).unwrap();
        assert_eq!(pack.name, "vanilla 1.21.11");
        assert_eq!(pack.face("minecraft:stone").avg, [200, 120, 60]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
