use crate::world::WorldMap;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum CutMode {
    CloseGap,
    FillHole,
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

    pub fn chunk_aligned(self) -> Rect {
        Rect {
            x0: self.x0 / 16 * 16,
            z0: self.z0 / 16 * 16,
            x1: self.x1.div_ceil(16) * 16,
            z1: self.z1.div_ceil(16) * 16,
        }
    }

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

pub fn chunks_in(r: Rect) -> u64 {
    (r.width() as u64).div_ceil(16) * (r.height() as u64).div_ceil(16)
}

pub const CHUNK: u32 = 16;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChunkSel {
    pub cols: u32,
    pub rows: u32,
    bits: Vec<bool>,
}

impl ChunkSel {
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

    pub fn invert(&mut self) {
        for b in &mut self.bits {
            *b = !*b;
        }
    }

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

    pub fn count(&self) -> usize {
        self.bits.iter().filter(|b| **b).count()
    }

    pub fn total(&self) -> usize {
        self.bits.len()
    }

    pub fn is_empty(&self) -> bool {
        !self.bits.iter().any(|b| *b)
    }

    pub fn is_all(&self) -> bool {
        self.bits.iter().all(|b| *b)
    }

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

    pub fn block_bbox(&self, map_w: u32, map_h: u32) -> Option<Rect> {
        let b = self.chunk_bbox()?;
        let r =
            Rect::new(b.x0 * CHUNK, b.z0 * CHUNK, b.x1 * CHUNK, b.z1 * CHUNK).clip(map_w, map_h);
        (!r.is_empty()).then_some(r)
    }

    pub fn as_rect(&self) -> Option<Rect> {
        let b = self.chunk_bbox()?;
        let area = b.width() as usize * b.height() as usize;
        (self.count() == area).then_some(b)
    }

    pub fn block_selected(&self, x: u32, z: u32) -> bool {
        self.get(x / CHUNK, z / CHUNK)
    }
}

fn cut_fill_levels(w: &WorldMap, fill_height: f32) -> (f32, f32) {
    let fill = fill_height.clamp(w.min_y() as f32, w.max_y() as f32);
    let dry = (fill - 1.0).clamp(w.min_y() as f32, w.max_y() as f32);
    (fill, dry)
}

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
