//! Hydrology: metric hydraulic geometry, channel stations and pool surfaces.
//!
//! Width and depth are physical (metres) and only quantised to blocks at the
//! end, with a two-block floor: a river is never narrower than two blocks, and
//! wide rivers stay wider on finer grids (for example 4 blocks at 30 m).
//!
//! Small streams (`stream_q_max`) are carved as a dry bed one block below the
//! water surface, with a single water source block at the upstream head of
//! each branch; in game the flowing water turns the carved bed into the stream.
//!
//! ```text
//! w = a * Q^0.5      (bankfull width, a = 8 by default)
//! d = c * Q^f        (mean depth, c = 0.4, f = 0.4 by default)
//! ```
//!
//! Stations are prepared once for the whole scene (not per build band), so the
//! downstream water-surface profile and every band see identical levels.

use crate::descriptor::SceneFile;
use crate::vector::{Feature, Part};

#[derive(Debug, Clone)]
pub struct Station {
    /// Scene coordinates of the station (CRS metres).
    pub x: f64,
    pub z: f64,
    /// Water surface, encoded grid Y (before `hoff`).
    pub wse_y: f32,
    /// Channel bed, encoded grid Y.
    pub bed_y: f32,
    pub width_blocks: f32,
    pub depth_blocks: f32,
    /// Upstream head of a stream branch: this station's own cell carries the
    /// branch's single water source block.
    pub source: bool,
}

#[derive(Debug, Clone)]
pub struct Channel {
    pub name: Option<String>,
    pub stations: Vec<Station>,
    pub bbox: [f64; 4],
    pub q_m3s: f64,
    pub width_m: f64,
    pub depth_m: f64,
    pub priority: i32,
    pub material: Option<u8>,
    pub biome: Option<u8>,
    /// Small stream: the channel is carved as a dry bed one block below the
    /// water surface and only the upstream head gets a water source block.
    pub stream: bool,
}

#[derive(Debug, Clone)]
pub struct Pool {
    pub name: Option<String>,
    pub parts: Vec<Part>,
    pub bbox: [f64; 4],
    pub wse_y: f32,
    pub depth_blocks: f32,
    pub area_m2: f64,
    pub priority: i32,
    pub material: Option<u8>,
    pub biome: Option<u8>,
}

#[derive(Debug, Clone)]
pub struct MaskFeature {
    pub name: String,
    pub parts: Vec<Part>,
    pub bbox: [f64; 4],
    pub value: bool,
}

#[derive(Debug, Default, Clone)]
pub struct PreparedVectors {
    pub channels: Vec<Channel>,
    pub pools: Vec<Pool>,
    pub masks: Vec<MaskFeature>,
    pub warnings: Vec<String>,
}

impl PreparedVectors {
    pub fn query_channels(&self, band: [f64; 4]) -> impl Iterator<Item = &Channel> {
        self.channels
            .iter()
            .filter(move |c| overlap(&c.bbox, &band))
    }
    pub fn query_pools(&self, band: [f64; 4]) -> impl Iterator<Item = &Pool> {
        self.pools.iter().filter(move |p| overlap(&p.bbox, &band))
    }
    pub fn query_masks(&self, band: [f64; 4]) -> impl Iterator<Item = &MaskFeature> {
        self.masks.iter().filter(move |m| overlap(&m.bbox, &band))
    }
}

fn overlap(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[2] >= b[0] && a[0] <= b[2] && a[3] >= b[1] && a[1] <= b[3]
}

/// Hydraulic geometry in metres. `q` is m³/s.
pub fn hydraulic(
    q: f64,
    width_coeff: f64,
    depth_coeff: f64,
    depth_exp: f64,
    min_width_m: f64,
    max_width_m: Option<f64>,
    max_depth_m: Option<f64>,
) -> (f64, f64) {
    let q = q.max(0.0);
    let w = width_coeff * q.sqrt();
    let w = w.max(min_width_m);
    let w = max_width_m.map_or(w, |m| w.min(m));
    let d = depth_coeff * q.powf(depth_exp);
    let d = d.max(0.05);
    let d = max_depth_m.map_or(d, |m| d.min(m));
    (w, d)
}

/// Every channel is at least this many blocks wide, whatever the block size.
pub const MIN_CHANNEL_WIDTH_BLOCKS: f32 = 2.0;

/// Width in blocks: metres / block, optionally snapped to whole blocks, and
/// never narrower than [`MIN_CHANNEL_WIDTH_BLOCKS`] (two blocks).
///
/// `round_width` snaps to whole blocks (`round(w_m / block)` clamped from below
/// to two blocks); without it a fractional width is kept, so a 200 m river at
/// 120 m blocks is 1.67 blocks and the stencil paints one or two cells depending
/// on where the centre lands. A one-block slot is neither visible nor swimmable,
/// so creeks get the same two-block floor as big rivers at coarse block sizes.
pub fn channel_width_blocks(
    width_m: f64,
    block_m: f64,
    round_width: bool,
    min_blocks: Option<f64>,
) -> f32 {
    let mut blocks = width_m / block_m;
    if round_width {
        blocks = blocks.round();
    }
    if let Some(m) = min_blocks {
        blocks = blocks.max(m);
    }
    blocks.max(MIN_CHANNEL_WIDTH_BLOCKS as f64) as f32
}

/// Area of a polygon part in square CRS units (holes subtract).
pub fn polygon_area(rings: &[Vec<[f64; 2]>]) -> f64 {
    fn ring_area(r: &[[f64; 2]]) -> f64 {
        let mut a = 0.0;
        for i in 0..r.len() {
            let j = (i + 1) % r.len();
            a += r[i][0] * r[j][1] - r[j][0] * r[i][1];
        }
        a * 0.5
    }
    match rings.split_first() {
        None => 0.0,
        Some((outer, holes)) => {
            let mut a = ring_area(outer).abs();
            for h in holes {
                a -= ring_area(h).abs();
            }
            a.max(0.0)
        }
    }
}

/// Even-odd point-in-polygon across every ring (holes included).
pub fn point_in_rings(rings: &[Vec<[f64; 2]>], x: f64, y: f64) -> bool {
    let mut inside = false;
    for ring in rings {
        if ring.len() < 3 {
            continue;
        }
        let mut j = ring.len() - 1;
        for i in 0..ring.len() {
            let (xi, yi) = (ring[i][0], ring[i][1]);
            let (xj, yj) = (ring[j][0], ring[j][1]);
            if ((yi > y) != (yj > y)) && (x < (xj - xi) * (y - yi) / (yj - yi) + xi) {
                inside = !inside;
            }
            j = i;
        }
    }
    inside
}

/// Sample a polyline at (at most) `spacing` metres, returning stations with a
/// unit tangent and the cumulative distance from the start.
fn walk_line(pts: &[[f64; 2]], spacing: f64) -> Vec<(f64, f64, f64, f64, f64)> {
    // (x, z, tx, tz, distance along)
    let mut out = Vec::new();
    if pts.len() < 2 {
        return out;
    }
    let mut acc = 0.0;
    for i in 0..pts.len() - 1 {
        let (x0, y0) = (pts[i][0], pts[i][1]);
        let (x1, y1) = (pts[i + 1][0], pts[i + 1][1]);
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-9 {
            continue;
        }
        let tx = dx / len;
        let ty = dy / len;
        let n = ((len / spacing).ceil() as usize).max(1);
        let step = len / n as f64;
        for k in 0..n {
            let t = k as f64 * step;
            out.push((x0 + tx * t, y0 + ty * t, tx, ty, acc + t));
        }
        acc += len;
    }
    let last = pts[pts.len() - 1];
    let prev = pts[pts.len() - 2];
    let dx = last[0] - prev[0];
    let dy = last[1] - prev[1];
    let len = (dx * dx + dy * dy).sqrt().max(1e-9);
    out.push((last[0], last[1], dx / len, dy / len, acc));
    out
}

fn smooth(v: &mut [f64], radius: usize) {
    if radius == 0 || v.len() < 3 {
        return;
    }
    let mut out = vec![0.0; v.len()];
    for i in 0..v.len() {
        let lo = i.saturating_sub(radius);
        let hi = (i + radius + 1).min(v.len());
        let s: f64 = v[lo..hi].iter().sum();
        out[i] = s / (hi - lo) as f64;
    }
    v.copy_from_slice(&out);
}

/// Vector features read once for a whole area, ready to be prepared again
/// whenever the channel settings change (the expensive I/O is not repeated).
pub struct LoadedFeatures {
    pub descs: Vec<crate::descriptor::VectorDesc>,
    /// `(layer index, feature)` sorted north to south.
    pub jobs: Vec<(usize, Feature)>,
}

/// Open the vector layers and read every feature that intersects `bounds`
/// (scene CRS). Features are sorted north-to-south so DEM sampling hits the
/// elevation cache sequentially.
pub fn load_features(
    scene_crs: &crate::vector::Crs,
    descs: &[crate::descriptor::VectorDesc],
    bounds: [f64; 4],
) -> Result<LoadedFeatures, String> {
    let mut layers = Vec::with_capacity(descs.len());
    for d in descs {
        layers.push(crate::vector::VectorLayer::open(d, scene_crs)?);
    }
    let mut jobs: Vec<(usize, Feature)> = Vec::new();
    for (li, layer) in layers.iter_mut().enumerate() {
        for f in layer.features(bounds)? {
            jobs.push((li, f));
        }
    }
    jobs.sort_by(|a, b| {
        b.1.bbox[3]
            .partial_cmp(&a.1.bbox[3])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(LoadedFeatures {
        descs: descs.to_vec(),
        jobs,
    })
}

/// Prepare every vector feature into stations/pools/masks for the whole scene.
///
/// Features are sorted north-to-south before sampling so the DEM row cache is
/// hit sequentially; `elev` returns metres at a scene coordinate.
pub fn prepare(
    scene: &SceneFile,
    layers: &mut [crate::vector::VectorLayer],
    elev: &mut dyn FnMut(f64, f64) -> Option<f64>,
) -> Result<PreparedVectors, String> {
    let descs: Vec<_> = layers.iter().map(|l| l.desc.clone()).collect();
    let mut jobs: Vec<(usize, Feature)> = Vec::new();
    for (li, layer) in layers.iter_mut().enumerate() {
        let feats = layer.features(scene.scene.bounds)?;
        for f in feats {
            jobs.push((li, f));
        }
    }
    // North to south (scene y decreases with row).
    jobs.sort_by(|a, b| {
        b.1.bbox[3]
            .partial_cmp(&a.1.bbox[3])
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let loaded = LoadedFeatures { descs, jobs };
    prepare_features(scene, &loaded, elev)
}

/// Build channel stations, pools and masks from previously loaded features.
/// Cheap to call again when only channel geometry settings changed.
pub fn prepare_features(
    scene: &SceneFile,
    loaded: &LoadedFeatures,
    elev: &mut dyn FnMut(f64, f64) -> Option<f64>,
) -> Result<PreparedVectors, String> {
    let mut out = PreparedVectors::default();
    let block_m = scene.scene.block_m;
    let vert_m = scene.scene.vert_m;
    // Station spacing along a line. Channels are stamped station by station, so the
    // step must stay well below one block or a diagonal reach leaves gaps.
    let ds = (block_m * 0.4).max(10.0);
    for (li, feat) in &loaded.jobs {
        let desc = loaded.descs[*li].clone();
        let mat = desc
            .material
            .as_deref()
            .and_then(|m| scene.material_index(m));
        let bio = desc.biome.as_deref().and_then(|b| scene.biome_index(b));
        match desc.kind {
            crate::descriptor::VectorKind::Channel => {
                let q = desc
                    .q_field
                    .as_deref()
                    .and_then(|f| feat.num(f))
                    .map(|v| v * desc.q_scale.unwrap_or(1.0))
                    .unwrap_or(0.0)
                    .max(0.0);
                let (hydraulic_w, depth_m) = match desc.width_m {
                    Some(w) => {
                        let d = hydraulic(
                            q,
                            desc.width_coeff,
                            desc.depth_coeff,
                            desc.depth_exp,
                            desc.min_width_m,
                            desc.max_width_m,
                            desc.max_depth_m,
                        )
                        .1;
                        (w, d)
                    }
                    None => hydraulic(
                        q,
                        desc.width_coeff,
                        desc.depth_coeff,
                        desc.depth_exp,
                        desc.min_width_m,
                        desc.max_width_m,
                        desc.max_depth_m,
                    ),
                };
                // A numeric width field on the feature (e.g. OSM `width`, metres)
                // overrides the hydraulic/fixed width when present and positive.
                let width_m = desc
                    .width_field
                    .as_deref()
                    .and_then(|f| feat.num(f))
                    .filter(|w| w.is_finite() && *w > 0.0)
                    .unwrap_or(hydraulic_w);
                let width_blocks =
                    channel_width_blocks(width_m, block_m, desc.round_width, desc.min_width_blocks);
                // Smaller streams: dry carved bed with one source block at the head.
                // A channel with a discharge field is a stream at or below
                // `stream_q_max`; a `stream_filter` expression marks streams by
                // attribute (e.g. OSM `waterway IN ('stream', 'brook')`). Channels
                // with neither keep their water.
                let stream_by_attr = desc
                    .stream_filter
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .and_then(|s| crate::expr::Expr::parse(s).ok())
                    .is_some_and(|e| e.eval(&feat.props).truthy());
                let stream =
                    (desc.q_field.is_some() && desc.stream_q_max > 0.0 && q <= desc.stream_q_max)
                        || stream_by_attr;
                let depth_blocks = if stream {
                    1.0
                } else {
                    (depth_m / vert_m).clamp(0.35, 24.0) as f32
                };
                let mut stations = Vec::new();
                for part in &feat.geom.parts {
                    let Part::Line(pts) = part else { continue };
                    let walked = walk_line(pts, ds);
                    if walked.len() < 2 {
                        continue;
                    }
                    let n = walked.len();
                    let mut e = Vec::with_capacity(n);
                    let mut bank = Vec::with_capacity(n);
                    let mut ok = true;
                    let half = (width_m * 0.5).max(block_m * 0.5);
                    for (x, z, tx, tz, _) in &walked {
                        let nx = -tz;
                        let nz = tx;
                        // Bed: minimum over a +/-1 block transect.
                        let mut best: Option<f64> = None;
                        for o in [-block_m, 0.0, block_m] {
                            if let Some(v) = elev(x + nx * o, z + nz * o) {
                                best = Some(best.map_or(v, |b: f64| b.min(v)));
                            }
                        }
                        let Some(v) = best else {
                            ok = false;
                            break;
                        };
                        e.push(v);
                        let b1 = elev(x + nx * (half + block_m), z + nz * (half + block_m));
                        let b2 = elev(x - nx * (half + block_m), z - nz * (half + block_m));
                        let b = match (b1, b2) {
                            (Some(a), Some(b)) => a.min(b),
                            (Some(a), None) | (None, Some(a)) => a,
                            (None, None) => v + 50.0,
                        };
                        bank.push(b);
                    }
                    if !ok || e.len() < 2 {
                        continue;
                    }
                    let radius = ((45.0 / ds).round() as usize).max(1);
                    smooth(&mut e, radius);
                    smooth(&mut bank, radius);
                    // Downstream is toward lower ground.
                    let k = (n / 8).max(1).min(n / 2);
                    let start = e[..k].iter().sum::<f64>() / k as f64;
                    let end = e[n - k..].iter().sum::<f64>() / k as f64;
                    let reverse = end > start + 0.25;
                    let mut order: Vec<usize> = (0..n).collect();
                    if reverse {
                        order.reverse();
                    }
                    // Encoded WSE, monotone downstream, never above the bank.
                    let mut prev: Option<f32> = None;
                    let mut wse = vec![0f32; n];
                    for &i in &order {
                        let enc = scene.encode_y(e[i]) as f32;
                        let bank_y = scene.encode_y(bank[i]) as f32;
                        let mut y = enc.min(bank_y - 1.0);
                        if let Some(p) = prev {
                            y = y.min(p);
                        }
                        prev = Some(y);
                        wse[i] = y;
                    }
                    if reverse {
                        // wse was filled in downstream order; it is indexed by station already.
                    }
                    for (i, (x, z, _, _, _)) in walked.iter().enumerate() {
                        // The upstream head is the first station walked when the
                        // line already runs downhill, the last when it was reversed.
                        let head = if reverse { i + 1 == n } else { i == 0 };
                        stations.push(Station {
                            x: *x,
                            z: *z,
                            wse_y: wse[i],
                            bed_y: wse[i] - depth_blocks,
                            width_blocks,
                            depth_blocks,
                            source: stream && head,
                        });
                    }
                }
                if stations.is_empty() {
                    continue;
                }
                let bbox = feat.bbox;
                out.channels.push(Channel {
                    name: feat.text("GNIS_Name").or_else(|| desc.name.clone()),
                    stations,
                    bbox,
                    q_m3s: q,
                    width_m,
                    depth_m,
                    priority: desc.priority,
                    material: mat,
                    biome: bio,
                    stream,
                });
            }
            crate::descriptor::VectorKind::Pool => {
                let area = feat
                    .geom
                    .parts
                    .iter()
                    .filter_map(|p| match p {
                        Part::Polygon(r) => Some(polygon_area(r)),
                        _ => None,
                    })
                    .sum::<f64>();
                let elev_m = desc
                    .elev_field
                    .as_deref()
                    .and_then(|f| feat.num(f))
                    .filter(|v| v.is_finite());
                let wse_m = match (elev_m, desc.water.as_deref()) {
                    (_, Some("sea")) => Some(scene.scene.sea_m),
                    (Some(v), _) => Some(v),
                    (None, _) => {
                        // Median DEM elevation over the polygon: sample a grid
                        // inside the rings, falling back to the boundary when the
                        // polygon is too thin to hold cells.
                        let mut samples: Vec<f64> = Vec::new();
                        for part in &feat.geom.parts {
                            if let Part::Polygon(rings) = part {
                                let bb = crate::vector::Geometry {
                                    parts: vec![part.clone()],
                                }
                                .bbox()
                                .unwrap_or(feat.bbox);
                                let step = (block_m * 0.5)
                                    .max(((bb[2] - bb[0]) * (bb[3] - bb[1]) / 4096.0).sqrt());
                                let nx = (((bb[2] - bb[0]) / step).ceil() as usize).max(1);
                                let nz = (((bb[3] - bb[1]) / step).ceil() as usize).max(1);
                                for iz in 0..nz {
                                    for ix in 0..nx {
                                        let x = bb[0] + (ix as f64 + 0.5) * step;
                                        let z = bb[1] + (iz as f64 + 0.5) * step;
                                        if point_in_rings(rings, x, z) {
                                            if let Some(v) = elev(x, z) {
                                                samples.push(v);
                                            }
                                        }
                                    }
                                }
                                if samples.is_empty() {
                                    if let Some(ring) = rings.first() {
                                        let step = (ring.len() / 32).max(1);
                                        for p in ring.iter().step_by(step) {
                                            if let Some(v) = elev(p[0], p[1]) {
                                                samples.push(v);
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        if samples.is_empty() {
                            for i in 0..5 {
                                for j in 0..5 {
                                    let x = feat.bbox[0]
                                        + (feat.bbox[2] - feat.bbox[0]) * (i as f64 + 0.5) / 5.0;
                                    let z = feat.bbox[1]
                                        + (feat.bbox[3] - feat.bbox[1]) * (j as f64 + 0.5) / 5.0;
                                    if let Some(v) = elev(x, z) {
                                        samples.push(v);
                                    }
                                }
                            }
                        }
                        if samples.is_empty() {
                            None
                        } else {
                            samples.sort_by(|a, b| {
                                a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal)
                            });
                            Some(samples[samples.len() / 2])
                        }
                    }
                };
                let wse_m = match wse_m {
                    Some(v) => v,
                    None => continue,
                };
                // Flat pool surface sits one block below the surrounding terrain
                // (`round(enc) - 1`).
                let wse_y = (scene.encode_y(wse_m).round() - 1.0) as f32;
                let depth_m = desc
                    .max_depth_m
                    .unwrap_or_else(|| (0.15 * area.max(1.0).sqrt()).clamp(1.0, 30.0));
                let depth_blocks = (depth_m / vert_m).clamp(0.5, 24.0) as f32;
                let parts = feat.geom.parts.clone();
                let bbox = feat.bbox;
                out.pools.push(Pool {
                    name: feat.text("GNIS_Name").or_else(|| desc.name.clone()),
                    parts,
                    bbox,
                    wse_y,
                    depth_blocks,
                    area_m2: area,
                    priority: desc.priority,
                    material: mat,
                    biome: bio,
                });
            }
            crate::descriptor::VectorKind::Mask | crate::descriptor::VectorKind::Boundary => {
                let name = desc
                    .mask
                    .clone()
                    .or_else(|| desc.name.clone())
                    .unwrap_or_else(|| "mask".to_string());
                if feat.geom.parts.is_empty() {
                    continue;
                }
                let bbox = feat.bbox;
                out.masks.push(MaskFeature {
                    name,
                    parts: feat.geom.parts.clone(),
                    bbox,
                    value: true,
                });
            }
        }
    }
    Ok(out)
}

/// Rasterise a channel's stations into per-cell (bed, wse) arrays.
///
/// `grid` covers rows `band[1]..band[3]` (scene y decreasing) and the full map
/// width; `x0`/`y0` are the scene bounds. Later stations overwrite earlier ones
/// at the same priority. A regular channel fills its whole footprint with water
/// (`wse` set); a stream (`Channel::stream`) only sets `bed` (a dry carved
/// channel) except for the single source cell at its upstream head.
pub fn stamp_channel(ch: &Channel, grid: &mut WaterGrid, scene: &SceneFile) {
    let block = scene.scene.block_m;
    let sx0 = scene.scene.bounds[0];
    let sy1 = scene.scene.bounds[3];
    let ramp_f = scene.scene.bank_ramp as f32;
    let radius_m = |w: f32| (w as f64 * 0.5).max(0.5) * block;
    for st in &ch.stations {
        let col_f = (st.x - sx0) / block;
        // Row 0 of the grid is scene row `grid.row0`; grid row 0 is the north edge.
        let row_f = (sy1 - st.z) / block - grid.row0 as f64;
        if row_f < -1.0 || row_f > grid.height as f64 {
            continue;
        }
        let half_f = st.width_blocks * 0.5;
        // Walkable bank shelf: one to four blocks of dry terrace outside the water.
        let bw = (half_f * 0.35 + 1.5).floor().clamp(1.0, 4.0);
        let shelf_f = half_f + bw;
        // One extra cell around the nominal reach so boundary cells are not missed.
        let outer = (shelf_f + ramp_f).ceil() as i32 + 1;
        let r0 = row_f.floor() as i32;
        let c0 = col_f.floor() as i32;
        let own_r = r0;
        let own_c = c0;
        let r_lo = (r0 - outer).max(0) as usize;
        let r_hi = ((r0 + outer).max(0) as usize).min(grid.height.saturating_sub(1));
        let c_lo = (c0 - outer).max(0) as usize;
        let c_hi = ((c0 + outer).max(0) as usize).min(grid.width.saturating_sub(1));
        if r_lo > r_hi || c_lo > c_hi {
            continue;
        }
        let reach = radius_m(st.width_blocks);
        let reach2 = reach * reach;
        let bank_reach = shelf_f.max(0.5) as f64 * block;
        let bank_reach2 = bank_reach * bank_reach;
        for r in r_lo..=r_hi {
            let cz = sy1 - (grid.row0 as f64 + r as f64 + 0.5) * block;
            for c in c_lo..=c_hi {
                let i = r * grid.width + c;
                let cx = sx0 + (c as f64 + 0.5) * block;
                let dx = cx - st.x;
                let dz = cz - st.z;
                let d2 = dx * dx + dz * dz;
                let own = r as i32 == own_r && c as i32 == own_c;
                if !own && d2 > reach2 {
                    // Outside the water but inside the bank shelf: mark it dry and
                    // remember the level so the builder can cut it flush.
                    if d2 <= bank_reach2 {
                        if ch.priority > grid.bank_pri[i]
                            || (ch.priority == grid.bank_pri[i] && st.wse_y > grid.bank_wse[i])
                        {
                            grid.bank_pri[i] = ch.priority;
                            grid.bank[i] = 1;
                            grid.bank_wse[i] = st.wse_y;
                        }
                    } else if ramp_f > 0.0 {
                        // Outside the shelf: record the distance beyond the shelf
                        // so the builder can grade the valley side up to the DEM.
                        let d_ramp = (d2.sqrt() / block) as f32 - shelf_f;
                        if d_ramp <= ramp_f {
                            let better = ch.priority > grid.ramp_pri[i]
                                || (ch.priority == grid.ramp_pri[i]
                                    && (d_ramp < grid.ramp_d[i] - 1e-4
                                        || ((d_ramp - grid.ramp_d[i]).abs() <= 1e-4
                                            && st.wse_y > grid.ramp_wse[i])));
                            if better {
                                grid.ramp_pri[i] = ch.priority;
                                grid.ramp_d[i] = d_ramp;
                                grid.ramp_wse[i] = st.wse_y;
                            }
                        }
                    }
                    continue;
                }
                // A stream is carved dry: only the source station's own cell
                // carries water (one source block at the upstream head). The
                // carved bed descends with the water profile, so the game's
                // flowing water turns it into the stream.
                let water_cell = !ch.stream || (own && st.source);
                if ch.stream && !water_cell {
                    if ch.priority < grid.priority[i] {
                        continue;
                    }
                    // Never dry out water already placed at the same or higher
                    // priority (this stream's own source, or a bigger channel).
                    if grid.wse[i].is_some() && grid.priority[i] >= ch.priority {
                        continue;
                    }
                    grid.priority[i] = ch.priority;
                    grid.bed[i] = Some(st.bed_y);
                    grid.wse[i] = None;
                    grid.kind[i] = 0;
                    grid.material[i] = ch.material;
                    grid.biome[i] = ch.biome;
                    continue;
                }
                let p = &mut grid.priority[i];
                if ch.priority < *p {
                    continue;
                }
                *p = ch.priority;
                grid.bed[i] = Some(st.bed_y);
                grid.wse[i] = Some(st.wse_y);
                grid.kind[i] = 1;
                grid.material[i] = ch.material;
                grid.biome[i] = ch.biome;
            }
        }
    }
}

/// Water overlays for one build band.
#[derive(Debug, Clone)]
pub struct WaterGrid {
    pub width: usize,
    pub height: usize,
    /// First scene row covered by the grid.
    pub row0: u32,
    pub priority: Vec<i32>,
    pub bed: Vec<Option<f32>>,
    pub wse: Vec<Option<f32>>,
    pub kind: Vec<u8>,
    pub material: Vec<Option<u8>>,
    pub biome: Vec<Option<u8>>,
    /// Dry bank shelf around a channel (one to four cells outside the water).
    pub bank: Vec<u8>,
    /// Channel water surface for a bank cell, encoded grid Y.
    pub bank_wse: Vec<f32>,
    bank_pri: Vec<i32>,
    /// Graded transition outside the bank shelf: distance beyond the shelf in
    /// cells, channel WSE there, and the winning channel priority.
    pub ramp_d: Vec<f32>,
    pub ramp_wse: Vec<f32>,
    pub ramp_pri: Vec<i32>,
}

impl WaterGrid {
    pub fn new(width: usize, height: usize, row0: u32) -> WaterGrid {
        WaterGrid {
            width,
            height,
            row0,
            priority: vec![i32::MIN; width * height],
            bed: vec![None; width * height],
            wse: vec![None; width * height],
            kind: vec![0; width * height],
            material: vec![None; width * height],
            biome: vec![None; width * height],
            bank: vec![0; width * height],
            bank_wse: vec![0.0; width * height],
            bank_pri: vec![i32::MIN; width * height],
            ramp_d: vec![f32::INFINITY; width * height],
            ramp_wse: vec![0.0; width * height],
            ramp_pri: vec![i32::MIN; width * height],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hydraulic_scales_with_q() {
        let (w1, d1) = hydraulic(10.0, 8.0, 0.4, 0.4, 1.0, None, None);
        let (w2, d2) = hydraulic(1000.0, 8.0, 0.4, 0.4, 1.0, None, None);
        assert!((w1 - 8.0 * 10f64.sqrt()).abs() < 1e-9);
        assert!(w2 > w1 * 9.0);
        assert!(d2 > d1);
    }

    #[test]
    fn channel_width_snaps_to_blocks() {
        // Every river is at least two blocks wide, even a 27 m creek at 120 m blocks.
        assert_eq!(channel_width_blocks(27.0, 120.0, false, None), 2.0);
        assert_eq!(channel_width_blocks(200.0, 120.0, false, None), 2.0);
        assert_eq!(channel_width_blocks(27.0, 120.0, true, None), 2.0);
        assert_eq!(channel_width_blocks(200.0, 120.0, true, None), 2.0);
        assert_eq!(channel_width_blocks(360.0, 120.0, true, None), 3.0);
        assert_eq!(channel_width_blocks(10.0, 30.0, true, Some(2.0)), 2.0);
        assert_eq!(channel_width_blocks(90.0, 30.0, true, Some(1.0)), 3.0);
        assert_eq!(channel_width_blocks(1.0, 120.0, true, None), 2.0);
        assert_eq!(MIN_CHANNEL_WIDTH_BLOCKS, 2.0);
    }

    fn stamp_test_scene() -> SceneFile {
        toml::from_str(
            r#"
[scene]
id = "stamp"
bounds = [0.0, 0.0, 1200.0, 1200.0]
block_m = 120.0
vert_m = 20.0
datum_m = 0.0
datum_y = 10
"#,
        )
        .unwrap()
    }

    fn test_channel(stream: bool) -> Channel {
        // Stations sit between two columns so a two-block-wide channel paints the
        // two cells (col 3 and col 4) the same way the min-width floor intends.
        let stations = (0..5)
            .map(|k| {
                let r = 2 + k;
                let wse = 30.0 - k as f32;
                Station {
                    x: 480.0,
                    z: 1200.0 - (r as f64 + 0.5) * 120.0,
                    wse_y: wse,
                    bed_y: wse - 1.0,
                    width_blocks: 2.0,
                    depth_blocks: 1.0,
                    source: stream && k == 0,
                }
            })
            .collect();
        Channel {
            name: None,
            stations,
            bbox: [0.0, 0.0, 1200.0, 1200.0],
            q_m3s: 10.0,
            width_m: 40.0,
            depth_m: 4.0,
            priority: 0,
            material: None,
            biome: None,
            stream,
        }
    }

    #[test]
    fn stream_stamps_a_dry_bed_and_one_source_at_the_head() {
        let scene = stamp_test_scene();
        let mut grid = WaterGrid::new(10, 10, 0);
        stamp_channel(&test_channel(true), &mut grid, &scene);
        let water: Vec<(usize, usize)> = (0..100)
            .filter(|&i| grid.wse[i].is_some())
            .map(|i| (i / 10, i % 10))
            .collect();
        assert_eq!(
            water,
            vec![(2, 4)],
            "exactly the upstream source cell holds water"
        );
        assert_eq!(grid.wse[2 * 10 + 4], Some(30.0));
        assert_eq!(grid.bed[2 * 10 + 4], Some(29.0));
        // Downstream stations are dry carved bed, two blocks wide (cols 3 and 4).
        for r in 4..=6usize {
            for c in [3usize, 4usize] {
                let i = r * 10 + c;
                assert_eq!(grid.wse[i], None, "cell ({r},{c}) must be dry");
                assert!(grid.bed[i].is_some(), "cell ({r},{c}) must be carved");
            }
            assert!(grid.wse[r * 10 + 2].is_none());
            assert!(grid.wse[r * 10 + 5].is_none());
        }
        // Bank shelf and graded ramp cells around the channel.
        assert!(grid.bank[4 * 10 + 2] != 0 || grid.bank[4 * 10 + 5] != 0);
        assert!(grid.ramp_pri[4 * 10 + 1] != i32::MIN);
        assert!(grid.ramp_d[4 * 10 + 1] > 0.4 && grid.ramp_d[4 * 10 + 1] < 0.6);
    }

    #[test]
    fn regular_channel_fills_its_whole_footprint() {
        let scene = stamp_test_scene();
        let mut grid = WaterGrid::new(10, 10, 0);
        stamp_channel(&test_channel(false), &mut grid, &scene);
        for r in 2..=6usize {
            for c in [3usize, 4usize] {
                let i = r * 10 + c;
                assert!(grid.wse[i].is_some(), "cell ({r},{c}) must be water");
            }
        }
        assert!(grid.wse[2 * 10 + 2].is_none());
        assert!(grid.wse[2 * 10 + 5].is_none());
    }

    #[test]
    fn polygon_area_and_hole() {
        let outer = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let hole = vec![[2.0, 2.0], [3.0, 2.0], [3.0, 3.0], [2.0, 3.0]];
        assert!((polygon_area(&[outer.clone(), hole.clone()]) - 99.0).abs() < 1e-9);
        assert!(point_in_rings(&[outer, hole], 5.0, 5.0));
        assert!(!point_in_rings(
            &[
                vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]],
                vec![[2.0, 2.0], [3.0, 2.0], [3.0, 3.0], [2.0, 3.0]]
            ],
            2.5,
            2.5
        ));
    }
}

/// Grade a ramp cell from the channel water surface `w` toward the natural
/// terrain `t`: a base rise of `slope` (blocks per cell) over `ramp` cells,
/// with any excess cliff spread over the ramp width by a smoothstep so the
/// ramp meets the untouched DEM exactly at `d = ramp`.
pub fn ramp_grade(t: f32, w: f32, d: f32, ramp: f32, slope: f32) -> f32 {
    let base = w + slope * ramp;
    let excess = (t - base).max(0.0);
    let u = (d / ramp).clamp(0.0, 1.0);
    let s = u * u * (3.0 - 2.0 * u);
    t.min(w + slope * d + excess * s)
}
