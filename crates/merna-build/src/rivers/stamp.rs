use super::*;

// ---------------------------------------------------------------------------
// Stamping
// ---------------------------------------------------------------------------

/// Optional per-grid stamping parameters. `scale` is the preview stride (1 for
/// the full-resolution map): bank shelf/ramp widths are converted from blocks
/// to this grid's cells. Materials/biomes are resolved indices, `None` leaves
/// them unchanged.
#[derive(Debug, Clone)]
pub struct StampOpts {
    pub scale: f64,
    pub bed_material: Option<u8>,
    pub bank_material: Option<u8>,
    pub river_biome: Option<u8>,
}

impl Default for StampOpts {
    fn default() -> Self {
        StampOpts {
            scale: 1.0,
            bed_material: None,
            bank_material: None,
            river_biome: None,
        }
    }
}

/// Sparse changes a stamp makes to a grid.
#[derive(Debug, Clone, Default)]
pub struct RiverDeltas {
    /// New heights (world Y) for cells whose height changed.
    pub heights: Vec<(u32, f32)>,
    /// Water surface (world Y) per cell touched by a channel/pool/stream bed;
    /// `f32::NAN` marks a dry stream bed (set water to the new ground height).
    pub water: Vec<(u32, f32)>,
    pub mat: Vec<(u32, u8)>,
    pub biome: Vec<(u32, u8)>,
    pub stats: RiverStats,
}

/// Summary of what a stamp did on a grid.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RiverStats {
    pub channels: usize,
    pub streams: usize,
    pub pools: usize,
    pub water_cells: usize,
    pub river_cells: usize,
    pub pool_cells: usize,
    pub stream_bed_cells: usize,
    pub source_cells: usize,
    pub bank_cells: usize,
    pub ramp_cells: usize,
    pub carved_cells: usize,
}

pub(super) fn overlap(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[2] >= b[0] && a[0] <= b[2] && a[3] >= b[1] && a[1] <= b[3]
}

pub(super) fn poly_spans(rings: &[Vec<[f64; 2]>], z: f64, out: &mut Vec<(f64, f64)>) {
    out.clear();
    let mut xs: Vec<f64> = Vec::new();
    for ring in rings {
        let n = ring.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = ring[i];
            let b = ring[(i + 1) % n];
            if (a[1] > z) != (b[1] > z) {
                let t = (z - a[1]) / (b[1] - a[1]);
                xs.push(a[0] + t * (b[0] - a[0]));
            }
        }
    }
    if xs.len() < 2 {
        return;
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    for pair in xs.chunks(2) {
        if pair.len() == 2 && pair[1] > pair[0] {
            out.push((pair[0], pair[1]));
        }
    }
}

pub(super) fn span_cols(lo: f64, hi: f64, x0: f64, block: f64, w: usize) -> (usize, usize) {
    let a = ((lo - x0) / block - 0.5).floor() + 1.0;
    let b = ((hi - x0) / block - 0.5).ceil();
    let a = a.max(0.0) as usize;
    let b = (b.max(0.0) as usize).min(w);
    (a.min(b), b)
}

pub(super) fn stamp_pool(p: &Pool, grid: &mut WaterGrid, ctx: &GridCtx) {
    let block = ctx.block_m;
    let x0 = ctx.bounds[0];
    let ztop = ctx.bounds[3];
    let (w, h) = (ctx.width, ctx.height);
    let r0 = ((ztop - p.bbox[3]) / block).floor().max(0.0) as usize;
    let r1 = (((ztop - p.bbox[1]) / block).ceil()).clamp(0.0, h as f64) as usize;
    if r0 >= r1 {
        return;
    }
    let mut spans = Vec::new();
    for r in r0..r1 {
        let z = ztop - r as f64 * block - block * 0.5;
        for part in &p.parts {
            let Part::Polygon(rings) = part else { continue };
            poly_spans(rings, z, &mut spans);
            for &(lo, hi) in &spans {
                let (c0, c1) = span_cols(lo, hi, x0, block, w);
                for c in c0..c1 {
                    let i = r * w + c;
                    if p.priority < grid.priority[i] {
                        continue;
                    }
                    grid.priority[i] = p.priority;
                    grid.wse[i] = Some(p.wse_y);
                    grid.bed[i] = Some(p.wse_y - p.depth_blocks);
                    grid.kind[i] = 2;
                    grid.material[i] = p.material;
                    grid.biome[i] = p.biome;
                }
            }
        }
    }
}

/// Channel copies sized for this grid: at full resolution the prepared
/// two-block minimum applies; at reduced preview resolution the physical width
/// is kept (at least a fraction of a cell so the centreline still paints) so a
/// wide river still looks wider than a creek.
pub(super) fn reblock_channels(
    channels: &[Channel],
    block_m: f64,
    full_res: bool,
    settings: &RiverSettings,
) -> Vec<Channel> {
    channels
        .iter()
        .map(|c| {
            let mut c2 = c.clone();
            let wb = if full_res {
                hydro::channel_width_blocks(
                    c.width_m,
                    block_m,
                    settings.round_width,
                    Some(settings.min_width_blocks.max(2.0)),
                )
            } else {
                ((c.width_m / block_m) as f32).max(0.75)
            };
            for st in &mut c2.stations {
                st.width_blocks = wb;
            }
            c2
        })
        .collect()
}

/// Stamp prepared channels and pools into `heights` (world Y, in place) and
/// return the sparse changes (height, water, material, biome) plus statistics.
///
/// Mirrors the builder: channel/pool beds are carved to the bed level (never
/// raised), filled channels and pools get their water surface, streams are
/// carved dry one block below the surface with a single source cell, a dry
/// bank shelf is cut flush with the water surface, and the valley side is
/// graded with the bank ramp.
pub fn stamp_into(
    ctx: &GridCtx,
    heights: &mut [f32],
    channels: &[Channel],
    pools: &[Pool],
    settings: &RiverSettings,
    opts: &StampOpts,
) -> RiverDeltas {
    let w = ctx.width;
    let h = ctx.height;
    let n = w * h;
    let mut out = RiverDeltas::default();
    if n == 0 || heights.len() != n {
        return out;
    }
    let scale = if opts.scale > 0.0 && opts.scale.is_finite() {
        opts.scale
    } else {
        1.0
    };
    let full_res = (scale - 1.0).abs() < 1e-9;
    let ramp_c: f32 = if settings.bank_ramp == 0 || settings.bank_slope <= 0.0 {
        0.0
    } else {
        (settings.bank_ramp as f32 / scale as f32).max(1.0)
    };
    let slope_c: f32 = (settings.bank_slope * scale).max(0.0) as f32;
    let ramp_int = if ramp_c > 0.0 {
        ramp_c.round().max(1.0) as u32
    } else {
        0
    };
    let scene = match scene_for(ctx, ramp_int, slope_c as f64) {
        Ok(s) => s,
        Err(_) => return out,
    };
    let orig = heights.to_vec();
    let mut grid = WaterGrid::new(w, h, 0);
    let chans = reblock_channels(channels, ctx.block_m, full_res, settings);
    for ch in &chans {
        if overlap(&ch.bbox, &ctx.bounds) {
            hydro::stamp_channel(ch, &mut grid, &scene);
            out.stats.channels += 1;
            if ch.stream {
                out.stats.streams += 1;
            }
        }
    }
    let mut pool_n = 0usize;
    for p in pools {
        if overlap(&p.bbox, &ctx.bounds) {
            stamp_pool(p, &mut grid, ctx);
            pool_n += 1;
        }
    }
    out.stats.pools = pool_n;

    let mut stream_bed = vec![false; n];
    let mut water_flag = vec![false; n];
    let mut bank = vec![false; n];
    let mut mat_d: Vec<(u32, u8)> = Vec::new();
    let mut bio_d: Vec<(u32, u8)> = Vec::new();

    for i in 0..n {
        if let Some(ws) = grid.wse[i] {
            water_flag[i] = true;
            out.water.push((i as u32, ws));
            out.stats.water_cells += 1;
            if grid.kind[i] == 2 {
                out.stats.pool_cells += 1;
            } else {
                out.stats.river_cells += 1;
            }
            if let Some(bd) = grid.bed[i] {
                if bd < heights[i] {
                    heights[i] = bd;
                }
            }
            if let Some(m) = opts.bed_material.or(grid.material[i]) {
                mat_d.push((i as u32, m));
            }
            if let Some(b) = opts.river_biome.or(grid.biome[i]) {
                bio_d.push((i as u32, b));
            }
        } else if let Some(bd) = grid.bed[i] {
            stream_bed[i] = true;
            out.stats.stream_bed_cells += 1;
            // A dry carved bed: water surface marks it dry at ground level.
            out.water.push((i as u32, f32::NAN));
            if bd < heights[i] {
                heights[i] = bd;
            }
            if let Some(m) = opts.bed_material.or(grid.material[i]) {
                mat_d.push((i as u32, m));
            }
            if let Some(b) = opts.river_biome.or(grid.biome[i]) {
                bio_d.push((i as u32, b));
            }
        }
    }
    // Stream source cells: water surface on a channel cell whose channel is a
    // stream. They are the filled cells that sit on a carved streamline bed:
    // detected by kind == 1 where the water is exactly one block over the bed.
    for i in 0..n {
        if water_flag[i] && grid.kind[i] == 1 {
            if let (Some(ws), Some(bd)) = (grid.wse[i], grid.bed[i]) {
                if (ws - bd - 1.0).abs() < 0.01 {
                    out.stats.source_cells += 1;
                }
            }
        }
    }

    // Dry bank shelf: stream beds count as bank (river biome, already bed mat),
    // filled channel shelves are cut flush with the water surface.
    for i in 0..n {
        if !water_flag[i] && stream_bed[i] {
            bank[i] = true;
        } else if !water_flag[i] && grid.bank[i] != 0 {
            bank[i] = true;
            if grid.bank_wse[i] < heights[i] {
                heights[i] = grid.bank_wse[i];
            }
        }
    }
    if let Some(m) = opts.bank_material {
        for i in 0..n {
            if bank[i] && !stream_bed[i] {
                mat_d.push((i as u32, m));
            }
        }
    }
    if let Some(b) = opts.river_biome {
        for i in 0..n {
            if bank[i] && !stream_bed[i] {
                bio_d.push((i as u32, b));
            }
        }
    }
    for i in 0..n {
        if bank[i] && !water_flag[i] {
            out.stats.bank_cells += 1;
        }
    }

    // Graded valley-side ramp outside the shelf.
    if ramp_c > 0.0 {
        for i in 0..n {
            if water_flag[i] || bank[i] || grid.ramp_pri[i] == i32::MIN {
                continue;
            }
            let d = grid.ramp_d[i].clamp(0.0, ramp_c);
            let new = hydro::ramp_grade(heights[i], grid.ramp_wse[i], d, ramp_c, slope_c);
            if new != heights[i] {
                heights[i] = new;
                out.stats.ramp_cells += 1;
            }
        }
    }

    let mut carved = 0usize;
    for i in 0..n {
        if (heights[i] - orig[i]).abs() > 1e-6 || heights[i] != orig[i] {
            out.heights.push((i as u32, heights[i]));
            if heights[i] < orig[i] {
                carved += 1;
            }
        }
    }
    out.stats.carved_cells = carved;
    out.mat = mat_d;
    out.biome = bio_d;
    out
}
