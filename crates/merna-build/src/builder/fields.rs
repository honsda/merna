use super::*;

// --- sea stage -------------------------------------------------------------
/// Give every 0 m sea cell a graded bed: one block below the surface at the
/// coast, two blocks deeper every two blocks offshore, capped at nine.
/// `shelf` marks the cells to regrade; the distance is measured to the
/// nearest cell that is not in `shelf` (land or real bathymetry).
pub(super) fn sea_shelf(y: &mut [f32], shelf: &[u8], w: usize, wh: usize, sea_y: f32, halo: usize) {
    let n = w * wh;
    let cap = (halo as u16).saturating_add(2);
    let mut dist = vec![u16::MAX; n];
    let mut q: VecDeque<usize> = VecDeque::new();
    for i in 0..n {
        if shelf[i] == 0 {
            dist[i] = 0;
            q.push_back(i);
        }
    }
    while let Some(i) = q.pop_front() {
        let d = dist[i];
        if d >= cap {
            continue;
        }
        let r = i / w;
        let c = i % w;
        let nd = d + 1;
        let mut cand = [usize::MAX; 4];
        let mut k = 0;
        if c > 0 {
            cand[k] = i - 1;
            k += 1;
        }
        if c + 1 < w {
            cand[k] = i + 1;
            k += 1;
        }
        if r > 0 {
            cand[k] = i - w;
            k += 1;
        }
        if r + 1 < wh {
            cand[k] = i + w;
            k += 1;
        }
        for &j in &cand[..k] {
            if dist[j] == u16::MAX {
                dist[j] = nd;
                q.push_back(j);
            }
        }
    }
    for i in 0..n {
        if shelf[i] != 0 {
            let d = if dist[i] == u16::MAX { cap } else { dist[i] };
            let depth = (1.0 + ((d as f32 - 1.0) / 2.0).floor()).clamp(1.0, 9.0);
            y[i] = sea_y - depth;
        }
    }
}
/// Sea plus the dry cells touching it (one 4-neighbour dilation): the shore ring.
///
/// Only a single step is grown: the ring is the beach, one block wide. Repeated
/// dilation would turn every coastal plain into sand.
pub(super) fn shore_ring(is_sea: &[u8], w: usize, wh: usize) -> Vec<u8> {
    let mut ring = is_sea.to_vec();
    for r in 0..wh {
        for c in 0..w {
            let i = r * w + c;
            if is_sea[i] == 0 {
                continue;
            }
            if c > 0 {
                ring[i - 1] = 1;
            }
            if c + 1 < w {
                ring[i + 1] = 1;
            }
            if r > 0 {
                ring[i - w] = 1;
            }
            if r + 1 < wh {
                ring[i + w] = 1;
            }
        }
    }
    ring
}

// --- derived fields --------------------------------------------------------
/// Per-cell max of `|v - neighbour|` over the 4-neighbourhood.
pub(super) fn slope4(surf: &[f32], w: usize, wh: usize) -> Vec<f32> {
    let mut out = vec![0f32; w * wh];
    for r in 0..wh {
        for c in 0..w {
            let i = r * w + c;
            let v = surf[i];
            let mut m = 0f32;
            if c > 0 {
                m = m.max((v - surf[i - 1]).abs());
            }
            if c + 1 < w {
                m = m.max((v - surf[i + 1]).abs());
            }
            if r > 0 {
                m = m.max((v - surf[i - w]).abs());
            }
            if r + 1 < wh {
                m = m.max((v - surf[i + w]).abs());
            }
            out[i] = m;
        }
    }
    out
}
/// 7x7 max-min relief via two separable passes.
pub(super) fn relief7(surf: &[f32], w: usize, wh: usize) -> Vec<f32> {
    let radius = 3usize;
    let mut hmax = vec![0f32; w * wh];
    let mut hmin = vec![0f32; w * wh];
    for r in 0..wh {
        for c in 0..w {
            let lo = c.saturating_sub(radius);
            let hi = (c + radius).min(w - 1);
            let mut mx = f32::MIN;
            let mut mn = f32::MAX;
            for cc in lo..=hi {
                let v = surf[r * w + cc];
                if v.is_finite() {
                    mx = mx.max(v);
                    mn = mn.min(v);
                }
            }
            hmax[r * w + c] = mx;
            hmin[r * w + c] = mn;
        }
    }
    let mut out = vec![0f32; w * wh];
    for r in 0..wh {
        let lo = r.saturating_sub(radius);
        let hi = (r + radius).min(wh - 1);
        for c in 0..w {
            let mut mx = f32::MIN;
            let mut mn = f32::MAX;
            for rr in lo..=hi {
                let i = rr * w + c;
                mx = mx.max(hmax[i]);
                mn = mn.min(hmin[i]);
            }
            let v = if mx.is_finite() && mn.is_finite() {
                (mx - mn).max(0.0)
            } else {
                0.0
            };
            out[r * w + c] = v;
        }
    }
    out
}
/// Distance to the nearest water cell (capped) and that cell's water surface.
pub(super) fn water_distance(
    water: &[u8],
    wse: &[f32],
    w: usize,
    wh: usize,
) -> (Vec<u8>, Vec<f32>) {
    let n = w * wh;
    let mut dist = vec![u8::MAX; n];
    let mut wwi = vec![f32::NAN; n];
    let mut q: VecDeque<usize> = VecDeque::new();
    for i in 0..n {
        if water[i] != 0 {
            dist[i] = 0;
            wwi[i] = wse[i].round();
            q.push_back(i);
        }
    }
    while let Some(i) = q.pop_front() {
        let d = dist[i];
        if d >= 3 {
            continue;
        }
        let r = i / w;
        let c = i % w;
        let nd = d + 1;
        let mut cand = [usize::MAX; 4];
        let mut k = 0;
        if c > 0 {
            cand[k] = i - 1;
            k += 1;
        }
        if c + 1 < w {
            cand[k] = i + 1;
            k += 1;
        }
        if r > 0 {
            cand[k] = i - w;
            k += 1;
        }
        if r + 1 < wh {
            cand[k] = i + w;
            k += 1;
        }
        for &j in &cand[..k] {
            if dist[j] == u8::MAX {
                dist[j] = nd;
                wwi[j] = wwi[i];
                q.push_back(j);
            }
        }
    }
    (dist, wwi)
}
/// Lattice hash for the value-noise field (32-bit wraps).
#[inline]
pub(super) fn hash2(ix: i64, iz: i64, seed: i64) -> f64 {
    const M32: u64 = 0xFFFF_FFFF;
    #[inline]
    fn imul32(a: i64, b: i64) -> u64 {
        (a as u64 & M32).wrapping_mul(b as u64 & M32) & M32
    }
    let mut h = imul32(ix, 374_761_393) ^ imul32(iz, 668_265_263) ^ imul32(seed, 362_437);
    h &= M32;
    h = (h ^ (h >> 13)) & M32;
    h = imul32(h as i64, 1_274_126_177);
    h = (h ^ (h >> 16)) & M32;
    h as f64 / 4_294_967_295.0
}
/// One octave of hashed lattice value noise.
#[inline]
pub(super) fn value_noise_at(x: f64, z: f64, scale: f64, seed: i64) -> f64 {
    let fx = x / scale;
    let fz = z / scale;
    let ix = fx.floor();
    let iz = fz.floor();
    let mut tx = fx - ix;
    let mut tz = fz - iz;
    tx = tx * tx * (3.0 - 2.0 * tx);
    tz = tz * tz * (3.0 - 2.0 * tz);
    let (ix, iz) = (ix as i64, iz as i64);
    let a = hash2(ix, iz, seed);
    let b = hash2(ix + 1, iz, seed);
    let c = hash2(ix, iz + 1, seed);
    let d = hash2(ix + 1, iz + 1, seed);
    let ab = a + (b - a) * tx;
    ab + ((c + (d - c) * tx) - ab) * tz
}
/// Two-octave value noise in 0..1 over block indices.
#[inline]
pub(super) fn value_noise(x: f64, z: f64, seed: i64) -> f32 {
    let n1 = value_noise_at(x, z, 7.0, seed);
    let n2 = value_noise_at(x + 99.0, z - 37.0, 2.2, seed + 17);
    (((0.6 * n1 + 0.4 * n2 - 0.28) / 0.44).clamp(0.0, 1.0)) as f32
}

pub(super) fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

// --- one band --------------------------------------------------------------

pub(super) struct Ids {
    pub(super) ocean: u8,
    pub(super) deep_ocean: u8,
    pub(super) beach: u8,
    pub(super) river: u8,
}

impl Ids {
    pub(super) fn new(scene: &SceneFile) -> Ids {
        let idx = |k: &str, fallback: u8| scene.biome_index(k).unwrap_or(fallback);
        Ids {
            ocean: idx("ocean", 0),
            deep_ocean: idx("deep_ocean", 1),
            beach: idx("beach", 2),
            river: idx("river", 3),
        }
    }
}

pub(super) struct Writers {
    pub(super) height: RowWriter,
    pub(super) water: RowWriter,
    pub(super) materials: RowWriter,
    pub(super) biomes: RowWriter,
}

impl Writers {
    pub(super) fn create(out: &Path, w: u32, h: u32) -> Result<Writers, String> {
        Ok(Writers {
            height: RowWriter::create(&out.join("height.png"), w, h)?,
            water: RowWriter::create(&out.join("water.png"), w, h)?,
            materials: RowWriter::create(&out.join("materials.png"), w, h)?,
            biomes: RowWriter::create(&out.join("biomes.png"), w, h)?,
        })
    }

    pub(super) fn finish(self) -> Result<(), String> {
        self.height.finish()?;
        self.water.finish()?;
        self.materials.finish()?;
        self.biomes.finish()
    }
}

#[derive(Default)]
pub(super) struct Stats {
    pub(super) hmin: i32,
    pub(super) hmax: i32,
    pub(super) wse_min: i32,
    pub(super) wse_max: i32,
    pub(super) water: u64,
    /// Water cells by kind: 1 = channel, 2 = pool (lake/area), 3 = sea.
    pub(super) river: u64,
    pub(super) lake: u64,
    pub(super) sea: u64,
    /// Dry cells on a channel's bank shelf / on the sea shore ring.
    pub(super) bank: u64,
    pub(super) shore: u64,
    pub(super) nodata: u64,
    pub(super) clamped: u64,
}

pub(super) fn new_stats() -> Stats {
    Stats {
        hmin: i32::MAX,
        hmax: i32::MIN,
        wse_min: i32::MAX,
        wse_max: i32::MIN,
        ..Stats::default()
    }
}
/// Graded river-bank ramp: height of a valley-side cell `d` cells beyond the
/// walkable shelf (0..=ramp) given its natural terrain height `t` and the
/// channel water surface `w`. A linear base rises at `slope` blocks per cell
/// from the water; any height above `w + slope * ramp` is spread over the
/// whole ramp with a smoothstep, so the ramp meets the untouched DEM exactly
/// at `d = ramp` (and joins it with the gentle `slope` gradient). The natural
/// terrain is never raised.
pub(super) fn ramp_grade(t: f32, w: f32, d: f32, ramp: f32, slope: f32) -> f32 {
    let base = w + slope * ramp;
    let excess = (t - base).max(0.0);
    let u = (d / ramp).clamp(0.0, 1.0);
    let s = u * u * (3.0 - 2.0 * u);
    t.min(w + slope * d + excess * s)
}
