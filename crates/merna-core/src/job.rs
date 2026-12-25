//! Streaming export job: PNG rows -> bands of 512 rows -> chunks (rayon) -> region files.
//!
//! Memory is bounded by one band of the four maps (`512 * width` bytes each) plus one region's
//! compressed chunks, regardless of the map height.

use crate::chunk::{build_chunk_nbt, ChunkColumns, ChunkScratch};
use crate::level::{patch_level_dat, LevelPatch, DEFAULT_LEVEL_TEMPLATE};
use crate::meta::{SceneMeta, SchematicDef, StructureDef};
use crate::palette::Palette;
use crate::png::RowReader;
use crate::region::write_region;
use crate::schem::{self, Blueprint};
use crate::terrain::{majority_biome_id, mesa_offset, BiomeTable, MAT_MESA};
use crate::tree::{self, TreeKind, TreeSpec, TreeStyle, DECO_DY};
use crate::MernaError;
use libdeflater::{CompressionError, CompressionLvl, Compressor};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn default_compression() -> i32 {
    6
}

/// Everything needed to run an export. Fields map 1:1 to CLI flags / JSON API fields.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportOptions {
    /// Directory containing `height.png`, `water.png`, `materials.png`, `biomes.png` and `meta.js`.
    pub maps: PathBuf,
    /// Output world directory (gets `level.dat` and `region/r.x.z.mca`).
    pub out: PathBuf,
    /// Worker threads (default: all logical cores).
    #[serde(default)]
    pub threads: Option<usize>,
    /// libdeflate level 1..=12 (default 6).
    #[serde(default = "default_compression")]
    pub compression: i32,
    /// Re-export regions even if their `.mca` file already exists.
    #[serde(default)]
    pub force: bool,
    /// Explicit region coordinates `(x, z)` to export (empty = all).
    #[serde(default)]
    pub regions: Vec<(i32, i32)>,
    /// Inclusive region range `((x1, z1), (x2, z2))`.
    #[serde(default)]
    pub region_range: Option<((i32, i32), (i32, i32))>,
    /// World seed written to `level.dat` (default: derived from the scene id).
    #[serde(default)]
    pub seed: Option<i64>,
    /// Level name written to `level.dat` (default: the scene title, else the scene id).
    #[serde(default)]
    pub level_name: Option<String>,
    /// Spawn point `(x, y, z)`; overrides `meta.spawn` and the automatic pick.
    #[serde(default)]
    pub spawn: Option<(i32, i32, i32)>,
    /// Custom `level.dat` template (default: the bundled verified 1.18+ template).
    #[serde(default)]
    pub level_template: Option<PathBuf>,
    /// Minecraft target version or `DataVersion` (default: `1.18.2`, the oldest supported format).
    #[serde(default)]
    pub mc_version: Option<String>,
    /// Tree scatter: `none`, `oak`, `birch`, `spruce`, `mixed`, optionally `:PERCENT`
    /// (default density 4 % of suitable columns).
    #[serde(default)]
    pub trees: Option<String>,
    /// Do not write `level.dat`.
    #[serde(default)]
    pub no_level: bool,
}

impl ExportOptions {
    pub fn new(maps: impl Into<PathBuf>, out: impl Into<PathBuf>) -> ExportOptions {
        ExportOptions {
            maps: maps.into(),
            out: out.into(),
            threads: None,
            compression: default_compression(),
            force: false,
            regions: Vec::new(),
            region_range: None,
            seed: None,
            level_name: None,
            spawn: None,
            level_template: None,
            mc_version: None,
            trees: None,
            no_level: false,
        }
    }
}

/// Snapshot passed to the progress callback.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub phase: &'static str,
    pub regions_total: usize,
    pub regions_done: usize,
    pub regions_skipped: usize,
    pub chunks_done: usize,
    pub bytes_written: u64,
    /// Sum of the compressed chunk payloads (zlib bytes, without the 5-byte chunk header or the
    /// 4 KiB sector padding of the region files).
    pub payload_bytes: u64,
    pub elapsed_ms: f64,
}

/// Result of an export run.
#[derive(Debug, Clone, Serialize)]
pub struct ExportReport {
    pub scene: String,
    pub map_width: u32,
    pub map_height: u32,
    pub regions_total: usize,
    pub regions_written: usize,
    pub regions_skipped: usize,
    pub chunks: usize,
    /// Region file bytes on disk (chunk payloads + headers + 4 KiB sector padding).
    pub bytes_written: u64,
    /// Sum of the compressed chunk payloads (zlib bytes, excluding headers and sector padding).
    pub payload_bytes: u64,
    pub elapsed_ms: f64,
    pub chunks_per_sec: f64,
    pub spawn: (i32, i32, i32),
    pub seed: i64,
    pub threads: usize,
    pub compression: i32,
    /// Minecraft version the world is tagged for (`level.dat` `DataVersion`).
    pub mc_version: String,
    /// Tree scatter actually applied (`"oak:4"`); `None` when trees are off.
    pub trees: Option<String>,
    pub out: String,
    pub level_dat: bool,
}

/// Cooperative cancellation token (shared with the GUI/API).
#[derive(Clone, Default)]
pub struct CancelToken(Arc<AtomicBool>);

impl CancelToken {
    pub fn new() -> CancelToken {
        CancelToken(Arc::new(AtomicBool::new(false)))
    }
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

pub fn region_path(out: &Path, rx: i32, rz: i32) -> PathBuf {
    out.join("region").join(format!("r.{rx}.{rz}.mca"))
}

struct Band {
    row0: u32,
    rows: u32,
    width: u32,
    height: u32,
    h: Vec<u8>,
    w: Vec<u8>,
    m: Vec<u8>,
    b: Vec<u8>,
    /// Painted trees: 0 none, else a `TreeKind` code (`trees.png`).
    t: Vec<u8>,
    has_trees: bool,
}

impl Band {
    fn new(width: u32, height: u32) -> Band {
        Band {
            row0: 0,
            rows: 0,
            width,
            height,
            h: Vec::new(),
            w: Vec::new(),
            m: Vec::new(),
            b: Vec::new(),
            t: Vec::new(),
            has_trees: false,
        }
    }
}

struct Worker {
    cols: ChunkColumns,
    cscratch: ChunkScratch,
    nbt: Vec<u8>,
    comp: Vec<u8>,
    compressor: Compressor,
}

impl Worker {
    fn new(level: i32) -> Worker {
        let lvl = CompressionLvl::new(level).expect("compression level validated");
        Worker {
            cols: ChunkColumns::default(),
            cscratch: ChunkScratch::new(),
            nbt: Vec::with_capacity(48 * 1024),
            comp: vec![0u8; 128 * 1024],
            compressor: Compressor::new(lvl),
        }
    }

    fn compress(&mut self) -> usize {
        loop {
            match self.compressor.zlib_compress(&self.nbt, &mut self.comp) {
                Ok(n) => return n,
                Err(CompressionError::InsufficientSpace) => {
                    let c = self.comp.len() * 2;
                    self.comp.resize(c, 0);
                }
            }
        }
    }
}

#[inline]
fn fill_columns(
    cols: &mut ChunkColumns,
    cx: i32,
    cz: i32,
    band: &Band,
    hoff: i32,
    biomes: &BiomeTable,
    pal: &Palette,
) {
    let width = band.width as usize;
    let biome_n = biomes.len().max(1);
    let max_x = width as i32 - 1;
    let max_z = band.height as i32 - 1;
    let x0 = cx * 16;
    let z0 = cz * 16;
    let mut btmp = [0u8; 256];

    for z in 0..16usize {
        let wz = (z0 + z as i32).clamp(0, max_z);
        let row = (wz - band.row0 as i32) as usize;
        let rowoff = row * width;
        for x in 0..16usize {
            let wx = (x0 + x as i32).clamp(0, max_x) as usize;
            let i = rowoff + wx;
            let ci = z * 16 + x;
            let h = band.h[i] as i32 - hoff;
            let mat = band.m[i];
            cols.h[ci] = h;
            cols.w[ci] = band.w[i] as i32 - hoff;
            cols.mat[ci] = mat;
            // Per-column terrain profile, computed from the *clamped* world coordinates so
            // padding columns in a partial edge chunk exactly replicate the edge pixel.
            cols.depth[ci] = pal.layer_depth(mat, wx as i32, wz, h) as i8;
            cols.mesa_off[ci] = if mat == MAT_MESA {
                mesa_offset(wx as i32, wz)
            } else {
                0.0
            };
            let bi = (band.b[i] as usize).min(biome_n - 1);
            btmp[ci] = bi as u8;
        }
    }

    // Majority biome per 4x4 cell, reproducing WorldPainter's getMostPrevalentBiome exactly
    // (early win at 8 occurrences in row-major order, otherwise lowest numeric id on ties).
    for z4 in 0..4usize {
        for x4 in 0..4usize {
            let mut cell = [0u16; 16];
            for dz in 0..4usize {
                let base = (z4 * 4 + dz) * 16 + x4 * 4;
                for dx in 0..4usize {
                    cell[dz * 4 + dx] = biomes.id_at(btmp[base + dx] as usize);
                }
            }
            cols.biome_cell[z4 * 4 + x4] = majority_biome_id(&cell);
        }
    }
}

/// A loaded schematic with its palette blocks interned into the export block table.
struct DecoModel {
    bp: Blueprint,
    ids: Vec<u16>,
}

impl DecoModel {
    /// Stamp the model with its bottom-centre at `(x, base, z)` into the chunk overlay.
    fn stamp(&self, cols: &mut ChunkColumns, x0: i32, z0: i32, x: i32, base: i32, z: i32) {
        schem::place(&self.bp, x, base, z, |bx, by, bz, local| {
            let tx = bx - x0;
            let tz = bz - z0;
            if !(0..16).contains(&tx) || !(0..16).contains(&tz) {
                return;
            }
            let ci = (tz * 16 + tx) as usize;
            let surface = cols.h[ci].max(cols.w[ci]);
            let d = by - surface - 1;
            if (0..DECO_DY as i32).contains(&d) {
                cols.deco[ci * DECO_DY + d as usize] = self.ids[local as usize];
                cols.deco_top = cols.deco_top.max(by);
            }
        });
    }
}

/// Custom-tree models (parallel to `meta.schematics`), structure models and their placements.
struct Deco {
    trees: Vec<Option<DecoModel>>,
    structures: Vec<(SchematicDef, DecoModel)>,
    placements: Vec<StructureDef>,
    /// How far outside a chunk a stamped model can reach (blocks).
    radius: i32,
}

impl Deco {
    fn structure(&self, key: &str) -> Option<&DecoModel> {
        self.structures
            .iter()
            .find(|(def, _)| def.key == key || def.label() == key)
            .map(|(_, model)| model)
    }
}

/// Parse every `meta.schematics` file and intern its blocks into `pal`.
fn load_deco(meta: &SceneMeta, dir: &Path, pal: &mut Palette) -> Result<Deco, String> {
    let mut trees = Vec::with_capacity(meta.schematics.len());
    let mut structures = Vec::new();
    let mut radius = 0i32;
    for def in &meta.schematics {
        let path = def.resolve(dir)?;
        let bp = schem::load(&path)?;
        let mut ids = Vec::with_capacity(bp.palette.len());
        for block in &bp.palette {
            let id = pal
                .add(block.clone())
                .map_err(|e| format!("{}: {e}", def.label()))?;
            ids.push(id);
        }
        radius = radius.max(bp.size[0] / 2 + 1).max(bp.size[2] / 2 + 1);
        let model = DecoModel { bp, ids };
        if def.kind.eq_ignore_ascii_case("structure") {
            trees.push(None);
            structures.push((def.clone(), model));
        } else {
            trees.push(Some(model));
        }
    }
    Ok(Deco {
        trees,
        structures,
        placements: meta.structures.clone(),
        radius,
    })
}

/// Write the tree overlay into `cols` for chunk `(cx, cz)`.
///
/// A painted column (`trees.png`, code 1..=4) always gets its tree. Other columns use the optional
/// deterministic `spec` (seed + terrain suitability). Roots within `TREE_RADIUS` of the chunk are
/// considered (canopies are radius 2); roots outside the map are skipped so no tree hangs over the
/// world border; roots outside the current band are read from the nearest band row (only the
/// first/last band row can differ).
#[allow(clippy::too_many_arguments)]
fn fill_trees(
    cols: &mut ChunkColumns,
    cx: i32,
    cz: i32,
    band: &Band,
    hoff: i32,
    seed: u64,
    spec: Option<TreeSpec>,
    style: TreeStyle,
    deco: &Deco,
) {
    cols.deco = [0; 256 * DECO_DY];
    cols.deco_top = i32::MIN;
    let width = band.width as i32;
    let height = band.height as i32;
    let band_z0 = band.row0 as i32;
    let band_z1 = band_z0 + band.rows as i32 - 1;
    let x0 = cx * 16;
    let z0 = cz * 16;
    let read = |wx: i32, wz: i32| -> Option<(i32, i32, u8, u8)> {
        if wx < 0 || wz < 0 || wx >= width || wz >= height {
            return None;
        }
        let wz = wz.clamp(band_z0, band_z1);
        let i = (wz - band_z0) as usize * band.width as usize + wx as usize;
        Some((
            band.h[i] as i32 - hoff,
            band.w[i] as i32 - hoff,
            band.m[i],
            band.t[i],
        ))
    };
    let r = tree::TREE_RADIUS.max(deco.radius);
    for rz in z0 - r..=z0 + 15 + r {
        for rx in x0 - r..=x0 + 15 + r {
            let Some((h, w, mat, painted)) = read(rx, rz) else {
                continue;
            };
            let mut slope = 0;
            let mut open = true;
            for (nx, nz) in [(rx - 1, rz), (rx + 1, rz), (rx, rz - 1), (rx, rz + 1)] {
                match read(nx, nz) {
                    Some((nh, ..)) => slope = slope.max((nh - h).abs()),
                    None => {
                        open = false;
                        break;
                    }
                }
            }
            if !open {
                continue;
            }
            let tree = if let Some(kind) = TreeKind::from_code(painted) {
                Some(tree::painted(kind, seed, rx, rz, style))
            } else if painted >= 5 {
                // Painted schematic tree: code 5 + index into `meta.schematics`.
                if let Some(model) = deco
                    .trees
                    .get((painted - 5) as usize)
                    .and_then(|m| m.as_ref())
                {
                    model.stamp(cols, x0, z0, rx, h + 1, rz);
                }
                None
            } else {
                spec.and_then(|s| s.tree_at(seed, rx, rz, h, mat, w > h, slope))
            };
            let Some(tree) = tree else {
                continue;
            };
            tree.blocks(rx, h, rz, |bx, by, bz, id| {
                let tx = bx - x0;
                let tz = bz - z0;
                if !(0..16).contains(&tx) || !(0..16).contains(&tz) {
                    return;
                }
                let ci = (tz * 16 + tx) as usize;
                let surface = cols.h[ci].max(cols.w[ci]);
                let d = by - surface - 1;
                if (0..DECO_DY as i32).contains(&d) {
                    cols.deco[ci * DECO_DY + d as usize] = id;
                    cols.deco_top = cols.deco_top.max(by);
                }
            });
        }
    }
}

/// Stamp every structure placement that can reach chunk `(cx, cz)`.
fn fill_structures(cols: &mut ChunkColumns, cx: i32, cz: i32, band: &Band, hoff: i32, deco: &Deco) {
    if deco.structures.is_empty() || deco.placements.is_empty() {
        return;
    }
    let width = band.width as i32;
    let height = band.height as i32;
    let band_z0 = band.row0 as i32;
    let band_z1 = band_z0 + band.rows as i32 - 1;
    let read = |wx: i32, wz: i32| -> Option<(i32, i32)> {
        if wx < 0 || wz < 0 || wx >= width || wz >= height {
            return None;
        }
        let wz = wz.clamp(band_z0, band_z1);
        let i = (wz - band_z0) as usize * band.width as usize + wx as usize;
        Some((band.h[i] as i32 - hoff, band.w[i] as i32 - hoff))
    };
    let x0 = cx * 16;
    let z0 = cz * 16;
    for p in &deco.placements {
        let Some(model) = deco.structure(&p.key) else {
            continue;
        };
        let hw = model.bp.size[0] / 2 + 1;
        let hl = model.bp.size[2] / 2 + 1;
        if p.x + hw < x0 || p.x - hw > x0 + 15 || p.z + hl < z0 || p.z - hl > z0 + 15 {
            continue;
        }
        let Some((h, w)) = read(p.x, p.z) else {
            continue;
        };
        model.stamp(cols, x0, z0, p.x, h.max(w) + 1 + p.offset, p.z);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_deco() -> Deco {
        Deco {
            trees: Vec::new(),
            structures: Vec::new(),
            placements: Vec::new(),
            radius: 0,
        }
    }

    #[test]
    fn fill_trees_scatters_deterministically_over_grass() {
        let mut band = Band::new(16, 16);
        band.rows = 16;
        band.h = vec![128; 256]; // world Y 64 with hoff 64
        band.w = vec![64; 256]; // world Y 0 (dry)
        band.m = vec![0; 256]; // grass
        band.t = vec![0; 256]; // no painted trees
        let baseline = || {
            let mut cols = ChunkColumns::default();
            cols.h = [64; 256];
            cols.w = [0; 256];
            cols.depth = [4; 256];
            cols
        };
        let spec = tree::parse("oak:100").unwrap().unwrap();
        let deco = empty_deco();
        let mut cols = baseline();
        fill_trees(
            &mut cols,
            0,
            0,
            &band,
            64,
            1,
            Some(spec),
            TreeStyle::default(),
            &deco,
        );
        assert!(cols.deco.iter().any(|&b| b != 0));
        assert!(cols.deco_top > 64);

        // The same terrain and seed produce the same overlay.
        let mut again = baseline();
        fill_trees(
            &mut again,
            0,
            0,
            &band,
            64,
            1,
            Some(spec),
            TreeStyle::default(),
            &deco,
        );
        assert_eq!(cols.deco, again.deco);

        // A painted column plants even without a spec (and on any material).
        let mut painted = band;
        painted.t = vec![0; 256];
        painted.t[5 * 16 + 5] = TreeKind::Spruce.code();
        let mut cols = baseline();
        fill_trees(
            &mut cols,
            0,
            0,
            &painted,
            64,
            1,
            None,
            TreeStyle::default(),
            &deco,
        );
        assert!(cols.deco.iter().any(|&b| b == crate::terrain::B_SPRUCE_LOG));
        // Nothing is scattered away from the painted root: every block sits over its column.
        for tz in 0..16usize {
            for tx in 0..16usize {
                if (tx as i32 - 5).abs() > 2 || (tz as i32 - 5).abs() > 2 {
                    let ci = tz * 16 + tx;
                    let col = &cols.deco[ci * DECO_DY..(ci + 1) * DECO_DY];
                    assert!(col.iter().all(|&b| b == 0), "stray tree at {tx},{tz}");
                }
            }
        }
    }

    #[test]
    fn fill_structures_stamps_on_the_surface_with_offset() {
        use crate::palette::parse_block;
        use crate::schem::{Blueprint, SchemBlock};
        let mut band = Band::new(16, 16);
        band.rows = 16;
        band.h = vec![128; 256]; // world Y 64 with hoff 64
        band.w = vec![64; 256]; // world Y 0 (dry)
        band.m = vec![0; 256];
        band.t = vec![0; 256];
        let bp = Blueprint {
            name: "hut".into(),
            size: [3, 2, 3],
            palette: vec![parse_block("minecraft:oak_planks").unwrap()],
            blocks: vec![
                SchemBlock {
                    x: 0,
                    y: 0,
                    z: 0,
                    block: 0,
                },
                SchemBlock {
                    x: 2,
                    y: 1,
                    z: 2,
                    block: 0,
                },
            ],
        };
        let def = SchematicDef {
            key: "hut".into(),
            file: "schematics/hut.schem".into(),
            kind: "structure".into(),
        };
        let deco = Deco {
            trees: vec![None],
            structures: vec![(def, DecoModel { bp, ids: vec![42] })],
            placements: vec![StructureDef {
                key: "hut".into(),
                x: 8,
                z: 8,
                offset: 1,
            }],
            radius: 2,
        };
        let baseline = || {
            let mut cols = ChunkColumns::default();
            cols.h = [64; 256];
            cols.w = [0; 256];
            cols.depth = [4; 256];
            cols
        };

        let mut cols = baseline();
        fill_structures(&mut cols, 0, 0, &band, 64, &deco);
        // Bottom-centre: ox = 8 - 1 = 7, oz = 7; first block at max(h, w) + 1 + offset = 66.
        // dy = 66 - 64 - 1 = 1.
        assert_eq!(cols.deco[(7 * 16 + 7) * DECO_DY + 1], 42);
        // Local (2, 1, 2) -> world (9, 67, 9): dy = 2.
        assert_eq!(cols.deco[(9 * 16 + 9) * DECO_DY + 2], 42);
        assert_eq!(cols.deco_top, 67);

        // A chunk that the model does not overlap is left untouched.
        let mut other = baseline();
        fill_structures(&mut other, 1, 0, &band, 64, &deco);
        assert!(other.deco.iter().all(|&b| b == 0));
    }
}

/// Build, compress and write one region. Returns `(chunks, bytes_written, raw_bytes, payload_bytes)`.
fn build_region(
    rx: i32,
    rz: i32,
    band: &Band,
    meta: &SceneMeta,
    biomes: &BiomeTable,
    pal: &Palette,
    threads: usize,
    level: i32,
    now_secs: u32,
    seed: u64,
    trees: Option<TreeSpec>,
    style: TreeStyle,
    deco: &Deco,
    out: &Path,
) -> Result<(usize, u64, u64, u64), MernaError> {
    let mut list: Vec<(u16, i32, i32)> = Vec::with_capacity(1024);
    for lcz in 0..32i32 {
        let cz = rz * 32 + lcz;
        if (cz * 16) as u32 >= band.height {
            break;
        }
        for lcx in 0..32i32 {
            let cx = rx * 32 + lcx;
            if (cx * 16) as u32 >= band.width {
                break;
            }
            let li = ((cx & 31) + ((cz & 31) << 5)) as u16;
            list.push((li, cx, cz));
        }
    }
    let n = list.len();
    let tasks = threads.min(n).max(1);
    let per_task = (n + tasks - 1) / tasks;
    let hoff = meta.hoff;

    let parts: Vec<Vec<(u16, Vec<u8>, u64)>> = list
        .par_chunks(per_task)
        .map(|slice| {
            let mut w = Worker::new(level);
            let mut out = Vec::with_capacity(slice.len());
            for &(li, cx, cz) in slice {
                fill_columns(&mut w.cols, cx, cz, band, hoff, biomes, pal);
                fill_trees(&mut w.cols, cx, cz, band, hoff, seed, trees, style, deco);
                fill_structures(&mut w.cols, cx, cz, band, hoff, deco);
                build_chunk_nbt(cx, cz, &w.cols, biomes, pal, &mut w.cscratch, &mut w.nbt);
                let raw_len = w.nbt.len() as u64;
                let clen = w.compress();
                out.push((li, w.comp[..clen].to_vec(), raw_len));
            }
            out
        })
        .collect();

    let mut chunks: Vec<(u16, Vec<u8>)> = Vec::with_capacity(n);
    let mut raw_total = 0u64;
    for p in parts {
        for (li, payload, raw) in p {
            raw_total += raw;
            chunks.push((li, payload));
        }
    }
    let bytes =
        write_region(&region_path(out, rx, rz), &chunks, now_secs).map_err(MernaError::msg)?;
    let payload_total: u64 = chunks.iter().map(|(_, p)| p.len() as u64).sum();
    Ok((chunks.len(), bytes, raw_total, payload_total))
}

/// Run an export.
pub fn export(
    opts: &ExportOptions,
    progress: Option<&(dyn Fn(&Progress) + Send + Sync)>,
    cancel: Option<&CancelToken>,
) -> Result<ExportReport, MernaError> {
    let t0 = Instant::now();
    if !(1..=12).contains(&opts.compression) {
        return Err(MernaError::msg(format!(
            "compression level {} out of range (1..=12)",
            opts.compression
        )));
    }
    let meta = SceneMeta::load(&opts.maps)?;

    let mut rh = RowReader::open(&opts.maps.join("height.png"))?;
    let mut rw = RowReader::open(&opts.maps.join("water.png"))?;
    let mut rm = RowReader::open(&opts.maps.join("materials.png"))?;
    let mut rb = RowReader::open(&opts.maps.join("biomes.png"))?;
    // Optional painted-tree layer (0 none, 1..=4 tree kind); absent means no painted trees.
    let mut rt = if opts.maps.join("trees.png").is_file() {
        Some(RowReader::open(&opts.maps.join("trees.png"))?)
    } else {
        None
    };
    let width = rh.width();
    let height = rh.height();
    for (name, w, h) in [
        ("water.png", rw.width(), rw.height()),
        ("materials.png", rm.width(), rm.height()),
        ("biomes.png", rb.width(), rb.height()),
    ] {
        if (w, h) != (width, height) {
            return Err(MernaError::msg(format!(
                "{name} is {w}x{h} but height.png is {width}x{height}"
            )));
        }
    }
    if let Some(r) = &rt {
        if (r.width(), r.height()) != (width, height) {
            return Err(MernaError::msg(format!(
                "trees.png is {}x{} but height.png is {width}x{height}",
                r.width(),
                r.height()
            )));
        }
    }

    let biomes = BiomeTable::from_meta(&meta);
    let mut pal = Palette::from_meta(&meta).map_err(MernaError::msg)?;
    let deco = load_deco(&meta, &opts.maps, &mut pal).map_err(MernaError::msg)?;
    let threads = opts.threads.filter(|&t| t > 0).unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    });
    let nrx = ((width + 511) / 512) as i32;
    let nrz = ((height + 511) / 512) as i32;

    let mut planned = vec![false; (nrx * nrz) as usize];
    let mut regions_total = 0usize;
    let mut regions_skipped = 0usize;
    for rz in 0..nrz {
        for rx in 0..nrx {
            if let Some(((x1, z1), (x2, z2))) = opts.region_range {
                if rx < x1 || rx > x2 || rz < z1 || rz > z2 {
                    continue;
                }
            }
            if !opts.regions.is_empty() && !opts.regions.contains(&(rx, rz)) {
                continue;
            }
            regions_total += 1;
            let p = region_path(&opts.out, rx, rz);
            if p.is_file() && !opts.force {
                regions_skipped += 1;
                continue;
            }
            planned[(rz * nrx + rx) as usize] = true;
        }
    }

    let seed = opts
        .seed
        .unwrap_or_else(|| (fnv1a64(meta.id.as_bytes()) & 0x0000_FFFF_FFFF_FFFF) as i64);
    // Prefer the scene's human-readable title for the world name; fall back to the id.
    let level_name = opts.level_name.clone().unwrap_or_else(|| {
        if meta.title.trim().is_empty() {
            meta.id.clone()
        } else {
            meta.title.trim().to_string()
        }
    });
    // `meta.spawn` (written by `merna build` from `[scene] spawn`) pins the spawn
    // point; an explicit option still wins.
    let spawn_override = opts.spawn.or_else(|| meta_spawn(&meta));
    let (mc_data_version, mc_name) = if opts.mc_version.is_none() && opts.level_template.is_some() {
        (
            crate::version::MIN_DATA_VERSION,
            "custom template".to_string(),
        )
    } else {
        crate::version::resolve(
            opts.mc_version
                .as_deref()
                .unwrap_or(crate::version::DEFAULT_MCV),
        )
        .map_err(MernaError::msg)?
    };
    // Trees are derived from the scene seed and the terrain, so the spec is parsed once here.
    let trees = match opts.trees.as_deref() {
        Some(s) => tree::parse(s).map_err(MernaError::msg)?,
        None => None,
    };

    let mut report = ExportReport {
        scene: meta.id.clone(),
        map_width: width,
        map_height: height,
        regions_total,
        regions_written: 0,
        regions_skipped,
        chunks: 0,
        bytes_written: 0,
        payload_bytes: 0,
        elapsed_ms: 0.0,
        chunks_per_sec: 0.0,
        spawn: (width as i32 / 2, 64, height as i32 / 2),
        seed,
        threads,
        compression: opts.compression,
        mc_version: mc_name.clone(),
        trees: trees.map(|t| t.label()),
        out: opts.out.display().to_string(),
        level_dat: false,
    };

    fs::create_dir_all(opts.out.join("region"))
        .map_err(|e| MernaError::msg(format!("cannot create {}: {e}", opts.out.display())))?;

    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);
    let now_secs = (now_ms / 1000) as u32;

    let any_planned = planned.iter().any(|&p| p);
    // A pinned spawn (`meta.spawn` or the option) is `(x, y, z)`; `y <= 0` asks for
    // the surface height at that column.
    let mut spawn: Option<(i32, i32, i32)> = spawn_override.map(|(x, y, z)| {
        (
            x.clamp(0, width as i32 - 1),
            y,
            z.clamp(0, height as i32 - 1),
        )
    });

    if any_planned {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .map_err(|e| MernaError::msg(format!("thread pool: {e}")))?;

        let mut band = Band::new(width, height);
        let center_row = height / 2;
        let mut regions_done = 0usize;
        let mut painted_seen = false;

        for bz in 0..nrz {
            let row0 = bz as u32 * 512;
            let rows = (height - row0).min(512);
            let n = rows as usize * width as usize;
            band.row0 = row0;
            band.rows = rows;
            band.h.resize(n, 0);
            band.w.resize(n, 0);
            band.m.resize(n, 0);
            band.b.resize(n, 0);
            band.t.resize(n, 0);
            band.has_trees = false;
            for r in 0..rows as usize {
                let off = r * width as usize;
                let dst = &mut band.h[off..off + width as usize];
                if !rh.read_row_into(dst).map_err(MernaError::msg)? {
                    return Err(MernaError::msg("height.png ended early"));
                }
                let dst = &mut band.w[off..off + width as usize];
                if !rw.read_row_into(dst).map_err(MernaError::msg)? {
                    return Err(MernaError::msg("water.png ended early"));
                }
                let dst = &mut band.m[off..off + width as usize];
                if !rm.read_row_into(dst).map_err(MernaError::msg)? {
                    return Err(MernaError::msg("materials.png ended early"));
                }
                let dst = &mut band.b[off..off + width as usize];
                if !rb.read_row_into(dst).map_err(MernaError::msg)? {
                    return Err(MernaError::msg("biomes.png ended early"));
                }
                if let Some(rt) = rt.as_mut() {
                    let dst = &mut band.t[off..off + width as usize];
                    if !rt.read_row_into(dst).map_err(MernaError::msg)? {
                        return Err(MernaError::msg("trees.png ended early"));
                    }
                    band.has_trees |= dst.iter().any(|&v| v != 0);
                }
            }
            painted_seen |= band.has_trees;

            let want_row = spawn.map(|s| s.2).unwrap_or(center_row as i32);
            let needs_pick = spawn.map(|s| s.1 <= 0).unwrap_or(true);
            if needs_pick && want_row >= row0 as i32 && want_row < (row0 + rows) as i32 {
                spawn = Some(find_spawn(
                    &band,
                    (want_row - row0 as i32) as usize,
                    meta.hoff,
                    spawn.map(|s| s.0),
                ));
            }

            for rx in 0..nrx {
                if !planned[(bz * nrx + rx) as usize] {
                    continue;
                }
                if let Some(c) = cancel {
                    if c.is_cancelled() {
                        return Err(MernaError::msg("cancelled"));
                    }
                }
                let (chunks, bytes, raw, payload) = pool.install(|| {
                    build_region(
                        rx,
                        bz,
                        &band,
                        &meta,
                        &biomes,
                        &pal,
                        threads,
                        opts.compression,
                        now_secs,
                        seed as u64,
                        trees,
                        meta.tree_style,
                        &deco,
                        &opts.out,
                    )
                })?;
                let _ = raw;
                report.regions_written += 1;
                report.chunks += chunks;
                report.bytes_written += bytes;
                report.payload_bytes += payload;
                regions_done += 1;
                if let Some(cb) = progress {
                    cb(&Progress {
                        phase: "export",
                        regions_total,
                        regions_done,
                        regions_skipped,
                        chunks_done: report.chunks,
                        bytes_written: report.bytes_written,
                        payload_bytes: report.payload_bytes,
                        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    });
                }
            }
        }
        if let Some(s) = spawn {
            report.spawn = s;
        }
        if painted_seen {
            report.trees = Some(match &report.trees {
                Some(t) => format!("{t} + painted"),
                None => "painted".to_string(),
            });
        }
    }

    // level.dat
    if !opts.no_level {
        let level_path = opts.out.join("level.dat");
        let write_level = any_planned || !level_path.is_file();
        if write_level {
            let custom;
            let template: &[u8] = match &opts.level_template {
                Some(p) => {
                    custom = fs::read(p).map_err(|e| {
                        MernaError::msg(format!("cannot read level template {}: {e}", p.display()))
                    })?;
                    &custom
                }
                None => DEFAULT_LEVEL_TEMPLATE,
            };
            let gz = patch_level_dat(
                template,
                &LevelPatch {
                    level_name,
                    seed,
                    spawn: report.spawn,
                    now_ms,
                    data_version: if mc_name == "custom template" {
                        None
                    } else {
                        Some(mc_data_version)
                    },
                    version_name: Some(mc_name.clone()),
                },
            )
            .map_err(MernaError::msg)?;
            fs::write(&level_path, &gz).map_err(|e| {
                MernaError::msg(format!("cannot write {}: {e}", level_path.display()))
            })?;
            report.level_dat = true;
        }
    }

    report.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    report.chunks_per_sec = if report.elapsed_ms > 0.0 {
        report.chunks as f64 / (report.elapsed_ms / 1000.0)
    } else {
        0.0
    };
    if let Some(cb) = progress {
        cb(&Progress {
            phase: "done",
            regions_total,
            regions_done: report.regions_written,
            regions_skipped,
            chunks_done: report.chunks,
            bytes_written: report.bytes_written,
            payload_bytes: report.payload_bytes,
            elapsed_ms: report.elapsed_ms,
        });
    }
    Ok(report)
}

/// Pick a spawn on the given row: nearest dry column to `at` (or the map centre), one block above
/// the surface.
/// `meta.spawn` (`{x, y, z}` or `[x, y, z]`), written by `merna build` from `[scene] spawn`.
/// A missing `y` means "use the surface".
fn meta_spawn(meta: &SceneMeta) -> Option<(i32, i32, i32)> {
    let v = meta.extra.get("spawn")?;
    let get = |k: &str, i: usize| -> Option<i32> {
        match v {
            serde_json::Value::Object(o) => o.get(k).and_then(|n| n.as_i64()).map(|n| n as i32),
            serde_json::Value::Array(a) => a.get(i).and_then(|n| n.as_i64()).map(|n| n as i32),
            _ => None,
        }
    };
    match (get("x", 0), get("z", 2)) {
        (Some(x), Some(z)) => Some((x, get("y", 1).unwrap_or(0), z)),
        _ => None,
    }
}

fn find_spawn(band: &Band, row_idx: usize, hoff: i32, at: Option<i32>) -> (i32, i32, i32) {
    let width = band.width as i32;
    let row = row_idx * band.width as usize;
    let cx = at.map(|x| x.clamp(0, width - 1)).unwrap_or(width / 2);
    for d in 0..=width / 2 {
        for &x in &[cx + d, cx - d] {
            if x < 0 || x >= width {
                continue;
            }
            let i = row + x as usize;
            let h = band.h[i] as i32 - hoff;
            let w = band.w[i] as i32 - hoff;
            if w <= h {
                return (x, h + 1, band.row0 as i32 + row_idx as i32);
            }
        }
    }
    let i = row + cx as usize;
    (
        cx,
        band.h[i] as i32 - hoff + 1,
        band.row0 as i32 + row_idx as i32,
    )
}

/// FNV-1a 64-bit (used for the default seed derived from the scene id).
pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
