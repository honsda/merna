//! Global map operations and adjustment layers for the world editor.
//!
//! [`resize`], [`cut_region`], [`smooth_heights`] and [`apply_global_op`] are pure raster
//! transforms on a [`WorldMap`]: grow/crop/scale the canvas, cut a rectangular or chunk-aligned
//! region out of the map, and smooth or otherwise process the whole height field.
//!
//! [`Layer`] and [`LayerStack`] are a WorldPainter-style layer stack: each layer holds a height
//! delta per block on top of the base map plus optional material, biome, water and tree paint.
//! Layers are non-destructive while they exist, composite bottom to top into a preview for the 2D
//! and 3D viewports, can be hidden, reordered, cleared, merged down or merged all, and are baked
//! into the map when the scene is saved or exported.

// Small self-contained transform/layer library: some helpers round out the API or serve the unit
// tests without being reachable from the UI yet.
#![allow(dead_code)]

use crate::world::{self, Preview, WorldMap};
use merna_core::meta::GroundMix;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

/// Ceiling on a resized map's side, so a fat-fingered drag cannot allocate gigabytes.
pub const MAX_SIDE: u32 = 16_384;
/// Ceiling on the total number of columns in a resized map.
pub const MAX_CELLS: u64 = 64_000_000;

// ---------------------------------------------------------------------------
// Resize / crop / scale
// ---------------------------------------------------------------------------

/// How new columns are filled when a resize grows the map.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FillMode {
    /// Continue the nearest edge column (clamp-to-edge). Good for extending terrain outward.
    Clamp,
    /// Use one constant height for new columns.
    Constant,
    /// Tile the existing map to fill the new extent.
    Tile,
}

impl FillMode {
    pub const ALL: [FillMode; 3] = [FillMode::Clamp, FillMode::Constant, FillMode::Tile];

    pub fn label(self) -> &'static str {
        match self {
            FillMode::Clamp => "Stretch edge",
            FillMode::Constant => "Fill height",
            FillMode::Tile => "Tile map",
        }
    }
}

/// Dimensions and fill settings for a resize.
#[derive(Clone, Debug)]
pub struct ResizeSpec {
    pub width: u32,
    pub height: u32,
    /// Top-left column of the old map inside the new map. Negative moves the old map left/up
    /// (cutting off the left/top); positive adds room before it (growing left/top).
    pub offset_x: i32,
    pub offset_z: i32,
    pub fill: FillMode,
    pub fill_height: i32,
    pub fill_material: u8,
    pub fill_biome: u8,
}

impl ResizeSpec {
    /// A centred crop of the current map to `width` x `height`.
    pub fn crop(w: &WorldMap, width: u32, height: u32) -> ResizeSpec {
        let ox = (w.width as i64 - width as i64).div_euclid(2) as i32;
        let oz = (w.height as i64 - height as i64).div_euclid(2) as i32;
        ResizeSpec {
            width,
            height,
            offset_x: -ox,
            offset_z: -oz,
            fill: FillMode::Clamp,
            fill_height: 64,
            fill_material: 0,
            fill_biome: 0,
        }
    }
}

/// Validate a target map size without building a resize request.
pub fn validate_size(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("The map must be at least 1 x 1 blocks.".into());
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!(
            "The map can be at most {MAX_SIDE} blocks on a side."
        ));
    }
    let cells = width as u64 * height as u64;
    if cells > MAX_CELLS {
        return Err(format!(
            "{} x {} is {:.1}M blocks; the editor holds up to {:.0}M.",
            width,
            height,
            cells as f64 / 1e6,
            MAX_CELLS as f64 / 1e6
        ));
    }
    Ok(())
}

/// Validate a resize request and return a reason when it is out of bounds.
pub fn validate_resize(spec: &ResizeSpec) -> Result<(), String> {
    validate_size(spec.width, spec.height)?;
    if spec.offset_x.unsigned_abs() as u64 > spec.width as u64 + MAX_SIDE as u64
        || spec.offset_z.unsigned_abs() as u64 > spec.height as u64 + MAX_SIDE as u64
    {
        return Err("The offset is too large for the requested size.".into());
    }
    Ok(())
}

/// Resize the canvas: copy the overlap, fill new columns, move structures with the map, and clamp
/// their coordinates into the new bounds.
pub fn resize(w: &WorldMap, spec: &ResizeSpec) -> Result<WorldMap, String> {
    validate_resize(spec)?;
    let ow = w.width as i32;
    let oh = w.height as i32;
    let nw = spec.width as i32;
    let nh = spec.height as i32;
    let (ox, oz) = (spec.offset_x, spec.offset_z);
    let (nwu, nhu) = (spec.width as usize, spec.height as usize);
    let n = nwu * nhu;
    let max_b = w.biomes.len().saturating_sub(1) as u8;
    let fill_b = if w.biomes.is_empty() {
        0
    } else {
        spec.fill_biome.min(max_b)
    };
    let fill_h = spec.fill_height.clamp(w.min_y(), w.max_y()) as f32;
    let fill_m = spec
        .fill_material
        .min(w.terrain.len().saturating_sub(1).min(9) as u8);

    let mut out = WorldMap {
        id: w.id.clone(),
        title: w.title.clone(),
        width: spec.width,
        height: spec.height,
        hoff: w.hoff,
        terrain: w.terrain.clone(),
        biomes: w.biomes.clone(),
        heights: vec![fill_h; n],
        water: vec![fill_h - 1.0; n],
        mat: vec![fill_m; n],
        biome: vec![fill_b; n],
        tree: vec![0; n],
        tree_style: w.tree_style,
        tree_presets: w.tree_presets.clone(),
        schematics: w.schematics.clone(),
        structures: w.structures.clone(),
        features: w.features.clone(),
        textures: w.textures.clone(),
        caves: w.caves.clone(),
        layers: None,
        source_dir: None,
    };

    // Source coordinates for a new-map block. Stretch/Tile apply to grown columns only; copy
    // blocks keep their exact old value.
    for nz in 0..nh {
        for nx in 0..nw {
            let dst = nz as usize * nwu + nx as usize;
            let ix = nx - ox;
            let iz = nz - oz;
            let in_old = (0..ow).contains(&ix) && (0..oh).contains(&iz);
            let (sx, sz) = if in_old {
                (ix as usize, iz as usize)
            } else {
                match spec.fill {
                    FillMode::Clamp => (ix.clamp(0, ow - 1) as usize, iz.clamp(0, oh - 1) as usize),
                    FillMode::Tile => (ix.rem_euclid(ow) as usize, iz.rem_euclid(oh) as usize),
                    FillMode::Constant => continue,
                }
            };
            let s = sz * ow as usize + sx;
            out.heights[dst] = w.heights[s];
            out.water[dst] = w.water[s];
            out.mat[dst] = w.mat[s];
            out.biome[dst] = w.biome[s].min(max_b);
            out.tree[dst] = w.tree.get(s).copied().unwrap_or(0);
        }
    }

    for p in &mut out.structures {
        p.x = p.x.saturating_add(ox).clamp(0, nw - 1);
        p.z = p.z.saturating_add(oz).clamp(0, nh - 1);
    }
    // Keep the layer stack aligned with the new canvas.
    if let Some(stack) = w.layers.as_deref().cloned() {
        let mut stack = stack;
        stack.resize_all(w.width, w.height, spec.width, spec.height, ox, oz);
        out.layers = Some(Box::new(stack));
    }
    out.source_dir = w.source_dir.clone();
    Ok(out)
}

/// Scale the map to `width` x `height` (nearest-neighbour for materials/biomes/trees, bilinear for
/// heights, nearest for water level). Upscaling repeats whole blocks, so a 2x upscale is exact.
pub fn scale(w: &WorldMap, width: u32, height: u32) -> Result<WorldMap, String> {
    let spec = ResizeSpec {
        width,
        height,
        offset_x: 0,
        offset_z: 0,
        fill: FillMode::Clamp,
        fill_height: 64,
        fill_material: 0,
        fill_biome: 0,
    };
    validate_resize(&spec)?;
    let (ow, oh) = (w.width.max(1) as usize, w.height.max(1) as usize);
    let (nwu, nhu) = (width as usize, height as usize);
    let n = nwu * nhu;
    let max_b = w.biomes.len().saturating_sub(1) as u8;
    let mut out = w.clone();
    out.width = width;
    out.height = height;
    out.heights = vec![0.0; n];
    out.water = vec![0.0; n];
    out.mat = vec![0; n];
    out.biome = vec![0; n];
    out.tree = vec![0; n];
    out.source_dir = w.source_dir.clone();
    let min_y = w.min_y() as f32;
    let max_y = w.max_y() as f32;
    for nz in 0..nhu {
        for nx in 0..nwu {
            let dst = nz * nwu + nx;
            // Nearest source block, for categorical rasters.
            let sx = ((nx as f32 + 0.5) * ow as f32 / nwu as f32).floor() as usize;
            let sz = ((nz as f32 + 0.5) * oh as f32 / nhu as f32).floor() as usize;
            let (sx, sz) = (sx.min(ow - 1), sz.min(oh - 1));
            let s = sz * ow + sx;
            out.mat[dst] = w.mat[s];
            out.biome[dst] = w.biome[s].min(max_b);
            out.tree[dst] = w.tree.get(s).copied().unwrap_or(0);
            // Heights: upscaling repeats whole blocks exactly; downscaling (or mixed) blends with
            // a bilinear sample in continuous source coordinates.
            let upscale = nwu >= ow && nhu >= oh;
            let h = if upscale {
                w.heights[s]
            } else {
                let fx =
                    ((nx as f32 + 0.5) * ow as f32 / nwu as f32 - 0.5).clamp(0.0, ow as f32 - 1.0);
                let fz =
                    ((nz as f32 + 0.5) * oh as f32 / nhu as f32 - 0.5).clamp(0.0, oh as f32 - 1.0);
                let x0 = fx.floor() as usize;
                let z0 = fz.floor() as usize;
                let x1 = (x0 + 1).min(ow - 1);
                let z1 = (z0 + 1).min(oh - 1);
                let (tx, tz) = (fx - x0 as f32, fz - z0 as f32);
                let h00 = w.heights[z0 * ow + x0];
                let h10 = w.heights[z0 * ow + x1];
                let h01 = w.heights[z1 * ow + x0];
                let h11 = w.heights[z1 * ow + x1];
                let top = h00 * (1.0 - tx) + h10 * tx;
                let bot = h01 * (1.0 - tx) + h11 * tx;
                top * (1.0 - tz) + bot * tz
            };
            out.heights[dst] = h.clamp(min_y, max_y);
            // Water surface keeps the nearest source value; dry columns stay dry.
            out.water[dst] = if w.water[s] > w.heights[s] {
                w.water[s]
            } else {
                out.heights[dst]
            };
        }
    }
    // Structures move with the map (their centre follows the scaled coordinate).
    for p in &mut out.structures {
        p.x = ((p.x as f32 + 0.5) * nwu as f32 / ow as f32)
            .floor()
            .clamp(0.0, nwu as f32 - 1.0) as i32;
        p.z = ((p.z as f32 + 0.5) * nhu as f32 / oh as f32)
            .floor()
            .clamp(0.0, nhu as f32 - 1.0) as i32;
    }
    // Scaling resamples every column, so layer paint would no longer line up; drop the layers.
    out.layers = None;
    Ok(out)
}

// ---------------------------------------------------------------------------
// Cut (crop / delete) a region, rectangular or chunk-aligned
// ---------------------------------------------------------------------------

/// How a cut treats the area it removes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CutMode {
    /// Close the hole: everything right/below moves over to fill it, or shrink the map when the
    /// cut touches the right/bottom edge.
    CloseGap,
    /// Leave the hole as empty flat ground (fill height) so the map size stays the same.
    FillHole,
    /// Crop the map to the rectangle (discard everything outside it).
    Crop,
}

impl CutMode {
    pub const ALL: [CutMode; 3] = [CutMode::CloseGap, CutMode::FillHole, CutMode::Crop];

    pub fn label(self) -> &'static str {
        match self {
            CutMode::CloseGap => "Cut out (close gap)",
            CutMode::FillHole => "Cut out (fill hole)",
            CutMode::Crop => "Crop to region",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            CutMode::CloseGap => {
                "Remove the region and pull the remaining map together; touching the right or bottom edge shrinks the map instead."
            }
            CutMode::FillHole => {
                "Remove the region and leave flat ground (fill height) in its place; the map keeps its size."
            }
            CutMode::Crop => "Keep only the region; everything outside it is discarded.",
        }
    }
}

/// A region in block coordinates `[x0, x1) x [z0, z1)`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: u32,
    pub z0: u32,
    pub x1: u32,
    pub z1: u32,
}

impl Rect {
    pub fn new(x0: u32, z0: u32, x1: u32, z1: u32) -> Rect {
        Rect {
            x0: x0.min(x1),
            z0: z0.min(z1),
            x1: x0.max(x1),
            z1: z0.max(z1),
        }
    }

    /// Snap outward to whole 16 x 16 chunks.
    /// Snap the rectangle outward to whole 16 x 16 chunks (clamped to the map for display; the
    /// cut itself clips to the map again).
    pub fn chunk_aligned(self) -> Rect {
        Rect {
            x0: self.x0 / 16 * 16,
            z0: self.z0 / 16 * 16,
            x1: self.x1.div_ceil(16) * 16,
            z1: self.z1.div_ceil(16) * 16,
        }
    }

    /// A centred window of `w` x `h` blocks in a map of `mw` x `mh`.
    pub fn centered(mw: u32, mh: u32, w: u32, h: u32) -> Rect {
        let w = w.min(mw).max(1);
        let h = h.min(mh).max(1);
        let x0 = (mw - w) / 2;
        let z0 = (mh - h) / 2;
        Rect {
            x0,
            z0,
            x1: x0 + w,
            z1: z0 + h,
        }
    }

    /// Clamp to the map bounds.
    pub fn clip(self, mw: u32, mh: u32) -> Rect {
        Rect {
            x0: self.x0.min(mw),
            z0: self.z0.min(mh),
            x1: self.x1.min(mw),
            z1: self.z1.min(mh),
        }
    }

    pub fn is_empty(self) -> bool {
        self.x1 <= self.x0 || self.z1 <= self.z0
    }

    pub fn width(self) -> u32 {
        self.x1.saturating_sub(self.x0)
    }

    pub fn height(self) -> u32 {
        self.z1.saturating_sub(self.z0)
    }

    pub fn blocks(self) -> u64 {
        self.width() as u64 * self.height() as u64
    }
}

/// Chunk count a rectangle covers (rounded up to whole chunks).
pub fn chunks_in(r: Rect) -> u64 {
    (r.width() as u64).div_ceil(16) * (r.height() as u64).div_ceil(16)
}

// ---------------------------------------------------------------------------
// Chunk selection (per-chunk grid pickers)
// ---------------------------------------------------------------------------

/// Size of a Minecraft chunk in blocks (also the cell size of the chunk grid).
pub const CHUNK: u32 = 16;

/// A set of whole 16 x 16 chunks over a map, used by the chunk-grid pickers in the
/// Cut / Crop and Resize dialogs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkSel {
    pub cols: u32,
    pub rows: u32,
    bits: Vec<bool>,
}

impl ChunkSel {
    /// An empty selection for a map of `width` x `height` blocks.
    pub fn for_map(width: u32, height: u32) -> ChunkSel {
        ChunkSel::new(width.div_ceil(CHUNK).max(1), height.div_ceil(CHUNK).max(1))
    }

    pub fn new(cols: u32, rows: u32) -> ChunkSel {
        ChunkSel {
            cols,
            rows,
            bits: vec![false; cols as usize * rows as usize],
        }
    }

    fn idx(&self, cx: u32, cy: u32) -> Option<usize> {
        (cx < self.cols && cy < self.rows).then(|| cy as usize * self.cols as usize + cx as usize)
    }

    pub fn get(&self, cx: u32, cy: u32) -> bool {
        self.idx(cx, cy).map(|i| self.bits[i]).unwrap_or(false)
    }

    pub fn set(&mut self, cx: u32, cy: u32, on: bool) {
        if let Some(i) = self.idx(cx, cy) {
            self.bits[i] = on;
        }
    }

    pub fn toggle(&mut self, cx: u32, cy: u32) {
        if let Some(i) = self.idx(cx, cy) {
            self.bits[i] = !self.bits[i];
        }
    }

    pub fn clear(&mut self) {
        for b in &mut self.bits {
            *b = false;
        }
    }

    pub fn select_all(&mut self) {
        for b in &mut self.bits {
            *b = true;
        }
    }

    /// Swap every selected chunk for an unselected one and the other way round.
    pub fn invert(&mut self) {
        for b in &mut self.bits {
            *b = !*b;
        }
    }

    /// Replace the selection with a rectangle of chunks `[cx0, cx1) x [cy0, cy1)`.
    pub fn set_chunk_rect(&mut self, cx0: u32, cy0: u32, cx1: u32, cy1: u32) {
        self.clear();
        let (ax, bx) = (cx0.min(cx1).min(self.cols), cx0.max(cx1).min(self.cols));
        let (az, bz) = (cy0.min(cy1).min(self.rows), cy0.max(cy1).min(self.rows));
        for cy in az..bz {
            for cx in ax..bx {
                self.set(cx, cy, true);
            }
        }
    }

    /// Replace the selection with every chunk touched by a block rectangle (snapped outward).
    pub fn set_block_rect(&mut self, map_w: u32, map_h: u32, r: Rect) {
        self.clear();
        let r = r.clip(map_w, map_h);
        if r.is_empty() {
            return;
        }
        let cx0 = r.x0 / CHUNK;
        let cy0 = r.z0 / CHUNK;
        let cx1 = ((r.x1 - 1) / CHUNK + 1).min(self.cols);
        let cy1 = ((r.z1 - 1) / CHUNK + 1).min(self.rows);
        for cy in cy0..cy1 {
            for cx in cx0..cx1 {
                self.set(cx, cy, true);
            }
        }
    }

    /// Number of selected chunks.
    pub fn count(&self) -> usize {
        self.bits.iter().filter(|b| **b).count()
    }

    /// Total number of chunks in the grid.
    pub fn total(&self) -> usize {
        self.bits.len()
    }

    pub fn is_empty(&self) -> bool {
        !self.bits.iter().any(|b| *b)
    }

    /// True when every chunk of the map is selected.
    pub fn is_all(&self) -> bool {
        self.bits.iter().all(|b| *b)
    }

    /// Bounding box of the selection in chunk coordinates, or `None` when empty.
    pub fn chunk_bbox(&self) -> Option<Rect> {
        let (mut x0, mut z0, mut x1, mut z1) = (u32::MAX, u32::MAX, 0, 0);
        let mut any = false;
        for cy in 0..self.rows {
            for cx in 0..self.cols {
                if self.get(cx, cy) {
                    any = true;
                    x0 = x0.min(cx);
                    z0 = z0.min(cy);
                    x1 = x1.max(cx + 1);
                    z1 = z1.max(cy + 1);
                }
            }
        }
        any.then(|| Rect::new(x0, z0, x1, z1))
    }

    /// Bounding box of the selection in block coordinates, clipped to the map.
    pub fn block_bbox(&self, map_w: u32, map_h: u32) -> Option<Rect> {
        let b = self.chunk_bbox()?;
        let r =
            Rect::new(b.x0 * CHUNK, b.z0 * CHUNK, b.x1 * CHUNK, b.z1 * CHUNK).clip(map_w, map_h);
        (!r.is_empty()).then_some(r)
    }

    /// When the selection is exactly one filled rectangle of chunks, return it in chunk
    /// coordinates (`x1`/`z1` exclusive).
    pub fn as_rect(&self) -> Option<Rect> {
        let b = self.chunk_bbox()?;
        let area = b.width() as usize * b.height() as usize;
        (self.count() == area).then_some(b)
    }

    /// Is the block at `(x, z)` inside a selected chunk?
    pub fn block_selected(&self, x: u32, z: u32) -> bool {
        self.get(x / CHUNK, z / CHUNK)
    }
}

// ---------------------------------------------------------------------------
// Cut (crop / delete) a region, rectangular or per chunk
// ---------------------------------------------------------------------------

fn cut_fill_levels(w: &WorldMap, fill_height: f32) -> (f32, f32) {
    let fill = fill_height.clamp(w.min_y() as f32, w.max_y() as f32);
    let dry = (fill - 1.0).clamp(w.min_y() as f32, w.max_y() as f32);
    (fill, dry)
}

/// Flatten the block rectangle `[x0, x1) x [z0, z1)` to dry flat ground.
fn clear_blocks(out: &mut WorldMap, x0: u32, z0: u32, x1: u32, z1: u32, fill: f32, dry: f32) {
    let mw = out.width as usize;
    for z in z0..z1 {
        for x in x0..x1 {
            let i = z as usize * mw + x as usize;
            out.heights[i] = fill;
            out.water[i] = dry;
            out.mat[i] = 0;
            out.biome[i] = 0;
            out.tree[i] = 0;
        }
    }
}

fn cut_crop(w: &WorldMap, r: Rect, fill: f32, dry: f32) -> WorldMap {
    let mw = w.width;
    let max_b = w.biomes.len().saturating_sub(1) as u8;
    let (nw, nh) = (r.width(), r.height());
    let n = nw as usize * nh as usize;
    let mut out = w.clone();
    out.width = nw;
    out.height = nh;
    out.heights = vec![fill; n];
    out.water = vec![dry; n];
    out.mat = vec![0; n];
    out.biome = vec![0; n];
    out.tree = vec![0; n];
    for nz in 0..nh {
        for nx in 0..nw {
            let s = (r.z0 + nz) as usize * mw as usize + (r.x0 + nx) as usize;
            let d = nz as usize * nw as usize + nx as usize;
            out.heights[d] = w.heights[s];
            out.water[d] = w.water[s];
            out.mat[d] = w.mat[s];
            out.biome[d] = w.biome[s].min(max_b);
            out.tree[d] = w.tree.get(s).copied().unwrap_or(0);
        }
    }
    out.structures.retain(|p| {
        let (px, pz) = (p.x as i64, p.z as i64);
        px >= r.x0 as i64 && px < r.x1 as i64 && pz >= r.z0 as i64 && pz < r.z1 as i64
    });
    for p in &mut out.structures {
        p.x = (p.x - r.x0 as i32).clamp(0, nw as i32 - 1);
        p.z = (p.z - r.z0 as i32).clamp(0, nh as i32 - 1);
    }
    if let Some(stack) = out.layers.as_deref().cloned() {
        let mut stack = stack;
        stack.crop_all(mw, w.height, r);
        out.layers = if stack.layers.is_empty() {
            None
        } else {
            Some(Box::new(stack))
        };
    }
    out.source_dir = w.source_dir.clone();
    out
}

fn cut_fill_hole_rect(w: &WorldMap, r: Rect, fill: f32, dry: f32) -> WorldMap {
    let mw = w.width;
    let mut out = w.clone();
    clear_blocks(&mut out, r.x0, r.z0, r.x1, r.z1, fill, dry);
    // Paint inside the hole is cleared from every layer; paint outside is untouched.
    if let Some(stack) = out.layers.as_deref_mut() {
        let in_hole = |k: u32| -> bool {
            let (x, z) = (k % mw, k / mw);
            x >= r.x0 && x < r.x1 && z >= r.z0 && z < r.z1
        };
        for l in &mut stack.layers {
            l.heights.retain(|k, _| !in_hole(*k));
            l.materials.retain(|k, _| !in_hole(*k));
            l.biomes.retain(|k, _| !in_hole(*k));
            l.water.retain(|k, _| !in_hole(*k));
        }
        stack.undos.clear();
        stack.redos.clear();
        stack.bump();
    }
    out.structures.retain(|p| {
        !(p.x >= r.x0 as i32 && p.x < r.x1 as i32 && p.z >= r.z0 as i32 && p.z < r.z1 as i32)
    });
    out
}

fn cut_close_gap(w: &WorldMap, r: Rect, fill: f32, dry: f32) -> Result<WorldMap, String> {
    let mw = w.width;
    let mh = w.height;
    let max_b = w.biomes.len().saturating_sub(1) as u8;
    // Close the gap: the cut disappears and the rest of the map slides together. A cut
    // spanning the full width/height only removes that band; a cut touching the right or
    // bottom edge trims the map; any other cut shrinks both sides that follow it.
    let full_w = r.width() >= mw;
    let full_h = r.height() >= mh;
    let close_right = !full_w && r.x1 >= mw;
    let close_bottom = !full_h && r.z1 >= mh;
    let (nw, gap_w) = if full_w {
        (mw, 0)
    } else if close_right {
        (r.x0, 0)
    } else {
        (mw - r.width(), r.width())
    };
    let (nh, gap_h) = if full_h {
        (mh, 0)
    } else if close_bottom {
        (r.z0, 0)
    } else {
        (mh - r.height(), r.height())
    };
    if nw == 0 || nh == 0 {
        return Err("That would cut away the whole map. Leave at least one row or column.".into());
    }
    let n = nw as usize * nh as usize;
    let mut out = w.clone();
    out.width = nw;
    out.height = nh;
    out.heights = vec![fill; n];
    out.water = vec![dry; n];
    out.mat = vec![0; n];
    out.biome = vec![0; n];
    out.tree = vec![0; n];
    for nz in 0..nh {
        // New row -> old row: rows below the cut pull from `+ gap_h`.
        let oz = if gap_h > 0 && nz >= r.z0 {
            (nz + gap_h).min(mh - 1)
        } else {
            nz.min(mh - 1)
        };
        for nx in 0..nw {
            let ox = if gap_w > 0 && nx >= r.x0 {
                (nx + gap_w).min(mw - 1)
            } else {
                nx.min(mw - 1)
            };
            let s = oz as usize * mw as usize + ox as usize;
            let d = nz as usize * nw as usize + nx as usize;
            out.heights[d] = w.heights[s];
            out.water[d] = w.water[s];
            out.mat[d] = w.mat[s];
            out.biome[d] = w.biome[s].min(max_b);
            out.tree[d] = w.tree.get(s).copied().unwrap_or(0);
        }
    }
    // Structures: drop those in the cut (or cut off by a trim), slide the rest.
    let mut kept = Vec::with_capacity(out.structures.len());
    for p in w.structures.iter() {
        let inside =
            p.x >= r.x0 as i32 && p.x < r.x1 as i32 && p.z >= r.z0 as i32 && p.z < r.z1 as i32;
        if inside {
            continue;
        }
        let mut q = p.clone();
        let mut nx = q.x;
        let mut nz = q.z;
        if gap_w > 0 && q.x >= r.x1 as i32 {
            nx -= gap_w as i32;
        }
        if close_right && q.x >= nw as i32 {
            continue;
        }
        if gap_h > 0 && q.z >= r.z1 as i32 {
            nz -= gap_h as i32;
        }
        if close_bottom && q.z >= nh as i32 {
            continue;
        }
        q.x = nx.clamp(0, nw as i32 - 1);
        q.z = nz.clamp(0, nh as i32 - 1);
        kept.push(q);
    }
    out.structures = kept;
    // Move layer data with the remaining map; columns that were cut (or trimmed) are gone.
    if let Some(stack) = out.layers.as_deref().cloned() {
        let mut stack = stack;
        for l in &mut stack.layers {
            let map_x = |x: i64| -> Option<i64> {
                if close_right {
                    (x < nw as i64).then_some(x)
                } else if gap_w > 0 && x >= r.x1 as i64 {
                    Some(x - gap_w as i64)
                } else {
                    Some(x)
                }
            };
            let map_z = |z: i64| -> Option<i64> {
                if close_bottom {
                    (z < nh as i64).then_some(z)
                } else if gap_h > 0 && z >= r.z1 as i64 {
                    Some(z - gap_h as i64)
                } else {
                    Some(z)
                }
            };
            let remap_key = |k: u32| -> Option<u32> {
                let x = (k % mw) as i64;
                let z = (k / mw) as i64;
                let inside =
                    x >= r.x0 as i64 && x < r.x1 as i64 && z >= r.z0 as i64 && z < r.z1 as i64;
                if inside {
                    return None;
                }
                let nx = map_x(x)?;
                let nz = map_z(z)?;
                if nx < 0 || nz < 0 || nx >= nw as i64 || nz >= nh as i64 {
                    None
                } else {
                    Some(nz as u32 * nw + nx as u32)
                }
            };
            l.heights = std::mem::take(&mut l.heights)
                .into_iter()
                .filter_map(|(k, d)| remap_key(k).map(|nk| (nk, d)))
                .collect();
            l.materials = std::mem::take(&mut l.materials)
                .into_iter()
                .filter_map(|(k, v)| remap_key(k).map(|n| (n, v)))
                .collect();
            l.biomes = std::mem::take(&mut l.biomes)
                .into_iter()
                .filter_map(|(k, v)| remap_key(k).map(|n| (n, v)))
                .collect();
            l.water = std::mem::take(&mut l.water)
                .into_iter()
                .filter_map(|(k, v)| remap_key(k).map(|n| (n, v)))
                .collect();
        }
        stack.undos.clear();
        stack.redos.clear();
        stack.bump();
        out.layers = if stack.layers.is_empty() {
            None
        } else {
            Some(Box::new(stack))
        };
    }
    Ok(out)
}

/// Cut `rect` out of the map according to `mode`.
///
/// Structures inside the cut are removed; the rest move with the map (or are dropped when outside
/// a crop). A cut that spans the whole map is refused.
pub fn cut_region(
    w: &WorldMap,
    rect: Rect,
    mode: CutMode,
    fill_height: f32,
) -> Result<WorldMap, String> {
    let mw = w.width;
    let mh = w.height;
    let r = rect.clip(mw, mh);
    if r.is_empty() {
        return Err("The selected region is empty.".into());
    }
    if r.width() >= mw && r.height() >= mh {
        return Err("That region is the whole map. Leave at least one row or column.".into());
    }
    let (fill, dry) = cut_fill_levels(w, fill_height);
    match mode {
        CutMode::Crop => Ok(cut_crop(w, r, fill, dry)),
        CutMode::FillHole => Ok(cut_fill_hole_rect(w, r, fill, dry)),
        CutMode::CloseGap => cut_close_gap(w, r, fill, dry),
    }
}

fn chunk_selection_rect(sel: &ChunkSel) -> Option<Rect> {
    let cb = sel.as_rect()?;
    Some(Rect::new(
        cb.x0 * CHUNK,
        cb.z0 * CHUNK,
        cb.x1 * CHUNK,
        cb.z1 * CHUNK,
    ))
}

const CLOSE_GAP_NEEDS_RECT: &str =
    "Close gap needs a single rectangular block of chunks. Select one rectangle, or use Fill hole / Crop.";

/// Resulting map size when cutting the selected chunks out of a `mw` x `mh` map, or the
/// reason the selection cannot be cut that way.
pub fn cut_chunks_size(
    mw: u32,
    mh: u32,
    sel: &ChunkSel,
    mode: CutMode,
) -> Result<(u32, u32), String> {
    if sel.cols != mw.div_ceil(CHUNK) || sel.rows != mh.div_ceil(CHUNK) {
        return Err("The chunk selection does not match the map size.".into());
    }
    if sel.is_empty() {
        return Err("The selection is empty.".into());
    }
    if sel.is_all() {
        return Err("That would remove the whole map. Use Resize instead.".into());
    }
    match mode {
        CutMode::FillHole => Ok((mw, mh)),
        CutMode::Crop => {
            let r = sel
                .block_bbox(mw, mh)
                .ok_or_else(|| "The selection is empty.".to_string())?;
            Ok((r.width(), r.height()))
        }
        CutMode::CloseGap => {
            let full = chunk_selection_rect(sel).ok_or_else(|| CLOSE_GAP_NEEDS_RECT.to_string())?;
            let r = full.clip(mw, mh);
            let full_w = r.width() >= mw;
            let full_h = r.height() >= mh;
            let close_right = !full_w && r.x1 >= mw;
            let close_bottom = !full_h && r.z1 >= mh;
            let nw = if full_w {
                mw
            } else if close_right {
                r.x0
            } else {
                mw - r.width()
            };
            let nh = if full_h {
                mh
            } else if close_bottom {
                r.z0
            } else {
                mh - r.height()
            };
            if nw == 0 || nh == 0 {
                return Err(
                    "That would cut away the whole map. Leave at least one row or column.".into(),
                );
            }
            Ok((nw, nh))
        }
    }
}

/// Cut the selected chunks out of the map according to `mode`.
///
/// * `FillHole`: every selected chunk is flattened to the fill height; the map keeps its size.
/// * `Crop`: keep only the chunk bounding box of the selection; chunks inside that box that are
///   not selected are flattened to the fill height as well.
/// * `CloseGap`: only a single rectangular block of chunks can slide together (a band or an
///   edge cut trims the map, any other rectangle closes the gap).
///
/// Structures and layer paint in removed chunks are dropped; everything else moves with the map.
pub fn cut_chunks(
    w: &WorldMap,
    sel: &ChunkSel,
    mode: CutMode,
    fill_height: f32,
) -> Result<WorldMap, String> {
    let mw = w.width;
    let mh = w.height;
    cut_chunks_size(mw, mh, sel, mode)?;
    let (fill, dry) = cut_fill_levels(w, fill_height);
    match mode {
        CutMode::CloseGap => {
            let full = chunk_selection_rect(sel).ok_or_else(|| CLOSE_GAP_NEEDS_RECT.to_string())?;
            cut_close_gap(w, full.clip(mw, mh), fill, dry)
        }
        CutMode::Crop => {
            let r = sel
                .block_bbox(mw, mh)
                .ok_or_else(|| "The selection is empty.".to_string())?;
            let cb = sel
                .chunk_bbox()
                .ok_or_else(|| "The selection is empty.".to_string())?;
            let mut out = cut_crop(w, r, fill, dry);
            let (nw, nh) = (out.width, out.height);
            // Chunks inside the crop box that were not selected are flattened flat ground.
            for cy in cb.z0..cb.z1 {
                for cx in cb.x0..cb.x1 {
                    if sel.get(cx, cy) {
                        continue;
                    }
                    let x0 = (cx - cb.x0) * CHUNK;
                    let z0 = (cy - cb.z0) * CHUNK;
                    let x1 = (x0 + CHUNK).min(nw);
                    let z1 = (z0 + CHUNK).min(nh);
                    if x0 < x1 && z0 < z1 {
                        clear_blocks(&mut out, x0, z0, x1, z1, fill, dry);
                    }
                }
            }
            // Structures outside the selected chunks go too (their coordinates are now relative
            // to the crop box, so translate back before looking the chunk up).
            out.structures.retain(|p| {
                let (ox, oz) = (p.x + r.x0 as i32, p.z + r.z0 as i32);
                ox >= 0 && oz >= 0 && sel.block_selected(ox as u32, oz as u32)
            });
            // Paint in the flattened chunks is cleared from every layer too.
            if let Some(stack) = out.layers.as_deref_mut() {
                for l in &mut stack.layers {
                    let keep = |k: &u32| -> bool {
                        let (x, z) = (*k % nw, *k / nw);
                        sel.block_selected(r.x0 + x, r.z0 + z)
                    };
                    l.heights.retain(|k, _| keep(k));
                    l.materials.retain(|k, _| keep(k));
                    l.biomes.retain(|k, _| keep(k));
                    l.water.retain(|k, _| keep(k));
                }
                stack.undos.clear();
                stack.redos.clear();
                stack.bump();
            }
            Ok(out)
        }
        CutMode::FillHole => {
            let mut out = w.clone();
            for cy in 0..sel.rows {
                for cx in 0..sel.cols {
                    if !sel.get(cx, cy) {
                        continue;
                    }
                    let x0 = cx * CHUNK;
                    let z0 = cy * CHUNK;
                    let x1 = (x0 + CHUNK).min(mw);
                    let z1 = (z0 + CHUNK).min(mh);
                    if x0 < x1 && z0 < z1 {
                        clear_blocks(&mut out, x0, z0, x1, z1, fill, dry);
                    }
                }
            }
            // Paint inside the hole is cleared from every layer; paint outside is untouched.
            if let Some(stack) = out.layers.as_deref_mut() {
                let in_hole = |k: u32| -> bool {
                    let (x, z) = (k % mw, k / mw);
                    sel.block_selected(x, z)
                };
                for l in &mut stack.layers {
                    l.heights.retain(|k, _| !in_hole(*k));
                    l.materials.retain(|k, _| !in_hole(*k));
                    l.biomes.retain(|k, _| !in_hole(*k));
                    l.water.retain(|k, _| !in_hole(*k));
                }
                stack.undos.clear();
                stack.redos.clear();
                stack.bump();
            }
            out.structures
                .retain(|p| p.x < 0 || p.z < 0 || !sel.block_selected(p.x as u32, p.z as u32));
            Ok(out)
        }
    }
}

// ---------------------------------------------------------------------------
// Whole-map smoothing and global height operations
// ---------------------------------------------------------------------------

/// Smooth every height column with a separable 1-2-1 binomial kernel. `passes` repeats the filter
/// so detail melts away progressively. Water levels follow the land where the column was wet (the
/// sheet stays at its old height unless the terrain rises past it); heights are clamped to the
/// map's Y range.
pub fn smooth_heights(w: &mut WorldMap, passes: u32) {
    let (wu, hu) = (w.width as usize, w.height as usize);
    if wu < 3 || hu < 3 || passes == 0 {
        return;
    }
    let n = wu * hu;
    let min_y = w.min_y() as f32;
    let max_y = w.max_y() as f32;
    let mut src = w.heights.clone();
    let mut tmp = vec![0f32; n];
    let kernel = |a: f32, b: f32, c: f32| a * 0.25 + b * 0.5 + c * 0.25;
    for _ in 0..passes {
        // Horizontal.
        for z in 0..hu {
            let row = z * wu;
            for x in 0..wu {
                let l = src[row + x.saturating_sub(1)];
                let m = src[row + x];
                let r = src[row + (x + 1).min(wu - 1)];
                tmp[row + x] = kernel(l, m, r);
            }
        }
        // Vertical.
        for z in 0..hu {
            let zu = z.saturating_sub(1);
            let zd = (z + 1).min(hu - 1);
            for x in 0..wu {
                src[z * wu + x] = kernel(tmp[zu * wu + x], tmp[z * wu + x], tmp[zd * wu + x]);
            }
        }
    }
    for i in 0..n {
        let was_wet = w.water[i] > w.heights[i];
        let h = src[i].clamp(min_y, max_y);
        w.heights[i] = h;
        if was_wet {
            // Keep the old water sheet, but never leave a wet column with water below the land.
            w.water[i] = w.water[i].max(h);
        } else if w.water[i] > h {
            w.water[i] = h;
        }
    }
}

/// A one-click global height operation that can be applied as an undoable step.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum GlobalOp {
    #[default]
    Erode,
    Smooth,
    Sharpen,
    Terrace,
    Noise,
}

impl GlobalOp {
    pub const ALL: [GlobalOp; 5] = [
        GlobalOp::Erode,
        GlobalOp::Smooth,
        GlobalOp::Sharpen,
        GlobalOp::Terrace,
        GlobalOp::Noise,
    ];

    pub fn label(self) -> &'static str {
        match self {
            GlobalOp::Erode => "Shift heights",
            GlobalOp::Smooth => "Smooth",
            GlobalOp::Sharpen => "Sharpen ridges",
            GlobalOp::Terrace => "Terrace steps",
            GlobalOp::Noise => "Add noise",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            GlobalOp::Erode => {
                "Add the amount below to every column (negative lowers the whole map)."
            }
            GlobalOp::Smooth => {
                "Binomial blur passes: melts block noise while keeping broad shapes."
            }
            GlobalOp::Sharpen => "High-pass boost that brings out ridges and peaks.",
            GlobalOp::Terrace => {
                "Quantise heights into flat steps of the given size (stepped mesas)."
            }
            GlobalOp::Noise => "Deterministic value noise added to (or subtracted from) heights.",
        }
    }
}

/// Apply a global height operation in place with the given amount.
///
/// * `Erode` adds `amount` blocks to every height (negative lowers).
/// * `Smooth` runs `amount.round().max(1)` blur passes.
/// * `Sharpen` adds `amount` times the high-pass (original - 4-neighbour mean).
/// * `Terrace` quantises to steps of `amount.max(1)` blocks around the map midpoint.
/// * `Noise` adds `amount` amplitude of seeded value noise.
pub fn apply_global_op(w: &mut WorldMap, op: GlobalOp, amount: f32, seed: u32) {
    let min_y = w.min_y() as f32;
    let max_y = w.max_y() as f32;
    let (wu, hu) = (w.width as usize, w.height as usize);
    let n = wu * hu;
    if n == 0 {
        return;
    }
    match op {
        GlobalOp::Erode => {
            for h in w.heights.iter_mut() {
                *h = (*h + amount).clamp(min_y, max_y);
            }
        }
        GlobalOp::Smooth => {
            smooth_heights(w, amount.round().max(1.0) as u32);
        }
        GlobalOp::Sharpen => {
            if wu < 3 || hu < 3 {
                return;
            }
            let src = w.heights.clone();
            let at = |x: usize, z: usize| src[z * wu + x];
            for z in 0..hu {
                for x in 0..wu {
                    let xl = x.saturating_sub(1);
                    let xr = (x + 1).min(wu - 1);
                    let zu = z.saturating_sub(1);
                    let zd = (z + 1).min(hu - 1);
                    let mean = (at(xl, z) + at(xr, z) + at(x, zu) + at(x, zd)) * 0.25;
                    let hp = at(x, z) - mean;
                    w.heights[z * wu + x] = (at(x, z) + hp * amount).clamp(min_y, max_y);
                }
            }
        }
        GlobalOp::Terrace => {
            let step = amount.abs().max(1.0);
            let mid = (min_y + max_y) * 0.5;
            for h in w.heights.iter_mut() {
                let q = ((*h - mid) / step).round() * step + mid;
                *h = q.clamp(min_y, max_y);
            }
        }
        GlobalOp::Noise => {
            let a = amount.abs();
            for z in 0..hu {
                for x in 0..wu {
                    let v = world::value_noise(x as i32, z as i32, 24, seed);
                    let n01 = (v & 0xffff) as f32 / 65535.0;
                    w.heights[z * wu + x] =
                        (w.heights[z * wu + x] + (n01 - 0.5) * 2.0 * a).clamp(min_y, max_y);
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Layer stack (WorldPainter-style non-destructive layers)
// ---------------------------------------------------------------------------

/// One layer: height deltas on top of the base map plus optional per-block paint.
///
/// `heights` is stored as a sparse list of `(index, delta)` pairs so large layers with a few
/// edited columns stay small on disk and cheap to composite. `materials`, `biomes`, `water` and
/// `trees` are sparse maps keyed by column index (`z * width + x`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Layer {
    pub id: u32,
    pub name: String,
    /// Height delta applied on top of the base map (and earlier layers), keyed by column index.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub heights: BTreeMap<u32, f32>,
    /// Painted material per block.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub materials: HashMap<u32, u8>,
    /// Painted biome per block.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub biomes: HashMap<u32, u8>,
    /// Painted water level per block.
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub water: HashMap<u32, f32>,
}

impl Layer {
    /// A fresh empty layer.
    pub fn empty(id: u32, name: &str) -> Layer {
        Layer {
            id,
            name: name.to_string(),
            ..Layer::default()
        }
    }

    /// True when the layer changes nothing.
    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
            && self.materials.is_empty()
            && self.biomes.is_empty()
            && self.water.is_empty()
    }

    /// How many distinct blocks this layer touches at all.
    pub fn touched(&self) -> usize {
        let mut keys = std::collections::HashSet::new();
        for k in self.heights.keys() {
            keys.insert(*k);
        }
        for k in self.materials.keys() {
            keys.insert(*k);
        }
        for k in self.biomes.keys() {
            keys.insert(*k);
        }
        for k in self.water.keys() {
            keys.insert(*k);
        }
        keys.len()
    }

    /// Height delta at column `k`.
    pub fn height_at(&self, k: u32) -> f32 {
        self.heights.get(&k).copied().unwrap_or(0.0)
    }

    /// Add `delta` to the height delta at column `k` (removing the entry when it becomes zero).
    pub fn add_height(&mut self, k: u32, delta: f32) {
        if let Some(v) = self.heights.get_mut(&k) {
            *v += delta;
            if v.abs() < 1e-4 {
                self.heights.remove(&k);
            }
        } else if delta.abs() >= 1e-4 {
            self.heights.insert(k, delta);
        }
    }

    /// Set the height delta at column `k` (removing the entry when it is ~zero).
    pub fn set_height(&mut self, k: u32, delta: f32) {
        let cur = self.height_at(k);
        self.add_height(k, delta - cur);
    }

    /// Scale every height delta by `factor` (layer strength slider).
    pub fn scale_heights(&mut self, factor: f32) {
        for d in self.heights.values_mut() {
            *d *= factor;
        }
        self.heights.retain(|_, d| d.abs() >= 1e-5);
    }

    /// Move this layer's data when the canvas changes from `old_w` x `old_h` to `new_w` x `new_h`
    /// with the old map's origin at `(ox, oz)` in the new map. Columns outside the new map are
    /// dropped.
    pub fn remap(&mut self, old_w: u32, old_h: u32, new_w: u32, new_h: u32, ox: i32, oz: i32) {
        let remap_key = |k: u32| -> Option<u32> {
            let x = (k % old_w.max(1)) as i64 + ox as i64;
            let z = (k / old_w.max(1)) as i64 + oz as i64;
            if x < 0 || z < 0 || x >= new_w as i64 || z >= new_h as i64 {
                None
            } else {
                Some(z as u32 * new_w + x as u32)
            }
        };
        self.heights = std::mem::take(&mut self.heights)
            .into_iter()
            .filter_map(|(k, d)| remap_key(k).map(|nk| (nk, d)))
            .collect();
        self.materials = std::mem::take(&mut self.materials)
            .into_iter()
            .filter_map(|(k, v)| remap_key(k).map(|n| (n, v)))
            .collect();
        self.biomes = std::mem::take(&mut self.biomes)
            .into_iter()
            .filter_map(|(k, v)| remap_key(k).map(|n| (n, v)))
            .collect();
        self.water = std::mem::take(&mut self.water)
            .into_iter()
            .filter_map(|(k, v)| remap_key(k).map(|n| (n, v)))
            .collect();
        let _ = old_h;
    }

    /// Copy of this layer with a new id and name.
    fn copy_as(&self, id: u32, name: &str) -> Layer {
        Layer {
            id,
            name: name.to_string(),
            ..self.clone()
        }
    }
}

/// One reversible step on the layer stack, for the Layers panel's own undo history.
#[derive(Clone, Debug)]
pub enum LayerEdit {
    Add {
        layer: Layer,
        index: usize,
        visible: bool,
    },
    Remove {
        layer: Layer,
        index: usize,
        visible: bool,
    },
    Move {
        from: usize,
        to: usize,
    },
    /// `before` is the layer state before a paint/clear/scale operation.
    Changed {
        before: Layer,
        after: Layer,
        index: usize,
    },
    Rename {
        before: String,
        after: String,
        index: usize,
    },
    Visibility {
        index: usize,
        before: bool,
        after: bool,
    },
}

/// The layer stack shown in the Layers panel and composed into the viewports.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayerStack {
    pub layers: Vec<Layer>,
    /// Index of the layer selected for painting.
    #[serde(default)]
    pub active: usize,
    /// Per-layer visibility (parallel to `layers`).
    #[serde(default)]
    pub visible: Vec<bool>,
    /// Per-layer opacity in `0..=1` (parallel to `layers`); scales height deltas on composite.
    #[serde(default)]
    pub opacity: Vec<f32>,
    #[serde(skip)]
    pub revision: u64,
    #[serde(skip)]
    next_id: u32,
    #[serde(skip)]
    undos: Vec<LayerEdit>,
    #[serde(skip)]
    redos: Vec<LayerEdit>,
}

impl Default for LayerStack {
    fn default() -> Self {
        LayerStack::new()
    }
}

impl LayerStack {
    pub fn new() -> LayerStack {
        LayerStack {
            layers: Vec::new(),
            active: 0,
            visible: Vec::new(),
            opacity: Vec::new(),
            revision: 1,
            next_id: 1,
            undos: Vec::new(),
            redos: Vec::new(),
        }
    }

    /// Normalise the parallel arrays and id counter after loading from disk.
    pub fn repair(&mut self) {
        let n = self.layers.len();
        self.visible.resize(n, true);
        self.opacity.resize(n, 1.0);
        self.visible.truncate(n);
        self.opacity.truncate(n);
        for o in &mut self.opacity {
            if !o.is_finite() {
                *o = 1.0;
            }
            *o = o.clamp(0.0, 1.0);
        }
        if n > 0 {
            self.active = self.active.min(n - 1);
        } else {
            self.active = 0;
        }
        self.next_id = self.next_id.max(
            self.layers
                .iter()
                .map(|l| l.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
        );
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    pub fn active_layer(&self) -> Option<&Layer> {
        self.layers.get(self.active)
    }

    pub fn active_layer_mut(&mut self) -> Option<&mut Layer> {
        let i = self.active;
        self.layers.get_mut(i)
    }

    /// Whether layer `i` is currently visible.
    pub fn is_visible(&self, i: usize) -> bool {
        self.visible.get(i).copied().unwrap_or(true)
    }

    pub fn set_visible(&mut self, i: usize, on: bool) {
        if i < self.layers.len() {
            self.visible.resize(self.layers.len(), true);
            let before = self.visible[i];
            if before == on {
                return;
            }
            self.visible[i] = on;
            self.undos.push(LayerEdit::Visibility {
                index: i,
                before,
                after: on,
            });
            self.redos.clear();
            self.bump();
        }
    }

    /// Opacity of layer `i` in `0..=1`.
    pub fn opacity(&self, i: usize) -> f32 {
        self.opacity.get(i).copied().unwrap_or(1.0)
    }

    pub fn set_opacity(&mut self, i: usize, v: f32) {
        if i < self.layers.len() {
            self.opacity.resize(self.layers.len(), 1.0);
            self.opacity[i] = v.clamp(0.0, 1.0);
            self.bump();
        }
    }

    /// Any layer visible and non-empty? Used to skip the compositing pass.
    pub fn has_visible_content(&self) -> bool {
        self.layers
            .iter()
            .enumerate()
            .any(|(i, l)| self.is_visible(i) && !l.is_empty() && self.opacity(i) > 0.0)
    }

    /// Bump the revision so cached previews and composites refresh.
    pub fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    /// Add a layer above the active one and make it active.
    pub fn add_layer(&mut self, name: Option<&str>) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let name = name
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("Layer {}", self.layers.len() + 1));
        let layer = Layer::empty(id, &name);
        let index = (self.active + 1).min(self.layers.len());
        self.layers.insert(index, layer.clone());
        self.visible.resize(self.layers.len(), true);
        self.visible.insert(index, true);
        self.visible.truncate(self.layers.len());
        self.opacity.resize(self.layers.len(), 1.0);
        self.opacity.insert(index, 1.0);
        self.opacity.truncate(self.layers.len());
        self.active = index;
        self.undos.push(LayerEdit::Add {
            layer,
            index,
            visible: true,
        });
        self.redos.clear();
        self.bump();
        index
    }

    /// Duplicate layer `i` above itself.
    pub fn duplicate(&mut self, i: usize) -> Option<usize> {
        let src = self.layers.get(i)?.clone();
        let id = self.next_id;
        self.next_id += 1;
        let copy = src.copy_as(id, &format!("{} copy", src.name));
        let index = i + 1;
        self.layers.insert(index, copy.clone());
        self.visible.resize(self.layers.len(), true);
        self.visible.insert(index, true);
        self.visible.truncate(self.layers.len());
        self.opacity.resize(self.layers.len(), 1.0);
        self.opacity.insert(index, 1.0);
        self.opacity.truncate(self.layers.len());
        self.active = index;
        self.undos.push(LayerEdit::Add {
            layer: copy,
            index,
            visible: true,
        });
        self.redos.clear();
        self.bump();
        Some(index)
    }

    /// Remove layer `i`.
    pub fn remove(&mut self, i: usize) -> Option<Layer> {
        if i >= self.layers.len() {
            return None;
        }
        let layer = self.layers.remove(i);
        let vis = if i < self.visible.len() {
            self.visible.remove(i)
        } else {
            true
        };
        if i < self.opacity.len() {
            self.opacity.remove(i);
        }
        self.active = self.active.min(self.layers.len().saturating_sub(1));
        self.undos.push(LayerEdit::Remove {
            layer: layer.clone(),
            index: i,
            visible: vis,
        });
        self.redos.clear();
        self.bump();
        Some(layer)
    }

    /// Move layer `from` to `to` (both are final indices).
    pub fn move_layer(&mut self, from: usize, to: usize) {
        if from >= self.layers.len() || to >= self.layers.len() || from == to {
            return;
        }
        let l = self.layers.remove(from);
        self.layers.insert(to, l);
        if from < self.visible.len() && to < self.visible.len() {
            let v = self.visible.remove(from);
            self.visible.insert(to, v);
        }
        if from < self.opacity.len() && to < self.opacity.len() {
            let v = self.opacity.remove(from);
            self.opacity.insert(to, v);
        }
        self.active = to;
        self.undos.push(LayerEdit::Move { from, to });
        self.redos.clear();
        self.bump();
    }

    /// Rename layer `i`.
    pub fn rename(&mut self, i: usize, name: &str) {
        let Some(l) = self.layers.get_mut(i) else {
            return;
        };
        let before = l.name.clone();
        if before == name {
            return;
        }
        l.name = name.to_string();
        self.undos.push(LayerEdit::Rename {
            before,
            after: name.to_string(),
            index: i,
        });
        self.redos.clear();
        self.bump();
    }

    /// Record a finished paint/edit on layer `i`.
    pub fn record_change(&mut self, i: usize, before: Layer) {
        let Some(after) = self.layers.get(i).cloned() else {
            return;
        };
        self.undos.push(LayerEdit::Changed {
            before,
            after,
            index: i,
        });
        self.redos.clear();
        self.bump();
    }

    /// Clear the pixels of layer `i` (keeps the layer).
    pub fn clear_layer(&mut self, i: usize) {
        let Some(l) = self.layers.get_mut(i) else {
            return;
        };
        let before = l.clone();
        l.heights.clear();
        l.materials.clear();
        l.biomes.clear();
        l.water.clear();
        self.record_change(i, before);
    }

    /// Undo the last layer edit.
    pub fn undo(&mut self) -> bool {
        let Some(e) = self.undos.pop() else {
            return false;
        };
        match e.clone() {
            LayerEdit::Add { index, .. } => {
                if index < self.layers.len() {
                    self.layers.remove(index);
                    if index < self.visible.len() {
                        self.visible.remove(index);
                    }
                    if index < self.opacity.len() {
                        self.opacity.remove(index);
                    }
                    self.active = self.active.min(self.layers.len().saturating_sub(1));
                }
            }
            LayerEdit::Remove {
                layer,
                index,
                visible,
            } => {
                let index = index.min(self.layers.len());
                self.layers.insert(index, layer);
                let vi = index.min(self.visible.len());
                self.visible.insert(vi, visible);
                let oi = index.min(self.opacity.len());
                self.opacity.insert(oi, 1.0);
                self.active = index;
            }
            LayerEdit::Move { from, to } => {
                if from < self.layers.len() && to < self.layers.len() {
                    let l = self.layers.remove(to);
                    self.layers.insert(from, l);
                    if from < self.visible.len() && to < self.visible.len() {
                        let v = self.visible.remove(to);
                        self.visible.insert(from, v);
                    }
                    if from < self.opacity.len() && to < self.opacity.len() {
                        let v = self.opacity.remove(to);
                        self.opacity.insert(from, v);
                    }
                    self.active = from;
                }
            }
            LayerEdit::Changed { before, index, .. } => {
                if let Some(slot) = self.layers.get_mut(index) {
                    *slot = before;
                    self.active = index;
                }
            }
            LayerEdit::Rename { before, index, .. } => {
                if let Some(l) = self.layers.get_mut(index) {
                    l.name = before;
                }
            }
            LayerEdit::Visibility { index, before, .. } => {
                if let Some(v) = self.visible.get_mut(index) {
                    *v = before;
                }
            }
        }
        self.redos.push(e);
        self.bump();
        true
    }

    /// Redo the last undone layer edit.
    pub fn redo(&mut self) -> bool {
        let Some(e) = self.redos.pop() else {
            return false;
        };
        match e.clone() {
            LayerEdit::Add {
                layer,
                index,
                visible,
            } => {
                let index = index.min(self.layers.len());
                self.layers.insert(index, layer);
                let vi = index.min(self.visible.len());
                self.visible.insert(vi, visible);
                let oi = index.min(self.opacity.len());
                self.opacity.insert(oi, 1.0);
                self.active = index;
            }
            LayerEdit::Remove { index, .. } => {
                if index < self.layers.len() {
                    self.layers.remove(index);
                    if index < self.visible.len() {
                        self.visible.remove(index);
                    }
                    if index < self.opacity.len() {
                        self.opacity.remove(index);
                    }
                    self.active = self.active.min(self.layers.len().saturating_sub(1));
                }
            }
            LayerEdit::Move { from, to } => {
                if from < self.layers.len() && to < self.layers.len() {
                    let l = self.layers.remove(from);
                    self.layers.insert(to, l);
                    if from < self.visible.len() && to < self.visible.len() {
                        let v = self.visible.remove(from);
                        self.visible.insert(to, v);
                    }
                    if from < self.opacity.len() && to < self.opacity.len() {
                        let v = self.opacity.remove(from);
                        self.opacity.insert(to, v);
                    }
                    self.active = to;
                }
            }
            LayerEdit::Changed { after, index, .. } => {
                if let Some(slot) = self.layers.get_mut(index) {
                    *slot = after;
                    self.active = index;
                }
            }
            LayerEdit::Rename { after, index, .. } => {
                if let Some(l) = self.layers.get_mut(index) {
                    l.name = after;
                }
            }
            LayerEdit::Visibility { index, after, .. } => {
                if let Some(v) = self.visible.get_mut(index) {
                    *v = after;
                }
            }
        }
        self.undos.push(e);
        self.bump();
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undos.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redos.is_empty()
    }

    /// Move `from` up or down one slot (for the panel's up/down buttons).
    pub fn shift(&mut self, from: usize, up: bool) -> usize {
        if up && from > 0 {
            self.move_layer(from, from - 1);
            from - 1
        } else if !up && from + 1 < self.layers.len() {
            self.move_layer(from, from + 1);
            from + 1
        } else {
            from
        }
    }

    /// Composite the visible layers above `base`. The base map is never modified.
    ///
    /// Layers are applied bottom to top. Height deltas add (scaled by the layer's opacity) and
    /// are clamped to the map's Y range; material, biome, water and tree paint overwrite the
    /// layers below them.
    pub fn composite(&self, base: &WorldMap) -> Composite {
        let (wu, hu) = (base.width as usize, base.height as usize);
        let n = wu * hu;
        let mut out = base.clone();
        out.layers = None;
        let min_y = base.min_y() as f32;
        let max_y = base.max_y() as f32;
        let max_m = base.terrain.len().saturating_sub(1).min(9) as u8;
        let max_b = base.biomes.len().saturating_sub(1) as u8;
        let mut any = false;
        for (i, l) in self.layers.iter().enumerate() {
            if !self.is_visible(i) || l.is_empty() {
                continue;
            }
            let op = self.opacity(i);
            if op <= 0.0 {
                continue;
            }
            let mut touched = false;
            for (&k, &d) in &l.heights {
                let k = k as usize;
                if k >= n {
                    continue;
                }
                let dd = d * op;
                if dd == 0.0 {
                    continue;
                }
                touched = true;
                let h = (out.heights[k] + dd).clamp(min_y, max_y);
                out.heights[k] = h;
                if out.water[k] > h {
                    out.water[k] = h;
                }
            }
            for (&k, &m) in &l.materials {
                let k = k as usize;
                if k < n {
                    touched = true;
                    out.mat[k] = m.min(max_m);
                }
            }
            for (&k, &b) in &l.biomes {
                let k = k as usize;
                if k < n {
                    touched = true;
                    out.biome[k] = b.min(max_b);
                }
            }
            for (&k, &wl) in &l.water {
                let k = k as usize;
                if k < n {
                    touched = true;
                    out.water[k] = wl.clamp(min_y - 1.0, max_y);
                }
            }
            any |= touched;
        }
        Composite { world: out, any }
    }

    /// Merge layer `i` into `base` (adding its height deltas and applying its paint) and remove
    /// it. Returns the removed layer's name.
    pub fn merge_into(&mut self, i: usize, base: &mut WorldMap) -> Option<String> {
        let l = self.layers.get(i)?.clone();
        let (wu, hu) = (base.width as usize, base.height as usize);
        let n = wu * hu;
        let min_y = base.min_y() as f32;
        let max_y = base.max_y() as f32;
        let op = self.opacity(i);
        let visible = self.is_visible(i);
        if visible && op > 0.0 {
            for (&k, &d) in &l.heights {
                let k = k as usize;
                if k >= n {
                    continue;
                }
                let dd = d * op;
                if dd == 0.0 {
                    continue;
                }
                let h = (base.heights[k] + dd).clamp(min_y, max_y);
                base.heights[k] = h;
                if base.water[k] > h {
                    base.water[k] = h;
                }
            }
            let max_m = base.terrain.len().saturating_sub(1).min(9) as u8;
            let max_b = base.biomes.len().saturating_sub(1) as u8;
            for (&k, &m) in &l.materials {
                let k = k as usize;
                if k < n {
                    base.mat[k] = m.min(max_m);
                }
            }
            for (&k, &b) in &l.biomes {
                let k = k as usize;
                if k < n {
                    base.biome[k] = b.min(max_b);
                }
            }
            for (&k, &wl) in &l.water {
                let k = k as usize;
                if k < n {
                    base.water[k] = wl.clamp(min_y - 1.0, max_y);
                }
            }
        }
        self.layers.remove(i);
        if i < self.visible.len() {
            self.visible.remove(i);
        }
        if i < self.opacity.len() {
            self.opacity.remove(i);
        }
        self.active = self.active.min(self.layers.len().saturating_sub(1));
        self.bump();
        Some(l.name)
    }

    /// Merge layer `i` into the layer below it (or into the base map when `i` is the bottom
    /// layer, via [`LayerStack::merge_into`]). The source layer's opacity and visibility are
    /// respected; its paint is applied on top of the destination. Returns the surviving index of
    /// the destination layer, or `None` when the bottom layer was merged into the base.
    pub fn merge_down(&mut self, i: usize, base: &mut WorldMap) -> Option<usize> {
        if i >= self.layers.len() || i == 0 {
            return None;
        }
        let src = self.layers[i].clone();
        let op = self.opacity(i);
        let visible = self.is_visible(i);
        let dst_idx = i - 1;
        let dst = &mut self.layers[dst_idx];
        if visible && op > 0.0 {
            for (&k, &d) in &src.heights {
                dst.add_height(k, d * op);
            }
            for (&k, &m) in &src.materials {
                dst.materials.insert(k, m);
            }
            for (&k, &b) in &src.biomes {
                dst.biomes.insert(k, b);
            }
            for (&k, &wl) in &src.water {
                dst.water.insert(k, wl);
            }
        }
        self.layers.remove(i);
        if i < self.visible.len() {
            self.visible.remove(i);
        }
        if i < self.opacity.len() {
            self.opacity.remove(i);
        }
        self.active = dst_idx.min(self.layers.len().saturating_sub(1));
        // Paint above the active layer must still compose on top; nothing else to shift.
        let _ = base;
        self.undos.clear();
        self.redos.clear();
        self.bump();
        Some(dst_idx)
    }

    /// Merge every visible, non-empty layer, bottom to top. Returns how many were merged.
    pub fn merge_all(&mut self, base: &mut WorldMap) -> usize {
        let mut count = 0;
        let mut live: Vec<usize> = self
            .layers
            .iter()
            .enumerate()
            .filter(|(i, l)| self.is_visible(*i) && !l.is_empty() && self.opacity(*i) > 0.0)
            .map(|(i, _)| i)
            .collect();
        // Remove from the top down so indices stay valid.
        live.sort_unstable_by(|a, b| b.cmp(a));
        for i in live {
            self.merge_into(i, base);
            count += 1;
        }
        self.undos.clear();
        self.redos.clear();
        count
    }

    /// Move every layer's data when the canvas changes: the old map's origin lands at
    /// `(ox, oz)` in the `new_w` x `new_h` canvas.
    pub fn resize_all(&mut self, old_w: u32, old_h: u32, new_w: u32, new_h: u32, ox: i32, oz: i32) {
        for l in &mut self.layers {
            l.remap(old_w, old_h, new_w, new_h, ox, oz);
        }
        self.undos.clear();
        self.redos.clear();
        self.trim();
        self.bump();
    }

    /// Keep only the `rect` region of the old map (`old_w` x `old_h`) as the new canvas.
    pub fn crop_all(&mut self, old_w: u32, old_h: u32, rect: Rect) {
        for l in &mut self.layers {
            l.remap(
                old_w,
                old_h,
                rect.width(),
                rect.height(),
                -(rect.x0 as i32),
                -(rect.z0 as i32),
            );
        }
        self.undos.clear();
        self.redos.clear();
        self.bump();
    }

    /// Drop empty layers (used after transforms that may leave a layer with nothing in bounds).
    fn trim(&mut self) {
        let mut i = 0;
        while i < self.layers.len() {
            if self.layers[i].is_empty() {
                self.layers.remove(i);
                if i < self.visible.len() {
                    self.visible.remove(i);
                }
                if i < self.opacity.len() {
                    self.opacity.remove(i);
                }
            } else {
                i += 1;
            }
        }
        self.active = self.active.min(self.layers.len().saturating_sub(1));
    }

    /// Drop empty layers and reset the layer history (after transforms).
    pub fn prune_empty(&mut self) {
        self.trim();
        self.undos.clear();
        self.redos.clear();
        self.bump();
    }

    /// Clear the undo/redo history (used when layers are merged or replaced).
    pub fn clear_history(&mut self) {
        self.undos.clear();
        self.redos.clear();
    }

    /// Drop every layer.
    pub fn clear(&mut self) -> usize {
        let n = self.layers.len();
        self.layers.clear();
        self.visible.clear();
        self.opacity.clear();
        self.active = 0;
        self.undos.clear();
        self.redos.clear();
        self.bump();
        n
    }

    /// Composite only the layers up to and including `last` (used when painting into the active
    /// layer, so layers above it do not hide or alter the stroke; the caller then composites the
    /// full stack on top).
    pub fn composite_up_to(&self, base: &WorldMap, last: usize) -> Composite {
        let mut sub = LayerStack {
            layers: self
                .layers
                .iter()
                .take(last.saturating_add(1))
                .cloned()
                .collect(),
            active: 0,
            visible: self.visible.clone(),
            opacity: self.opacity.clone(),
            revision: self.revision,
            next_id: self.next_id,
            undos: Vec::new(),
            redos: Vec::new(),
        };
        sub.repair_parallel();
        sub.composite(base)
    }

    /// Keep `visible` and `opacity` parallel to `layers` (without touching the undo history).
    pub(crate) fn repair_parallel(&mut self) {
        let n = self.layers.len();
        self.visible.resize(n, true);
        self.visible.truncate(n);
        self.opacity.resize(n, 1.0);
        self.opacity.truncate(n);
        for o in &mut self.opacity {
            if !o.is_finite() {
                *o = 1.0;
            }
            *o = o.clamp(0.0, 1.0);
        }
        if n > 0 {
            self.active = self.active.min(n - 1);
        } else {
            self.active = 0;
        }
    }

    /// Total number of painted blocks across every layer (for the panel summary).
    pub fn painted_blocks(&self) -> usize {
        self.layers.iter().map(|l| l.touched()).sum()
    }

    /// Composite the visible layers into the single column `(x, z)` of `out`. Used while a brush
    /// stroke paints into a layer: only the blocks under the stroke are recomputed.
    pub fn composite_column(&self, base: &WorldMap, out: &mut WorldMap, x: u32, z: u32) {
        let (wu, hu) = (base.width as usize, base.height as usize);
        if x >= base.width
            || z >= base.height
            || out.width != base.width
            || out.height != base.height
        {
            return;
        }
        let k = z as usize * wu + x as usize;
        let n = wu * hu;
        if k >= n || k >= out.heights.len() {
            return;
        }
        let min_y = base.min_y() as f32;
        let max_y = base.max_y() as f32;
        let max_m = base.terrain.len().saturating_sub(1).min(9) as u8;
        let max_b = base.biomes.len().saturating_sub(1) as u8;
        let (mut h, mut water, mut mat, mut biome) =
            (base.heights[k], base.water[k], base.mat[k], base.biome[k]);
        let mut water_painted = false;
        for (i, l) in self.layers.iter().enumerate() {
            if !self.is_visible(i) || l.is_empty() {
                continue;
            }
            let op = self.opacity(i);
            if op <= 0.0 {
                continue;
            }
            let ku = k as u32;
            if let Some(&d) = l.heights.get(&ku) {
                let dd = d * op;
                if dd != 0.0 {
                    h = (h + dd).clamp(min_y, max_y);
                    if water > h {
                        water = h;
                    }
                }
            }
            if let Some(&m) = l.materials.get(&ku) {
                mat = m.min(max_m);
            }
            if let Some(&b) = l.biomes.get(&ku) {
                biome = b.min(max_b);
            }
            if let Some(&wl) = l.water.get(&ku) {
                water = wl.clamp(min_y - 1.0, max_y);
                water_painted = true;
            }
        }
        let _ = water_painted;
        out.heights[k] = h;
        out.water[k] = water;
        out.mat[k] = mat;
        out.biome[k] = biome;
    }
}

/// Result of compositing the visible layers over a base map.
pub struct Composite {
    pub world: WorldMap,
    /// True when at least one visible non-empty layer was applied.
    pub any: bool,
}

impl Composite {
    /// Render the shaded 2D preview of the composite.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn preview(&self, x0: u32, z0: u32, x1: u32, z1: u32, stride: u32) -> Preview {
        world::render_preview_region(&self.world, x0, z0, x1, z1, stride)
    }
}

// ---------------------------------------------------------------------------
// Layer paint helpers
// ---------------------------------------------------------------------------

/// Kind of paint a layer can hold per column.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayerPaint {
    Height,
    Material,
    Biome,
    Water,
}

/// Add a height delta at one column of `layer`, keeping it inside the map's Y range against the
/// base map.
pub fn layer_add_height(layer: &mut Layer, base: &WorldMap, k: usize, delta: f32) {
    let n = base.width as usize * base.height as usize;
    if k >= n {
        return;
    }
    let cur = layer.height_at(k as u32);
    let lo = base.min_y() as f32 - base.heights[k];
    let hi = base.max_y() as f32 - base.heights[k];
    let next = (cur + delta).clamp(lo, hi);
    layer.add_height(k as u32, next - cur);
}

/// True when column `k` of `layer` has an explicit paint of `kind`.
#[cfg_attr(not(test), allow(dead_code))]
pub fn layer_paints(layer: &Layer, k: u32, kind: LayerPaint) -> bool {
    match kind {
        LayerPaint::Height => layer.heights.get(&k).is_some_and(|d| *d != 0.0),
        LayerPaint::Material => layer.materials.contains_key(&k),
        LayerPaint::Biome => layer.biomes.contains_key(&k),
        LayerPaint::Water => layer.water.contains_key(&k),
    }
}

/// Global "apply biome ground mix" helper, kept for symmetry with the editor's biome tools.
#[cfg_attr(not(test), allow(dead_code))]
pub fn apply_ground_mix_all(w: &mut WorldMap, biome: usize, mix: &GroundMix) -> usize {
    w.apply_ground_mix(biome, mix)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn h_at(w: &WorldMap, x: u32, z: u32) -> f32 {
        w.heights[w.index(x, z)]
    }

    fn set_h(w: &mut WorldMap, x: u32, z: u32, v: f32) {
        let i = w.index(x, z);
        w.heights[i] = v;
    }

    fn flat(w: u32, h: u32) -> WorldMap {
        WorldMap::new_flat("t", "T", w, h, 64, 0, 0)
    }

    #[test]
    fn resize_grow_copies_and_fills_new_columns() {
        let mut base = flat(8, 6);
        for z in 0..6u32 {
            for x in 0..8u32 {
                let i = base.index(x, z);
                base.heights[i] = (60 + x + z * 10) as f32;
                base.mat[i] = (x % 3) as u8;
                base.biome[i] = (z % 2) as u8;
                base.tree[i] = if x == 7 { 2 } else { 0 };
            }
        }
        // Grow 4 blocks on the right and 2 on the top: old top-left moves to (0, 2).
        let spec = ResizeSpec {
            width: 12,
            height: 8,
            offset_x: 0,
            offset_z: 2,
            fill: FillMode::Clamp,
            fill_height: 64,
            fill_material: 5,
            fill_biome: 1,
        };
        let out = resize(&base, &spec).unwrap();
        assert_eq!((out.width, out.height), (12, 8));
        for z in 0..6u32 {
            for x in 0..8u32 {
                let s = base.index(x, z);
                let d = out.index(x, z + 2);
                assert_eq!(out.heights[d], base.heights[s]);
                assert_eq!(out.mat[d], base.mat[s]);
                assert_eq!(out.biome[d], base.biome[s]);
                assert_eq!(out.tree[d], base.tree[s]);
            }
        }
        // The right strip stretches the last existing column of each row.
        for z in 2..8u32 {
            assert_eq!(h_at(&out, 11, z), h_at(&base, 7, z - 2));
        }
        // New rows above the old map stretch the top row of the old map (clamp fill).
        for x in 0..8u32 {
            assert_eq!(h_at(&out, x, 0), h_at(&base, x, 0));
        }
        for x in 8..12u32 {
            assert_eq!(h_at(&out, x, 0), h_at(&base, 7, 0));
        }
        // Tile fill repeats the map.
        let t = resize(
            &base,
            &ResizeSpec {
                fill: FillMode::Tile,
                ..spec
            },
        )
        .unwrap();
        for x in 0..12u32 {
            // Row 0 of the new map is 2 rows above the old map: -2 mod 6 = 4.
            let expect = h_at(&base, x % 8, 4);
            assert_eq!(h_at(&t, x, 0), expect);
        }
        // FillMode::Constant leaves new columns at the fill height/material.
        let c = resize(
            &base,
            &ResizeSpec {
                fill: FillMode::Constant,
                ..spec
            },
        )
        .unwrap();
        assert_eq!(h_at(&c, 11, 3), 64.0);
        assert_eq!(c.mat[c.index(11, 3)], 5);
    }

    #[test]
    fn resize_crop_centred_and_shift_structures() {
        let mut w = flat(10, 10);
        for z in 0..10u32 {
            for x in 0..10u32 {
                set_h(&mut w, x, z, (x + z) as f32);
            }
        }
        let st = merna_core::meta::StructureDef {
            key: "k".into(),
            x: 8,
            z: 2,
            offset: 0,
        };
        w.structures.push(st);
        let spec = ResizeSpec::crop(&w, 6, 6);
        let out = resize(&w, &spec).unwrap();
        assert_eq!(out.width, 6);
        // Crop is centred: old (2,2) lands at (0,0).
        for z in 0..6u32 {
            for x in 0..6u32 {
                assert_eq!(h_at(&out, x, z), ((x + 2) + (z + 2)) as f32);
            }
        }
        // The structure at old (8, 2) is clamped into the 6x6 crop: old (2,2) was its corner.
        assert_eq!(out.structures[0].x, 5);
        assert_eq!(out.structures[0].z, 0);
        // Invalid sizes are refused.
        assert!(resize(
            &w,
            &ResizeSpec {
                width: 0,
                ..spec.clone()
            }
        )
        .is_err());
        assert!(resize(
            &w,
            &ResizeSpec {
                width: MAX_SIDE + 1,
                height: 1,
                ..spec
            }
        )
        .is_err());
    }

    #[test]
    fn scale_doubles_exactly_and_halves_smoothly() {
        let mut w = flat(4, 4);
        for z in 0..4u32 {
            for x in 0..4u32 {
                let i = w.index(x, z);
                w.heights[i] = (10 * x + z) as f32;
                w.mat[i] = (x % 3) as u8;
            }
        }
        let up = scale(&w, 8, 8).unwrap();
        for z in 0..4u32 {
            for x in 0..4u32 {
                let s = w.index(x, z);
                for dz in 0..2u32 {
                    for dx in 0..2u32 {
                        let d = up.index(x * 2 + dx, z * 2 + dz);
                        assert_eq!(up.heights[d], w.heights[s]);
                        assert_eq!(up.mat[d], w.mat[s]);
                        assert_eq!(up.biome[d], w.biome[s]);
                    }
                }
            }
        }
        let down = scale(&w, 2, 2).unwrap();
        assert_eq!((down.width, down.height), (2, 2));
        for &h in &down.heights {
            assert!((0.0..=170.0).contains(&h), "{h}");
        }
        assert!(scale(&w, 0, 4).is_err());
    }

    #[test]
    fn cut_closes_gap_fills_hole_and_crops() {
        let mut w = flat(16, 16);
        for z in 0..16u32 {
            for x in 0..16u32 {
                let i = w.index(x, z);
                w.heights[i] = (z * 16 + x) as f32;
                w.tree[i] = if x == 2 && z == 2 { 1 } else { 0 };
            }
        }
        let s = merna_core::meta::StructureDef {
            key: "k".into(),
            x: 6,
            z: 1,
            offset: 0,
        };
        let inside = merna_core::meta::StructureDef {
            key: "k".into(),
            x: 5,
            z: 5,
            offset: 0,
        };
        w.structures.push(s);
        w.structures.push(inside);

        // Interior cut [4,8) x [4,8): the map shrinks to 12x12 and blocks right/below slide in.
        let r = Rect::new(4, 4, 8, 8);
        let out = cut_region(&w, r, CutMode::CloseGap, 64.0).unwrap();
        assert_eq!((out.width, out.height), (12, 12));
        // Row 5 is below the cut rows, so it pulls from old row 9; column 4 pulls from old column 8.
        assert_eq!(h_at(&out, 4, 5), h_at(&w, 8, 9));
        assert_eq!(h_at(&out, 5, 4), h_at(&w, 9, 8));
        assert_eq!(h_at(&out, 5, 5), h_at(&w, 9, 9));
        assert_eq!(h_at(&out, 2, 2), h_at(&w, 2, 2));
        assert_eq!(out.tree[out.index(2, 2)], 1);
        // The structure at (6,1) lies before the cut in both axes and keeps its place; the one at
        // (5,5) is inside the cut and is gone.
        assert_eq!(out.structures.len(), 1);
        assert_eq!(out.structures[0].x, 6);
        assert_eq!(out.structures[0].z, 1);

        // A band spanning the full width removes only those rows (the map gets shorter).
        let band = cut_region(&w, Rect::new(0, 5, 16, 9), CutMode::CloseGap, 64.0).unwrap();
        assert_eq!((band.width, band.height), (16, 12));
        assert_eq!(h_at(&band, 3, 5), h_at(&w, 3, 9));
        assert_eq!(h_at(&band, 3, 4), h_at(&w, 3, 4));

        // Cut touching the right edge shrinks the width.
        let e = cut_region(&w, Rect::new(12, 0, 16, 16), CutMode::CloseGap, 64.0).unwrap();
        assert_eq!((e.width, e.height), (12, 16));
        assert_eq!(h_at(&e, 11, 3), h_at(&w, 11, 3));

        // Cut touching the bottom edge shrinks the height.
        let b = cut_region(&w, Rect::new(0, 10, 16, 16), CutMode::CloseGap, 64.0).unwrap();
        assert_eq!((b.width, b.height), (16, 10));

        // Fill mode keeps the size and flattens the hole.
        let f = cut_region(&w, Rect::new(2, 2, 6, 6), CutMode::FillHole, 40.0).unwrap();
        assert_eq!((f.width, f.height), (16, 16));
        for z in 2..6u32 {
            for x in 2..6u32 {
                assert_eq!(h_at(&f, x, z), 40.0);
                assert_eq!(f.mat[f.index(x, z)], 0);
            }
        }
        assert_eq!(h_at(&f, 7, 7), h_at(&w, 7, 7));

        // Crop keeps only the rectangle and shifts its origin to (0,0).
        let c = cut_region(&w, Rect::new(4, 6, 10, 12), CutMode::Crop, 64.0).unwrap();
        assert_eq!((c.width, c.height), (6, 6));
        for z in 0..6u32 {
            for x in 0..6u32 {
                assert_eq!(h_at(&c, x, z), h_at(&w, x + 4, z + 6));
            }
        }
    }

    #[test]
    fn cut_chunk_aligned_snaps_outward_and_rejects_everything() {
        let r = Rect::new(17, 3, 30, 31).chunk_aligned();
        assert_eq!(r, Rect::new(16, 0, 32, 32));
        assert_eq!(chunks_in(r), 2);
        let w = flat(32, 32);
        assert!(cut_region(&w, Rect::new(0, 0, 32, 32), CutMode::CloseGap, 64.0).is_err());
        assert!(cut_region(&w, Rect::new(32, 0, 32, 5), CutMode::CloseGap, 64.0).is_err());
        assert!(cut_region(&w, Rect::new(0, 0, 0, 5), CutMode::Crop, 64.0).is_err());
    }

    #[test]
    fn chunk_selection_invert_bbox_and_rect() {
        let mut s = ChunkSel::new(5, 3);
        assert!(s.is_empty() && !s.is_all() && s.as_rect().is_none());
        s.set(1, 1, true);
        s.set(3, 0, true);
        assert_eq!(s.count(), 2);
        assert_eq!(s.chunk_bbox(), Some(Rect::new(1, 0, 4, 2)));
        assert!(s.as_rect().is_none());
        s.invert();
        assert_eq!(s.count(), 13);
        assert!(s.block_selected(0, 0));
        assert!(!s.block_selected(16, 16));
        s.select_all();
        assert!(s.is_all());
        assert_eq!(s.as_rect(), Some(Rect::new(0, 0, 5, 3)));
        s.clear();
        s.set_chunk_rect(1, 1, 3, 3);
        assert_eq!(s.as_rect(), Some(Rect::new(1, 1, 3, 3)));
        assert_eq!(s.count(), 4);
        s.toggle(1, 1);
        assert_eq!(s.count(), 3);
        assert!(s.as_rect().is_none());
        // Block rectangles snap outward to every chunk they touch.
        let mut t = ChunkSel::for_map(40, 24); // 3 x 2 chunks, the last ones partial
        assert_eq!((t.cols, t.rows), (3, 2));
        t.set_block_rect(40, 24, Rect::new(15, 5, 17, 20));
        assert_eq!(t.as_rect(), Some(Rect::new(0, 0, 2, 2)));
        assert_eq!(t.block_bbox(40, 24), Some(Rect::new(0, 0, 32, 24)));
        t.set_block_rect(40, 24, Rect::new(32, 0, 40, 10));
        assert_eq!(t.block_bbox(40, 24), Some(Rect::new(32, 0, 40, 16)));
        // An empty block rectangle clears the selection.
        t.set_block_rect(40, 24, Rect::new(10, 10, 10, 20));
        assert!(t.is_empty());
    }

    #[test]
    fn cut_chunks_fill_hole_clears_exactly_the_selected_chunks() {
        let mut w = flat(48, 32); // 3 x 2 chunks
        for z in 0..32u32 {
            for x in 0..48u32 {
                set_h(&mut w, x, z, 60.0 + x as f32 * 0.1 + z as f32 * 0.01);
            }
        }
        let mut stack = LayerStack::new();
        stack.add_layer(Some("L"));
        stack.layers[0].materials.insert(w.index(5, 5) as u32, 4); // chunk (0,0) - selected
        stack.layers[0].materials.insert(w.index(20, 5) as u32, 4); // chunk (1,0) - kept
        w.layers = Some(Box::new(stack));
        let mut sel = ChunkSel::for_map(48, 32);
        sel.set(0, 0, true);
        sel.set(1, 1, true);
        let out = cut_chunks(&w, &sel, CutMode::FillHole, 50.0).unwrap();
        assert_eq!((out.width, out.height), (48, 32));
        for z in 0..32u32 {
            for x in 0..48u32 {
                let inside = (x < 16 && z < 16) || (x >= 16 && x < 32 && z >= 16);
                if inside {
                    assert_eq!(h_at(&out, x, z), 50.0, "({x},{z}) should be flattened");
                    assert_eq!(out.mat[out.index(x, z)], 0);
                } else {
                    assert_eq!(h_at(&out, x, z), h_at(&w, x, z), "({x},{z}) must be kept");
                }
            }
        }
        let l = &out.layers.as_ref().unwrap().layers[0];
        assert!(!l.materials.contains_key(&(out.index(5, 5) as u32)));
        assert!(l.materials.contains_key(&(out.index(20, 5) as u32)));
    }

    #[test]
    fn cut_chunks_crop_keeps_bbox_and_flattens_unselected_chunks() {
        let mut w = flat(48, 32);
        for z in 0..32u32 {
            for x in 0..48u32 {
                set_h(&mut w, x, z, 60.0 + x as f32 * 0.1);
            }
        }
        // Structure in chunk (1,0) (selected) and chunk (1,1) (not selected).
        w.structures.push(merna_core::meta::StructureDef {
            key: "a".into(),
            x: 20,
            z: 5,
            offset: 0,
        });
        w.structures.push(merna_core::meta::StructureDef {
            key: "b".into(),
            x: 20,
            z: 20,
            offset: 0,
        });
        w.structures.push(merna_core::meta::StructureDef {
            key: "c".into(),
            x: 40,
            z: 20,
            offset: 0,
        });
        let mut sel = ChunkSel::for_map(48, 32);
        sel.set(1, 0, true);
        sel.set(2, 0, true);
        sel.set(2, 1, true);
        // L-shape: chunk bbox x 1..3, z 0..2 -> blocks x 16..48, z 0..32.
        assert_eq!(cut_chunks_size(48, 32, &sel, CutMode::Crop), Ok((32, 32)));
        let out = cut_chunks(&w, &sel, CutMode::Crop, 50.0).unwrap();
        assert_eq!((out.width, out.height), (32, 32));
        assert_eq!(h_at(&out, 4, 5), h_at(&w, 20, 5)); // chunk (1,0) kept
        assert_eq!(h_at(&out, 24, 5), h_at(&w, 40, 5)); // chunk (2,0) kept
        assert_eq!(h_at(&out, 4, 20), 50.0); // chunk (1,1) flattened
        assert_eq!(h_at(&out, 24, 20), h_at(&w, 40, 20)); // chunk (2,1) kept
                                                          // Structures in flattened chunks are dropped; the others move with the crop.
        let keys: Vec<&str> = out.structures.iter().map(|s| s.key.as_str()).collect();
        assert_eq!(keys, vec!["a", "c"]);
        let a = out.structures.iter().find(|s| s.key == "a").unwrap();
        assert_eq!((a.x, a.z), (4, 5));
        let c = out.structures.iter().find(|s| s.key == "c").unwrap();
        assert_eq!((c.x, c.z), (24, 20));
    }

    #[test]
    fn cut_chunks_close_gap_needs_a_rectangle() {
        let mut w = flat(64, 48); // 4 x 3 chunks
        for z in 0..48u32 {
            for x in 0..64u32 {
                set_h(&mut w, x, z, 60.0 + (z * 64 + x) as f32 * 0.001);
            }
        }
        // Non-rectangular selection is refused for CloseGap...
        let mut sel = ChunkSel::for_map(64, 48);
        sel.set(0, 0, true);
        sel.set(1, 0, true);
        sel.set(0, 1, true);
        assert!(cut_chunks(&w, &sel, CutMode::CloseGap, 50.0).is_err());
        assert!(cut_chunks_size(64, 48, &sel, CutMode::CloseGap).is_err());
        // ...but works for a rectangle of chunks: x 16..48, z 16..32.
        let mut rsel = ChunkSel::for_map(64, 48);
        rsel.set(1, 1, true);
        rsel.set(2, 1, true);
        assert_eq!(
            cut_chunks_size(64, 48, &rsel, CutMode::CloseGap),
            Ok((32, 32))
        );
        let out = cut_chunks(&w, &rsel, CutMode::CloseGap, 50.0).unwrap();
        assert_eq!((out.width, out.height), (32, 32));
        // Same result as the block-rectangle version.
        let by_rect = cut_region(&w, Rect::new(16, 16, 48, 32), CutMode::CloseGap, 50.0).unwrap();
        assert_eq!(out.heights, by_rect.heights);
        assert_eq!(out.water, by_rect.water);
        assert_eq!(out.mat, by_rect.mat);
        // A full-width band of chunks trims the map.
        let mut band = ChunkSel::for_map(64, 48);
        band.set_chunk_rect(0, 1, 4, 2);
        assert_eq!(
            cut_chunks_size(64, 48, &band, CutMode::CloseGap),
            Ok((64, 32))
        );
        // Inverting a single-chunk selection leaves a hole, which is not a rectangle.
        let mut one = ChunkSel::for_map(64, 48);
        one.set(1, 1, true);
        one.invert();
        assert!(one.as_rect().is_none());
        // Selecting the whole map (directly or by inverting a selection) is refused for every
        // action; so is an empty selection.
        let mut all = ChunkSel::for_map(64, 48);
        all.select_all();
        assert!(cut_chunks(&w, &all, CutMode::FillHole, 50.0).is_err());
        assert!(cut_chunks(&w, &all, CutMode::Crop, 50.0).is_err());
        assert!(cut_chunks(&w, &all, CutMode::CloseGap, 50.0).is_err());
        all.invert();
        assert!(all.is_empty());
        assert!(cut_chunks(&w, &all, CutMode::FillHole, 50.0).is_err());
        let empty = ChunkSel::for_map(64, 48);
        assert!(cut_chunks(&w, &empty, CutMode::FillHole, 50.0).is_err());
        // A selection built for another map size is rejected.
        assert!(cut_chunks(&w, &ChunkSel::for_map(32, 32), CutMode::FillHole, 50.0).is_err());
    }

    #[test]
    fn smooth_blurs_a_spike_and_keeps_wet_columns_wet() {
        let mut w = flat(9, 9);
        for h in w.heights.iter_mut() {
            *h = 64.0;
        }
        set_h(&mut w, 4, 4, 74.0);
        let wi = w.index(0, 0);
        w.water[wi] = 70.0;
        smooth_heights(&mut w, 1);
        let c = h_at(&w, 4, 4);
        assert!(c < 74.0 && c > 66.0, "spike centre after one pass: {c}");
        assert!(h_at(&w, 3, 4) > 64.0);
        // One pass spreads a spike by exactly one block.
        assert_eq!(h_at(&w, 1, 4), 64.0);
        // Water survives where the terrain after smoothing is still below it.
        assert!(w.water[w.index(0, 0)] >= h_at(&w, 0, 0));
        // More passes melt the spike further.
        let after_one = c;
        smooth_heights(&mut w, 3);
        assert!(h_at(&w, 4, 4) < after_one);
    }

    #[test]
    fn layers_composite_additively_and_merge_in_order() {
        let base = flat(8, 8);
        let mut stack = LayerStack::new();
        let a = stack.add_layer(Some("Raise"));
        assert_eq!(a, 0);
        stack.layers[0].add_height(0, 5.0);
        stack.layers[0].materials.insert(1, 3);
        let b = stack.add_layer(Some("More"));
        assert_eq!(b, 1);
        stack.layers[1].add_height(0, 7.0);
        stack.layers[1].add_height(1, -2.0);
        stack.layers[1].biomes.insert(1, 1);
        stack.bump();

        let comp = stack.composite(&base);
        assert!(comp.any);
        assert_eq!(comp.world.heights[comp.world.index(0, 0)], 64.0 + 12.0);
        assert_eq!(comp.world.heights[comp.world.index(1, 0)], 62.0);
        assert_eq!(comp.world.mat[1], 3);
        assert_eq!(comp.world.biome[1], 1);
        // The base map is untouched by compositing.
        assert_eq!(base.heights[0], 64.0);

        // Hiding a layer removes its effect.
        stack.set_visible(1, false);
        let comp = stack.composite(&base);
        assert_eq!(comp.world.heights[comp.world.index(0, 0)], 69.0);
        assert_eq!(comp.world.heights[comp.world.index(1, 0)], 64.0);
        assert_eq!(comp.world.biome[1], 0);
        stack.set_visible(1, true);

        // Opacity scales the height delta proportionally.
        stack.set_opacity(1, 0.5);
        let comp = stack.composite(&base);
        assert_eq!(comp.world.heights[comp.world.index(0, 0)], 69.0 + 3.5);
        assert_eq!(comp.world.heights[comp.world.index(1, 0)], 63.0);
        stack.set_opacity(1, 1.0);

        // Merge the bottom layer only.
        let mut merged = base.clone();
        stack.merge_into(0, &mut merged);
        assert_eq!(merged.heights[0], 69.0);
        assert_eq!(merged.mat[1], 3);
        assert_eq!(stack.len(), 1);
        // The remaining layer still sits on top of the merged base.
        let comp = stack.composite(&merged);
        assert_eq!(comp.world.heights[0], 76.0);
        assert_eq!(comp.world.heights[1], 62.0);
        assert_eq!(comp.world.biome[1], 1);

        let n = stack.merge_all(&mut merged);
        assert_eq!(n, 1);
        assert!(stack.is_empty());
        assert_eq!(merged.heights[0], 76.0);
        assert_eq!(merged.heights[1], 62.0);
    }

    #[test]
    fn hidden_layers_are_not_merged() {
        let mut base = flat(4, 4);
        let mut s = LayerStack::new();
        let a = s.add_layer(Some("Shown"));
        s.layers[a].add_height(0, 3.0);
        let b = s.add_layer(Some("Hidden"));
        s.layers[b].add_height(0, 10.0);
        s.set_visible(b, false);
        let n = s.merge_all(&mut base);
        assert_eq!(n, 1);
        assert_eq!(base.heights[0], 67.0);
        assert_eq!(s.len(), 1);
        assert_eq!(s.layers[0].name, "Hidden");
    }

    #[test]
    fn layer_stack_undo_redo_covers_add_remove_move_and_clear() {
        let mut s = LayerStack::new();
        let a = s.add_layer(Some("A"));
        let b = s.add_layer(Some("B"));
        assert_eq!(s.len(), 2);
        s.layers[b].add_height(0, 3.0);
        let before = Layer::empty(s.layers[b].id, "B");
        s.record_change(b, before);
        s.undo();
        assert_eq!(s.layers[b].height_at(0), 0.0);
        s.redo();
        assert_eq!(s.layers[b].height_at(0), 3.0);
        // Move A above B, then undo.
        s.move_layer(a, 1);
        assert_eq!(s.layers[1].name, "A");
        s.undo();
        assert_eq!(s.layers[0].name, "A");
        // Remove and restore via undo.
        s.remove(0);
        assert_eq!(s.len(), 1);
        s.undo();
        assert_eq!(s.len(), 2);
        // Clear is undoable.
        s.clear_layer(b);
        assert!(s.layers[b].is_empty());
        s.undo();
        assert_eq!(s.layers[b].height_at(0), 3.0);
        // Visibility toggles are undoable too.
        s.set_visible(0, false);
        assert!(!s.is_visible(0));
        s.undo();
        assert!(s.is_visible(0));
    }

    #[test]
    fn layer_stack_resizes_crops_and_serialises_with_the_map() {
        let mut base = flat(4, 4);
        base.layers = Some(Box::new(LayerStack::new()));
        {
            let s = base.layers.as_mut().unwrap();
            let i = s.add_layer(Some("L"));
            s.layers[i].add_height(5, 2.0);
            s.layers[i].materials.insert(5, 2.0 as u8);
        }
        // Shift the old map down by one row inside a 6x6 canvas: block (1,1) -> (1,2).
        let spec = ResizeSpec {
            width: 6,
            height: 6,
            offset_x: 0,
            offset_z: 1,
            fill: FillMode::Constant,
            fill_height: 64,
            fill_material: 0,
            fill_biome: 0,
        };
        let out = resize(&base, &spec).unwrap();
        let stack = out.layers.as_ref().unwrap();
        assert_eq!(stack.layers[0].height_at(2 * 6 + 1), 2.0);
        assert_eq!(stack.layers[0].materials.get(&(2 * 6 + 1)), Some(&2));

        // Crop the resized map to the region holding the layer data: old (1,2) sits at (0,0).
        let cropped = cut_region(&out, Rect::new(1, 2, 5, 6), CutMode::Crop, 64.0).unwrap();
        let stack = cropped.layers.as_ref().unwrap();
        assert_eq!(stack.layers[0].height_at(0), 2.0);
        assert_eq!(stack.layers[0].materials.get(&0), Some(&2));

        // Serialises and reloads intact, including visibility and opacity.
        {
            let s = base.layers.as_mut().unwrap();
            s.set_visible(0, false);
            s.set_opacity(0, 0.25);
        }
        let json = serde_json::to_string(base.layers.as_ref().unwrap()).unwrap();
        let mut back: LayerStack = serde_json::from_str(&json).unwrap();
        back.repair();
        assert_eq!(back.len(), 1);
        assert_eq!(back.layers[0].name, "L");
        assert_eq!(back.layers[0].height_at(5), 2.0);
        assert!(!back.is_visible(0));
        assert!((back.opacity(0) - 0.25).abs() < 1e-4);
        // A new layer added after load gets a fresh id.
        let n = back.add_layer(Some("M"));
        assert_ne!(back.layers[n].id, back.layers[0].id);
    }

    #[test]
    fn global_ops_change_heights_as_documented() {
        let mut w = flat(16, 16);
        for z in 0..16u32 {
            for x in 0..16u32 {
                set_h(&mut w, x, z, 64.0 + x as f32 * 0.25);
            }
        }
        // Shift adds the amount to every height (negative lowers).
        let mut e = w.clone();
        apply_global_op(&mut e, GlobalOp::Erode, -2.0, 1);
        assert_eq!(h_at(&e, 0, 0), 62.0);
        apply_global_op(&mut e, GlobalOp::Erode, 5.0, 1);
        assert_eq!(h_at(&e, 0, 0), 67.0);
        // Terrace quantises to multiples of the step.
        let mut t = w.clone();
        apply_global_op(&mut t, GlobalOp::Terrace, 4.0, 1);
        for &h in &t.heights {
            let r = (h - 127.5) / 4.0;
            assert!((r - r.round()).abs() < 1e-4, "{h}");
        }
        // Noise is deterministic and bounded.
        let mut n1 = w.clone();
        let mut n2 = w.clone();
        apply_global_op(&mut n1, GlobalOp::Noise, 3.0, 42);
        apply_global_op(&mut n2, GlobalOp::Noise, 3.0, 42);
        assert_eq!(n1.heights, n2.heights);
        for (a, b) in n1.heights.iter().zip(&w.heights) {
            assert!((a - b).abs() <= 3.0 + 1e-4);
        }
        // Sharpen moves a peak up.
        let mut s = w.clone();
        set_h(&mut s, 8, 8, 80.0);
        let before = h_at(&s, 8, 8);
        apply_global_op(&mut s, GlobalOp::Sharpen, 1.0, 1);
        assert!(h_at(&s, 8, 8) > before);
        // Smooth pass count must not panic on a tiny map.
        let mut tiny = flat(2, 2);
        apply_global_op(&mut tiny, GlobalOp::Smooth, 3.0, 1);
    }
}
