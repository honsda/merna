use super::smooth_heights;
use crate::world::{self, WorldMap};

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
