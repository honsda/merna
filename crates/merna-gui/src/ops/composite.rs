use super::Layer;
use crate::world::{self, Preview, WorldMap};
use merna_core::meta::GroundMix;

pub struct Composite {
    pub world: WorldMap,
    pub any: bool,
}

impl Composite {
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn preview(&self, x0: u32, z0: u32, x1: u32, z1: u32, stride: u32) -> Preview {
        world::render_preview_region(&self.world, x0, z0, x1, z1, stride)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayerPaint {
    Height,
    Material,
    Biome,
    Water,
}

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

#[cfg_attr(not(test), allow(dead_code))]
pub fn layer_paints(layer: &Layer, k: u32, kind: LayerPaint) -> bool {
    match kind {
        LayerPaint::Height => layer.heights.get(&k).is_some_and(|d| *d != 0.0),
        LayerPaint::Material => layer.materials.contains_key(&k),
        LayerPaint::Biome => layer.biomes.contains_key(&k),
        LayerPaint::Water => layer.water.contains_key(&k),
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn apply_ground_mix_all(w: &mut WorldMap, biome: usize, mix: &GroundMix) -> usize {
    w.apply_ground_mix(biome, mix)
}
