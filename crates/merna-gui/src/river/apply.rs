use crate::world::WorldMap;
use merna_build::rivers::{Dataset, RiverConfig, RiverDeltas};
use std::collections::HashMap;
pub struct AppliedSession {
    pub(super) h: HashMap<u32, f32>,
    pub(super) w: HashMap<u32, f32>,
    pub(super) m: HashMap<u32, u8>,
    pub(super) b: HashMap<u32, u8>,
}

impl AppliedSession {
    pub fn new() -> AppliedSession {
        AppliedSession {
            h: HashMap::new(),
            w: HashMap::new(),
            m: HashMap::new(),
            b: HashMap::new(),
        }
    }

    pub fn apply(&mut self, t: &mut WorldMap, deltas: &RiverDeltas) {
        let n = t.width as usize * t.height as usize;
        let ok = |i: u32| (i as usize) < n;
        // 1. Remember the pre-Apply values of every newly touched cell.
        for &(i, _) in &deltas.heights {
            if ok(i) && !self.h.contains_key(&i) {
                self.h.insert(i, t.heights[i as usize]);
            }
        }
        for &(i, _) in &deltas.water {
            if ok(i) && !self.w.contains_key(&i) {
                self.w.insert(i, t.water[i as usize]);
            }
        }
        for &(i, _) in &deltas.mat {
            if ok(i) && !self.m.contains_key(&i) {
                self.m.insert(i, t.mat[i as usize]);
            }
        }
        for &(i, _) in &deltas.biome {
            if ok(i) && !self.b.contains_key(&i) {
                self.b.insert(i, t.biome[i as usize]);
            }
        }
        // 2. Restore the cells touched by earlier Applies this session.
        for (&i, &v) in &self.h {
            t.heights[i as usize] = v;
        }
        for (&i, &v) in &self.w {
            t.water[i as usize] = v;
        }
        for (&i, &v) in &self.m {
            t.mat[i as usize] = v;
        }
        for (&i, &v) in &self.b {
            t.biome[i as usize] = v;
        }
        // 3. Stamp the new deltas.
        for &(i, y) in &deltas.heights {
            if ok(i) {
                t.heights[i as usize] = y.clamp(0.0, 255.0);
            }
        }
        for &(i, ws) in &deltas.water {
            if ok(i) {
                let k = i as usize;
                t.water[k] = if ws.is_nan() {
                    t.heights[k]
                } else {
                    ws.clamp(0.0, 255.0)
                };
            }
        }
        for &(i, v) in &deltas.mat {
            if ok(i) {
                t.mat[i as usize] = v;
            }
        }
        for &(i, v) in &deltas.biome {
            if ok(i) {
                t.biome[i as usize] = v;
            }
        }
    }
}

/// True when there is nothing at all to stamp: no data files and no derivation
/// (a Custom without slots, for example).
pub(super) fn apply_not_possible(cfg: &RiverConfig, resolved: Dataset) -> bool {
    !cfg.is_derived(resolved)
        && cfg.flow_path.trim().is_empty()
        && cfg.lakes_path.trim().is_empty()
        && cfg.areas_path.trim().is_empty()
}
