//! Verification: read back an exported world and check it
//!
//! 1. against the input maps (every block column, every heightmap, every biome cell), and
//! 2. optionally against a WorldPainter-exported reference world (terrain top, water top, biomes).

use crate::chunk::{block_at, DATA_VERSION};
use crate::level::gzip_decompress;
use crate::meta::{CaveSettings, SceneMeta};
use crate::nbt::{self, Value};
use crate::palette::Palette as BlockPalette;
use crate::png::RowReader;
use crate::region::read_region_raw;
use crate::terrain::*;
use crate::MernaError;
use libdeflater::{DecompressionError, Decompressor};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VerifyOptions {
    pub maps: PathBuf,
    pub world: PathBuf,
    /// Optional WorldPainter reference world directory (containing `region/r.x.z.mca`).
    #[serde(default)]
    pub reference: Option<PathBuf>,
    /// World seed used for cave carving; defaults to the same rule as the exporter.
    #[serde(default)]
    pub seed: Option<i64>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct ReferenceReport {
    pub ref_chunks: usize,
    pub chunks_compared: usize,
    pub columns_compared: u64,
    pub top_height_mismatches: u64,
    pub top_block_mismatches: u64,
    /// Mesa columns skipped because WorldPainter's mesa strata seed is random per world import
    /// (`new Random().nextLong()` in `ImportHeightMapOp`) and is not stored in the exported
    /// world, so the reference's strata table and layer-depth noise cannot be reproduced. Both
    /// blocks are valid mesa strata materials.
    pub mesa_strata_skipped: u64,
    pub water_top_mismatches: u64,
    /// Columns where WorldPainter's surface objects (chests, plants, ...) sit on the top water
    /// block, so the reference has no water there; these are not counted as mismatches.
    pub water_top_decorated_skipped: u64,
    pub biome_cells_compared: u64,
    pub biome_cell_mismatches: u64,
    pub missing_in_world: u64,
    pub missing_in_reference: u64,
    pub samples: Vec<String>,
    pub ok: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct VerifyReport {
    pub world_chunks: usize,
    pub map_chunks: usize,
    pub missing_chunks: usize,
    pub extra_chunks: usize,
    pub blocks_checked: u64,
    pub block_mismatches: u64,
    pub heightmap_mismatches: u64,
    pub biome_cells_checked: u64,
    pub biome_mismatches: u64,
    pub meta_errors: Vec<String>,
    pub reference: Option<ReferenceReport>,
    pub ok: bool,
    pub elapsed_ms: f64,
}

// ---------------------------------------------------------------------------
// Reading chunks back
// ---------------------------------------------------------------------------

fn zlib_decompress(d: &mut Decompressor, data: &[u8]) -> Result<Vec<u8>, String> {
    let mut cap = 64 * 1024usize;
    loop {
        let mut out = vec![0u8; cap];
        match d.zlib_decompress(data, &mut out) {
            Ok(n) => {
                out.truncate(n);
                return Ok(out);
            }
            Err(DecompressionError::InsufficientSpace) if cap < 64 * 1024 * 1024 => cap *= 2,
            Err(e) => return Err(format!("zlib: {e}")),
        }
    }
}

struct Palette {
    data: Vec<i64>,
    bits: u32,
    single: bool,
}

impl Palette {
    fn index(&self, idx: usize) -> usize {
        if self.single || self.data.is_empty() {
            return 0;
        }
        let per = (64 / self.bits) as usize;
        let li = idx / per;
        if li >= self.data.len() {
            return 0;
        }
        let sh = (idx % per) * self.bits as usize;
        let mask = if self.bits >= 64 {
            u64::MAX
        } else {
            (1u64 << self.bits) - 1
        };
        (((self.data[li] as u64) >> sh) & mask) as usize
    }
}

fn bits_for(k: usize, min_bits: u32) -> u32 {
    let b = if k <= 1 {
        0
    } else {
        32 - ((k as u32) - 1).leading_zeros()
    };
    b.max(min_bits)
}

struct SectionView {
    blocks: Palette,
    block_names: Vec<String>,
    biomes: Palette,
    biome_names: Vec<String>,
}

pub struct ChunkView {
    sections: Vec<Option<SectionView>>,
    heightmaps: BTreeMap<String, Vec<i64>>,
    pub data_version: i32,
    pub status: String,
}

impl ChunkView {
    pub fn from_nbt(v: &Value) -> Result<ChunkView, String> {
        let data_version = v.get("DataVersion").and_then(|x| x.as_i32()).unwrap_or(0);
        let status = v
            .get("Status")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        let mut sections: Vec<Option<SectionView>> = (0..SECTION_COUNT).map(|_| None).collect();
        if let Some(list) = v.get("sections").and_then(|x| x.as_list()) {
            for s in list {
                let y = s.get("Y").and_then(|x| x.as_i32()).unwrap_or(i32::MIN);
                let si = y - MIN_SECTION;
                if si < 0 || si as usize >= SECTION_COUNT {
                    continue;
                }
                // block_states
                let mut block_names = Vec::new();
                let mut blocks = Palette {
                    data: Vec::new(),
                    bits: 4,
                    single: true,
                };
                if let Some(bs) = s.get("block_states") {
                    if let Some(pal) = bs.get("palette").and_then(|x| x.as_list()) {
                        for p in pal {
                            let name = p
                                .get("Name")
                                .and_then(|x| x.as_str())
                                .unwrap_or("minecraft:air")
                                .to_string();
                            block_names.push(name);
                        }
                    }
                    if let Some(data) = bs.get("data").and_then(|x| x.as_long_array()) {
                        blocks.data = data.clone();
                    }
                    let k = block_names.len().max(1);
                    blocks.bits = bits_for(k, 4);
                    blocks.single = block_names.len() <= 1 || blocks.data.is_empty();
                }
                // biomes
                let mut biome_names = Vec::new();
                let mut biomes = Palette {
                    data: Vec::new(),
                    bits: 1,
                    single: true,
                };
                if let Some(b) = s.get("biomes") {
                    if let Some(pal) = b.get("palette").and_then(|x| x.as_list()) {
                        for p in pal {
                            biome_names.push(p.as_str().unwrap_or("").to_string());
                        }
                    }
                    if let Some(data) = b.get("data").and_then(|x| x.as_long_array()) {
                        biomes.data = data.clone();
                    }
                    let k = biome_names.len().max(1);
                    biomes.bits = bits_for(k, 1);
                    biomes.single = biome_names.len() <= 1 || biomes.data.is_empty();
                }
                sections[si as usize] = Some(SectionView {
                    blocks,
                    block_names,
                    biomes,
                    biome_names,
                });
            }
        }
        let mut heightmaps = BTreeMap::new();
        if let Some(hm) = v.get("Heightmaps").and_then(|x| x.as_compound()) {
            for (k, val) in hm {
                if let Some(arr) = val.as_long_array() {
                    heightmaps.insert(k.clone(), arr.clone());
                }
            }
        }
        Ok(ChunkView {
            sections,
            heightmaps,
            data_version,
            status,
        })
    }

    #[inline]
    pub fn block(&self, x: i32, y: i32, z: i32) -> &str {
        let si = (y.div_euclid(16) - MIN_SECTION) as usize;
        match self.sections.get(si).and_then(|s| s.as_ref()) {
            None => "minecraft:air",
            Some(sec) => {
                if sec.block_names.is_empty() {
                    return "minecraft:air";
                }
                let idx = (((y & 15) << 8) | ((z & 15) << 4) | (x & 15)) as usize;
                let pi = sec.blocks.index(idx).min(sec.block_names.len() - 1);
                &sec.block_names[pi]
            }
        }
    }

    /// Biome name at a block position, or `None` if the chunk has no section (or no biome
    /// palette) there. WorldPainter only writes the sections that contain terrain, so an
    /// absent section in a reference world is not a biome mismatch.
    #[inline]
    pub fn biome_opt(&self, x: i32, y: i32, z: i32) -> Option<&str> {
        let si = (y.div_euclid(16) - MIN_SECTION) as usize;
        let sec = self.sections.get(si).and_then(|s| s.as_ref())?;
        if sec.biome_names.is_empty() {
            return None;
        }
        let idx = ((((y >> 2) & 3) << 4) | (((z >> 2) & 3) << 2) | ((x >> 2) & 3)) as usize;
        let pi = sec.biomes.index(idx).min(sec.biome_names.len() - 1);
        Some(&sec.biome_names[pi])
    }

    #[inline]
    pub fn biome(&self, x: i32, y: i32, z: i32) -> &str {
        self.biome_opt(x, y, z).unwrap_or("")
    }

    fn heightmap_value(&self, name: &str, idx: usize) -> Option<i32> {
        let arr = self.heightmaps.get(name)?;
        let per = 7usize;
        let li = idx / per;
        if li >= arr.len() {
            return None;
        }
        let sh = (idx % per) * 9;
        Some((((arr[li] as u64) >> sh) & 0x1FF) as i32)
    }
}

/// List the `region/r.x.z.mca` files of a world, sorted by `(rx, rz)`.
fn list_regions(world: &Path) -> Result<Vec<(i32, i32, PathBuf)>, String> {
    let region_dir = world.join("region");
    let rd = fs::read_dir(&region_dir)
        .map_err(|e| format!("cannot read {}: {e}", region_dir.display()))?;
    let mut files: Vec<(i32, i32, PathBuf)> = Vec::new();
    for e in rd {
        let e = e.map_err(|e| e.to_string())?;
        let name = e.file_name().to_string_lossy().to_string();
        if !name.ends_with(".mca") {
            continue;
        }
        let stem = name.trim_end_matches(".mca");
        let parts: Vec<&str> = stem.split('.').collect();
        if parts.len() != 3 || parts[0] != "r" {
            continue;
        }
        let rx: i32 = parts[1]
            .parse()
            .map_err(|_| format!("bad region name {name}"))?;
        let rz: i32 = parts[2]
            .parse()
            .map_err(|_| format!("bad region name {name}"))?;
        files.push((rx, rz, e.path()));
    }
    files.sort();
    Ok(files)
}

/// Decompress and parse every chunk of one region file into `(chunk_x, chunk_z) -> ChunkView`.
fn parse_region(
    path: &Path,
    rx: i32,
    rz: i32,
    dec: &mut Decompressor,
) -> Result<Vec<((i32, i32), ChunkView)>, String> {
    let mut chunks = Vec::new();
    for raw in read_region_raw(path)? {
        if raw.compression != 2 {
            return Err(format!(
                "{}: unsupported compression type {}",
                path.display(),
                raw.compression
            ));
        }
        let bytes = zlib_decompress(dec, &raw.payload)?;
        let root = nbt::read_compound(&bytes)?;
        let cv = ChunkView::from_nbt(&root)?;
        let lx = (raw.local_index & 31) as i32;
        let lz = (raw.local_index >> 5) as i32;
        chunks.push(((rx * 32 + lx, rz * 32 + lz), cv));
    }
    Ok(chunks)
}

/// Load a whole world into memory (used for the optional WorldPainter reference world, which is
/// small). The world under test is checked with [`check_world`], which never holds more than one
/// region's chunks per worker.
fn load_world_chunks(world: &Path) -> Result<BTreeMap<(i32, i32), ChunkView>, String> {
    let files = list_regions(world)?;
    // Regions are independent: decompress and parse them in parallel, then merge in region order.
    let per_region: Result<Vec<Vec<((i32, i32), ChunkView)>>, String> = files
        .par_iter()
        .map(|(rx, rz, path)| parse_region(path, *rx, *rz, &mut Decompressor::new()))
        .collect();
    let mut out = BTreeMap::new();
    for chunks in per_region? {
        out.extend(chunks);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Verification
// ---------------------------------------------------------------------------

struct MapData {
    width: usize,
    height: usize,
    h: Vec<u8>,
    w: Vec<u8>,
    m: Vec<u8>,
    b: Vec<u8>,
}

fn load_maps(maps: &Path) -> Result<MapData, String> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut dims = (0usize, 0usize);
    for name in ["height.png", "water.png", "materials.png", "biomes.png"] {
        let mut rr = RowReader::open(&maps.join(name))?;
        let (w, h) = (rr.width() as usize, rr.height() as usize);
        if dims == (0, 0) {
            dims = (w, h);
        } else if dims != (w, h) {
            return Err(format!("{name} is {w}x{h}, expected {}x{}", dims.0, dims.1));
        }
        let mut buf = vec![0u8; w * h];
        for r in 0..h {
            if !rr.read_row_into(&mut buf[r * w..(r + 1) * w])? {
                return Err(format!("{name} ended early"));
            }
        }
        out.push(buf);
    }
    let mut it = out.into_iter();
    Ok(MapData {
        width: dims.0,
        height: dims.1,
        h: it.next().unwrap(),
        w: it.next().unwrap(),
        m: it.next().unwrap(),
        b: it.next().unwrap(),
    })
}

/// WorldPainter terrain blocks (used to find the terrain top in the reference world; plants, snow
/// layers, lava, chests etc. above/below the terrain are ignored).
fn is_wp_terrain(name: &str) -> bool {
    let n = name.strip_prefix("minecraft:").unwrap_or(name);
    matches!(
        n,
        "bedrock"
            | "deepslate"
            | "stone"
            | "dirt"
            | "grass_block"
            | "podzol"
            | "sand"
            | "gravel"
            | "mud"
            | "snow_block"
            | "red_sand"
            | "terracotta"
            | "andesite"
            | "granite"
            | "diorite"
            | "tuff"
            | "calcite"
            | "clay"
            | "coarse_dirt"
            | "rooted_dirt"
            | "packed_mud"
            | "sandstone"
            | "red_sandstone"
            | "cobblestone"
    ) || n.ends_with("_terracotta")
        || n.ends_with("_ore")
}

/// The eight blocks WorldPainter's `Terrain.MESA` strata table is built from.
fn is_mesa_strata_block(name: &str) -> bool {
    let n = name.strip_prefix("minecraft:").unwrap_or(name);
    matches!(
        n,
        "red_sand"
            | "terracotta"
            | "white_terracotta"
            | "light_gray_terracotta"
            | "yellow_terracotta"
            | "orange_terracotta"
            | "red_terracotta"
            | "brown_terracotta"
    )
}

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

fn expected_block(
    y: i32,
    h: i32,
    w: i32,
    top: u16,
    sub: u16,
    depth: i32,
    mesa: bool,
    mesa_off: f32,
    caves: &CaveSettings,
    seed: u64,
    wx: i32,
    wz: i32,
) -> u16 {
    let b = block_at(y, h, w, top, sub, depth, mesa, mesa_off);
    if caves.active()
        && y <= h - 2
        && y >= caves.min_y.max(MIN_Y + 1)
        && y <= caves.max_y
        && crate::chunk::is_carvable(b)
        && caves.carves(seed, wx, y, wz)
    {
        caves.carved_block(y)
    } else {
        b
    }
}

fn push_capped(samples: &mut Vec<String>, s: String) {
    if samples.len() < 12 {
        samples.push(s);
    }
}

#[derive(Default)]
struct ChunkCheck {
    meta_errors: Vec<String>,
    biome_cells_checked: u64,
    biome_mismatches: u64,
    heightmap_mismatches: u64,
    blocks_checked: u64,
    block_mismatches: u64,
    samples: Vec<String>,
}

/// Check one chunk against the maps: metadata, biome cells, heightmaps and every block column.
#[allow(clippy::too_many_arguments)]
fn check_chunk(
    cx: i32,
    cz: i32,
    cv: &ChunkView,
    maps: &MapData,
    biomes: &BiomeTable,
    pal: &BlockPalette,
    biome_n: usize,
    width: usize,
    height: usize,
    hoff: i32,
    sunk_deco: bool,
    caves: &CaveSettings,
    seed: u64,
) -> ChunkCheck {
    let mut meta_errors: Vec<String> = Vec::new();
    let mut samples: Vec<String> = Vec::new();
    let mut biome_cells_checked = 0u64;
    let mut biome_mismatches = 0u64;
    let mut heightmap_mismatches = 0u64;
    let mut blocks_checked = 0u64;
    let mut block_mismatches = 0u64;

    if cv.data_version != DATA_VERSION {
        meta_errors.push(format!(
            "chunk ({cx},{cz}): DataVersion {} != {DATA_VERSION}",
            cv.data_version
        ));
    }
    if cv.status != "full" {
        meta_errors.push(format!("chunk ({cx},{cz}): Status {:?} != full", cv.status));
    }

    // biome cells for the chunk
    let mut btmp = [0u8; 256];
    for z4 in 0..4usize {
        for x4 in 0..4usize {
            for dz in 0..4usize {
                let wz = (cz * 16 + (z4 * 4) as i32 + dz as i32) as usize;
                let wz = wz.min(height - 1);
                for dx in 0..4usize {
                    let wx = (cx * 16 + (x4 * 4) as i32 + dx as i32) as usize;
                    let wx = wx.min(width - 1);
                    btmp[(z4 * 4 + dz) * 16 + x4 * 4 + dx] =
                        (maps.b[wz * width + wx] as usize).min(biome_n - 1) as u8;
                }
            }
        }
    }
    let (cells, under_cells) = biomes.cells(&btmp);
    // check biome cells in every section
    for sy in MIN_SECTION..=MAX_SECTION {
        for z4 in 0..4usize {
            for x4 in 0..4usize {
                biome_cells_checked += 1;
                let want = biomes.name_by_id(biomes.cell_biome(
                    cells[z4 * 4 + x4],
                    under_cells[z4 * 4 + x4],
                    sy * 16,
                ));
                let got = cv.biome(x4 as i32 * 4, sy * 16, z4 as i32 * 4);
                if got != want {
                    biome_mismatches += 1;
                    push_capped(
                        &mut samples,
                        format!("chunk ({cx},{cz}) section {sy} biome cell ({x4},{z4}): world {got:?}, expected {want:?}"),
                    );
                }
            }
        }
    }

    // heightmaps
    for (hm_name, use_water) in [
        ("MOTION_BLOCKING", true),
        ("OCEAN_FLOOR", false),
        ("WORLD_SURFACE", true),
    ] {
        let mut hm_ok = true;
        for i in 0..256usize {
            let x = i & 15;
            let z = i >> 4;
            let wx = (cx * 16 + x as i32).min(width as i32 - 1) as usize;
            let wz = (cz * 16 + z as i32).min(height as i32 - 1) as usize;
            let idx = wz * width + wx;
            let h = maps.h[idx] as i32 - hoff;
            let w = maps.w[idx] as i32 - hoff;
            let y = if use_water { h.max(w) } else { h };
            let want = (y - MIN_Y + 1).clamp(0, 511);
            match cv.heightmap_value(hm_name, i) {
                Some(got) if got == want => {}
                _ => {
                    hm_ok = false;
                    break;
                }
            }
        }
        if !hm_ok {
            heightmap_mismatches += 1;
            push_capped(
                &mut samples,
                format!("chunk ({cx},{cz}): heightmap {hm_name} mismatch"),
            );
        }
    }

    // every block column
    for z in 0..16usize {
        let wz = (cz * 16 + z as i32).min(height as i32 - 1);
        for x in 0..16usize {
            let wx = (cx * 16 + x as i32).min(width as i32 - 1);
            let idx = wz as usize * width + wx as usize;
            let h = maps.h[idx] as i32 - hoff;
            let w = maps.w[idx] as i32 - hoff;
            let mat = maps.m[idx];
            let mesa = pal.is_mesa(mat);
            let mesa_off = if mesa { mesa_offset(wx, wz) } else { 0.0 };
            let (top, sub) = pal.profile(mat);
            let depth = pal.layer_depth(mat, wx, wz, h);
            let mut bad = 0u64;
            let mut first_bad: Option<(i32, String, String)> = None;
            for y in MIN_Y..MAX_Y {
                let want = expected_block(
                    y, h, w, top, sub, depth, mesa, mesa_off, caves, seed, wx as i32, wz as i32,
                );
                let got = cv.block(x as i32, y, z as i32);
                blocks_checked += 1;
                let want_name = pal.name(want);
                // Decorations (trees, schematic trees, structures, patches) sit above the terrain,
                // so `air` there may hold any block state. Models with a negative offset and
                // submerged patches also write into the sunk band at/below the surface.
                let sunk_band =
                    sunk_deco && y <= h.max(w) && y >= h.max(w) - (crate::tree::SUB_DY as i32 - 1);
                // Carved caves and their moss/dripstone/sculk surfaces are deterministic but
                // depend on neighbouring blocks, so any cave block is accepted in the cave range.
                let cave_band = caves.active()
                    && y <= h - 2
                    && y >= caves.min_y.max(MIN_Y + 1)
                    && y <= caves.max_y
                    && matches!(
                        got,
                        "minecraft:cave_air"
                            | "minecraft:lava"
                            | "minecraft:moss_block"
                            | "minecraft:sculk"
                            | "minecraft:dripstone_block"
                    );
                let ok =
                    got == want_name || (want == B_AIR && y > h.max(w)) || sunk_band || cave_band;
                if !ok {
                    bad += 1;
                    if first_bad.is_none() {
                        first_bad = Some((y, want_name.to_string(), got.to_string()));
                    }
                }
            }
            if bad > 0 {
                block_mismatches += bad;
                if let Some((y, want, got)) = first_bad {
                    push_capped(
                        &mut samples,
                        format!("chunk ({cx},{cz}) column ({wx},{wz}) y={y}: world {got:?}, expected {want:?} ({bad} blocks in column)"),
                    );
                }
            }
        }
    }

    ChunkCheck {
        meta_errors,
        biome_cells_checked,
        biome_mismatches,
        heightmap_mismatches,
        blocks_checked,
        block_mismatches,
        samples,
    }
}

/// Per-region totals of the streaming world-vs-maps check.
#[derive(Default)]
struct RegionCheck {
    world_chunks: usize,
    in_extent: usize,
    meta_errors: Vec<String>,
    biome_cells_checked: u64,
    biome_mismatches: u64,
    heightmap_mismatches: u64,
    blocks_checked: u64,
    block_mismatches: u64,
    samples: Vec<String>,
}

/// Read the world region by region (one region per worker, in parallel) and check each chunk
/// against the maps as soon as it is parsed. A parsed chunk is dropped before the next one is
/// decompressed, so peak memory is the maps plus one region file per worker instead of the whole
/// decompressed world.
#[allow(clippy::too_many_arguments)]
fn check_world(
    world: &Path,
    maps: &MapData,
    biomes: &BiomeTable,
    pal: &BlockPalette,
    biome_n: usize,
    hoff: i32,
    nchunks_x: usize,
    nchunks_z: usize,
    sunk_deco: bool,
    caves: &CaveSettings,
    seed: u64,
) -> Result<Vec<RegionCheck>, String> {
    let files = list_regions(world)?;
    files
        .par_iter()
        .map(|(rx, rz, path)| -> Result<RegionCheck, String> {
            let mut dec = Decompressor::new();
            let mut rc = RegionCheck::default();
            for raw in read_region_raw(path)? {
                if raw.compression != 2 {
                    return Err(format!(
                        "{}: unsupported compression type {}",
                        path.display(),
                        raw.compression
                    ));
                }
                let bytes = zlib_decompress(&mut dec, &raw.payload)?;
                let root = nbt::read_compound(&bytes)?;
                let cv = ChunkView::from_nbt(&root)?;
                let lx = (raw.local_index & 31) as i32;
                let lz = (raw.local_index >> 5) as i32;
                let (cx, cz) = (rx * 32 + lx, rz * 32 + lz);
                rc.world_chunks += 1;
                if cx >= 0 && cz >= 0 && (cx as usize) < nchunks_x && (cz as usize) < nchunks_z {
                    rc.in_extent += 1;
                    let c = check_chunk(
                        cx,
                        cz,
                        &cv,
                        maps,
                        biomes,
                        pal,
                        biome_n,
                        maps.width,
                        maps.height,
                        hoff,
                        sunk_deco,
                        caves,
                        seed,
                    );
                    rc.meta_errors.extend(c.meta_errors);
                    rc.biome_cells_checked += c.biome_cells_checked;
                    rc.biome_mismatches += c.biome_mismatches;
                    rc.heightmap_mismatches += c.heightmap_mismatches;
                    rc.blocks_checked += c.blocks_checked;
                    rc.block_mismatches += c.block_mismatches;
                    for s in c.samples {
                        if rc.samples.len() < 12 {
                            rc.samples.push(s);
                        }
                    }
                }
                // `cv` (every section of the chunk) is dropped here, before the next chunk is read.
            }
            Ok(rc)
        })
        .collect()
}

/// Verify `opts.world` against `opts.maps` and optionally against `opts.reference`.
pub fn verify(opts: &VerifyOptions) -> Result<VerifyReport, MernaError> {
    let t0 = std::time::Instant::now();
    let meta = SceneMeta::load(&opts.maps)?;
    let biomes = BiomeTable::from_meta(&meta);
    let pal = BlockPalette::from_meta(&meta).map_err(MernaError::msg)?;
    let biome_n = biomes.len().max(1);
    // Scenes that sink structures/models below the surface write decoration blocks into the
    // terrain band, so verification tolerates decoration there (plain scenes stay strict).
    let sunk_deco = meta.structures.iter().any(|s| s.offset < 0)
        || meta.biomes.iter().any(|b| {
            b.style
                .as_ref()
                .map(|s| {
                    s.features.iter().any(|u| {
                        meta.features
                            .iter()
                            .find(|d| d.id == u.feature || d.label() == u.feature)
                            .map(|d| d.offset_for(u) < 0)
                            .unwrap_or(false)
                    })
                })
                .unwrap_or(false)
        });
    let t_load = std::time::Instant::now();
    let maps = load_maps(&opts.maps)?;
    let t_maps = t_load.elapsed();
    let width = maps.width;
    let height = maps.height;
    let hoff = meta.hoff;
    let nchunks_x = (width + 15) / 16;
    let nchunks_z = (height + 15) / 16;
    // Same seed rule as the exporter, so cave carving verifies against the exported world.
    let seed = opts
        .seed
        .unwrap_or_else(|| (fnv1a64(meta.id.as_bytes()) & 0x0000_FFFF_FFFF_FFFF) as i64)
        as u64;
    let t_scan = std::time::Instant::now();
    let region_checks = check_world(
        &opts.world,
        &maps,
        &biomes,
        &pal,
        biome_n,
        hoff,
        nchunks_x,
        nchunks_z,
        sunk_deco,
        &meta.caves,
        seed,
    )
    .map_err(MernaError::msg)?;
    let t_world = t_scan.elapsed();
    let timing = std::env::var_os("MERNA_VERIFY_TIMING").is_some();
    if timing {
        eprintln!(
            "verify timing: load maps {:.2}s, scan world {:.2}s ({} threads)",
            t_maps.as_secs_f64(),
            t_world.as_secs_f64(),
            rayon::current_num_threads()
        );
    }

    let mut rep = VerifyReport::default();
    let mut samples: Vec<String> = Vec::new();
    let mut in_extent = 0usize;
    for c in &region_checks {
        rep.world_chunks += c.world_chunks;
        in_extent += c.in_extent;
        rep.meta_errors.extend(c.meta_errors.iter().cloned());
        rep.biome_cells_checked += c.biome_cells_checked;
        rep.biome_mismatches += c.biome_mismatches;
        rep.heightmap_mismatches += c.heightmap_mismatches;
        rep.blocks_checked += c.blocks_checked;
        rep.block_mismatches += c.block_mismatches;
        for s in &c.samples {
            if samples.len() < 12 {
                samples.push(s.clone());
            }
        }
    }
    rep.map_chunks = nchunks_x * nchunks_z;
    rep.missing_chunks = rep.map_chunks.saturating_sub(in_extent);
    rep.extra_chunks = rep.world_chunks.saturating_sub(in_extent);

    // ---- 2. world vs WorldPainter reference ----
    let mut reference_report: Option<ReferenceReport> = None;
    if let Some(ref_dir) = &opts.reference {
        let reference = load_world_chunks(ref_dir).map_err(MernaError::msg)?;
        let world = load_world_chunks(&opts.world).map_err(MernaError::msg)?;
        let mut rr = ReferenceReport {
            ref_chunks: reference.len(),
            ..Default::default()
        };
        let mut rsamples: Vec<String> = Vec::new();
        let mut rsample = |s: String| {
            if rsamples.len() < 10 {
                rsamples.push(s);
            }
        };
        for (&(cx, cz), rv) in &reference {
            let wv = match world.get(&(cx, cz)) {
                Some(w) => w,
                None => {
                    rr.missing_in_world += 1;
                    continue;
                }
            };
            rr.chunks_compared += 1;
            for z in 0..16usize {
                let wz = (cz * 16 + z as i32).min(height as i32 - 1);
                for x in 0..16usize {
                    let wx = (cx * 16 + x as i32).min(width as i32 - 1);
                    let idx = wz as usize * width + wx as usize;
                    let h = maps.h[idx] as i32 - hoff;
                    let w = maps.w[idx] as i32 - hoff;

                    // reference terrain top + water top
                    let mut ref_top: Option<(i32, &str)> = None;
                    let mut ref_water: Option<i32> = None;
                    let mut y = MAX_Y - 1;
                    while y >= MIN_Y {
                        let b = rv.block(x as i32, y, z as i32);
                        if is_wp_terrain(b) {
                            ref_top = Some((y, b));
                            break;
                        }
                        if b == "minecraft:water" && ref_water.is_none() {
                            ref_water = Some(y);
                        }
                        y -= 1;
                    }
                    rr.columns_compared += 1;
                    let our_top_y = h;
                    let our_top_block = wv.block(x as i32, our_top_y, z as i32);
                    let our_water = if w > h { Some(w) } else { None };

                    match ref_top {
                        None => {
                            rr.top_height_mismatches += 1;
                            rsample(format!(
                                "({wx},{wz}): reference has no terrain top; world top {our_top_block} at {our_top_y}"
                            ));
                        }
                        Some((ry, rname)) => {
                            if ry != our_top_y {
                                rr.top_height_mismatches += 1;
                                rsample(format!(
                                    "({wx},{wz}): top height reference {ry} ({rname}), world {our_top_y} ({our_top_block})"
                                ));
                            }
                            if rname != our_top_block {
                                if is_mesa_strata_block(rname)
                                    && is_mesa_strata_block(our_top_block)
                                {
                                    rr.mesa_strata_skipped += 1;
                                } else {
                                    rr.top_block_mismatches += 1;
                                    rsample(format!(
                                        "({wx},{wz}): top block reference {rname}, world {our_top_block}"
                                    ));
                                }
                            }
                        }
                    }
                    let ref_water_top = match ref_water {
                        Some(wy) if ref_top.map(|(ty, _)| wy > ty).unwrap_or(true) => Some(wy),
                        _ => None,
                    };
                    if ref_water_top != our_water {
                        // WorldPainter places surface objects (chests, plants, ...) that can occupy
                        // the top water block of a column; that is not a terrain difference.
                        let decorated = match (ref_top, our_water) {
                            (Some((ty, _)), Some(ow)) if ref_water_top.is_none() && ow > ty => {
                                let b = rv.block(x as i32, ow, z as i32);
                                b != "minecraft:air" && b != "minecraft:water" && !is_wp_terrain(b)
                            }
                            _ => false,
                        };
                        if decorated {
                            rr.water_top_decorated_skipped += 1;
                        } else {
                            rr.water_top_mismatches += 1;
                            rsample(format!(
                                "({wx},{wz}): water top reference {ref_water_top:?}, world {our_water:?}"
                            ));
                        }
                    }
                }
            }
            // biomes: 4x4 cells in section 0 and section 10 (only where the reference has
            // that section; WorldPainter omits sections above the terrain)
            for &sy in &[0i32, 10i32] {
                for z4 in 0..4i32 {
                    for x4 in 0..4i32 {
                        let Some(b) = rv.biome_opt(x4 * 4, sy * 16, z4 * 4) else {
                            continue;
                        };
                        rr.biome_cells_compared += 1;
                        let a = wv.biome(x4 * 4, sy * 16, z4 * 4);
                        if a != b {
                            rr.biome_cell_mismatches += 1;
                            rsample(format!(
                                "chunk ({cx},{cz}) section {sy} biome cell ({x4},{z4}): reference {b:?}, world {a:?}"
                            ));
                        }
                    }
                }
            }
        }
        for k in world.keys() {
            if !reference.contains_key(k) {
                rr.missing_in_reference += 1;
            }
        }
        rr.samples = rsamples;
        rr.ok = rr.top_height_mismatches == 0
            && rr.top_block_mismatches == 0
            && rr.water_top_mismatches == 0
            && rr.biome_cell_mismatches == 0
            && rr.missing_in_world == 0
            && rr.missing_in_reference == 0;
        reference_report = Some(rr);
    }

    rep.ok = rep.missing_chunks == 0
        && rep.extra_chunks == 0
        && rep.block_mismatches == 0
        && rep.heightmap_mismatches == 0
        && rep.biome_mismatches == 0
        && rep.meta_errors.is_empty()
        && reference_report.as_ref().map(|r| r.ok).unwrap_or(true);
    rep.reference = reference_report;
    rep.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;

    // Attach samples into a side channel: VerifyReport has no samples field for the map check,
    // so expose them through meta_errors if there are block mismatches and no meta error yet.
    if !samples.is_empty() {
        for s in samples {
            rep.meta_errors.push(s);
        }
    }
    Ok(rep)
}

/// Check `level.dat` consistency with the world (helper for `merna info`/tests).
pub fn check_level_dat(path: &Path, expect_name: &str) -> Result<String, String> {
    let gz = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let raw = gzip_decompress(&gz, 64 * 1024 * 1024)?;
    let root = nbt::read_compound(&raw)?;
    let data = root.get("Data").ok_or("missing Data")?;
    let name = data.get("LevelName").and_then(|v| v.as_str()).unwrap_or("");
    let spawn_x = data.get("SpawnX").and_then(|v| v.as_i64()).unwrap_or(0);
    let spawn_y = data.get("SpawnY").and_then(|v| v.as_i64()).unwrap_or(0);
    let spawn_z = data.get("SpawnZ").and_then(|v| v.as_i64()).unwrap_or(0);
    let _ = fnv1a64(b"");
    if name != expect_name {
        return Err(format!("level.dat LevelName {name:?} != {expect_name:?}"));
    }
    Ok(format!(
        "LevelName={name} spawn=({spawn_x},{spawn_y},{spawn_z})"
    ))
}
