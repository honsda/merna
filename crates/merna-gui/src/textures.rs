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
    /// The packed atlas (RGBA), with the default plains tint baked into greyscale tiles.
    pub atlas: ColorImage,
    /// The same atlas with untinted (raw) pixels, for runtime biome tinting in the viewport.
    pub atlas_raw: ColorImage,
    /// Per-slot runtime tint colour for greyscale-tintable tiles (grass, leaves, water);
    /// `None` for tiles vanilla leaves untinted.
    pub tint_by_slot: Vec<Option<[u8; 3]>>,
    /// Normalised rectangle of the atlas's reserved pure-white tile. Flat-coloured quads sample
    /// it so they can share one depth-sorted mesh with the textured terrain.
    white: Rect,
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
        slot_rect(self.per_row, slot)
    }

    /// The atlas rectangle of the reserved pure-white tile (white, opaque, at every corner).
    pub fn white_rect(&self) -> Rect {
        self.white
    }

    /// Like [`tile_rect`], but for a sub-rectangle of one tile given in `0..1` tile space. Used by
    /// blocks whose texture packs several parts into one image (the lantern's body, cap and hook).
    pub fn tile_sub_rect(&self, slot: u32, uv: [f32; 4]) -> Rect {
        let per = self.per_row.max(1) as f32;
        let tile = 1.0 / per;
        let (cx, cy) = (
            (slot as usize % self.per_row) as f32,
            (slot as usize / self.per_row) as f32,
        );
        let inset = 0.02 / per;
        let x0 = cx * tile;
        let y0 = cy * tile;
        Rect::from_min_max(
            Pos2::new(x0 + uv[0] * tile + inset, y0 + uv[1] * tile + inset),
            Pos2::new(x0 + uv[2] * tile - inset, y0 + uv[3] * tile - inset),
        )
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

/// Ordered `(side, top)` texture-name pairs to try for a block. The first pair whose side texture
/// is present in the pack wins; the top falls back to the side when the top texture is absent.
fn texture_candidates(base: &str) -> Vec<(String, String)> {
    // Blocks whose top and side need different textures (grass-like tops, pillars, oriented
    // blocks). Minecraft has no single texture for these, so spell the pair out.
    const SPECIAL: &[(&str, &str, &str)] = &[
        ("grass_block", "grass_block_side", "grass_block_top"),
        ("podzol", "podzol_side", "podzol_top"),
        ("mycelium", "mycelium_side", "mycelium_top"),
        ("dirt_path", "dirt_path_side", "dirt_path_top"),
        ("farmland", "dirt", "farmland"),
        ("crimson_nylium", "crimson_nylium_side", "crimson_nylium"),
        ("warped_nylium", "warped_nylium_side", "warped_nylium"),
        ("quartz_block", "quartz_block_side", "quartz_block_top"),
        ("quartz_pillar", "quartz_pillar_side", "quartz_pillar_top"),
        (
            "chiseled_quartz_block",
            "chiseled_quartz_block",
            "chiseled_quartz_block_top",
        ),
        (
            "smooth_quartz",
            "quartz_block_bottom",
            "quartz_block_bottom",
        ),
        ("moss_carpet", "moss_block", "moss_block"),
        ("water", "water_still", "water_still"),
        ("lava", "lava_still", "lava_still"),
        ("purpur_pillar", "purpur_pillar", "purpur_pillar_top"),
        ("bone_block", "bone_block_side", "bone_block_top"),
        ("basalt", "basalt_side", "basalt_top"),
        ("hay_block", "hay_block_side", "hay_block_top"),
        (
            "muddy_mangrove_roots",
            "muddy_mangrove_roots_side",
            "muddy_mangrove_roots_top",
        ),
        ("azalea", "azalea_side", "azalea_top"),
        (
            "flowering_azalea",
            "flowering_azalea_side",
            "flowering_azalea_top",
        ),
        ("tall_grass", "tall_grass_top", "tall_grass_top"),
        ("large_fern", "large_fern_top", "large_fern_top"),
        ("iron_chain", "chain", "chain"),
        ("wall_torch", "torch", "torch"),
        ("soul_wall_torch", "soul_torch", "soul_torch"),
        ("redstone_wall_torch", "redstone_torch", "redstone_torch"),
    ];
    for &(block, side, top) in SPECIAL {
        if base == block {
            return vec![(side.to_string(), top.to_string())];
        }
    }
    // Logs / woods / stems: the `_top` texture goes on the top face.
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
    // Shape blocks: fall back to the base material's texture.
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
        let Some(stem) = base.strip_suffix(shape) else {
            continue;
        };
        // `smooth_quartz` shapes use the plain quartz bottom texture.
        let stem = if stem == "smooth_quartz" {
            "quartz_block_bottom"
        } else {
            stem
        };
        let mut out: Vec<(String, String)> = Vec::new();
        // Shapes with a texture of their own (glass panes, iron bars, trapdoors, doors, signs).
        if matches!(
            shape,
            "_trapdoor" | "_door" | "_sign" | "_banner" | "_pane" | "_bars" | "_carpet"
        ) {
            out.push((base.to_string(), base.to_string()));
        }
        // Carpets reuse the matching wool texture (there is no `white_carpet` texture).
        if shape == "_carpet" {
            out.push((format!("{stem}_wool"), format!("{stem}_wool")));
            return out;
        }
        // The material, best first: an exact name, a distinct top, a `_block` variant (quartz,
        // bone, hay, ...), plural brick/tile names, then planks for wood shapes.
        out.push((stem.to_string(), format!("{stem}_top")));
        out.push((stem.to_string(), stem.to_string()));
        out.push((format!("{stem}_block_side"), format!("{stem}_block_top")));
        out.push((format!("{stem}_block"), format!("{stem}_block")));
        if stem.ends_with("brick") || stem.ends_with("tile") {
            out.push((format!("{stem}s"), format!("{stem}s")));
        }
        if is_wood(stem) {
            out.push((format!("{stem}_planks"), format!("{stem}_planks")));
        }
        return out;
    }
    vec![(base.to_string(), base.to_string())]
}

/// True for the wood species whose shapes name their planks `<stem>_planks`.
fn is_wood(stem: &str) -> bool {
    matches!(
        stem,
        "oak"
            | "spruce"
            | "birch"
            | "jungle"
            | "acacia"
            | "dark_oak"
            | "mangrove"
            | "cherry"
            | "pale_oak"
            | "bamboo"
            | "crimson"
            | "warped"
    )
}

/// The default vanilla tint baked into a greyscale block texture (the plains-biome grass, foliage
/// and water colours). Minecraft multiplies these at runtime; we bake them into the atlas so the
/// preview looks right. `None` for textures vanilla leaves untinted.
fn tint_for(stem: &str) -> Option<[u8; 3]> {
    const GRASS: [u8; 3] = [0x91, 0xBD, 0x59];
    const FOLIAGE: [u8; 3] = [0x77, 0xAB, 0x2F];
    const SPRUCE: [u8; 3] = [0x61, 0x99, 0x61];
    const BIRCH: [u8; 3] = [0x80, 0xA7, 0x55];
    const WATER: [u8; 3] = [0x3F, 0x76, 0xE4];
    Some(match stem {
        "grass_block_top" | "short_grass" | "tall_grass_top" | "tall_grass_bottom" | "fern"
        | "large_fern_top" | "large_fern_bottom" | "lily_pad" => GRASS,
        "spruce_leaves" => SPRUCE,
        "birch_leaves" => BIRCH,
        "oak_leaves" | "jungle_leaves" | "acacia_leaves" | "dark_oak_leaves"
        | "mangrove_leaves" | "vine" => FOLIAGE,
        "water_still" | "water_flow" => WATER,
        _ => return None,
    })
}

/// True when a colour is (nearly) greyscale, so a vanilla tint should be applied to it.
fn greyscale(c: [u8; 3]) -> bool {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    mx - mn <= 12
}

/// Average RGB over the opaque pixels of a texture's first frame.
fn frame_avg(rgba: &[u8], w: usize, h: usize) -> [u8; 3] {
    let frame_h = if h > w && h % w == 0 { w } else { h };
    let mut sum = [0u64; 3];
    let mut n = 0u64;
    for i in 0..w * frame_h {
        if rgba[i * 4 + 3] > 8 {
            sum[0] += rgba[i * 4] as u64;
            sum[1] += rgba[i * 4 + 1] as u64;
            sum[2] += rgba[i * 4 + 2] as u64;
            n += 1;
        }
    }
    if n == 0 {
        [140, 140, 140]
    } else {
        [(sum[0] / n) as u8, (sum[1] / n) as u8, (sum[2] / n) as u8]
    }
}

/// Load a resource pack from a folder or a `.zip`.
pub fn load_pack(path: &Path) -> Result<TexturePack, String> {
    let name = path
        .file_stem()
        .or_else(|| path.file_name())
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "resource pack".into());

    // texture-name (file stem) -> (is it the minecraft namespace, PNG bytes)
    let mut files: HashMap<String, (bool, Vec<u8>)> = HashMap::new();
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
                let is_mc = entry_name
                    .replace('\\', "/")
                    .to_ascii_lowercase()
                    .starts_with("assets/minecraft/");
                let mut bytes = Vec::new();
                if entry.read_to_end(&mut bytes).is_ok() {
                    // Prefer the minecraft namespace over any mod's same-named texture.
                    let keep = files
                        .get(&stem)
                        .map(|(prev_mc, _)| is_mc || !*prev_mc)
                        .unwrap_or(true);
                    if keep {
                        files.insert(stem, (is_mc, bytes));
                    }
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
                    files.insert(stem.to_ascii_lowercase(), (true, bytes));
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
    for (stem, (_is_mc, bytes)) in files {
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
    // One slot is reserved for a pure-white tile (flat-coloured quads sample it), so the atlas
    // always has a known-white texel whatever the pack contains.
    let white_slot = decoded.len();
    let per_row = ((decoded.len() + 1) as f64).sqrt().ceil() as usize;
    let atlas_side = (per_row * tile).max(tile);
    let mut atlas = vec![0u8; atlas_side * atlas_side * 4];
    let mut atlas_raw = vec![0u8; atlas_side * atlas_side * 4];

    // Slot order is arbitrary but stable within a load.
    decoded.sort_by(|a, b| a.0.cmp(&b.0));
    let mut by_name = HashMap::new();
    let mut avg_by_slot = Vec::with_capacity(decoded.len());
    let mut tint_by_slot = Vec::with_capacity(decoded.len());
    for (slot, (stem, w, h, rgba)) in decoded.iter().enumerate() {
        let (w, h) = (*w, *h);
        let (cx, cy) = (slot % per_row, slot / per_row);
        let ox = cx * tile;
        let oy = cy * tile;
        // Bake the vanilla tint into greyscale textures (leaves, grass, water) so the preview
        // matches the game instead of showing grey.
        let tint = tint_for(stem).filter(|_| greyscale(frame_avg(rgba, w, h)));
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
                atlas_raw[oi..oi + 4].copy_from_slice(&px);
                let px = match tint {
                    Some(t) => [
                        (px[0] as u16 * t[0] as u16 / 255) as u8,
                        (px[1] as u16 * t[1] as u16 / 255) as u8,
                        (px[2] as u16 * t[2] as u16 / 255) as u8,
                        px[3],
                    ],
                    None => px,
                };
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
        tint_by_slot.push(tint);
    }
    // Paint the reserved white tile in both atlases.
    let (wx, wy) = (white_slot % per_row, white_slot / per_row);
    for ty in 0..tile {
        for tx in 0..tile {
            let oi = ((wy * tile + ty) * atlas_side + wx * tile + tx) * 4;
            atlas[oi..oi + 4].copy_from_slice(&[255, 255, 255, 255]);
            atlas_raw[oi..oi + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }

    let image = ColorImage::from_rgba_unmultiplied([atlas_side, atlas_side], &atlas);
    let image_raw = ColorImage::from_rgba_unmultiplied([atlas_side, atlas_side], &atlas_raw);
    Ok(TexturePack {
        name,
        per_row,
        atlas: image,
        atlas_raw: image_raw,
        tint_by_slot,
        white: slot_rect(per_row, white_slot as u32),
        by_name,
        avg_by_slot,
        cache: RefCell::new(HashMap::new()),
    })
}

/// Normalised atlas rectangle for one slot, inset so nearest sampling cannot bleed a
/// neighbouring tile into the edge.
fn slot_rect(per_row: usize, slot: u32) -> Rect {
    let per = per_row.max(1) as f32;
    let (cx, cy) = (
        (slot as usize % per_row.max(1)),
        (slot as usize / per_row.max(1)),
    );
    let inset = 0.02 / per;
    let x0 = cx as f32 / per + inset;
    let x1 = (cx + 1) as f32 / per - inset;
    let y0 = cy as f32 / per + inset;
    let y1 = (cy + 1) as f32 / per - inset;
    Rect::from_min_max(Pos2::new(x0, y0), Pos2::new(x1, y1))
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
    fn heuristics_prefer_distinct_tops_and_shape_fallbacks() {
        // Sandstone-family shapes use `sandstone` on the sides and `sandstone_top` on top.
        let s = texture_candidates("sandstone_stairs");
        assert_eq!(
            (s[0].0.as_str(), s[0].1.as_str()),
            ("sandstone", "sandstone_top")
        );
        // Quartz shapes fall back to the `_block` textures.
        assert!(texture_candidates("quartz_stairs")
            .iter()
            .any(|(side, top)| side == "quartz_block_side" && top == "quartz_block_top"));
        // Carpets fall back to wool (there is no `white_carpet` texture).
        assert!(texture_candidates("white_carpet")
            .iter()
            .any(|(side, _)| side == "white_wool"));
        // Deepslate tile shapes fall back to `deepslate_tiles`.
        assert!(texture_candidates("deepslate_tile_stairs")
            .iter()
            .any(|(side, _)| side == "deepslate_tiles"));
        // Logs keep a distinct top.
        let log = texture_candidates("spruce_log");
        assert_eq!(
            (log[0].0.as_str(), log[0].1.as_str()),
            ("spruce_log", "spruce_log_top")
        );
    }

    #[test]
    fn greyscale_vanilla_textures_get_the_right_tint() {
        assert_eq!(tint_for("oak_leaves"), Some([0x77, 0xAB, 0x2F]));
        assert_eq!(tint_for("spruce_leaves"), Some([0x61, 0x99, 0x61]));
        assert_eq!(tint_for("water_still"), Some([0x3F, 0x76, 0xE4]));
        assert_eq!(tint_for("grass_block_top"), Some([0x91, 0xBD, 0x59]));
        assert_eq!(tint_for("stone"), None);
        assert!(greyscale([140, 140, 140]));
        assert!(!greyscale([148, 192, 101]));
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

    #[test]
    fn loads_a_pack_tints_greyscale_leaves_only() {
        let dir = std::env::temp_dir().join(format!("merna_tint_{}", std::process::id()));
        let block = dir.join("assets/minecraft/textures/block");
        std::fs::create_dir_all(&block).unwrap();
        // A greyscale leaves texture (like vanilla) must be tinted green.
        std::fs::write(
            block.join("oak_leaves.png"),
            png_bytes([144, 144, 144, 255]),
        )
        .unwrap();
        // An already-coloured leaves texture must be left alone.
        std::fs::write(
            block.join("spruce_leaves.png"),
            png_bytes([100, 160, 90, 255]),
        )
        .unwrap();

        let pack = load_pack(&dir).unwrap();
        let oak = pack.face("minecraft:oak_leaves").avg;
        assert!(
            oak[1] > oak[0] && oak[0] > oak[2],
            "greyscale leaves should be tinted: {oak:?}"
        );
        let spruce = pack.face("minecraft:spruce_leaves").avg;
        assert_eq!(spruce, [100, 160, 90], "coloured leaves must stay untinted");
        let _ = std::fs::remove_dir_all(&dir);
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
    fn raw_atlas_keeps_greyscale_for_runtime_tinting() {
        let dir = std::env::temp_dir().join(format!("merna_atlas_tint_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let block = dir.join("assets/minecraft/textures/block");
        std::fs::create_dir_all(&block).unwrap();
        // Greyscale grass: the baked atlas turns it vanilla plains green, but the raw atlas keeps
        // it grey so the editor can multiply it by any biome's grass colour at draw time.
        std::fs::write(
            block.join("grass_block_top.png"),
            png_bytes([140, 140, 140, 255]),
        )
        .unwrap();
        // A coloured texture must not be tinted at all.
        std::fs::write(block.join("stone.png"), png_bytes([120, 90, 60, 255])).unwrap();

        let pack = load_pack(&dir).unwrap();
        let read = |img: &ColorImage, slot: u32| {
            let tile = img.width() / pack.per_row;
            let (cx, cy) = (
                (slot as usize % pack.per_row),
                (slot as usize / pack.per_row),
            );
            let px = img.as_raw();
            let i = ((cy * tile) * img.width() + cx * tile) * 4;
            [px[i], px[i + 1], px[i + 2], px[i + 3]]
        };
        let slot = |name: &str| pack.by_name[name];

        let grass = slot("grass_block_top");
        let plains = [0x91, 0xBD, 0x59];
        assert_eq!(read(&pack.atlas_raw, grass), [140, 140, 140, 255]);
        assert_eq!(
            read(&pack.atlas, grass),
            [
                (140 * plains[0] as u16 / 255) as u8,
                (140 * plains[1] as u16 / 255) as u8,
                (140 * plains[2] as u16 / 255) as u8,
                255
            ]
        );
        assert_eq!(pack.tint_by_slot[grass as usize], Some(plains));

        let stone = slot("stone");
        assert_eq!(read(&pack.atlas_raw, stone), [120, 90, 60, 255]);
        assert_eq!(read(&pack.atlas, stone), [120, 90, 60, 255]);
        assert_eq!(pack.tint_by_slot[stone as usize], None);
        let _ = std::fs::remove_dir_all(&dir);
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

    #[test]
    fn white_tile_is_opaque_white_in_both_atlases() {
        // Flat-coloured quads sample this tile so they can share the atlas mesh with textured
        // terrain; it must stay pure white even when the pack has only a few textures.
        let dir = std::env::temp_dir().join(format!("merna_white_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let block = dir.join("assets/minecraft/textures/block");
        std::fs::create_dir_all(&block).unwrap();
        std::fs::write(block.join("stone.png"), png_bytes([120, 90, 60, 255])).unwrap();
        std::fs::write(block.join("dirt.png"), png_bytes([90, 60, 40, 255])).unwrap();

        let pack = load_pack(&dir).unwrap();
        let white = pack.white_rect();
        assert!(white.min.x >= 0.0 && white.max.x <= 1.0 && white.max.x > white.min.x);
        for img in [&pack.atlas, &pack.atlas_raw] {
            let w = img.width();
            let px = img.as_raw();
            let cx = (white.center().x * w as f32) as usize;
            let cy = (white.center().y * w as f32) as usize;
            let i = (cy * w + cx) * 4;
            assert_eq!(
                [px[i], px[i + 1], px[i + 2], px[i + 3]],
                [255, 255, 255, 255]
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
