use super::*;
use merna_core::meta::GroundMix;
use std::path::PathBuf;

pub fn terrain_label(idx: usize, key: &str) -> String {
    if idx < TERRAIN_LABELS.len() {
        TERRAIN_LABELS[idx].to_string()
    } else {
        let mut s = key.to_ascii_lowercase();
        if let Some(c) = s.get_mut(0..1) {
            c.make_ascii_uppercase();
        }
        s
    }
}

fn hash32(x: i32, z: i32, seed: u32) -> u32 {
    let mut h = seed ^ (x as u32).wrapping_mul(0x9E37_79B1) ^ (z as u32).wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^= h >> 15;
    h
}

pub(crate) fn value_noise(x: i32, z: i32, scale: i32, seed: u32) -> u32 {
    let s = scale.max(1) as f32;
    let fx = x as f32 / s;
    let fz = z as f32 / s;
    let x0 = fx.floor() as i32;
    let z0 = fz.floor() as i32;
    let tx = fx - x0 as f32;
    let tz = fz - z0 as f32;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sz = tz * tz * (3.0 - 2.0 * tz);
    let n = |i: i32, j: i32| (hash32(x0 + i, z0 + j, seed) & 0xffff) as f32;
    let a = n(0, 0) + (n(1, 0) - n(0, 0)) * sx;
    let b = n(0, 1) + (n(1, 1) - n(0, 1)) * sx;
    (a + (b - a) * sz).clamp(0.0, 65535.0) as u32
}

impl WorldMap {
    fn ground_table(&self, mix: &GroundMix) -> Vec<(u32, u8)> {
        mix.blocks
            .iter()
            .filter(|b| b.weight > 0)
            .filter_map(|b| {
                let idx = self
                    .terrain
                    .iter()
                    .position(|k| k.eq_ignore_ascii_case(&b.name))?;
                Some((b.weight as u32, idx as u8))
            })
            .collect()
    }

    pub fn apply_ground_mix(&mut self, biome: usize, mix: &GroundMix) -> usize {
        let table = self.ground_table(mix);
        let total: u32 = table.iter().map(|(w, _)| *w).sum();
        if total == 0 {
            return 0;
        }
        let biome = biome as u8;
        let scale = mix.scale.max(1) as i32;
        let seed = 0x51ED_2701u32 ^ (biome as u32).wrapping_mul(2654435761);
        let (w, h) = (self.width as usize, self.height as usize);
        let mut changed = 0;
        for z in 0..h {
            for x in 0..w {
                let i = z * w + x;
                if self.biome[i] != biome {
                    continue;
                }
                // Underwater columns keep their seabed.
                if self.water[i] > self.heights[i] + 0.5 {
                    continue;
                }
                let noise = match mix.mode {
                    merna_core::meta::GroundMode::Smooth => {
                        value_noise(x as i32, z as i32, scale, seed)
                    }
                    merna_core::meta::GroundMode::Rough => {
                        hash32(x as i32, z as i32, seed) & 0xffff
                    }
                };
                let mut pick = (noise as u64 * total as u64 / 65536) as u32;
                pick = pick.min(total - 1);
                let mut mat = table.last().map(|(_, m)| *m).unwrap_or(0);
                let mut acc = 0u32;
                for &(weight, m) in &table {
                    acc += weight;
                    if pick < acc {
                        mat = m;
                        break;
                    }
                }
                if self.mat[i] != mat {
                    self.mat[i] = mat;
                    changed += 1;
                }
            }
        }
        changed
    }

    pub fn scatter_biome_trees(
        &mut self,
        biome: usize,
        trees: u8,
        small_trees: u8,
        spacing: u8,
        density: u8,
    ) -> usize {
        if density == 0 || (trees == 0 && small_trees == 0) {
            return 0;
        }
        let kind = if trees > 0 { 4 } else { 2 };
        let (w, h) = (self.width as usize, self.height as usize);
        if w == 0 || h == 0 {
            return 0;
        }
        let biome = biome as u8;
        let allow: Vec<bool> = (0..w * h)
            .map(|i| {
                self.biome[i] == biome
                    && self.tree[i] == 0
                    && self.water[i] <= self.heights[i] + 0.5
            })
            .collect();
        let mut placed = 0usize;
        merna_core::tree::scatter(
            (0, 0, w as i32 - 1, h as i32 - 1),
            spacing.max(1),
            density.clamp(1, 100),
            |x, z| {
                let i = z as usize * w + x as usize;
                if allow.get(i).copied().unwrap_or(false) {
                    Some(1.0)
                } else {
                    None
                }
            },
            |x, z| {
                self.tree[z as usize * w + x as usize] = kind;
                placed += 1;
            },
        );
        placed
    }
}

pub fn work_dir(id: &str) -> PathBuf {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let safe: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    std::env::temp_dir().join(format!("merna-edit-{safe}-{}-{stamp}", std::process::id()))
}
