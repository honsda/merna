use crate::chunk::{build_chunk_nbt, ChunkColumns, ChunkScratch};
use crate::feature::{self, FeatureDef, FeatureKind, FeatureUse, WaterRule};
use crate::level::{patch_level_dat, LevelPatch, DEFAULT_LEVEL_TEMPLATE};
use crate::meta::{SceneMeta, SchematicDef, StructureDef};
use crate::palette::{parse_block, Palette};
use crate::png::RowReader;
use crate::region::write_region;
use crate::schem::{self, Blueprint};
use crate::terrain::{mesa_offset, BiomeTable, MAT_MESA};
use crate::tree::{self, TreeKind, TreeSpec, TreeStyle, DECO_DY, SUB_DY};
use crate::MernaError;
use libdeflater::{CompressionError, CompressionLvl, Compressor};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

mod deco;
mod export;
#[cfg(test)]
mod tests;

use deco::*;
pub use export::{export, fnv1a64};

fn default_compression() -> i32 {
    6
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportOptions {
    pub maps: PathBuf,
    pub out: PathBuf,
    #[serde(default)]
    pub threads: Option<usize>,
    #[serde(default = "default_compression")]
    pub compression: i32,
    #[serde(default)]
    pub force: bool,
    #[serde(default)]
    pub regions: Vec<(i32, i32)>,
    #[serde(default)]
    pub region_range: Option<((i32, i32), (i32, i32))>,
    #[serde(default)]
    pub seed: Option<i64>,
    #[serde(default)]
    pub level_name: Option<String>,
    #[serde(default)]
    pub spawn: Option<(i32, i32, i32)>,
    #[serde(default)]
    pub level_template: Option<PathBuf>,
    #[serde(default)]
    pub mc_version: Option<String>,
    #[serde(default)]
    pub trees: Option<String>,
    #[serde(default)]
    pub no_level: bool,
    #[serde(default)]
    pub mtime: Option<i64>,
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
            mtime: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Progress {
    pub phase: &'static str,
    pub regions_total: usize,
    pub regions_done: usize,
    pub regions_skipped: usize,
    pub chunks_done: usize,
    pub bytes_written: u64,
    pub payload_bytes: u64,
    pub elapsed_ms: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportReport {
    pub scene: String,
    pub map_width: u32,
    pub map_height: u32,
    pub regions_total: usize,
    pub regions_written: usize,
    pub regions_skipped: usize,
    pub chunks: usize,
    pub bytes_written: u64,
    pub payload_bytes: u64,
    pub elapsed_ms: f64,
    pub chunks_per_sec: f64,
    pub spawn: (i32, i32, i32),
    pub seed: i64,
    pub threads: usize,
    pub compression: i32,
    pub mc_version: String,
    pub trees: Option<String>,
    pub out: String,
    pub level_dat: bool,
}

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
            cols.fluid_tick[ci] = cols.w[ci] > h;
            cols.mat[ci] = mat;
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

    let (surface, under) = biomes.cells(&btmp);
    cols.biome_cell = surface;
    cols.under_cell = under;
    cols.under_floor = [0; 16];
    cols.under_cov = [0; 16];
    for cell in 0..16usize {
        if under[cell] != 0 {
            if let Some((floor, cov)) = biomes.under_decoration(under[cell]) {
                cols.under_floor[cell] = floor;
                cols.under_cov[cell] = cov;
            }
        }
    }
}
