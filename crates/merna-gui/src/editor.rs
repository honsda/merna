use crate::biomepreview::{BiomePreview, StructurePreview};
use crate::brush::{self, Builtin, Mask};
use crate::chunkgrid::{self, ChunkGridState};
use crate::icons;
use crate::ops::{self, FillMode, GlobalOp, LayerPaint, LayerStack, ResizeSpec};
use crate::pixel::PixelEditor;
use crate::view3d::Camera3d;
use crate::world::{self, WorldMap};
use crate::{JobKind, MernaApp, Outcome, GREEN, MUTED, RED};
use eframe::egui::{self, Color32, RichText};
use merna_core::feature::{
    ensure_builtin, FeatureBlock, FeatureDef, FeatureKind, FeatureUse, WaterRule,
};
use merna_core::meta::{
    BiomeStyle, CaveSettings, CaveStyle, GroundBlock, GroundMode, StructureDef,
};
use merna_core::vanilla::{vanilla_biome, vanilla_biomes};
use merna_core::{CancelToken, Progress};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

mod app;
mod biome;
mod biome_editor;
mod dialog_resize_cut;
mod dialog_smooth_scale;
mod dialogs;
mod edit_ops;
mod features;
mod new_world;
mod paint;
mod side;
mod state;
mod structures;
#[cfg(test)]
mod tests;
mod tools_ui;
mod top_bar;
mod viewport;
mod widgets;

#[allow(unused_imports)]
pub use self::app::*;
#[allow(unused_imports)]
pub use self::biome::*;
#[allow(unused_imports)]
pub use self::biome_editor::*;
#[allow(unused_imports)]
pub use self::dialog_resize_cut::*;
#[allow(unused_imports)]
pub use self::dialog_smooth_scale::*;
#[allow(unused_imports)]
pub use self::dialogs::*;
#[allow(unused_imports)]
pub use self::edit_ops::*;
#[allow(unused_imports)]
pub use self::features::*;
#[allow(unused_imports)]
pub use self::new_world::*;
#[allow(unused_imports)]
pub use self::paint::*;
#[allow(unused_imports)]
pub use self::side::*;
#[allow(unused_imports)]
pub use self::state::*;
#[allow(unused_imports)]
pub use self::structures::*;
#[allow(unused_imports)]
pub use self::tools_ui::*;
#[allow(unused_imports)]
pub use self::top_bar::*;
#[allow(unused_imports)]
pub use self::viewport::*;
#[allow(unused_imports)]
pub use self::widgets::*;

pub type WorldLoad = Result<(WorldMap, PathBuf), String>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Editor,
    Biome,
    Models,
    Export,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum BiomeTab {
    #[default]
    Identity,
    Colours,
    Features,
    Structures,
    Ground,
    Underground,
    Blocks,
    Catalog,
}

impl BiomeTab {
    pub const ALL: [BiomeTab; 8] = [
        BiomeTab::Identity,
        BiomeTab::Colours,
        BiomeTab::Features,
        BiomeTab::Structures,
        BiomeTab::Ground,
        BiomeTab::Underground,
        BiomeTab::Blocks,
        BiomeTab::Catalog,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BiomeTab::Identity => "Identity",
            BiomeTab::Colours => "Colours",
            BiomeTab::Features => "Features",
            BiomeTab::Structures => "Structures",
            BiomeTab::Ground => "Ground",
            BiomeTab::Underground => "Underground",
            BiomeTab::Blocks => "Blocks",
            BiomeTab::Catalog => "Catalog",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Height,
    Water,
    Material,
    Biome,
    Tree,
    Structure,
}

impl Tool {
    pub fn label(self) -> &'static str {
        match self {
            Tool::Height => "Height",
            Tool::Water => "Water",
            Tool::Material => "Material",
            Tool::Biome => "Biome",
            Tool::Tree => "Tree",
            Tool::Structure => "Structure",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pattern {
    Round,
    Square,
    Diamond,
    Custom(usize),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum HeightMode {
    Raise,
    Lower,
    Flatten,
    Smooth,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WaterMode {
    Fill,
    Dry,
}

pub struct Snapshot {
    label: String,
    width: u32,
    height: u32,
    heights: Vec<f32>,
    water: Vec<f32>,
    mat: Vec<u8>,
    biome: Vec<u8>,
    tree: Vec<u8>,
    structures: Vec<StructureDef>,
    layers: Option<Box<LayerStack>>,
    base: Option<Box<WorldMap>>,
}

struct StrokeState {
    last: egui::Vec2,
    last_dab: Instant,
    flatten_target: f32,
}

pub struct Editor {
    pub world: WorldMap,
    pub saved_dir: Option<PathBuf>,
    pub dirty: bool,
    pub edit_rev: u64,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,

    tool: Tool,
    height_mode: HeightMode,
    water_mode: WaterMode,
    radius: f32,
    strength_pct: f32,
    height_step: f32,
    flatten_level: f32,
    water_level: f32,
    material: usize,
    biome: usize,
    tree_kind: u8,
    pattern: Pattern,
    brushes: Vec<Mask>,
    pub(crate) brush_randomize: bool,
    pub(crate) brush_scatter_pct: f32,
    pub(crate) brush_spread: u32,
    rng: u64,
    structure_sel: Option<usize>,
    structure_offset: i32,
    structure_dir: Option<PathBuf>,

    preview_tex: Option<egui::TextureHandle>,
    preview_gpu: Option<crate::gpu::PreviewTex>,
    gpu: crate::gpu::Gpu,
    preview_dims: (usize, usize),
    preview_dirty: bool,
    last_render: Option<Instant>,
    preview_key: Option<(u32, u32, u32, u32, u32)>,
    preview_rect: (u32, u32, u32, u32),

    zoom: f32,
    center: egui::Vec2,
    needs_fit: bool,
    stroke: Option<StrokeState>,
    pub status: Option<(String, bool)>,

    pub show_3d: bool,
    pub cam3d: Camera3d,
    pub biome_preview: BiomePreview,
    pub structure_preview: StructurePreview,
    pub biome_tab: BiomeTab,
    pub pixel: PixelEditor,
    pub pack: Option<crate::textures::TexturePack>,
    pack_rx: Option<Receiver<Result<crate::textures::TexturePack, String>>>,
    pub pack_source: Option<PathBuf>,
    pub pack_error: Option<String>,
    pub(crate) feature_rev: u64,
    pub(crate) content_rev: u64,
    pub(crate) view3d_cache: Option<crate::view3d::View3dCache>,
    pub(crate) feature_cache: Option<(u64, crate::features3d::FeatureVoxels)>,
    pub(crate) last_feature_build: Option<Instant>,
    pub view_textures: bool,
    pub view_lighting: bool,
    atlas: Option<egui::TextureHandle>,
    atlas_gen: u64,
    pub(crate) pack_gen: u64,
    auto_vanilla: bool,

    pub layers: LayerStack,
    base: Option<Box<WorldMap>>,
    layer_rev: u64,
    stroke_layer: Option<(usize, ops::Layer)>,
    pub show_layers: bool,
    pub show_history: bool,
    dlg_resize: Option<ResizeDialog>,
    dlg_cut: Option<CutDialog>,
    dlg_smooth: Option<SmoothDialog>,
    dlg_scale: Option<ScaleDialog>,
    pub(crate) dlg_river: Option<crate::river::RiverDialog>,
    dlg_offset: (i32, i32),
    dlg_fill_material: u8,
    dlg_fill_biome: u8,
    opacity_drag: Option<usize>,
}

pub struct ResizeDialog {
    width: u32,
    height: u32,
    fill: ops::FillMode,
    fill_height: i32,
    sel: ops::ChunkSel,
    cut_mode: ops::CutMode,
    cut_fill_height: i32,
    grid: ChunkGridState,
    terrain: Option<egui::TextureHandle>,
    error: Option<String>,
}

pub struct CutDialog {
    sel: ops::ChunkSel,
    x0: u32,
    z0: u32,
    x1: u32,
    z1: u32,
    mode: ops::CutMode,
    fill_height: i32,
    grid: ChunkGridState,
    terrain: Option<egui::TextureHandle>,
    error: Option<String>,
}

pub struct SmoothDialog {
    op: GlobalOp,
    amount: f32,
    seed: u32,
    error: Option<String>,
}

pub struct ScaleDialog {
    width: u32,
    height: u32,
    error: Option<String>,
}

impl ResizeDialog {
    fn new(ed: &Editor) -> ResizeDialog {
        let fill_height = ed.world.heights.first().copied().unwrap_or(0.0).round() as i32;
        ResizeDialog {
            width: ed.world.width,
            height: ed.world.height,
            fill: FillMode::Clamp,
            fill_height,
            sel: ops::ChunkSel::for_map(ed.world.width, ed.world.height),
            cut_mode: ops::CutMode::FillHole,
            cut_fill_height: fill_height,
            grid: ChunkGridState::default(),
            terrain: None,
            error: None,
        }
    }
}

impl CutDialog {
    fn new(ed: &Editor) -> CutDialog {
        let (w, h) = (ed.world.width, ed.world.height);
        // Start with the central quarter of the map selected, snapped outward to whole chunks.
        let cw = (w / 4).max(16).min(w);
        let ch = (h / 4).max(16).min(h);
        let r = ops::Rect::centered(w, h, cw, ch);
        let mut sel = ops::ChunkSel::for_map(w, h);
        sel.set_block_rect(w, h, r);
        let b = sel.block_bbox(w, h).unwrap_or(ops::Rect::new(0, 0, 0, 0));
        CutDialog {
            sel,
            x0: b.x0,
            z0: b.z0,
            x1: b.x1,
            z1: b.z1,
            mode: ops::CutMode::Crop,
            fill_height: ed.world.heights.first().copied().unwrap_or(0.0).round() as i32,
            grid: ChunkGridState::default(),
            terrain: None,
            error: None,
        }
    }
}

impl SmoothDialog {
    fn new() -> SmoothDialog {
        SmoothDialog {
            op: GlobalOp::Smooth,
            amount: 2.0,
            seed: 1,
            error: None,
        }
    }

    fn default_amount(op: GlobalOp) -> f32 {
        match op {
            GlobalOp::Smooth => 2.0,
            GlobalOp::Sharpen => 0.6,
            GlobalOp::Terrace => 8.0,
            GlobalOp::Noise => 3.0,
            GlobalOp::Erode => 1.0,
        }
    }
}

impl ScaleDialog {
    fn new(ed: &Editor) -> ScaleDialog {
        ScaleDialog {
            width: ed.world.width,
            height: ed.world.height,
            error: None,
        }
    }
}
