use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Layer {
    pub id: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub heights: BTreeMap<u32, f32>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub materials: HashMap<u32, u8>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub biomes: HashMap<u32, u8>,
    #[serde(default, skip_serializing_if = "HashMap::is_empty")]
    pub water: HashMap<u32, f32>,
}

impl Layer {
    pub fn empty(id: u32, name: &str) -> Layer {
        Layer {
            id,
            name: name.to_string(),
            ..Layer::default()
        }
    }

    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
            && self.materials.is_empty()
            && self.biomes.is_empty()
            && self.water.is_empty()
    }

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

    pub fn height_at(&self, k: u32) -> f32 {
        self.heights.get(&k).copied().unwrap_or(0.0)
    }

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

    pub fn set_height(&mut self, k: u32, delta: f32) {
        let cur = self.height_at(k);
        self.add_height(k, delta - cur);
    }

    pub fn scale_heights(&mut self, factor: f32) {
        for d in self.heights.values_mut() {
            *d *= factor;
        }
        self.heights.retain(|_, d| d.abs() >= 1e-5);
    }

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

    pub(super) fn copy_as(&self, id: u32, name: &str) -> Layer {
        Layer {
            id,
            name: name.to_string(),
            ..self.clone()
        }
    }
}
