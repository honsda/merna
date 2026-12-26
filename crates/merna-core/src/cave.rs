//! Deterministic cave carving.
//!
//! Caves are computed per block from the scene seed and world coordinates, so the exporter needs
//! no extra memory and two runs of the same scene produce identical chunks. Three styles mirror
//! vanilla's cave types: cheese (blob chambers), spaghetti (tunnels) and noodle (thin tubes).
//!
//! Carving never touches the surface: the caller only carves `y <= h - 2`, keeps bedrock, and
//! skips decoration overlays, so heightmaps, the walkable top layer and structures stay intact.

use crate::meta::{CaveSettings, CaveStyle};
use crate::terrain::{B_CAVE_AIR, B_LAVA};

#[inline]
fn mix(mut h: u64) -> u64 {
    h ^= h >> 33;
    h = h.wrapping_mul(0xff51_afd7_ed55_8ccd);
    h ^= h >> 33;
    h = h.wrapping_mul(0xc4ce_b9fe_1a85_ec53);
    h ^= h >> 33;
    h
}

#[inline]
fn lattice(seed: u64, x: i32, y: i32, z: i32) -> f32 {
    let h = mix(
        seed ^ (x as i64 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ (y as i64 as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f)
            ^ (z as i64 as u64).wrapping_mul(0x1656_67b1_9e37_79f9),
    );
    (h >> 40) as f32 / 16_777_216.0
}

#[inline]
fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Trilinear, smoothly interpolated value noise in `[0, 1]`.
fn noise3(seed: u64, x: f32, y: f32, z: f32) -> f32 {
    let (xf, yf, zf) = (x.floor(), y.floor(), z.floor());
    let (xi, yi, zi) = (xf as i32, yf as i32, zf as i32);
    let (tx, ty, tz) = (smooth(x - xf), smooth(y - yf), smooth(z - zf));
    let c000 = lattice(seed, xi, yi, zi);
    let c100 = lattice(seed, xi + 1, yi, zi);
    let c010 = lattice(seed, xi, yi + 1, zi);
    let c110 = lattice(seed, xi + 1, yi + 1, zi);
    let c001 = lattice(seed, xi, yi, zi + 1);
    let c101 = lattice(seed, xi + 1, yi, zi + 1);
    let c011 = lattice(seed, xi, yi + 1, zi + 1);
    let c111 = lattice(seed, xi + 1, yi + 1, zi + 1);
    let x00 = c000 + (c100 - c000) * tx;
    let x10 = c010 + (c110 - c010) * tx;
    let x01 = c001 + (c101 - c001) * tx;
    let x11 = c011 + (c111 - c011) * tx;
    let y0 = x00 + (x10 - x00) * ty;
    let y1 = x01 + (x11 - x01) * ty;
    y0 + (y1 - y0) * tz
}

/// Two-octave field in `[0, 1]`.
#[inline]
fn fbm3(seed: u64, x: f32, y: f32, z: f32, sx: f32, sy: f32, sz: f32) -> f32 {
    let a = noise3(seed, x / sx, y / sy, z / sz);
    let b = noise3(
        seed ^ 0x51ed_270b_9d3a_8f61,
        x / (sx * 0.45),
        y / (sy * 0.45),
        z / (sz * 0.45),
    );
    0.72 * a + 0.28 * b
}

impl CaveSettings {
    /// Whether the block at world `(wx, y, wz)` is carved out. The caller is responsible for the
    /// surface/bedrock/decoration guards; this only evaluates the cave fields inside the range.
    ///
    /// The fields are smooth value noise sampled at roughly 10-25 block scales, so the result
    /// reads as chambers and tunnels instead of scattered holes. `density` moves the thresholds
    /// (never the noise), which keeps carving stable when the slider moves.
    pub fn carves(&self, seed: u64, wx: i32, y: i32, wz: i32) -> bool {
        if !self.active() || y < self.min_y || y > self.max_y {
            return false;
        }
        let t = (self.density.min(100) as f32 / 100.0).clamp(0.01, 1.0);
        let (x, yy, z) = (wx as f32, y as f32, wz as f32);
        match self.style {
            CaveStyle::Cheese => {
                // Wide, rounded chambers: one blob field with a flat vertical scale.
                let n = fbm3(seed, x, yy, z, 22.0, 9.0, 22.0);
                n > 0.80 - 0.22 * t
            }
            CaveStyle::Spaghetti => {
                // Two field sheets have to cross: long winding tunnels a few blocks wide.
                let w = 0.010 + 0.030 * t;
                let a = fbm3(seed, x, yy, z, 26.0, 14.0, 26.0);
                let b = fbm3(seed ^ 0x2f8a_5c31_9b7d_0461, x, yy, z, 26.0, 14.0, 26.0);
                (a - 0.5).abs() < w && (b - 0.5).abs() < w
            }
            CaveStyle::Noodle => {
                // Thinner, more vertical tubes from two tighter fields.
                let w = 0.006 + 0.016 * t;
                let a = fbm3(seed, x, yy, z, 14.0, 9.0, 14.0);
                let b = fbm3(seed ^ 0x6d2b_79f5_3a1c_8e07, x, yy, z, 14.0, 9.0, 14.0);
                (a - 0.5).abs() < w && (b - 0.5).abs() < w
            }
            CaveStyle::Mix => {
                let cheese = fbm3(seed, x, yy, z, 26.0, 11.0, 26.0) > 0.83 - 0.22 * t;
                let w = 0.008 + 0.024 * t;
                let a = fbm3(seed ^ 0x6d2b_79f5_3a1c_8e07, x, yy, z, 26.0, 14.0, 26.0);
                let b = fbm3(seed ^ 0x2f8a_5c31_9b7d_0461, x, yy, z, 26.0, 14.0, 26.0);
                let tunnel = (a - 0.5).abs() < w && (b - 0.5).abs() < w;
                cheese || tunnel
            }
        }
    }

    /// Replacement block for a carved position: `cave_air`, or lava at/below the lava level.
    #[inline]
    pub fn carved_block(&self, y: i32) -> u16 {
        if self.lava_level != CaveSettings::NO_LAVA && y <= self.lava_level {
            B_LAVA
        } else {
            B_CAVE_AIR
        }
    }
}

/// Deterministic share check for cave-surface decoration (`floor` on floors/ceilings).
#[inline]
pub fn covers(seed: u64, wx: i32, y: i32, wz: i32, percent: u8) -> bool {
    if percent == 0 {
        return false;
    }
    if percent >= 100 {
        return true;
    }
    let h = mix(
        seed ^ (wx as i64 as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15)
            ^ (y as i64 as u64).wrapping_mul(0x85eb_ca6b)
            ^ (wz as i64 as u64).wrapping_mul(0xc2b2_ae3d_27d4_eb4f),
    );
    (h % 100) < percent as u64
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::{CaveSettings, CaveStyle};

    fn caves(style: CaveStyle, density: u8) -> CaveSettings {
        CaveSettings {
            enabled: true,
            style,
            density,
            min_y: -64,
            max_y: 200,
            lava_level: CaveSettings::NO_LAVA,
        }
    }

    #[test]
    fn carving_is_deterministic_and_range_limited() {
        for style in CaveStyle::ALL {
            let c = caves(style, 45);
            let mut hits = 0;
            for x in 0..32 {
                for z in 0..32 {
                    for y in 0..48 {
                        let a = c.carves(7, x, y, z);
                        assert_eq!(a, c.carves(7, x, y, z), "{style:?} is not deterministic");
                        if a {
                            hits += 1;
                        }
                        assert!(!c.carves(7, x, y + 500, z), "{style:?} carved out of range");
                    }
                }
            }
            assert!(hits > 0, "{style:?} carved nothing at density 45");
            // Not everything: caves stay a minority of the underground volume.
            assert!(
                hits < 32 * 32 * 48 / 2,
                "{style:?} carved more than half the volume"
            );
        }
    }

    #[test]
    fn disabled_and_zero_density_carve_nothing() {
        let mut c = caves(CaveStyle::Mix, 45);
        c.enabled = false;
        assert!(!c.active());
        assert!(!(0..64).any(|y| c.carves(1, 0, y, 0)));
        let c = caves(CaveStyle::Mix, 0);
        assert!(!c.active());
        assert!(!(0..64).any(|y| c.carves(1, 0, y, 0)));
    }

    #[test]
    fn lava_fills_low_caves_only() {
        let mut c = caves(CaveStyle::Cheese, 100);
        c.lava_level = 0;
        assert_eq!(c.carved_block(-5), B_LAVA);
        assert_eq!(c.carved_block(5), B_CAVE_AIR);
    }

    #[test]
    fn coverage_is_deterministic_and_roughly_percent() {        let mut hits = 0;
        for x in 0..100 {
            for z in 0..100 {
                if covers(9, x, -20, z, 30) {
                    hits += 1;
                }
            }
        }
        let pct = hits as f32 / 100.0 / 100.0 * 100.0;
        assert!((18.0..42.0).contains(&pct), "coverage was {pct}%");
    }
}


