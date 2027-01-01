mod build;
mod math;
mod mesh;
mod ui;

#[cfg(test)]
mod tests;

pub(crate) use build::mesh_from;
pub(crate) use math::{shade_scale, Basis, V3};
pub use math::{Camera3d, RenderOpts};
pub(crate) use mesh::{push_quad, push_quad_uv, Quad, QuadExtras, View3dCache};
#[allow(unused_imports)]
pub(crate) use ui::camera_input;
pub use ui::ui_viewport;
pub(crate) use ui::{ui_plot, ui_plot_2d};

const RELIEF_SAMPLES: usize = 256;
const TILE_BLOCKS: usize = 64;
const TREE_DECO_HEIGHT: f32 = 32.0;
const LOD_PIXELS: f32 = 2.0;
const LOD_MAX_PIXELS: f32 = LOD_PIXELS * 256.0;
const MAX_CELLS: usize = 180_000;
const TILE_DECO_MARGIN: f32 = 128.0;
const NEAR_Z: f32 = 0.0005;
const MAX_QUADS: usize = 400_000;
const MAX_DECO_BLOCKS: usize = 80_000;
const FOV: f32 = 52.0 * std::f32::consts::PI / 180.0;
