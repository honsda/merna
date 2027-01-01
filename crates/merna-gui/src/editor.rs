//! In-app world editor: create, load, paint, save and export a world without leaving the GUI.
//!
//! The editor works on an in-memory [`WorldMap`] (heights, water, materials, biomes). Painting
//! happens on the central viewport: left button paints with the current tool, right/middle drag
//! pans, the wheel zooms around the cursor. "Export world" stages the edited world as a normal
//! scene directory (four PNGs + meta.json) in a scratch folder and runs the same streaming
//! `merna_core::export` the CLI uses.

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

/// Result of loading a scene folder on a background thread: the world plus its directory.
pub type WorldLoad = Result<(WorldMap, PathBuf), String>;

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// Top-level view: the world editor, the biome editor, the model viewer or the classic
/// export-from-folder form.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Editor,
    Biome,
    Models,
    Export,
}

/// Tabs in the bottom half of the Biome editor view.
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

/// Active brush pattern. Custom masks index [`Editor::brushes`].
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

/// Undo snapshot of the editable rasters, the map size, the layer stack and the base map.
struct Snapshot {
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
    /// The un-layered base map when it differs from the displayed `world` (i.e. layers are
    /// shown); `None` means `world` is itself the base.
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
    /// Tree preset code: 0 erases, non-zero matches a `world.tree_presets` entry.
    tree_kind: u8,
    /// Brush pattern (built-in shape or a custom mask).
    pattern: Pattern,
    /// Custom masks loaded from `brushes/` folders.
    brushes: Vec<Mask>,
    /// Selected structure model (index into `world.schematics`).
    structure_sel: Option<usize>,
    /// Vertical offset for newly stamped structures.
    structure_offset: i32,
    /// Last folder imported from in the Structures tab (remembered for the next import).
    structure_dir: Option<PathBuf>,

    /// CPU-rendered preview texture (used unless the GPU compute path is active).
    preview_tex: Option<egui::TextureHandle>,
    /// GPU-rendered preview currently drawn instead of `preview_tex`.
    preview_gpu: Option<crate::gpu::PreviewTex>,
    /// GPU preview accelerator state: probed on the first frame, then kept On or Off.
    gpu: crate::gpu::Gpu,
    preview_dims: (usize, usize),
    preview_dirty: bool,
    last_render: Option<Instant>,
    /// `(x0, z0, x1, z1, stride)` the current preview texture was rendered for.
    preview_key: Option<(u32, u32, u32, u32, u32)>,
    /// Block rectangle `(x0, z0, x1, z1)` the current preview texture covers.
    preview_rect: (u32, u32, u32, u32),

    zoom: f32,
    center: egui::Vec2,
    needs_fit: bool,
    stroke: Option<StrokeState>,
    pub status: Option<(String, bool)>,

    /// Split the viewport: the painting view on the left, the read-only 3D preview on the right.
    pub show_3d: bool,
    pub cam3d: Camera3d,
    /// Seeded 3D generation preview shown in the top half of the biome editor view.
    pub biome_preview: BiomePreview,
    /// Single-structure preview shown in the top half while the Structures tab is open.
    pub structure_preview: StructurePreview,
    /// Active tab in the bottom half of the biome editor view.
    pub biome_tab: BiomeTab,
    /// 16 x 16 custom block texture editor.
    pub pixel: PixelEditor,
    /// Optional resource pack; imported structure/tree blocks are tinted from its average texture
    /// colours in the 3D preview.
    pub pack: Option<crate::textures::TexturePack>,
    pack_rx: Option<Receiver<Result<crate::textures::TexturePack, String>>>,
    /// Folder or zip the current pack came from, shown next to the load buttons.
    pub pack_source: Option<PathBuf>,
    pub pack_error: Option<String>,
    /// Bumped whenever terrain/biome rasters change, to invalidate the 3D feature cache.
    pub(crate) feature_rev: u64,
    /// Bumped whenever the world content changes; keys the cached 3D preview mesh so a repaint
    /// (e.g. moving or resizing the window) reuses the mesh instead of rebuilding it.
    pub(crate) content_rev: u64,
    /// Depth-sorted mesh of the last 3D preview, reused while the camera, viewport size, world
    /// content and render options are unchanged. Moving the window only translates it.
    pub(crate) view3d_cache: Option<crate::view3d::View3dCache>,
    /// Cached baked-feature voxels for the main 3D view: `(cache key, voxels)`.
    pub(crate) feature_cache: Option<(u64, crate::features3d::FeatureVoxels)>,
    /// Last time the feature cache was rebuilt (throttles rebuilds while sliders move).
    pub(crate) last_feature_build: Option<Instant>,
    /// Draw terrain and water with the resource pack's real textures.
    pub view_textures: bool,
    /// Apply directional face shading; off gives flat, evenly lit colours.
    pub view_lighting: bool,
    /// Atlas of raw (untinted) textures uploaded for runtime biome tinting in the viewport.
    atlas: Option<egui::TextureHandle>,
    /// Pack generation the atlas was uploaded from.
    atlas_gen: u64,
    /// Bumped whenever a resource pack finishes loading or unloads.
    pub(crate) pack_gen: u64,
    /// The vanilla pack was loaded automatically (failures stay quiet).
    auto_vanilla: bool,

    /// The layer stack being edited (independent of `world.layers`, which only carries it
    /// through world transforms).
    pub layers: LayerStack,
    /// The un-layered base map while layers are shown; `world` is the composite then.
    base: Option<Box<WorldMap>>,
    /// Bumped on every layer change so the viewports refresh their composite caches.
    layer_rev: u64,
    /// Layer that was selected when the current layer stroke began, with its state before it.
    stroke_layer: Option<(usize, ops::Layer)>,
    /// Whether the layers panel is open.
    pub show_layers: bool,
    /// Whether the action history panel is open.
    pub show_history: bool,
    /// Modal dialog state for the top-bar global operations.
    dlg_resize: Option<ResizeDialog>,
    dlg_cut: Option<CutDialog>,
    dlg_smooth: Option<SmoothDialog>,
    dlg_scale: Option<ScaleDialog>,
    /// River conversion dialog (Global ops → River conversion…).
    pub(crate) dlg_river: Option<crate::river::RiverDialog>,
    /// Offset (X, Z) used by the open resize dialog: where the old map's top-left lands.
    dlg_offset: (i32, i32),
    /// Fill material (terrain code) and biome (index) picked in the resize dialog.
    dlg_fill_material: u8,
    dlg_fill_biome: u8,
    /// Layer whose opacity slider is being dragged (so the composite rebuilds once per gesture
    /// instead of on every frame).
    opacity_drag: Option<usize>,
}

/// Global resize dialog: target size, how new columns are filled, and optional chunks of the
/// current map to cut out before the resize is applied.
pub struct ResizeDialog {
    width: u32,
    height: u32,
    fill: ops::FillMode,
    fill_height: i32,
    /// Chunks of the current map to cut out before resizing.
    sel: ops::ChunkSel,
    cut_mode: ops::CutMode,
    cut_fill_height: i32,
    grid: ChunkGridState,
    /// Terrain preview texture drawn under the chunk grid (created when the dialog opens).
    terrain: Option<egui::TextureHandle>,
    error: Option<String>,
}

/// Cut / crop dialog: per-chunk selection (grid + typed bounds), action and fill height.
pub struct CutDialog {
    sel: ops::ChunkSel,
    /// Block bounds of `sel`, snapped outward to whole chunks (kept in sync with the grid).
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

/// Smooth / global operation dialog.
pub struct SmoothDialog {
    op: GlobalOp,
    amount: f32,
    seed: u32,
    error: Option<String>,
}

/// Smooth map scale dialog.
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

impl Editor {
    pub fn from_world(w: WorldMap, saved_dir: Option<PathBuf>) -> Editor {
        let n = w.heights.len();
        let mut hsum = 0.0f64;
        for &h in &w.heights {
            hsum += h as f64;
        }
        let mean = if n > 0 { (hsum / n as f64) as f32 } else { 0.0 };
        let base = mean.round().clamp(w.min_y() as f32, w.max_y() as f32);
        // Water level: a wet column if there is one, otherwise one block below the average ground.
        let mut wet_sum = 0.0f32;
        let mut wet_cnt = 0usize;
        for i in 0..n {
            if w.water[i] > w.heights[i] {
                wet_sum += w.water[i];
                wet_cnt += 1;
            }
        }
        let water_level = if wet_cnt > 0 {
            (wet_sum / wet_cnt as f32).round()
        } else {
            (base - 1.0).round()
        }
        .clamp(w.min_y() as f32, w.max_y() as f32);
        let radius = ((w.width.min(w.height) as f32) / 24.0)
            .clamp(4.0, 48.0)
            .round();
        let center = egui::vec2(w_half(w.width), w_half(w.height));
        let brushes = brush::load_dirs(&brush_dirs(saved_dir.as_deref()));
        let structure_sel = w.schematics.iter().position(|e| !e.is_tree());
        let mut layers = w.layers.as_deref().cloned().unwrap_or_default();
        layers.repair();
        let mut world = w;
        world.layers = None;
        let mut ed = Editor {
            world,
            saved_dir,
            dirty: false,
            edit_rev: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            tool: Tool::Height,
            height_mode: HeightMode::Raise,
            water_mode: WaterMode::Fill,
            radius,
            strength_pct: 80.0,
            height_step: 1.0,
            flatten_level: base.round(),
            water_level,
            material: 0,
            biome: 0,
            tree_kind: 1,
            pattern: Pattern::Round,
            brushes,
            structure_sel,
            structure_offset: 0,
            structure_dir: None,
            preview_tex: None,
            preview_gpu: None,
            gpu: crate::gpu::Gpu::Pending,
            preview_dims: (0, 0),
            preview_dirty: true,
            last_render: None,
            preview_key: None,
            preview_rect: (0, 0, 0, 0),
            zoom: 1.0,
            center,
            needs_fit: true,
            stroke: None,
            status: None,
            show_3d: true,
            cam3d: Camera3d::default(),
            biome_preview: BiomePreview::default(),
            structure_preview: StructurePreview::default(),
            biome_tab: BiomeTab::default(),
            pixel: PixelEditor::default(),
            pack: None,
            pack_rx: None,
            pack_source: None,
            pack_error: None,
            feature_rev: 0,
            content_rev: 0,
            view3d_cache: None,
            feature_cache: None,
            last_feature_build: None,
            view_textures: true,
            view_lighting: true,
            atlas: None,
            atlas_gen: 0,
            pack_gen: 0,
            auto_vanilla: false,
            layers,
            base: None,
            layer_rev: 0,
            stroke_layer: None,
            show_layers: true,
            show_history: false,
            dlg_resize: None,
            dlg_cut: None,
            dlg_smooth: None,
            dlg_scale: None,
            dlg_river: None,
            dlg_offset: (0, 0),
            dlg_fill_material: 0,
            dlg_fill_biome: 0,
            opacity_drag: None,
        };
        // Try the user's installed Minecraft textures quietly; a missing install just leaves the
        // flat colours (the side panel still offers Pack zip/folder and Use vanilla).
        ed.begin_vanilla();
        ed.auto_vanilla = true;
        ed
    }

    /// Mark the world as changed: stale scene, stale 2D preview and stale 3D feature cache.
    fn mark_dirty(&mut self) {
        self.dirty = true;
        self.preview_dirty = true;
        self.feature_rev = self.feature_rev.wrapping_add(1);
        self.edit_rev = self.edit_rev.wrapping_add(1);
    }

    /// True while layers are being shown: the visible map is the composite and `base` holds the
    /// un-layered rasters.
    pub fn layers_shown(&self) -> bool {
        self.base.is_some()
    }

    /// True while one of the global-operation dialogs is open (blocks canvas painting/undo keys).
    pub fn ops_dialog_open(&self) -> bool {
        self.dlg_resize.is_some()
            || self.dlg_cut.is_some()
            || self.dlg_smooth.is_some()
            || self.dlg_scale.is_some()
            || self.dlg_river.is_some()
    }

    /// The un-layered map when layers are hidden, otherwise the shown map itself.
    #[cfg(test)]
    fn base_world(&self) -> &WorldMap {
        self.base.as_deref().unwrap_or(&self.world)
    }

    /// Rebuild the shown `world` from the base map and the layer stack. With no content left the
    /// base map is restored as-is so layers stay free.
    pub fn refresh_layers(&mut self) {
        self.layer_rev = self.layer_rev.wrapping_add(1);
        if self.layers.is_empty() {
            self.world.layers = None;
            if let Some(base) = self.base.take() {
                self.world = *base;
            }
            self.preview_dirty = true;
            self.feature_rev = self.feature_rev.wrapping_add(1);
            return;
        }
        if self.base.is_none() {
            let mut base = self.world.clone();
            base.layers = None;
            self.base = Some(Box::new(base));
        }
        let comp = self.layers.composite(self.base.as_deref().unwrap());
        if comp.any {
            self.world = comp.world;
        } else {
            self.world = self.base.as_deref().unwrap().clone();
        }
        // Carry the stack into the world so resize/crop transforms move it along.
        self.world.layers = Some(Box::new(self.layers.clone()));
        self.preview_dirty = true;
        self.feature_rev = self.feature_rev.wrapping_add(1);
    }

    /// Stable seed for scattered features in the main 3D view, derived from the scene id exactly
    /// like the exporter's default seed.
    pub(crate) fn feature_seed(&self) -> u64 {
        merna_core::job::fnv1a64(self.world.id.as_bytes()) & 0x0000_FFFF_FFFF_FFFF
    }

    /// Key covering everything the main-view feature voxels depend on: the rasters revision, biome
    /// feature lists and tree styles, the feature catalog, and the schematic keys.
    pub(crate) fn feature_cache_key(&self) -> u64 {
        fn add(h: &mut u64, bytes: &[u8]) {
            for &b in bytes {
                *h ^= b as u64;
                *h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        add(&mut h, self.world.id.as_bytes());
        add(&mut h, &self.world.width.to_le_bytes());
        add(&mut h, &self.world.height.to_le_bytes());
        add(&mut h, &self.feature_rev.to_le_bytes());
        add(
            &mut h,
            &[self.world.tree_style.trunk, self.world.tree_style.canopy],
        );
        for b in &self.world.biomes {
            add(&mut h, b.key.as_bytes());
            add(&mut h, b.name.as_bytes());
            if let Ok(json) = serde_json::to_vec(&b.style.features) {
                add(&mut h, &json);
            }
        }
        if let Ok(json) = serde_json::to_vec(&self.world.features) {
            add(&mut h, &json);
        }
        for s in &self.world.schematics {
            add(&mut h, s.def.key.as_bytes());
            add(&mut h, s.def.label().as_bytes());
        }
        for t in &self.world.textures {
            add(&mut h, t.def.name.as_bytes());
            add(&mut h, &t.def.color);
            add(&mut h, t.def.base.as_bytes());
        }
        h
    }

    /// Drop the preview texture (called when the editor tab is hidden or the world changes) and
    /// mark it for re-render, so a hidden tab never keeps a full-size texture alive.
    pub fn release_preview(&mut self) {
        self.preview_tex = None;
        self.preview_gpu = None;
        self.preview_dims = (0, 0);
        self.preview_dirty = true;
        self.preview_key = None;
        self.preview_rect = (0, 0, 0, 0);
        self.view3d_cache = None;
    }

    /// One-line status of the 2D preview renderer (GPU compute shader or CPU).
    pub fn gpu_label(&self) -> String {
        self.gpu.label()
    }

    // -- resource pack -------------------------------------------------------

    /// Start loading a resource pack folder or `.zip` on a background thread.
    pub fn begin_pack(&mut self, path: PathBuf) {
        let (tx, rx) = channel();
        let p = path.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::textures::load_pack(&p));
        });
        self.pack_source = Some(path);
        self.pack_rx = Some(rx);
        self.pack_error = None;
    }

    /// Load the installed vanilla client textures (not shipped with merna).
    pub fn begin_vanilla(&mut self) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::textures::load_vanilla());
        });
        self.pack_source = None;
        self.pack_rx = Some(rx);
        self.pack_error = None;
    }

    /// Pick a pack zip or folder with a file dialog.
    pub fn pick_pack(&mut self, zip: bool) {
        let dialog = rfd::FileDialog::new().set_title(if zip {
            "Open a resource-pack zip"
        } else {
            "Open a resource-pack folder"
        });
        let picked = if zip {
            dialog.add_filter("Resource pack", &["zip"]).pick_file()
        } else {
            dialog.pick_folder()
        };
        if let Some(path) = picked {
            self.begin_pack(path);
        }
    }

    /// True while a pack is loading in the background.
    pub fn pack_loading(&self) -> bool {
        self.pack_rx.is_some()
    }

    /// Drain the pack loader once it finishes.
    pub fn poll_pack(&mut self) {
        if let Some(rx) = self.pack_rx.take() {
            match rx.try_recv() {
                Ok(Ok(pack)) => {
                    self.pack = Some(pack);
                    self.pack_error = None;
                    self.pack_gen = self.pack_gen.wrapping_add(1);
                    self.auto_vanilla = false;
                }
                Ok(Err(e)) => {
                    self.pack_error = (!self.auto_vanilla).then_some(e);
                    self.auto_vanilla = false;
                }
                Err(TryRecvError::Empty) => self.pack_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    if !self.auto_vanilla {
                        self.pack_error = Some("the pack loader stopped unexpectedly".into());
                    }
                    self.auto_vanilla = false;
                }
            }
        }
    }

    /// Drop the current pack so the preview falls back to flat block colours.
    pub fn unload_pack(&mut self) {
        self.pack = None;
        self.pack_source = None;
        self.pack_error = None;
        self.pack_rx = None;
        self.pack_gen = self.pack_gen.wrapping_add(1);
        self.auto_vanilla = false;
    }

    /// Render switches for the viewports (textures need a loaded pack).
    pub(crate) fn render_opts(&self) -> crate::view3d::RenderOpts {
        crate::view3d::RenderOpts {
            textured: self.view_textures && self.pack.is_some(),
            lighting: self.view_lighting,
        }
    }

    /// Upload the pack's raw atlas for runtime tinting, when textures are enabled. Re-uploads only
    /// after a pack load.
    pub(crate) fn ensure_atlas(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        if !self.view_textures {
            return None;
        }
        let pack = self.pack.as_ref()?;
        if self.atlas.is_none() || self.atlas_gen != self.pack_gen {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [pack.atlas_raw.width(), pack.atlas_raw.height()],
                pack.atlas_raw.as_raw(),
            );
            self.atlas =
                Some(ctx.load_texture("merna_editor_atlas", image, egui::TextureOptions::NEAREST));
            self.atlas_gen = self.pack_gen;
        }
        self.atlas.as_ref().map(|t| t.id())
    }

    // -- undo / redo ---------------------------------------------------------

    /// How many undo snapshots to keep, bounded by memory (~192 MB of rasters).
    fn max_undo(&self) -> usize {
        let bytes = (self.world.heights.len() * 10).max(1);
        ((192 * 1024 * 1024) / bytes).clamp(1, 32)
    }

    fn snapshot_with_label(&self, label: String) -> Snapshot {
        Snapshot {
            label,
            width: self.world.width,
            height: self.world.height,
            heights: self.world.heights.clone(),
            water: self.world.water.clone(),
            mat: self.world.mat.clone(),
            biome: self.world.biome.clone(),
            tree: self.world.tree.clone(),
            structures: self.world.structures.clone(),
            layers: Some(Box::new(self.layers.clone())),
            base: self.base.clone(),
        }
    }

    fn restore(&mut self, s: Snapshot) {
        let resized = s.width != self.world.width || s.height != self.world.height;
        self.world.width = s.width;
        self.world.height = s.height;
        self.world.heights = s.heights;
        self.world.water = s.water;
        self.world.mat = s.mat;
        self.world.biome = s.biome;
        self.world.tree = s.tree;
        self.world.structures = s.structures;
        if resized {
            self.needs_fit = true;
        }
        self.base = s.base;
        if let Some(l) = s.layers {
            self.layers = *l;
        } else {
            self.layers = LayerStack::new();
        }
        // Keep the world's carried stack in step with the restored one.
        self.world.layers = if self.layers.is_empty() {
            None
        } else {
            Some(Box::new(self.layers.clone()))
        };
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.mark_dirty();
    }

    pub(crate) fn push_undo(&mut self) {
        self.push_undo_labeled("Edit");
    }

    pub(crate) fn push_undo_labeled(&mut self, label: impl Into<String>) {
        let snap = self.snapshot_with_label(label.into());
        self.undo.push(snap);
        let max = self.max_undo();
        if self.undo.len() > max {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }

    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }

    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    pub fn jump_to_history(&mut self, target_undo_len: usize) {
        let target = target_undo_len.min(self.undo.len() + self.redo.len());
        while self.undo.len() > target {
            if !self.undo() {
                break;
            }
        }
        while self.undo.len() < target {
            if !self.redo() {
                break;
            }
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else {
            return false;
        };
        let label = s.label.clone();
        let cur = self.snapshot_with_label(label.clone());
        self.redo.push(cur);
        self.restore(s);
        // The restored snapshot carries the whole layer stack, so drop the visual stack's own
        // history (which referred to the undone stack).
        self.layers.clear_history();
        self.status = Some((format!("Undid {label}."), false));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else {
            return false;
        };
        let label = s.label.clone();
        let cur = self.snapshot_with_label(label.clone());
        self.undo.push(cur);
        self.restore(s);
        self.layers.clear_history();
        self.status = Some((format!("Redid {label}."), false));
        true
    }

    // -- view ----------------------------------------------------------------

    fn fit(&mut self, rect: egui::Rect) {
        let w = self.world.width.max(1) as f32;
        let h = self.world.height.max(1) as f32;
        let avail_w = (rect.width() - 28.0).max(64.0);
        let avail_h = (rect.height() - 28.0).max(64.0);
        self.zoom = (avail_w / w).min(avail_h / h).clamp(0.02, 64.0);
        self.center = egui::vec2(w * 0.5, h * 0.5);
        self.needs_fit = false;
    }

    // -- painting ------------------------------------------------------------

    /// Apply one brush dab centred on world position `(cx, cz)` (continuous block coordinates).
    fn apply_dab(&mut self, cx: f32, cz: f32, flatten_target: f32) {
        let r = self.radius.round().max(1.0);
        let strength = (self.strength_pct / 100.0).clamp(0.0, 1.0);
        let tool = self.tool;
        let height_mode = self.height_mode;
        let water_mode = self.water_mode;
        let height_step = self.height_step.max(0.01);
        let water_level = self.water_level;
        let material = self.material;
        let biome = self.biome;
        let tree_kind = self.tree_kind;
        let pattern = self.pattern;
        let custom: Option<(usize, usize, Vec<u8>)> = match pattern {
            Pattern::Custom(i) => self
                .brushes
                .get(i)
                .map(|m| (m.width, m.height, m.alpha.clone())),
            _ => None,
        };
        // When layers are shown, brush dabs paint into the active layer on top of the base and
        // the previous layers; the full stack is then recomposed on the affected columns only.
        let layer_no = if self.base.is_some() && !self.layers.is_empty() {
            Some(self.layers.active.min(self.layers.len() - 1))
        } else {
            None
        };
        let (ww, wh) = (self.world.width as i32, self.world.height as i32);
        if ww == 0 || wh == 0 {
            return;
        }
        let x0 = ((cx - r).floor() as i32).max(0);
        let x1 = ((cx + r).ceil() as i32).min(ww - 1);
        let z0 = ((cz - r).floor() as i32).max(0);
        let z1 = ((cz + r).ceil() as i32).min(wh - 1);
        if x0 > x1 || z0 > z1 {
            return;
        }
        // The active layer is edited on top of the base and the layers below it; a hidden or
        // fully transparent active layer is still edited down to the bottom-most visible layer.
        let base_ref: &WorldMap = self.base.as_deref().unwrap_or(&self.world);
        let mut scratch = if let Some(upto) = layer_no {
            let mut w = base_ref.clone();
            let mut below_i = upto;
            while below_i > 0 {
                below_i -= 1;
                if self.layers.is_visible(below_i) {
                    break;
                }
            }
            let below = self.layers.composite_up_to(base_ref, below_i);
            if below.any {
                w = below.world;
            }
            Some(w)
        } else {
            None
        };
        let w: &mut WorldMap = match scratch.as_mut() {
            Some(w) => w,
            None => &mut self.world,
        };
        let min_y = w.min_y() as f32;
        let max_y = w.max_y() as f32;
        let r2 = r * r;
        let wu = w.width as usize;
        let idx = |x: i32, z: i32| -> usize { z as usize * wu + x as usize };
        let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
        // Pattern strength at a column: 1 at the centre, 0 at the rim (or the mask's alpha).
        let falloff = |x: i32, z: i32| -> Option<f32> {
            let dx = x as f32 + 0.5 - cx;
            let dz = z as f32 + 0.5 - cz;
            match pattern {
                Pattern::Round => {
                    let d2 = dx * dx + dz * dz;
                    if d2 > r2 {
                        return None;
                    }
                    Some(smooth(1.0 - d2.sqrt() / r))
                }
                Pattern::Square => {
                    let m = dx.abs().max(dz.abs());
                    if m > r {
                        None
                    } else {
                        Some(smooth(1.0 - m / r))
                    }
                }
                Pattern::Diamond => {
                    let m = dx.abs() + dz.abs();
                    if m > r {
                        None
                    } else {
                        Some(smooth(1.0 - m / r))
                    }
                }
                Pattern::Custom(_) => {
                    let (mw, mh, ref alpha) = custom.as_ref()?;
                    let u = (dx / r + 1.0) * 0.5;
                    let v = (dz / r + 1.0) * 0.5;
                    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                        return None;
                    }
                    let px = ((u * *mw as f32) as usize).min(mw.saturating_sub(1));
                    let py = ((v * *mh as f32) as usize).min(mh.saturating_sub(1));
                    let a = alpha[py * *mw + px];
                    if a == 0 {
                        None
                    } else {
                        Some(a as f32 / 255.0)
                    }
                }
            }
        };

        match tool {
            Tool::Height => match height_mode {
                HeightMode::Raise | HeightMode::Lower => {
                    let sign = if height_mode == HeightMode::Raise {
                        1.0
                    } else {
                        -1.0
                    };
                    let step = height_step * strength * sign;
                    for z in z0..=z1 {
                        for x in x0..=x1 {
                            let Some(k) = falloff(x, z) else { continue };
                            let i = idx(x, z);
                            w.heights[i] = (w.heights[i] + step * k).clamp(min_y, max_y);
                        }
                    }
                }
                HeightMode::Flatten => {
                    let target = flatten_target.clamp(min_y, max_y);
                    let k = 0.35 * strength;
                    for z in z0..=z1 {
                        for x in x0..=x1 {
                            let Some(kf) = falloff(x, z) else { continue };
                            let i = idx(x, z);
                            w.heights[i] += (target - w.heights[i]) * (k * kf).clamp(0.0, 1.0);
                        }
                    }
                }
                HeightMode::Smooth => {
                    let (mut sum, mut cnt) = (0.0f32, 0.0f32);
                    for z in z0..=z1 {
                        for x in x0..=x1 {
                            if falloff(x, z).is_some() {
                                sum += w.heights[idx(x, z)];
                                cnt += 1.0;
                            }
                        }
                    }
                    if cnt > 0.0 {
                        let avg = sum / cnt;
                        let k = 0.5 * strength;
                        for z in z0..=z1 {
                            for x in x0..=x1 {
                                let Some(kf) = falloff(x, z) else { continue };
                                let i = idx(x, z);
                                w.heights[i] += (avg - w.heights[i]) * (k * kf).clamp(0.0, 1.0);
                            }
                        }
                    }
                }
            },
            Tool::Water => {
                let level = water_level.clamp(min_y, max_y);
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        let i = idx(x, z);
                        w.water[i] = match water_mode {
                            WaterMode::Fill => level,
                            WaterMode::Dry => w.heights[i],
                        };
                    }
                }
            }
            Tool::Material => {
                let max_m = w.terrain.len().saturating_sub(1).min(9);
                let m = material.min(max_m) as u8;
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        w.mat[idx(x, z)] = m;
                    }
                }
            }
            Tool::Biome => {
                if w.biomes.is_empty() {
                    return;
                }
                let b = biome.min(w.biomes.len() - 1) as u8;
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        w.biome[idx(x, z)] = b;
                    }
                }
            }
            Tool::Tree => {
                // WorldPainter-style: paint the area mask for the selected tree preset (0 erases).
                // Actual trees are scattered and generated only at export time.
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        w.tree[idx(x, z)] = tree_kind;
                    }
                }
            }
            // Structures are placed once per click (see `stroke_to`), not painted per dab.
            Tool::Structure => {}
        }
        if let (Some(li), Some(base), Some(scratch)) =
            (layer_no, self.base.as_deref(), scratch.as_ref())
        {
            let kind = match tool {
                Tool::Height => Some(LayerPaint::Height),
                Tool::Water => Some(LayerPaint::Water),
                Tool::Material => Some(LayerPaint::Material),
                Tool::Biome => Some(LayerPaint::Biome),
                // Trees and structures are not layered; fall through to the plain edit below.
                Tool::Tree | Tool::Structure => None,
            };
            if let Some(kind) = kind {
                let mut layer = self.layers.layers[li].clone();
                absorb_layer(&mut layer, base, scratch, kind);
                self.layers.layers[li] = layer;
                // Re-composite the full stack for the painted columns only.
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        self.layers
                            .composite_column(base, &mut self.world, x as u32, z as u32);
                    }
                }
                self.layers.bump();
                self.layer_rev = self.layer_rev.wrapping_add(1);
                return;
            }
        }
        // Trees and structures while layers are shown: apply the edit to the base map and
        // refresh the shown composite at the affected columns.
        if let (Some(base), Some(scratch)) = (self.base.as_deref_mut(), scratch.as_ref()) {
            for z in z0..=z1 {
                for x in x0..=x1 {
                    if falloff(x, z).is_none() {
                        continue;
                    }
                    let k = idx(x, z);
                    base.tree[k] = scratch.tree[k];
                }
            }
            for p in &scratch.structures {
                let exists = base
                    .structures
                    .iter()
                    .any(|q| q.key == p.key && q.x == p.x && q.z == p.z && q.offset == p.offset);
                if !exists {
                    base.structures.push(p.clone());
                }
            }
            let base_full = self.base.as_deref().unwrap();
            for z in z0..=z1 {
                for x in x0..=x1 {
                    if falloff(x, z).is_none() {
                        continue;
                    }
                    self.layers
                        .composite_column(base_full, &mut self.world, x as u32, z as u32);
                }
            }
            self.layer_rev = self.layer_rev.wrapping_add(1);
        }
    }

    /// Stamp the selected structure with its bottom centre on the surface under `(wx, wz)`.
    fn place_structure(&mut self, wx: f32, wz: f32) {
        let Some(idx) = self.structure_sel else {
            return;
        };
        let Some(entry) = self.world.schematics.get(idx) else {
            return;
        };
        if entry.is_tree() {
            return;
        }
        let x = (wx.floor() as i32).clamp(0, self.world.width as i32 - 1);
        let z = (wz.floor() as i32).clamp(0, self.world.height as i32 - 1);
        let def = StructureDef {
            key: entry.def.key.clone(),
            x,
            z,
            offset: self.structure_offset,
        };
        self.world.structures.push(def.clone());
        if let Some(base) = self.base.as_deref_mut() {
            base.structures.push(def);
        }
        self.mark_dirty();
    }

    /// Import a schematic as a tree (`kind = "tree"`) or structure (`kind = "structure"`).
    ///
    /// The model is normalised to Sponge `.schem` v3 and written into the scene folder when one
    /// is known; otherwise the save step writes it. Returns the new key.
    pub fn import_schematic(&mut self, path: &Path, kind: &str) -> Result<String, String> {
        let bp = merna_core::schem::load(path)?;
        if bp.blocks.is_empty() {
            return Err(format!("{} contains no blocks", path.display()));
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "model".into());
        let mut key = stem.clone();
        let mut n = 2;
        while self
            .world
            .schematics
            .iter()
            .any(|e| e.def.key.eq_ignore_ascii_case(&key))
        {
            key = format!("{stem}-{n}");
            n += 1;
        }
        let mut slug: String = key
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        if slug.is_empty() {
            slug = "model".into();
        }
        let def = merna_core::meta::SchematicDef {
            key: key.clone(),
            file: format!("schematics/{slug}.schem"),
            kind: kind.to_string(),
        };
        if let Some(dir) = self.saved_dir.clone() {
            merna_core::schem::write_sponge(&dir.join(&def.file), &bp)?;
        }
        self.world
            .schematics
            .push(world::SchematicEntry { def, bp });
        self.mark_dirty();
        Ok(key)
    }

    /// Rescan the `brushes/` folders (scene, working directory, executable folder).
    pub fn reload_brushes(&mut self) {
        self.brushes = brush::load_dirs(&brush_dirs(self.saved_dir.as_deref()));
        if let Pattern::Custom(i) = self.pattern {
            if i >= self.brushes.len() {
                self.pattern = Pattern::Round;
            }
        }
    }

    /// Continue (or begin) a stroke at world position `(wx, wz)`.
    fn stroke_to(&mut self, wx: f32, wz: f32, now: Instant) {
        // Capture the active layer as it was before the stroke, so the whole stroke becomes one
        // undo step of the layer stack's own history as well as of the map history.
        if self.stroke.is_none() && self.base.is_some() && !self.layers.is_empty() {
            let i = self.layers.active.min(self.layers.len() - 1);
            self.stroke_layer = Some((i, self.layers.layers[i].clone()));
        }
        // Structures are placed once per click, not smeared along the stroke.
        if self.tool == Tool::Structure {
            if self.stroke.is_none() {
                self.push_undo_labeled("Stamp structure");
                self.place_structure(wx, wz);
            }
            self.stroke = Some(StrokeState {
                last: egui::vec2(wx, wz),
                last_dab: now,
                flatten_target: 0.0,
            });
            return;
        }
        let Some(s) = &self.stroke else {
            self.push_undo_labeled(format!("{} brush", self.tool.label()));
            let ft = self.flatten_level;
            self.apply_dab(wx, wz, ft);
            self.stroke = Some(StrokeState {
                last: egui::vec2(wx, wz),
                last_dab: now,
                flatten_target: ft,
            });
            self.mark_dirty();
            return;
        };
        let (mut lx, mut lz, ft, last_dab) = (s.last.x, s.last.y, s.flatten_target, s.last_dab);
        let spacing = (self.radius.round() * 0.22).max(0.5);
        let (dx, dz) = (wx - lx, wz - lz);
        let dist = (dx * dx + dz * dz).sqrt();
        let mut did = false;
        if dist >= spacing {
            let steps = ((dist / spacing).floor() as usize).min(128);
            let (ux, uz) = (dx / dist, dz / dist);
            for _ in 0..steps {
                lx += ux * spacing;
                lz += uz * spacing;
                self.apply_dab(lx, lz, ft);
            }
            did = true;
        } else if self.tool == Tool::Height
            && now.duration_since(last_dab) >= Duration::from_millis(60)
        {
            // Holding the button keeps raising / lowering under the cursor.
            self.apply_dab(wx, wz, ft);
            lx = wx;
            lz = wz;
            did = true;
        }
        if let Some(s) = &mut self.stroke {
            s.last = egui::vec2(lx, lz);
            if did {
                s.last_dab = now;
            }
        }
        if did {
            self.mark_dirty();
        }
    }

    /// Finish the current brush stroke: record one layer-history entry for the active layer when
    /// the stroke painted into it.
    pub fn end_stroke(&mut self) {
        self.stroke = None;
        if let Some((i, before)) = self.stroke_layer.take() {
            if i < self.layers.len() && self.layers.layers.get(i) != Some(&before) {
                self.layers.record_change(i, before);
                self.sync_stack_carried();
            }
        }
    }

    // -- global operations ---------------------------------------------------

    /// A copy of the shown map with every layer baked in and no layer stack attached, plus how
    /// many layers were merged. Used by export staging, which must not disturb the live editor.
    pub fn baked_save_map(&self) -> (WorldMap, usize) {
        let n = self.layers.len();
        if n == 0 {
            let mut m = self.world.clone();
            m.layers = None;
            return (m, 0);
        }
        // Same rule as save: bake hidden layers too, so the staged scene shows everything.
        let mut sub = self.layers.clone();
        for v in &mut sub.visible {
            *v = true;
        }
        let base = self.base.as_deref().unwrap_or(&self.world);
        let comp = sub.composite(base);
        let mut m = if comp.any { comp.world } else { base.clone() };
        m.layers = None;
        (m, n)
    }

    /// Merge every layer into the base map in order (for save), leaving an empty stack.
    /// Returns how many layers were merged.
    pub fn bake_layers_for_save(&mut self) -> usize {
        if self.layers.is_empty() {
            if let Some(base) = self.base.take() {
                self.world = *base;
            }
            self.world.layers = None;
            return 0;
        }
        let merged = self.layers.len();
        if self.base.is_some() {
            // All layers are replaced by one bottom-up composite (hidden layers are baked too
            // when saving: what is written is what the map would show with everything on).
            let mut sub = self.layers.clone();
            for v in &mut sub.visible {
                *v = true;
            }
            let comp = sub.composite(self.base.as_deref().unwrap());
            if comp.any {
                self.world = comp.world;
            } else {
                self.world = self.base.as_deref().unwrap().clone();
            }
            self.base = None;
        } else {
            let comp = self.layers.composite(&self.world);
            if comp.any {
                self.world = comp.world;
            }
        }
        self.world.layers = None;
        self.layers = LayerStack::new();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.preview_dirty = true;
        self.feature_rev = self.feature_rev.wrapping_add(1);
        merged
    }

    fn sync_stack_carried(&mut self) {
        self.world.layers = if self.layers.is_empty() {
            None
        } else {
            Some(Box::new(self.layers.clone()))
        };
    }

    /// Resize the canvas with the chosen fill mode (and move layers along). The change is one
    /// undo step and keeps the current view where possible.
    pub fn op_resize(&mut self, spec: &ResizeSpec) -> Result<(), String> {
        ops::validate_resize(spec)?;
        self.push_undo_labeled(format!("Resize to {}×{}", spec.width, spec.height));
        self.end_stroke();
        let ow = self.world.width;
        let oh = self.world.height;
        // Resize the un-layered base, then remap the layer stack into the new canvas.
        let base_src = self.base.as_deref().unwrap_or(&self.world);
        let mut out = ops::resize(base_src, spec)?;
        if !self.layers.is_empty() {
            self.layers.resize_all(
                ow,
                oh,
                spec.width,
                spec.height,
                spec.offset_x,
                spec.offset_z,
            );
        }
        out.layers = None;
        if self.layers.is_empty() {
            self.base = None;
            self.world = out;
        } else {
            self.base = Some(Box::new(out));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.needs_fit = true;
        self.mark_dirty();
        self.status = Some((
            format!(
                "Resized the map to {} x {} blocks.",
                spec.width, spec.height
            ),
            false,
        ));
        Ok(())
    }

    /// Resample the whole map (heights bilinear, categoricals nearest). Layers are baked by the
    /// scaler, so they are cleared here afterwards.
    pub fn op_scale(&mut self, width: u32, height: u32) -> Result<(), String> {
        ops::validate_size(width, height)?;
        self.push_undo_labeled(format!("Resample to {width}×{height}"));
        self.end_stroke();
        let src = self.base.as_deref().unwrap_or(&self.world);
        let out = ops::scale(src, width, height)?;
        self.layers = LayerStack::new();
        self.base = None;
        self.world = out;
        self.world.layers = None;
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.needs_fit = true;
        self.mark_dirty();
        self.status = Some((
            format!("Scaled the map to {width} x {height} blocks."),
            false,
        ));
        Ok(())
    }

    /// Cut/crop a block-exact rectangle of the map (chunk aligned when `chunk` is set).
    /// The dialogs pick whole chunks through [`Editor::op_cut_chunks`]; this stays for
    /// block-precise callers and tests.
    #[allow(dead_code)]
    pub fn op_cut(
        &mut self,
        mut rect: ops::Rect,
        mode: ops::CutMode,
        chunk: bool,
        fill_height: i32,
    ) -> Result<(), String> {
        let (ow, oh) = (self.world.width, self.world.height);
        if chunk {
            rect = rect.chunk_aligned();
        }
        rect = rect.clip(ow, oh);
        if rect.is_empty() {
            return Err("The selection is empty.".into());
        }
        if rect.width() == ow && rect.height() == oh {
            return Err("That would remove the whole map. Use Resize instead.".into());
        }
        let cut_label = match mode {
            ops::CutMode::CloseGap => "Cut (close gap)",
            ops::CutMode::FillHole => "Cut (fill hole)",
            ops::CutMode::Crop => "Crop",
        };
        self.push_undo_labeled(cut_label);
        self.end_stroke();
        let fill = fill_height.clamp(self.world.min_y(), self.world.max_y()) as f32;
        let src = self.base.as_deref().unwrap_or(&self.world);
        // Hand the live layer stack to the cut so it can move layer paint with the map.
        let mut src = src.clone();
        src.layers = if self.layers.is_empty() {
            None
        } else {
            Some(Box::new(self.layers.clone()))
        };
        let mut out = match ops::cut_region(&src, rect, mode, fill) {
            Ok(o) => o,
            Err(e) => {
                // Nothing changed except the snapshot we pushed; drop it.
                self.undo.pop();
                return Err(e);
            }
        };
        let stack = out.layers.take().map(|b| *b).unwrap_or_default();
        let mut out = out;
        out.layers = None;
        match mode {
            ops::CutMode::CloseGap | ops::CutMode::Crop => {
                self.layers = stack;
                self.layers.repair();
            }
            ops::CutMode::FillHole => {
                // Paint inside the hole was cleared by cut_region; keep the live stack in sync.
                let in_hole = |k: u32| -> bool {
                    let (x, z) = (k % ow, k / ow);
                    x >= rect.x0 && x < rect.x1 && z >= rect.z0 && z < rect.z1
                };
                for l in &mut self.layers.layers {
                    l.heights.retain(|k, _| !in_hole(*k));
                    l.materials.retain(|k, _| !in_hole(*k));
                    l.biomes.retain(|k, _| !in_hole(*k));
                    l.water.retain(|k, _| !in_hole(*k));
                }
                self.layers.prune_empty();
            }
        }
        let (nw, nh) = (out.width, out.height);
        if self.layers.is_empty() {
            self.layers = LayerStack::new();
            self.base = None;
            self.world = out;
        } else {
            self.base = Some(Box::new(out));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.needs_fit = true;
        self.mark_dirty();
        self.status = Some((
            format!(
                "{} {} x {} blocks ({} chunk(s)).",
                match mode {
                    ops::CutMode::CloseGap => "Cut and closed the gap; the map is now",
                    ops::CutMode::FillHole => "Filled the hole; the map is",
                    ops::CutMode::Crop => "Cropped the map to",
                },
                nw,
                nh,
                ops::chunks_in(rect),
            ),
            false,
        ));
        Ok(())
    }

    /// Cut the selected whole chunks out of the map (Fill hole / Crop / Close gap), as one undo
    /// step. Layers move with the remaining map and paint in removed chunks is dropped.
    pub fn op_cut_chunks(
        &mut self,
        sel: &ops::ChunkSel,
        mode: ops::CutMode,
        fill_height: i32,
    ) -> Result<(), String> {
        let (ow, oh) = (self.world.width, self.world.height);
        // Validate before taking an undo snapshot.
        ops::cut_chunks_size(ow, oh, sel, mode)?;
        self.push_undo();
        self.end_stroke();
        let fill = fill_height.clamp(self.world.min_y(), self.world.max_y()) as f32;
        let src = self.base.as_deref().unwrap_or(&self.world);
        // Hand the live layer stack to the cut so it can move layer paint with the map.
        let mut src = src.clone();
        src.layers = if self.layers.is_empty() {
            None
        } else {
            Some(Box::new(self.layers.clone()))
        };
        let mut out = match ops::cut_chunks(&src, sel, mode, fill) {
            Ok(o) => o,
            Err(e) => {
                // Nothing changed except the snapshot we pushed; drop it.
                self.undo.pop();
                return Err(e);
            }
        };
        let stack = out.layers.take().map(|b| *b).unwrap_or_default();
        self.layers = stack;
        self.layers.repair();
        self.layers.prune_empty();
        out.layers = None;
        let (nw, nh) = (out.width, out.height);
        if self.layers.is_empty() {
            self.layers = LayerStack::new();
            self.base = None;
            self.world = out;
        } else {
            self.base = Some(Box::new(out));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.needs_fit = true;
        self.mark_dirty();
        self.status = Some((
            format!(
                "{} {} x {} blocks ({} chunk(s)).",
                match mode {
                    ops::CutMode::CloseGap => "Cut and closed the gap; the map is now",
                    ops::CutMode::FillHole => "Filled the hole; the map is",
                    ops::CutMode::Crop => "Cropped the map to",
                },
                nw,
                nh,
                sel.count(),
            ),
            false,
        ));
        Ok(())
    }

    /// Cut the selected chunks out of the current map first (when the selection is not empty),
    /// then resize the result with `spec`. Both steps are one undo step.
    pub fn op_cut_and_resize(
        &mut self,
        sel: &ops::ChunkSel,
        mode: ops::CutMode,
        cut_fill_height: i32,
        spec: &ResizeSpec,
    ) -> Result<(), String> {
        ops::validate_resize(spec)?;
        if sel.is_empty() {
            return self.op_resize(spec);
        }
        let (ow, oh) = (self.world.width, self.world.height);
        let (cw, ch) = ops::cut_chunks_size(ow, oh, sel, mode)?;
        self.push_undo();
        self.end_stroke();
        let fill = cut_fill_height.clamp(self.world.min_y(), self.world.max_y()) as f32;
        let base_src = self.base.as_deref().unwrap_or(&self.world);
        let mut src = base_src.clone();
        src.layers = if self.layers.is_empty() {
            None
        } else {
            Some(Box::new(self.layers.clone()))
        };
        let mut cut = match ops::cut_chunks(&src, sel, mode, fill) {
            Ok(c) => c,
            Err(e) => {
                self.undo.pop();
                return Err(e);
            }
        };
        let mut stack = cut.layers.take().map(|b| *b).unwrap_or_default();
        cut.layers = None;
        let mut out = match ops::resize(&cut, spec) {
            Ok(o) => o,
            Err(e) => {
                self.undo.pop();
                return Err(e);
            }
        };
        if !stack.layers.is_empty() {
            stack.resize_all(
                cw,
                ch,
                spec.width,
                spec.height,
                spec.offset_x,
                spec.offset_z,
            );
        }
        self.layers = stack;
        self.layers.repair();
        out.layers = None;
        if self.layers.is_empty() {
            self.layers = LayerStack::new();
            self.base = None;
            self.world = out;
        } else {
            self.base = Some(Box::new(out));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.needs_fit = true;
        self.mark_dirty();
        self.status = Some((
            format!(
                "Cut {} chunk(s) and resized the map to {} x {} blocks.",
                sel.count(),
                spec.width,
                spec.height
            ),
            false,
        ));
        Ok(())
    }

    /// Run a smooth/global op over the whole map, as one undo step. With layers, the op is
    /// applied to the base map below the layers so the layers stay live on top.
    pub fn op_global(&mut self, op: GlobalOp, amount: f32, seed: u32) -> Result<(), String> {
        if !amount.is_finite() || amount == 0.0 {
            return Err("The amount must not be zero.".into());
        }
        if op == GlobalOp::Smooth && amount < 0.0 {
            return Err("The smooth pass count must be positive.".into());
        }
        self.push_undo_labeled(format!(
            "{} ({})",
            op.label(),
            global_amount_label(op, amount)
        ));
        self.end_stroke();
        if let Some(base) = self.base.as_deref_mut() {
            ops::apply_global_op(base, op, amount, seed);
            self.refresh_layers();
        } else {
            ops::apply_global_op(&mut self.world, op, amount, seed);
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.mark_dirty();
        self.status = Some((
            format!(
                "Applied {} ({}).",
                op.label(),
                global_amount_label(op, amount)
            ),
            false,
        ));
        Ok(())
    }

    /// Merge all visible layers into the base map (one undo step) and keep hidden ones.
    pub fn op_merge_visible_layers(&mut self) -> usize {
        if self.layers.is_empty() || self.base.is_none() {
            return 0;
        }
        self.push_undo_labeled("Merge visible layers");
        self.end_stroke();
        // Compose only visible layers (bottom-up), keep hidden layers live on top.
        let base_src = self.base.as_deref().unwrap().clone();
        let mut out = base_src.clone();
        let mut keep: Vec<ops::Layer> = Vec::new();
        let mut keep_vis: Vec<bool> = Vec::new();
        let mut keep_op: Vec<f32> = Vec::new();
        let mut count = 0usize;
        for (i, l) in self.layers.layers.iter().enumerate() {
            if !self.layers.is_visible(i) {
                keep.push(l.clone());
                keep_vis.push(false);
                keep_op.push(self.layers.opacity(i));
            } else if !l.is_empty() && self.layers.opacity(i) > 0.0 {
                count += 1;
            }
        }
        let mut sub = self.layers.clone();
        sub.layers = self
            .layers
            .layers
            .iter()
            .enumerate()
            .filter(|(i, _)| self.layers.is_visible(*i))
            .map(|(_, l)| l.clone())
            .collect();
        sub.visible = vec![true; sub.layers.len()];
        sub.opacity = self
            .layers
            .opacity
            .iter()
            .enumerate()
            .filter(|(i, _)| self.layers.is_visible(*i))
            .map(|(_, o)| *o)
            .collect();
        sub.repair_parallel();
        let comp = sub.composite(&base_src);
        if comp.any {
            out = comp.world;
        }
        out.layers = None;
        if keep.is_empty() {
            self.layers = LayerStack::new();
            self.base = None;
            self.world = out;
        } else {
            self.layers.layers = keep;
            self.layers.visible = keep_vis;
            self.layers.opacity = keep_op;
            self.layers.active = 0;
            self.layers.clear_history();
            self.layers.repair();
            self.base = Some(Box::new(out));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.mark_dirty();
        self.status = Some((
            format!("Merged {count} visible layer(s) into the map."),
            false,
        ));
        count
    }

    /// Merge one layer into the map (drops the layer) as one undo step.
    pub fn op_merge_layer(&mut self, i: usize) -> bool {
        if self.layers.is_empty() || i >= self.layers.len() || self.base.is_none() {
            return false;
        }
        self.push_undo_labeled("Merge layer");
        self.end_stroke();
        let mut base = self.base.as_deref().unwrap().clone();
        self.layers.merge_into(i, &mut base);
        base.layers = None;
        if self.layers.is_empty() {
            self.world = base;
            self.base = None;
            self.layers = LayerStack::new();
        } else {
            self.base = Some(Box::new(base));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.mark_dirty();
        true
    }

    /// Apply a layer-stack undo/redo step to the live map.
    pub fn op_layer_undo(&mut self, redo: bool) {
        if self.layers.is_empty() {
            return;
        }
        self.push_undo_labeled(if redo {
            "Redo layer edit"
        } else {
            "Undo layer edit"
        });
        let changed = if redo {
            self.layers.redo()
        } else {
            self.layers.undo()
        };
        if changed {
            if self.layers.is_empty() {
                if let Some(base) = self.base.take() {
                    self.world = *base;
                }
                self.world.layers = None;
            } else {
                self.refresh_layers();
            }
            self.mark_dirty();
        } else {
            self.undo.pop();
        }
    }
}

fn global_amount_label(op: GlobalOp, amount: f32) -> String {
    match op {
        GlobalOp::Smooth => format!("{amount:.0} pass(es)"),
        GlobalOp::Terrace => format!("{amount:.0} blocks per step"),
        GlobalOp::Erode => format!("{amount:+.1} blocks"),
        GlobalOp::Sharpen => format!("{amount:+.2} strength"),
        GlobalOp::Noise => format!("{amount:.1} blocks of variation"),
    }
}

/// Fold the difference between the un-layered `before` and `after` maps into one paint kind of
/// `layer` (the column kinds are painted in separate strokes, so only one kind differs).
fn absorb_layer(layer: &mut ops::Layer, before: &WorldMap, after: &WorldMap, kind: LayerPaint) {
    let n = (before.width as usize * before.height as usize)
        .min(after.width as usize * after.height as usize)
        .min(layer_scratch_len(before, after));
    let min_y = before.min_y() as f32;
    let max_y = before.max_y() as f32;
    let max_m = before.terrain.len().saturating_sub(1).min(9) as u8;
    let max_b = before.biomes.len().saturating_sub(1) as u8;
    for k in 0..n {
        match kind {
            LayerPaint::Height => {
                let (a, b) = (before.heights[k], after.heights[k]);
                if a != b {
                    let cur = layer.height_at(k as u32);
                    let next = (cur + (b - a)).clamp(min_y - max_y, max_y - min_y);
                    layer.set_height(k as u32, next);
                }
            }
            LayerPaint::Material => {
                let (a, b) = (before.mat[k], after.mat[k]);
                if a != b {
                    layer.materials.insert(k as u32, b.min(max_m));
                }
            }
            LayerPaint::Biome => {
                let (a, b) = (before.biome[k], after.biome[k]);
                if a != b {
                    layer.biomes.insert(k as u32, b.min(max_b));
                }
            }
            LayerPaint::Water => {
                let (a, b) = (before.water[k], after.water[k]);
                if a != b && b.is_finite() {
                    layer.water.insert(k as u32, b);
                }
            }
        }
    }
}

fn layer_scratch_len(before: &WorldMap, after: &WorldMap) -> usize {
    before
        .heights
        .len()
        .min(after.heights.len())
        .min(before.water.len())
        .min(after.water.len())
        .min(before.mat.len())
        .min(after.mat.len())
        .min(before.biome.len())
        .min(after.biome.len())
}

fn w_half(v: u32) -> f32 {
    v as f32 * 0.5
}

/// Folders scanned for custom brush masks: the scene's own `brushes/`, then the working
/// directory and the folder next to the executable.
fn brush_dirs(scene: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(s) = scene {
        dirs.push(s.join("brushes"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.join("brushes"));
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            dirs.push(parent.join("brushes"));
        }
    }
    dirs
}

/// True when `a` and `b` name the same existing directory (or the same path when missing).
pub fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => {
            let norm = |p: &std::path::Path| {
                let s = p
                    .to_string_lossy()
                    .replace('/', "\\")
                    .trim_end_matches('\\')
                    .to_string();
                if cfg!(windows) {
                    s.to_lowercase()
                } else {
                    s
                }
            };
            norm(a) == norm(b)
        }
    }
}

/// Largest side of the 2D viewport preview texture. The texture covers only the visible block
/// region; this just caps unusually large viewports, and off-screen blocks are never rendered.
const PREVIEW_MAX_SIDE: usize = 2048;

fn preview_key_of(x0: u32, z0: u32, x1: u32, z1: u32, stride: usize) -> (u32, u32, u32, u32, u32) {
    (x0, z0, x1, z1, stride as u32)
}

/// (Re)render the 2D preview for the blocks currently visible in `rect`, unless the cached
/// texture already covers the visible region and the world is unchanged. While a stroke is in
/// progress the world changes many times a second, so content-only refreshes are throttled to
/// ~30 fps. The rendered region is padded around the viewport so panning, zooming and resizing
/// reuse the cached texture until the viewport leaves it; only then is the new region rendered.
/// Blocks outside the rendered region are never sampled or uploaded.
///
/// On a discrete GPU with OpenGL 4.3+ the preview is shaded by a compute shader into a GPU
/// texture (`gpu.rs`); otherwise (iGPU, old driver, shader failure) the CPU path below renders
/// the visible region and uploads it with the egui texture.
fn sync_preview(ed: &mut Editor, ctx: &egui::Context, rect: egui::Rect, frame: &mut eframe::Frame) {
    let w = ed.world.width.max(1);
    let h = ed.world.height.max(1);
    let zoom = ed.zoom.max(1e-4);
    let half_w = rect.width() * 0.5 / zoom;
    let half_h = rect.height() * 0.5 / zoom;
    let fx0 = (ed.center.x - half_w).floor().clamp(0.0, w as f32);
    let fx1 = (ed.center.x + half_w).ceil().clamp(0.0, w as f32);
    let fz0 = (ed.center.y - half_h).floor().clamp(0.0, h as f32);
    let fz1 = (ed.center.y + half_h).ceil().clamp(0.0, h as f32);
    if fx1 <= fx0 || fz1 <= fz0 {
        return; // the whole map is outside the viewport
    }
    let (x0, x1) = (fx0 as u32, fx1 as u32);
    let (z0, z1) = (fz0 as u32, fz1 as u32);
    let (vx0, vz0, vx1, vz1) = (x0, z0, x1, z1);
    let vw = (vx1 - vx0) as usize;
    let vh = (vz1 - vz0) as usize;
    let cap_w = (rect.width().ceil() as usize).clamp(1, PREVIEW_MAX_SIDE);
    let cap_h = (rect.height().ceil() as usize).clamp(1, PREVIEW_MAX_SIDE);
    // One texel per block once the zoom is at least 100%; further out, about one texel per screen
    // pixel. The cap keeps huge viewports bounded on very large monitors.
    let mut stride = if zoom >= 1.0 {
        1
    } else {
        (1.0 / zoom).ceil() as usize
    };
    stride = stride
        .max(vw.div_ceil(cap_w))
        .max(vh.div_ceil(cap_h))
        .max(1);
    // Render a padded region around the viewport and reuse the texture while the visible blocks
    // stay inside it, so panning, zooming and resizing the window do not re-render (and upload)
    // the preview on every frame; only leaving the cached region triggers a fresh render.
    let cached_covers = ed.preview_key.is_some_and(|(cx0, cz0, cx1, cz1, cs)| {
        cs as usize == stride && cx0 <= vx0 && cz0 <= vz0 && cx1 >= vx1 && cz1 >= vz1
    });
    let (x0, z0, x1, z1, key) = if cached_covers {
        let k = ed
            .preview_key
            .unwrap_or(preview_key_of(vx0, vz0, vx1, vz1, stride));
        (k.0, k.1, k.2, k.3, k)
    } else {
        // Keep the padded region within the preview texture cap.
        let max_blocks = PREVIEW_MAX_SIDE * stride;
        let pad_x =
            ((vw as f32 * 0.25).ceil() as usize).min(max_blocks.saturating_sub(vw) / 2) as u32;
        let pad_z =
            ((vh as f32 * 0.25).ceil() as usize).min(max_blocks.saturating_sub(vh) / 2) as u32;
        let rx0 = vx0.saturating_sub(pad_x);
        let rz0 = vz0.saturating_sub(pad_z);
        let rx1 = (vx1 + pad_x).min(w);
        let rz1 = (vz1 + pad_z).min(h);
        let key = preview_key_of(rx0, rz0, rx1, rz1, stride);
        (rx0, rz0, rx1, rz1, key)
    };
    let key_changed = ed.preview_key != Some(key);
    if !key_changed && !ed.preview_dirty {
        return;
    }
    if !key_changed {
        let due = ed
            .last_render
            .map(|t| t.elapsed() >= Duration::from_millis(33))
            .unwrap_or(true);
        if !due {
            return;
        }
    }
    let content_changed = ed.preview_dirty;
    if content_changed {
        // A content change also invalidates the cached 3D preview mesh.
        ed.content_rev = ed.content_rev.wrapping_add(1);
    }

    // --- GPU path: compute shader on a discrete GPU, texture stays on the GPU ------------------
    if !matches!(ed.gpu, crate::gpu::Gpu::Off(_)) {
        if matches!(ed.gpu, crate::gpu::Gpu::Pending) {
            ed.gpu = match frame.gl().cloned() {
                Some(gl) => {
                    let mut register =
                        |tex: eframe::glow::Texture| frame.register_native_glow_texture(tex);
                    match crate::gpu::GpuPreview::new(gl, &mut register) {
                        Ok(g) => crate::gpu::Gpu::On(g),
                        Err(why) => crate::gpu::Gpu::Off(why),
                    }
                }
                None => crate::gpu::Gpu::Off("no OpenGL context".into()),
            };
        }
        if let crate::gpu::Gpu::On(g) = &mut ed.gpu {
            match g.render(&ed.world, x0, z0, x1, z1, stride as u32, content_changed) {
                Ok(pt) => {
                    ed.preview_gpu = Some(pt);
                    ed.preview_tex = None;
                    ed.preview_dims = (pt.pw, pt.ph);
                    ed.preview_key = Some(key);
                    ed.preview_rect = (x0, z0, x1, z1);
                    ed.preview_dirty = false;
                    ed.last_render = Some(Instant::now());
                    return;
                }
                Err(why) => {
                    // Drop to the CPU path for the rest of the session.
                    ed.gpu = crate::gpu::Gpu::Off(why);
                    ed.preview_gpu = None;
                }
            }
        }
    }

    // --- CPU path ------------------------------------------------------------------------------
    let p = world::render_preview_region(&ed.world, x0, z0, x1, z1, stride as u32);
    if p.width == 0 || p.height == 0 {
        return;
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([p.width, p.height], &p.pixels);
    // Nearest magnification keeps the map crisp and pixel-aligned (one block = hard squares)
    // while linear minification stays smooth if a texture is ever drawn smaller than its texels.
    if let Some(tex) = ed.preview_tex.as_mut() {
        tex.set(img, PIXELATED);
    } else {
        ed.preview_tex = Some(ctx.load_texture("editor_preview", img, PIXELATED));
    }
    ed.preview_gpu = None;
    ed.preview_dims = (p.width, p.height);
    ed.preview_key = Some(key);
    ed.preview_rect = (x0, z0, x1, z1);
    ed.preview_dirty = false;
    ed.last_render = Some(Instant::now());
}

fn screen_to_world(ed: &Editor, rect: egui::Rect, p: egui::Pos2) -> egui::Vec2 {
    egui::vec2(
        ed.center.x + (p.x - rect.center().x) / ed.zoom,
        ed.center.y + (p.y - rect.center().y) / ed.zoom,
    )
}

fn world_to_screen(ed: &Editor, rect: egui::Rect, wx: f32, wz: f32) -> egui::Pos2 {
    egui::pos2(
        rect.center().x + (wx - ed.center.x) * ed.zoom,
        rect.center().y + (wz - ed.center.y) * ed.zoom,
    )
}

// ---------------------------------------------------------------------------
// New world dialog form
// ---------------------------------------------------------------------------

pub struct NewWorldForm {
    pub name: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub base: i32,
    pub material: usize,
    pub biome: usize,
    pub error: Option<String>,
}

impl Default for NewWorldForm {
    fn default() -> Self {
        NewWorldForm {
            name: "my_world".into(),
            title: String::new(),
            width: 512,
            height: 512,
            base: 64,
            material: 0,
            biome: 0,
            error: None,
        }
    }
}

enum Act {
    NewWorld,
    Open,
    OpenBiomeEditor,
    Save,
    SaveAs,
    Undo,
    Redo,
    Fit,
}

// ---------------------------------------------------------------------------
// MernaApp editor plumbing
// ---------------------------------------------------------------------------

impl MernaApp {
    /// Load a scene folder into the editor on a background thread.
    pub fn editor_start_load(&mut self, ctx: &egui::Context, dir: PathBuf) {
        self.world_error = None;
        self.world_loading = true;
        let (tx, rx): (_, Receiver<WorldLoad>) = channel();
        self.world_rx = Some(rx);
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let res = WorldMap::load(&dir).map(|w| (w, dir));
            let _ = tx.send(res);
            ctx2.request_repaint();
        });
    }

    pub fn editor_open_picker(&mut self, ctx: &egui::Context) {
        let start = self
            .editor
            .as_ref()
            .and_then(|e| e.saved_dir.clone())
            .or_else(|| crate::parent_dir(&self.maps));
        let mut dlg = rfd::FileDialog::new().set_title(
            "Open scene folder (height.png, water.png, materials.png, biomes.png, meta)",
        );
        if let Some(d) = start {
            dlg = dlg.set_directory(d);
        }
        if let Some(dir) = dlg.pick_folder() {
            // Forget an auto-suggested output (e.g. ...\saves\my_world) so the next scene
            // does not export into a folder named after the previous one. A folder the user
            // typed themselves is kept.
            if self.out_auto.as_deref() == Some(self.out.trim()) {
                self.out.clear();
            }
            self.editor_start_load(ctx, dir);
        }
    }

    /// Install a freshly loaded / created world as the active editor world.
    pub fn editor_set_world(&mut self, w: WorldMap, dir: Option<PathBuf>, ctx: &egui::Context) {
        let id = w.id.clone();
        // Drop everything tied to the previous world: a loader still in flight, its status, the
        // scratch scene staged for the last export and the preview texture (freed when the old
        // `Editor` is replaced).
        self.world_rx = None;
        self.world_loading = false;
        self.world_error = None;
        self.last_export_maps = None;
        if self.job.is_none() {
            if let Some(old) = self.editor_work.take() {
                let _ = std::fs::remove_dir_all(old);
            }
        }
        self.editor = Some(Editor::from_world(w, dir.clone()));
        self.mode = Mode::Editor;
        // Maximise the viewport once an editor is open; the menu is one click away.
        self.nav_collapsed = true;
        if let Some(d) = dir {
            if self.maps.trim().is_empty() {
                self.maps = d.display().to_string();
            }
        }
        // Suggest an output folder in the Minecraft saves directory when the game is installed
        // and the output field is still empty or holds our previous suggestion. A folder the
        // user chose is never overwritten.
        let is_auto = self.out_auto.as_deref() == Some(self.out.trim());
        if self.out.trim().is_empty() || is_auto {
            self.out.clear();
            self.out_auto = None;
            if let Some(saves) = crate::minecraft_saves_dir() {
                if saves.is_dir() {
                    let suggested = saves
                        .join(crate::sanitize_folder_name(&id))
                        .display()
                        .to_string();
                    self.out = suggested.clone();
                    self.out_auto = Some(suggested);
                }
            }
        }
        ctx.request_repaint();
    }

    /// Open the biome editor without loading a world: a scratch "Biome workshop" scene is
    /// created on demand, and the biome editor becomes the main-window view.
    pub fn open_biome_workshop(&mut self, ctx: &egui::Context) {
        if self.editor.is_none() {
            let w = WorldMap::new_flat("biome_workshop", "Biome workshop", 128, 128, 64, 0, 0);
            self.editor = Some(Editor::from_world(w, None));
        }
        self.mode = Mode::Biome;
        // Maximise the biome editor once it is open; the menu is one click away.
        self.nav_collapsed = true;
        ctx.request_repaint();
    }

    /// The Biome editor as the main-window view: pick, create, duplicate and delete biomes, then
    /// edit the selected biome's identity, colours, features and ground mix. Selecting "World
    /// editor" in the side menu returns to the viewport on the same scene.
    pub fn ui_biome_editor(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(ed) = self.editor.as_mut() else {
            ui.label("Open the Biome editor from the side menu to create and edit biomes.");
            return;
        };
        ed.poll_pack();
        if ed.world.biomes.is_empty() {
            ui.label("This scene has no biomes to edit.");
            return;
        }
        ui.horizontal(|ui| {
            ui.heading("Biome editor");
            ui.label(
                RichText::new(
                    "Changes apply to the current scene; choose World editor in the side menu to paint with them.",
                )
                .small()
                .color(MUTED),
            );
            ui.separator();
            view_settings_menu(ui, ed);
        });
        ui.separator();
        biome_editor_panel(ui, ctx, ed);
    }

    /// Poll the background scene loader and refresh the editor preview texture when needed.
    pub fn editor_poll(&mut self, ctx: &egui::Context) {
        // Any error in the editor is shown in the bottom status area, which is visible whatever
        // the sidebar scroll position is.
        if let Some(e) = self.world_error.take() {
            self.outcome = Some(Outcome {
                kind: JobKind::Export,
                cancelled: false,
                error: Some(e),
                report: None,
                verify: None,
                elapsed_ms: 0.0,
            });
        }
        let mut loaded: Option<WorldLoad> = None;
        if let Some(rx) = &self.world_rx {
            match rx.try_recv() {
                Ok(r) => loaded = Some(r),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    loaded = Some(Err("the scene loader stopped unexpectedly".into()))
                }
            }
        }
        if let Some(r) = loaded {
            self.world_rx = None;
            self.world_loading = false;
            match r {
                Ok((w, dir)) => self.editor_set_world(w, Some(dir), ctx),
                Err(e) => self.world_error = Some(e),
            }
        }
        if self.mode == Mode::Editor {
            if let Some(ed) = self.editor.as_mut() {
                // The 2D preview is rendered on demand in `ui_viewport_2d`, where the visible
                // block region is known, so blocks outside the camera view are never rasterized.
                if ed.preview_dirty || ed.stroke.is_some() {
                    ctx.request_repaint();
                }
            }
        }
    }

    /// Save the edited world as a scene folder (four PNGs + meta.json).
    pub fn editor_save(&mut self, save_as: bool) -> bool {
        let Some(ed) = self.editor.as_ref() else {
            return false;
        };
        let dir = if save_as { None } else { ed.saved_dir.clone() };
        let dir = match dir {
            Some(d) => d,
            None => {
                let mut dlg = rfd::FileDialog::new().set_title(
                    "Choose a folder to save the scene into (writes height.png, water.png, materials.png, biomes.png, meta.json)",
                );
                if let Some(p) = ed
                    .saved_dir
                    .clone()
                    .or_else(|| crate::parent_dir(&self.maps))
                {
                    dlg = dlg.set_directory(p);
                }
                match dlg.pick_folder() {
                    Some(d) => d,
                    None => return false,
                }
            }
        };
        let ed = self.editor.as_mut().unwrap();
        let baked = ed.bake_layers_for_save();
        match ed.world.save(&dir) {
            Ok(()) => {
                ed.saved_dir = Some(dir.clone());
                ed.world.source_dir = Some(dir.clone());
                ed.dirty = false;
                ed.status = Some((
                    format!(
                        "Saved scene to {}{}",
                        dir.display(),
                        if baked > 0 {
                            format!(" ({baked} layer(s) baked into the map)")
                        } else {
                            String::new()
                        }
                    ),
                    false,
                ));
                true
            }
            Err(e) => {
                ed.status = Some((format!("Save failed: {e}"), true));
                false
            }
        }
    }

    /// Stage the edited world in a scratch folder and run the streaming export on it.
    pub fn start_export_editor(&mut self, ctx: &egui::Context) {
        let err = |msg: String| Outcome {
            kind: JobKind::Export,
            cancelled: false,
            error: Some(msg),
            report: None,
            verify: None,
            elapsed_ms: 0.0,
        };
        let Some(ed) = self.editor.as_ref() else {
            return;
        };
        if self.out.trim().is_empty() {
            self.outcome = Some(err("Choose an output world directory first.".into()));
            return;
        }
        if let Some(sd) = &ed.saved_dir {
            if same_dir(sd, Path::new(self.out.trim())) {
                self.outcome = Some(err(
                    "The output folder is the scene folder itself - pick a different output world folder (e.g. “Minecraft saves”)."
                        .into(),
                ));
                return;
            }
        }
        // Export stages the shown map; bake every live layer into the staged copy so the PNGs
        // match, but leave the editor's own layers untouched.
        let ed = self.editor.as_ref().unwrap();
        let (stage, _baked) = ed.baked_save_map();
        let dir = world::work_dir(&ed.world.id);
        if let Err(e) = stage.save(&dir) {
            self.outcome = Some(err(format!("could not stage the edited world: {e}")));
            return;
        }
        let (opts, reference, do_verify) = match self.build_options_for(&dir) {
            Ok(v) => v,
            Err(e) => {
                self.outcome = Some(err(e));
                return;
            }
        };
        // Keep this staging folder around so "Verify only" can use it; drop the previous one.
        if let Some(old) = self.editor_work.replace(dir.clone()) {
            if old != dir {
                let _ = std::fs::remove_dir_all(old);
            }
        }
        self.last_export_maps = Some(dir);
        self.spawn_export(ctx, opts, reference, do_verify);
    }

    // -- editor UI -----------------------------------------------------------

    pub fn ui_editor_side(&mut self, ctx: &egui::Context) {
        if let Some(ed) = self.editor.as_mut() {
            ed.poll_pack();
        }
        let mut actions: Vec<Act> = Vec::new();
        egui::SidePanel::left("editor_side")
            .resizable(true)
            .default_width(290.0)
            .width_range(262.0..=420.0)
            .show(ctx, |ui| {
                if self.editor.is_some() {
                    // Keep the export controls pinned at the bottom of the side panel so they stay
                    // reachable while the tool list scrolls.
                    egui::TopBottomPanel::bottom("editor_export_panel")
                        .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(0, 6)))
                        .show_inside(ui, |ui| {
                            let ed = self.editor.as_mut().unwrap();
                            editor_export_ui(
                                ui,
                                ed,
                                &mut self.out,
                                &mut self.out_auto,
                                &mut self.force,
                                &mut self.verify_after,
                                &mut self.mc_version,
                                &mut self.trees,
                            );
                        });
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.editor.is_some() {
                            {
                                let ed = self.editor.as_mut().unwrap();
                                editor_world_ui(ui, ed, &mut actions);
                            }
                            {
                                let ed = self.editor.as_mut().unwrap();
                                editor_tools_ui(ui, ed, &mut actions);
                            }
                            self.ui_options(ui);
                            if let Some(ed) = self.editor.as_ref() {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.label(RichText::new(ed.gpu_label()).small().color(MUTED))
                                    .on_hover_text(
                                        "The 2D map preview is shaded by a compute shader on a \
                                         discrete GPU (OpenGL 4.3+) when one is present; on \
                                         integrated GPUs or older drivers it is rendered on the \
                                         CPU. Set MERNA_PREVIEW=cpu to force the CPU path or \
                                         MERNA_PREVIEW=gpu to try the GPU on any device.",
                                    );
                            }
                        }
                        ui.add_space(10.0);
                    });
            });
        if let Some(ed) = self.editor.as_mut() {
            if ed.pixel.open {
                crate::pixel::window(ctx, ed);
            }
        }
        for a in actions {
            match a {
                Act::NewWorld => self.new_dialog = Some(NewWorldForm::default()),
                Act::Open => self.editor_open_picker(ctx),
                Act::OpenBiomeEditor => self.open_biome_workshop(ctx),
                Act::Save => {
                    self.editor_save(false);
                }
                Act::SaveAs => {
                    self.editor_save(true);
                }
                Act::Undo => {
                    if let Some(ed) = self.editor.as_mut() {
                        ed.undo();
                    }
                }
                Act::Redo => {
                    if let Some(ed) = self.editor.as_mut() {
                        ed.redo();
                    }
                }
                Act::Fit => {
                    if let Some(ed) = self.editor.as_mut() {
                        ed.needs_fit = true;
                    }
                }
            }
        }
    }

    pub fn ui_welcome(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.vertical_centered(|ui| {
            ui.add_space(56.0);
            ui.label(RichText::new("World editor").heading().strong());
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Paint terrain, water, materials and biomes on a heightmap, then export straight to Minecraft.",
                )
                .color(MUTED),
            );
            ui.add_space(24.0);
            if ui
                .add(
                    egui::Button::new(RichText::new("New world…").strong())
                        .min_size(egui::vec2(230.0, 34.0)),
                )
                .clicked()
            {
                self.new_dialog = Some(NewWorldForm::default());
            }
            ui.add_space(8.0);
            if ui
                .add(egui::Button::new("Open scene folder…").min_size(egui::vec2(230.0, 30.0)))
                .clicked()
            {
                self.editor_open_picker(ctx);
            }
            ui.add_space(8.0);
            if ui
                .add(
                    egui::Button::new("Open biome editor")
                        .min_size(egui::vec2(230.0, 30.0)),
                )
                .on_hover_text(
                    "Create, edit and preview biomes and 16 x 16 custom block textures without loading a world",
                )
                .clicked()
            {
                self.open_biome_workshop(ctx);
            }
            if self.world_loading {
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 130.0).max(0.0) * 0.5);
                    ui.spinner();
                    ui.label("Loading scene…");
                });
            }
            if let Some(e) = &self.world_error {
                ui.add_space(12.0);
                ui.label(RichText::new(format!("Could not open scene: {e}")).color(RED));
            }
            ui.add_space(20.0);
            ui.label(
                RichText::new(
                    "Tip: drop a maps folder on this window to edit it. The “Export a maps folder” tab still exports an existing scene as-is. The Biome editor in the side menu works without a world: it opens a scratch map so you can design biomes, preview generation and save a scene or datapack.",
                )
                .small()
                .color(MUTED),
            );
        });
    }

    pub fn ui_viewport(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
    ) {
        if self.editor.is_none() {
            return;
        }
        // Split view: the paintable 2D map on the left (resizable divider, half by default) and
        // the read-only 3D preview on the right.
        if self.editor.as_ref().map(|e| e.show_3d).unwrap_or(false) {
            let total = ui.available_width();
            let default_w = (total * 0.5).clamp(180.0, (total - 160.0).max(180.0));
            let max_w = (total - 140.0).max(140.0);
            egui::SidePanel::left("world_viewport_2d")
                .resizable(true)
                .default_width(default_w)
                .width_range(140.0..=max_w)
                .frame(egui::Frame::default().inner_margin(egui::Margin::ZERO))
                .show_inside(ui, |ui| self.ui_viewport_2d(ui, ctx, frame));
            if let Some(ed) = self.editor.as_mut() {
                crate::view3d::ui_viewport(ui, ctx, ed);
            }
            return;
        }
        self.ui_viewport_2d(ui, ctx, frame);
    }

    /// The paintable top-down map view.
    fn ui_viewport_2d(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
    ) {
        if self.editor.is_none() {
            return;
        }
        let avail = ui.available_size();
        let (rect, resp) = ui.allocate_exact_size(avail, egui::Sense::click_and_drag());
        let (pointer_pos, primary_down, pan_down, pointer_delta, scroll, zoom_delta) =
            ctx.input(|i| {
                (
                    i.pointer.hover_pos(),
                    i.pointer.primary_down(),
                    i.pointer.secondary_down() || i.pointer.middle_down(),
                    i.pointer.delta(),
                    i.smooth_scroll_delta.y,
                    i.zoom_delta(),
                )
            });
        if self.editor.as_ref().map(|e| e.needs_fit).unwrap_or(false) {
            if let Some(ed) = self.editor.as_mut() {
                ed.fit(rect);
            }
        }
        let over = pointer_pos.map(|p| rect.contains(p)).unwrap_or(false);

        // Wheel / pinch zoom around the cursor.
        if over && (scroll.abs() > 0.01 || (zoom_delta - 1.0).abs() > 0.001) {
            if let Some(p) = pointer_pos {
                if let Some(ed) = self.editor.as_mut() {
                    let factor = (scroll * 0.0018).exp() * zoom_delta;
                    let z0 = ed.zoom;
                    let z1 = (z0 * factor).clamp(0.02, 64.0);
                    if (z1 - z0).abs() > f32::EPSILON {
                        let before = screen_to_world(ed, rect, p);
                        ed.center.x = before.x - (p.x - rect.center().x) / z1;
                        ed.center.y = before.y - (p.y - rect.center().y) / z1;
                        ed.zoom = z1;
                    }
                }
            }
        }

        // Right / middle drag pans.
        if pan_down && over {
            if let Some(ed) = self.editor.as_mut() {
                ed.center.x -= pointer_delta.x / ed.zoom;
                ed.center.y -= pointer_delta.y / ed.zoom;
                let w = ed.world.width as f32;
                let h = ed.world.height as f32;
                ed.center.x = ed.center.x.clamp(-w * 0.25, w * 1.25);
                ed.center.y = ed.center.y.clamp(-h * 0.25, h * 1.25);
            }
        }

        // Left button paints.
        let modal =
            self.new_dialog.is_some() || self.editor.as_ref().is_some_and(|e| e.ops_dialog_open());
        let painting = primary_down && resp.is_pointer_button_down_on() && !modal;
        if painting {
            if let (Some(p), Some(ed)) = (pointer_pos, self.editor.as_ref()) {
                if rect.contains(p) {
                    let wp = screen_to_world(ed, rect, p);
                    let now = Instant::now();
                    if let Some(ed) = self.editor.as_mut() {
                        ed.stroke_to(wp.x, wp.y, now);
                    }
                }
            }
        } else if self
            .editor
            .as_ref()
            .map(|e| e.stroke.is_some())
            .unwrap_or(false)
        {
            if let Some(ed) = self.editor.as_mut() {
                ed.end_stroke();
            }
        }

        if let Some(ed) = self.editor.as_mut() {
            sync_preview(ed, ctx, rect, frame);
        }

        // ---- draw ----
        let ed = self.editor.as_ref().unwrap();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(20, 22, 26));
        let tl = world_to_screen(ed, rect, 0.0, 0.0);
        let br = world_to_screen(ed, rect, ed.world.width as f32, ed.world.height as f32);
        let wrect = egui::Rect::from_min_max(tl, br);
        let (px0, pz0, px1, pz1) = ed.preview_rect;
        match (&ed.preview_gpu, &ed.preview_tex) {
            (Some(g), _) if px1 > px0 && pz1 > pz0 => {
                // The GPU-rendered preview covers the cached block region (padded around the
                // viewport).
                let ptl = world_to_screen(ed, rect, px0 as f32, pz0 as f32);
                let pbr = world_to_screen(ed, rect, px1 as f32, pz1 as f32);
                let prect = egui::Rect::from_min_max(ptl, pbr);
                painter.image(
                    g.id,
                    prect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), g.uv_max()),
                    Color32::WHITE,
                );
            }
            (_, Some(tex)) if px1 > px0 && pz1 > pz0 => {
                // The texture covers only the cached block region; place it over that region so
                // it stays registered with the map while panning or zooming.
                let ptl = world_to_screen(ed, rect, px0 as f32, pz0 as f32);
                let pbr = world_to_screen(ed, rect, px1 as f32, pz1 as f32);
                let prect = egui::Rect::from_min_max(ptl, pbr);
                painter.image(
                    tex.id(),
                    prect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            _ => {
                painter.rect_filled(wrect, 0.0, Color32::from_rgb(46, 50, 56));
            }
        }
        painter.rect_stroke(
            wrect,
            0.0,
            egui::Stroke::new(1.0_f32, Color32::from_rgb(96, 102, 112)),
            egui::StrokeKind::Outside,
        );

        let hover_world = pointer_pos
            .filter(|p| rect.contains(*p))
            .map(|p| screen_to_world(ed, rect, p));
        if let Some(wp) = hover_world {
            let inside = wp.x >= 0.0
                && wp.y >= 0.0
                && wp.x < ed.world.width as f32
                && wp.y < ed.world.height as f32;
            let near = wp.x > -ed.radius
                && wp.y > -ed.radius
                && wp.x < ed.world.width as f32 + ed.radius
                && wp.y < ed.world.height as f32 + ed.radius;
            if self.new_dialog.is_none() && (inside || near) {
                let c = world_to_screen(ed, rect, wp.x, wp.y);
                let rpx = (ed.radius * ed.zoom).max(2.5);
                let col = match ed.tool {
                    Tool::Height => Color32::from_rgb(255, 226, 120),
                    Tool::Water => Color32::from_rgb(120, 190, 255),
                    Tool::Material => Color32::from_rgb(170, 240, 150),
                    Tool::Biome => Color32::from_rgb(225, 165, 255),
                    Tool::Tree => Color32::from_rgb(120, 220, 130),
                    Tool::Structure => Color32::from_rgb(240, 180, 110),
                };
                let fill = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 24);
                let edge = egui::Stroke::new(1.5_f32, col);
                match ed.pattern {
                    Pattern::Round | Pattern::Custom(_) => {
                        painter.circle_filled(c, rpx, fill);
                        painter.circle_stroke(c, rpx, edge);
                    }
                    Pattern::Square => {
                        let r = egui::Rect::from_center_size(c, egui::vec2(rpx * 2.0, rpx * 2.0));
                        painter.rect_filled(r, 0.0, fill);
                        painter.rect_stroke(r, 0.0, edge, egui::StrokeKind::Inside);
                    }
                    Pattern::Diamond => {
                        let d = |dx: f32, dy: f32| c + egui::vec2(dx, dy);
                        painter.add(egui::Shape::convex_polygon(
                            vec![d(0.0, -rpx), d(rpx, 0.0), d(0.0, rpx), d(-rpx, 0.0)],
                            fill,
                            edge,
                        ));
                    }
                }
                painter.circle_stroke(
                    c,
                    rpx * 0.5,
                    egui::Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 120),
                    ),
                );
            }
        }

        let readout = match hover_world {
            Some(wp) => {
                let (fx, fz) = (wp.x.floor(), wp.y.floor());
                if fx >= 0.0
                    && fz >= 0.0
                    && (fx as u32) < ed.world.width
                    && (fz as u32) < ed.world.height
                {
                    let (x, z) = (fx as u32, fz as u32);
                    let i = ed.world.index(x, z);
                    let m = ed.world.mat[i] as usize;
                    let mlabel = world::terrain_label(
                        m,
                        ed.world.terrain.get(m).map(|s| s.as_str()).unwrap_or(""),
                    );
                    let blabel = ed
                        .world
                        .biomes
                        .get(ed.world.biome[i] as usize)
                        .map(|b| b.name.clone())
                        .unwrap_or_default();
                    format!(
                        "x {x}  z {z}  ·  height {:.0}  ·  water {:.0}  ·  {}  ·  {}",
                        ed.world.heights[i].round(),
                        ed.world.water[i].round(),
                        mlabel,
                        blabel
                    )
                } else {
                    format!("x {:.0}  z {:.0}  (outside the map)", wp.x, wp.y)
                }
            }
            None => format!("{} × {} blocks", ed.world.width, ed.world.height),
        };
        let line = format!("zoom {:.2}×  ·  {readout}", ed.zoom);
        let galley = painter.layout_no_wrap(
            line,
            egui::FontId::proportional(12.5),
            Color32::from_rgb(228, 231, 238),
        );
        let pos = egui::pos2(rect.left() + 10.0, rect.bottom() - 10.0 - galley.size().y);
        let bg = egui::Rect::from_min_size(pos, galley.size()).expand2(egui::vec2(7.0, 4.0));
        painter.rect_filled(bg, 4.0, Color32::from_rgba_unmultiplied(10, 12, 16, 200));
        painter.galley(pos, galley, Color32::WHITE);
        if ed.preview_dirty {
            // A content refresh was throttled; come back when the 33 ms window has passed.
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }

    pub fn ui_new_dialog(&mut self, ctx: &egui::Context) {
        if self.new_dialog.is_none() {
            return;
        }
        let mut create = false;
        let mut cancel = false;
        let closed = dialog_viewport(
            ctx,
            "merna_new_world_dialog",
            "New world",
            [500.0, 440.0],
            [440.0, 380.0],
            |ui, _ctx| {
                let form = self.new_dialog.as_mut().unwrap();
                ui.set_min_width(430.0);
                egui::Grid::new("new_world_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Name").color(MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut form.name)
                                .desired_width(300.0)
                                .hint_text("my_world"),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Title").color(MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut form.title)
                                .desired_width(300.0)
                                .hint_text("optional display title"),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Size").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut form.width)
                                    .range(16..=4096)
                                    .speed(8)
                                    .suffix(" ×"),
                            );
                            ui.add(
                                egui::DragValue::new(&mut form.height)
                                    .range(16..=4096)
                                    .speed(8)
                                    .suffix(" blocks"),
                            );
                        });
                        ui.end_row();

                        ui.label("");
                        ui.horizontal(|ui| {
                            for s in [256u32, 512, 1024, 2048] {
                                if ui
                                    .selectable_label(
                                        form.width == s && form.height == s,
                                        format!("{s}×{s}"),
                                    )
                                    .clicked()
                                {
                                    form.width = s;
                                    form.height = s;
                                }
                            }
                        });
                        ui.end_row();

                        ui.label(RichText::new("Ground level").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut form.base)
                                    .range(1..=250)
                                    .speed(1)
                                    .suffix(" Y"),
                            );
                            ui.label(
                                RichText::new("sea level is one block lower")
                                    .small()
                                    .color(MUTED),
                            );
                        });
                        ui.end_row();

                        ui.label(RichText::new("Surface").color(MUTED));
                        egui::ComboBox::from_id_salt("new_world_mat")
                            .width(230.0)
                            .selected_text(world::TERRAIN_LABELS[form.material.min(9)])
                            .show_ui(ui, |ui| {
                                for (i, label) in world::TERRAIN_LABELS.iter().enumerate() {
                                    ui.selectable_value(&mut form.material, i, *label);
                                }
                            });
                        ui.end_row();

                        ui.label(RichText::new("Biome").color(MUTED));
                        egui::ComboBox::from_id_salt("new_world_biome")
                            .width(230.0)
                            .selected_text(
                                world::DEFAULT_BIOMES
                                    [form.biome.min(world::DEFAULT_BIOMES.len() - 1)]
                                .2,
                            )
                            .show_ui(ui, |ui| {
                                for (i, &(_, id, name)) in world::DEFAULT_BIOMES.iter().enumerate()
                                {
                                    ui.selectable_value(
                                        &mut form.biome,
                                        i,
                                        format!("{name} ({id})"),
                                    );
                                }
                            });
                        ui.end_row();
                    });
                if let Some(e) = &form.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(e).color(RED));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(RichText::new("Create world").strong()))
                        .clicked()
                    {
                        create = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            },
        );
        if closed {
            cancel = true;
        }
        if cancel {
            self.new_dialog = None;
        }
        if create {
            let form = self.new_dialog.take().unwrap();
            let w = form.width.clamp(16, 4096);
            let h = form.height.clamp(16, 4096);
            if (w as u64) * (h as u64) > 4096 * 4096 {
                self.new_dialog = Some(NewWorldForm {
                    error: Some("That world would be larger than 4096 × 4096 blocks.".into()),
                    ..form
                });
                return;
            }
            let mut id: String = form
                .name
                .trim()
                .to_lowercase()
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            while id.contains("__") {
                id = id.replace("__", "_");
            }
            let id = id.trim_matches('_').to_string();
            let id = if id.is_empty() {
                "my_world".to_string()
            } else {
                id
            };
            let title = form.title.trim().to_string();
            let world = WorldMap::new_flat(
                &id,
                &title,
                w,
                h,
                form.base.clamp(1, 250),
                form.material.min(9) as u8,
                form.biome.min(world::DEFAULT_BIOMES.len() - 1) as u8,
            );
            self.editor_set_world(world, None, ctx);
            if let Some(ed) = self.editor.as_mut() {
                ed.dirty = true;
                ed.radius = ((w.min(h) as f32) / 24.0).clamp(4.0, 48.0);
                ed.status = Some((
                    format!("Created {id} ({w} × {h}). Paint with the tools on the left, then Export world."),
                    false,
                ));
            }
        }
    }
}

// ---------------------------------------------------------------------------
// ---------------------------------------------------------------------------
// Top bar: global operations and layers
// ---------------------------------------------------------------------------

/// Picker labels for terrain materials (index = the u8 code stored per block).
const TERRAIN_NAMES: [&str; 10] = [
    "Grass", "Podzol", "Sand", "Stone", "Gravel", "Dirt", "Moss", "Mud", "Snow", "Mycelium",
];

/// Draw a dialog in its own OS window (an immediate egui viewport) so it can be moved and
/// resized freely next to the main editor. Returns `true` when the window's close button was
/// pressed this frame.
///
/// The window is created hidden and only shown after its first frame has been painted. eframe
/// does this for the root window itself, but not for immediate viewports: without it a dialog
/// appears as a blank white rectangle for a frame before its content is drawn.
pub fn dialog_viewport(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    size: [f32; 2],
    min_size: [f32; 2],
    body: impl FnOnce(&mut egui::Ui, &egui::Context),
) -> bool {
    let mut closed = false;
    let mut body = Some(body);
    let builder = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(size)
        .with_min_inner_size(min_size)
        .with_visible(false);
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(id),
        builder,
        |ctx, _class| {
            if ctx.input(|i| i.viewport().close_requested()) {
                closed = true;
                return;
            }
            let first_frame = ctx.cumulative_pass_nr() == 0;
            if let Some(body) = body.take() {
                egui::CentralPanel::default().show(ctx, |ui| {
                    body(ui, ctx);
                });
            }
            if first_frame {
                // Handled after the frame is painted and swapped, so the window never shows
                // an unpainted surface.
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                // The OS window exists by the next root frame; square its corners then.
                crate::request_square_windows();
            }
        },
    );
    closed
}

/// Quick-action bar pinned above the editor: resize, cut/crop, smooth/global ops and layers.
pub fn top_bar_ui(ui: &mut egui::Ui, ed: &mut Editor) {
    ui.horizontal(|ui| {
        let undo_tip = ed
            .undo_label()
            .map(|l| format!("Undo: {l} (Ctrl+Z)"))
            .unwrap_or_else(|| "Nothing to undo (Ctrl+Z)".into());
        if ui
            .add_enabled(ed.can_undo(), egui::Button::new("Undo"))
            .on_hover_text(undo_tip)
            .clicked()
        {
            ed.undo();
        }
        let redo_tip = ed
            .redo_label()
            .map(|l| format!("Redo: {l} (Ctrl+Y)"))
            .unwrap_or_else(|| "Nothing to redo (Ctrl+Y)".into());
        if ui
            .add_enabled(ed.can_redo(), egui::Button::new("Redo"))
            .on_hover_text(redo_tip)
            .clicked()
        {
            ed.redo();
        }
        let hist_count = ed.undo_len();
        let hist_label = if hist_count > 0 {
            format!("History ({hist_count})")
        } else {
            "History".to_string()
        };
        if ui
            .selectable_label(ed.show_history, hist_label)
            .on_hover_text("Show or hide the action history panel")
            .clicked()
        {
            ed.show_history = !ed.show_history;
        }
        ui.separator();
        ui.label(
            RichText::new("MAP")
                .strong()
                .size(12.0)
                .color(Color32::from_rgb(150, 178, 225)),
        );
        ui.separator();
        if ui
            .button("Resize…")
            .on_hover_text("Change the map size; new rows and columns are stretched, tiled or filled")
            .clicked()
        {
            ed.dlg_resize = Some(ResizeDialog::new(ed));
            ed.dlg_offset = (0, 0);
        }
        if ui
            .button("Cut / Crop…")
            .on_hover_text("Remove a rectangle or whole chunks: close the gap, fill it flat, or crop to it")
            .clicked()
        {
            ed.dlg_cut = Some(CutDialog::new(ed));
        }
        if ui
            .button("Smooth…")
            .on_hover_text("Smooth the terrain or run a global height operation")
            .clicked()
        {
            ed.dlg_smooth = Some(SmoothDialog::new());
        }
        ui.menu_button("Global ops", |ui| {
            if ui
                .button("Resize…")
                .on_hover_text(
                    "Change the map size (new rows and columns are stretched, tiled or \
                     filled), optionally cutting whole chunks first; one undo step",
                )
                .clicked()
            {
                ed.dlg_resize = Some(ResizeDialog::new(ed));
                ed.dlg_offset = (0, 0);
                ui.close_menu();
            }
            if ui
                .button("Cut / Crop…")
                .on_hover_text(
                    "Pick whole 16 × 16 chunks on the grid (click or drag, invert) and close \
                     the gap, fill them flat or crop the map to them",
                )
                .clicked()
            {
                ed.dlg_cut = Some(CutDialog::new(ed));
                ui.close_menu();
            }
            ui.separator();
            for op in [
                GlobalOp::Sharpen,
                GlobalOp::Terrace,
                GlobalOp::Noise,
                GlobalOp::Erode,
                GlobalOp::Smooth,
            ] {
                if ui.button(op.label()).on_hover_text(op.hint()).clicked() {
                    let mut d = SmoothDialog::new();
                    d.op = op;
                    d.amount = SmoothDialog::default_amount(op);
                    ed.dlg_smooth = Some(d);
                    ui.close_menu();
                }
            }
            ui.separator();
            if ui
                .button("River conversion…")
                .on_hover_text(
                    "Carve rivers, streams and lakes from hydrology datasets \
                     (NHDPlus HR, HydroRIVERS, OpenStreetMap, MERIT Hydro…) or derived from \
                     the terrain, with a live preview; applied as one undo step",
                )
                .clicked()
            {
                ed.dlg_river = Some(crate::river::RiverDialog::new(ui.ctx(), &ed.saved_dir));
                ui.close_menu();
            }
            if ui
                .button("Resample map…")
                .on_hover_text("Scale the whole map up or down (heights blend, materials and biomes use nearest)")
                .clicked()
            {
                ed.dlg_scale = Some(ScaleDialog::new(ed));
                ui.close_menu();
            }
        });
        ui.separator();
        let layer_count = ed.layers.len();
        let layer_label = if layer_count > 0 {
            format!("Layers ({layer_count})")
        } else {
            "Layers".to_string()
        };
        let open = ed.show_layers;
        if ui
            .selectable_label(open, layer_label)
            .on_hover_text("Show or hide the non-destructive layers panel")
            .clicked()
        {
            ed.show_layers = !open;
        }
        ui.menu_button("Layer actions", |ui| {
            if ui
                .button("New layer")
                .on_hover_text("Add a layer above the active one; the base map is kept as it is now")
                .clicked()
            {
                ed.push_undo_labeled("New layer");
                ed.add_layer_at_base();
                ui.close_menu();
            }
            if ui
                .add_enabled(layer_count > 0, egui::Button::new("Duplicate active"))
                .clicked()
            {
                ed.layer_act(LayerPanelAct::Duplicate(ed.layers.active));
                ui.close_menu();
            }
            if ui
                .add_enabled(layer_count > 0, egui::Button::new("Merge visible into the map"))
                .on_hover_text("Bake every visible layer into the base map; hidden layers stay live")
                .clicked()
            {
                ed.layer_act(LayerPanelAct::MergeAll);
                ui.close_menu();
            }
            if ui
                .add_enabled(layer_count > 0, egui::Button::new("Remove all layers"))
                .on_hover_text("Throw away every layer; the base map stays unchanged")
                .clicked()
            {
                ed.layer_act(LayerPanelAct::RemoveAll);
                ui.close_menu();
            }
        });
        ui.separator();
        ui.label(
            RichText::new(format!("{} × {} blocks", ed.world.width, ed.world.height))
                .color(MUTED)
                .small(),
        );
        if ed.layers_shown() {
            ui.label(
                RichText::new(format!("· previewing {} layer(s)", ed.layers.len()))
                    .color(Color32::from_rgb(230, 200, 120))
                    .small(),
            )
            .on_hover_text("The viewports show the base map with the visible layers composited on top");
        }
    });
}

impl Editor {
    /// All global-operation dialogs and the layers panel, drawn as floating windows.
    pub fn ui_global_ops(&mut self, ctx: &egui::Context) {
        self.ui_resize_dialog(ctx);
        self.ui_cut_dialog(ctx);
        self.ui_smooth_dialog(ctx);
        self.ui_scale_dialog(ctx);
        self.ui_river_dialog(ctx);
        self.ui_layers_panel(ctx);
        self.ui_history_panel(ctx);
    }

    fn ui_history_panel(&mut self, ctx: &egui::Context) {
        if !self.show_history {
            return;
        }
        let mut jump_to: Option<usize> = None;
        let mut do_undo = false;
        let mut do_redo = false;
        let mut do_clear = false;
        let closed = dialog_viewport(
            ctx,
            "merna_history_panel",
            "Action history",
            [280.0, 340.0],
            [220.0, 200.0],
            |ui, _ctx| {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.can_undo(), egui::Button::new("Undo"))
                        .clicked()
                    {
                        do_undo = true;
                    }
                    if ui
                        .add_enabled(self.can_redo(), egui::Button::new("Redo"))
                        .clicked()
                    {
                        do_redo = true;
                    }
                    if ui
                        .add_enabled(
                            !self.undo.is_empty() || !self.redo.is_empty(),
                            egui::Button::new("Clear"),
                        )
                        .clicked()
                    {
                        do_clear = true;
                    }
                });
                ui.separator();
                let current = self.undo.len();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if ui.selectable_label(current == 0, "Initial state").clicked() {
                            jump_to = Some(0);
                        }
                        for (idx, snap) in self.undo.iter().enumerate() {
                            let step = idx + 1;
                            let label = format!("{step}. {}", snap.label);
                            if ui.selectable_label(current == step, label).clicked() {
                                jump_to = Some(step);
                            }
                        }
                        for (r_idx, snap) in self.redo.iter().rev().enumerate() {
                            let step = current + r_idx + 1;
                            let text = RichText::new(format!("{step}. {} (undone)", snap.label))
                                .color(MUTED);
                            if ui.selectable_label(false, text).clicked() {
                                jump_to = Some(step);
                            }
                        }
                    });
            },
        );
        if closed {
            self.show_history = false;
        }
        if do_clear {
            self.undo.clear();
            self.redo.clear();
        } else if do_undo {
            self.undo();
        } else if do_redo {
            self.redo();
        } else if let Some(target) = jump_to {
            self.jump_to_history(target);
        }
    }

    /// River conversion dialog: draw it, feed the worker with the whole-map
    /// preview or a full-resolution Apply, and hand finished Apply deltas to
    /// [`Editor::op_river_apply`].
    pub fn ui_river_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = self.dlg_river.as_mut() else {
            return;
        };
        let view = crate::river::RiverView::of(&self.world, &self.saved_dir);
        let mut pending = None;
        crate::river::draw(ctx, d, &view, &mut pending);
        let close = d.close_requested;
        let need_job = d.need_job;
        let apply_requested = d.apply_requested;
        // Send queued jobs with the map the global operations edit (the base map
        // when layers are shown).
        {
            let target: &WorldMap = match &self.base {
                Some(b) => b.as_ref(),
                None => &self.world,
            };
            if apply_requested {
                d.apply_requested = false;
                if !matches!(d.busy, Some((crate::river::BusyKind::Apply, _))) {
                    d.send_apply(target, &view);
                }
            } else if need_job {
                d.need_job = false;
                d.send_preview(target, &view);
            }
        }
        if let Some(deltas) = pending {
            self.op_river_apply(&deltas);
        }
        if close {
            let d = self.dlg_river.take();
            if let Some(d) = d {
                d.save_config(&self.saved_dir);
            }
        }
    }

    /// Apply river-conversion deltas to the map (the base map under the visible
    /// layers, like the other global operations). One undo step per dialog
    /// session: the first Apply snapshots the map, later Applies restore the
    /// cells earlier Applies touched before stamping again.
    pub fn op_river_apply(&mut self, deltas: &merna_build::rivers::RiverDeltas) {
        let taken = self.dlg_river.as_mut().and_then(|d| d.applied.take());
        let first = taken.is_none();
        if first {
            self.push_undo();
            self.end_stroke();
        }
        let mut session = taken.unwrap_or_else(crate::river::AppliedSession::new);
        {
            let target: &mut WorldMap = match self.base.as_deref_mut() {
                Some(b) => b,
                None => &mut self.world,
            };
            session.apply(target, deltas);
        }
        if let Some(d) = self.dlg_river.as_mut() {
            d.applied = Some(session);
        }
        if self.base.is_some() {
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.mark_dirty();
        let s = &deltas.stats;
        self.status = Some((
            format!(
                "Rivers applied: {} water, {} dry stream bed, {} bank, {} ramp cells \
                 ({}{} — one undo step).",
                s.water_cells,
                s.stream_bed_cells,
                s.bank_cells,
                s.ramp_cells,
                if self.base.is_some() {
                    "base map under the layers"
                } else {
                    "map"
                },
                if first {
                    ", first Apply this session"
                } else {
                    ""
                },
            ),
            false,
        ));
    }

    /// Create a new layer above the active one and make it active.
    pub fn add_layer_at_base(&mut self) {
        if self.layers.is_empty() && self.base.is_none() {
            let mut base = self.world.clone();
            base.layers = None;
            self.base = Some(Box::new(base));
        }
        let at = if self.layers.is_empty() {
            0
        } else {
            (self.layers.active + 1).min(self.layers.len())
        };
        self.layers.add_layer(None);
        // add_layer appends; move it right above the active layer so it paints in view.
        let last = self.layers.len() - 1;
        if at < last {
            self.layers.move_layer(last, at);
            self.layers.active = at;
        }
        self.refresh_layers();
        self.sync_stack_carried();
        self.show_layers = true;
        self.mark_dirty();
        self.dirty = true;
    }

    /// Resize dialog: a real separate OS window (immediate viewport) so it can be moved and
    /// resized freely next to the main editor.
    fn ui_resize_dialog(&mut self, ctx: &egui::Context) {
        if self.dlg_resize.is_none() {
            return;
        }
        let closed = dialog_viewport(
            ctx,
            "merna_resize_dialog",
            "Resize map",
            [660.0, 800.0],
            [520.0, 460.0],
            |ui, ctx| self.resize_dialog_body(ui, ctx),
        );
        if closed {
            self.dlg_resize = None;
        }
    }

    fn resize_dialog_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(d) = self.dlg_resize.as_ref() else {
            return;
        };
        let (ow, oh) = (self.world.width, self.world.height);
        let (min_y, max_y) = (self.world.min_y(), self.world.max_y());
        let mut dlg = ResizeDialog {
            width: d.width,
            height: d.height,
            fill: d.fill,
            fill_height: d.fill_height,
            sel: d.sel.clone(),
            cut_mode: d.cut_mode,
            cut_fill_height: d.cut_fill_height,
            grid: d.grid.clone(),
            terrain: d.terrain.clone(),
            error: d.error.clone(),
        };
        if dlg.terrain.is_none() {
            dlg.terrain = Some(chunkgrid::terrain_texture(
                ctx,
                &self.world,
                "resize_dialog_terrain",
            ));
        }
        let mut apply = false;
        let mut cancel = false;
        let mut make_scale = false;

        ui.label(
            RichText::new(format!(
                "Current size: {ow} × {oh} blocks ({} × {} chunks). The old map keeps its top-left corner where the offset puts it. Resizing is one undo step and carries layers along.",
                ow.div_ceil(16),
                oh.div_ceil(16)
            ))
            .color(MUTED)
            .small(),
        );
        ui.add_space(4.0);
        ui.label(RichText::new("Cut chunks before resizing (optional)").strong());
        ui.label(
            RichText::new(
                "Pick whole 16 × 16 chunks of the current map to cut out first; the resize below then applies to what remains. Click toggles a chunk, drag selects a bounding box (Shift adds, Ctrl removes); wheel zooms, right-drag pans.",
            )
            .color(MUTED)
            .small(),
        );
        ui.add_space(2.0);
        if chunkgrid::grid_ui(
            ui,
            "resize_cut_grid",
            &mut dlg.grid,
            &mut dlg.sel,
            ow,
            oh,
            dlg.terrain.as_ref(),
        ) {
            dlg.error = None;
        }
        ui.add_space(4.0);

        let btn_h = 40.0;
        let rest_h = (ui.available_height() - btn_h).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("resize_dialog_scroll")
            .max_height(rest_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !dlg.sel.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Cut action").color(MUTED));
                        let rect_ok = dlg.sel.as_rect().is_some();
                        for (mode, tip) in [
                            (
                                ops::CutMode::FillHole,
                                "Remove the selected chunks and leave flat ground (cut fill height); the map keeps its size before the resize",
                            ),
                            (
                                ops::CutMode::CloseGap,
                                "Remove the selected chunks and slide the rest together; only for a single rectangle of chunks",
                            ),
                            (
                                ops::CutMode::Crop,
                                "Keep only the chunk bounding box of the selection; unselected chunks inside it are flattened to flat ground",
                            ),
                        ] {
                            let enabled = mode != ops::CutMode::CloseGap || rect_ok;
                            ui.add_enabled_ui(enabled, |ui| {
                                ui.selectable_value(&mut dlg.cut_mode, mode, mode.label())
                            })
                            .inner
                            .on_hover_text(tip)
                            .on_disabled_hover_text(
                                "Close gap needs a single rectangular block of chunks — select a rectangle, or pick Fill hole / Crop",
                            );
                        }
                    });
                    ui.label(RichText::new(dlg.cut_mode.hint()).color(MUTED).small());
                    if dlg.cut_mode != ops::CutMode::CloseGap {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Cut fill height").color(MUTED));
                            ui.add(
                                egui::DragValue::new(&mut dlg.cut_fill_height)
                                    .range(min_y..=max_y)
                                    .speed(1)
                                    .suffix(" Y"),
                            )
                            .on_hover_text("Height of the flat ground left where chunks are removed");
                        });
                    }
                    match ops::cut_chunks_size(ow, oh, &dlg.sel, dlg.cut_mode) {
                        Ok((cw, ch)) => {
                            ui.label(
                                RichText::new(format!(
                                    "Cutting {} chunk(s) leaves {cw} × {ch} blocks; the resize then makes it {} × {} blocks.",
                                    dlg.sel.count(),
                                    dlg.width,
                                    dlg.height
                                ))
                                .small()
                                .color(MUTED),
                            );
                        }
                        Err(e) => {
                            ui.label(RichText::new(e).color(RED).small());
                        }
                    }
                }
                ui.add_space(6.0);
                ui.separator();
                ui.label(RichText::new("Resize").strong());
                egui::Grid::new("resize_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Width").color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut dlg.width)
                                .range(1..=ops::MAX_SIDE)
                                .speed(8)
                                .suffix(" blocks"),
                        );
                        ui.end_row();
                        ui.label(RichText::new("Height").color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut dlg.height)
                                .range(1..=ops::MAX_SIDE)
                                .speed(8)
                                .suffix(" blocks"),
                        );
                        ui.end_row();
                        ui.label(RichText::new("New area").color(MUTED));
                        ui.horizontal(|ui| {
                            for (mode, tip) in [
                                (FillMode::Clamp, "Stretch the edge column/row into the new area (pads the map)"),
                                (FillMode::Tile, "Repeat the old map into the new area"),
                                (FillMode::Constant, "Fill the new area with the chosen height, material and biome"),
                            ] {
                                ui.selectable_value(&mut dlg.fill, mode, mode.label())
                                    .on_hover_text(tip);
                            }
                        });
                        ui.end_row();
                        ui.label(RichText::new("Old map at").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.label("X");
                            ui.add(egui::DragValue::new(&mut self.dlg_offset.0).speed(1));
                            ui.label("Z");
                            ui.add(egui::DragValue::new(&mut self.dlg_offset.1).speed(1));
                            if ui
                                .small_button("Centre")
                                .on_hover_text("Centre the old map in the new canvas")
                                .clicked()
                            {
                                self.dlg_offset = (
                                    ((dlg.width as f64 - ow as f64) / 2.0).round() as i32,
                                    ((dlg.height as f64 - oh as f64) / 2.0).round() as i32,
                                );
                            }
                            if ui
                                .small_button("Corner")
                                .on_hover_text("Put the old map back in the top-left corner")
                                .clicked()
                            {
                                self.dlg_offset = (0, 0);
                            }
                        });
                        ui.end_row();
                        if dlg.fill == FillMode::Constant {
                            ui.label(RichText::new("Fill height").color(MUTED));
                            ui.add(
                                egui::DragValue::new(&mut dlg.fill_height)
                                    .range(min_y..=max_y)
                                    .speed(1)
                                    .suffix(" Y"),
                            );
                            ui.end_row();
                            ui.label(RichText::new("Fill material").color(MUTED));
                            egui::ComboBox::from_id_salt("resize_fill_mat")
                                .width(200.0)
                                .selected_text(
                                    TERRAIN_NAMES[usize::from(self.dlg_fill_material.min(9))],
                                )
                                .show_ui(ui, |ui| {
                                    for (i, name) in TERRAIN_NAMES.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut self.dlg_fill_material,
                                            i as u8,
                                            *name,
                                        );
                                    }
                                });
                            ui.end_row();
                            ui.label(RichText::new("Fill biome").color(MUTED));
                            egui::ComboBox::from_id_salt("resize_fill_biome")
                                .width(200.0)
                                .selected_text(
                                    self.world
                                        .biomes
                                        .get(usize::from(self.dlg_fill_biome))
                                        .map(|b| b.name.clone())
                                        .unwrap_or_else(|| "-".into()),
                                )
                                .show_ui(ui, |ui| {
                                    for (i, b) in self.world.biomes.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut self.dlg_fill_biome,
                                            i as u8,
                                            &b.name,
                                        );
                                    }
                                });
                            ui.end_row();
                        }
                    });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "New size: {} × {} blocks = {} chunks. Memory: about {:.0} MB.",
                        dlg.width,
                        dlg.height,
                        (dlg.width as u64).div_ceil(16) * (dlg.height as u64).div_ceil(16),
                        dlg.width as f64 * dlg.height as f64 * 10.0 / 1_048_576.0
                    ))
                    .small()
                    .color(MUTED),
                );
                if let Some(err) = &dlg.error {
                    ui.label(RichText::new(err).color(RED).small());
                }
            });
        ui.add_space(4.0);
        ui.separator();
        let spec = ResizeSpec {
            width: dlg.width,
            height: dlg.height,
            offset_x: self.dlg_offset.0,
            offset_z: self.dlg_offset.1,
            fill: dlg.fill,
            fill_height: dlg.fill_height,
            fill_material: self.dlg_fill_material.min(9),
            fill_biome: self.dlg_fill_biome,
        };
        let valid = ops::validate_resize(&spec);
        if let Some(err) = valid.as_ref().err() {
            ui.label(RichText::new(err.as_str()).color(RED).small());
        }
        let cut_ok =
            dlg.sel.is_empty() || ops::cut_chunks_size(ow, oh, &dlg.sel, dlg.cut_mode).is_ok();
        let same = dlg.width == ow && dlg.height == oh && self.dlg_offset == (0, 0);
        let can_apply = valid.is_ok() && cut_ok && (!same || !dlg.sel.is_empty());
        ui.horizontal(|ui| {
            let label = if dlg.sel.is_empty() {
                "Apply resize".to_string()
            } else {
                format!("Cut {} chunk(s) + resize", dlg.sel.count())
            };
            if ui
                .add_enabled(can_apply, egui::Button::new(RichText::new(label).strong()))
                .clicked()
            {
                apply = true;
            }
            if ui
                .button("Resample instead…")
                .on_hover_text("Scale the contents with the canvas instead of copying/filling (bilinear heights, nearest materials); any selected chunks are ignored")
                .clicked()
            {
                make_scale = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
        if make_scale {
            let mut sd = ScaleDialog::new(self);
            sd.width = dlg.width;
            sd.height = dlg.height;
            self.dlg_scale = Some(sd);
            self.dlg_resize = None;
            return;
        }
        if cancel {
            self.dlg_resize = None;
            return;
        }
        if apply {
            let spec = ResizeSpec {
                width: dlg.width,
                height: dlg.height,
                offset_x: self.dlg_offset.0,
                offset_z: self.dlg_offset.1,
                fill: dlg.fill,
                fill_height: dlg.fill_height,
                fill_material: self.dlg_fill_material.min(9),
                fill_biome: self.dlg_fill_biome,
            };
            let res = if dlg.sel.is_empty() {
                self.op_resize(&spec)
            } else {
                self.op_cut_and_resize(&dlg.sel, dlg.cut_mode, dlg.cut_fill_height, &spec)
            };
            match res {
                Ok(()) => self.dlg_resize = None,
                Err(e) => {
                    dlg.error = Some(e);
                    self.dlg_resize = Some(dlg);
                }
            }
        } else {
            self.dlg_resize = Some(dlg);
        }
    }

    /// Cut / Crop dialog: a real separate OS window (immediate viewport) with the chunk grid.
    fn ui_cut_dialog(&mut self, ctx: &egui::Context) {
        if self.dlg_cut.is_none() {
            return;
        }
        let closed = dialog_viewport(
            ctx,
            "merna_cut_dialog",
            "Cut / Crop map",
            [680.0, 780.0],
            [520.0, 460.0],
            |ui, ctx| self.cut_dialog_body(ui, ctx),
        );
        if closed {
            self.dlg_cut = None;
        }
    }

    fn cut_dialog_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(d) = self.dlg_cut.as_ref() else {
            return;
        };
        let (ow, oh) = (self.world.width, self.world.height);
        let (min_y, max_y) = (self.world.min_y(), self.world.max_y());
        let mut dlg = CutDialog {
            sel: d.sel.clone(),
            x0: d.x0,
            z0: d.z0,
            x1: d.x1,
            z1: d.z1,
            mode: d.mode,
            fill_height: d.fill_height,
            grid: d.grid.clone(),
            terrain: d.terrain.clone(),
            error: d.error.clone(),
        };
        if dlg.terrain.is_none() {
            dlg.terrain = Some(chunkgrid::terrain_texture(
                ctx,
                &self.world,
                "cut_dialog_terrain",
            ));
        }
        let mut apply = false;
        let mut cancel = false;

        ui.label(
            RichText::new(format!(
                "Map: {ow} × {oh} blocks ({} × {} chunks). Every selection is whole 16 × 16 chunks; coordinates are blocks from the top-left, x to the right and z down.",
                ow.div_ceil(16),
                oh.div_ceil(16)
            ))
            .color(MUTED)
            .small(),
        );
        ui.add_space(4.0);
        if chunkgrid::grid_ui(
            ui,
            "cut_chunk_grid",
            &mut dlg.grid,
            &mut dlg.sel,
            ow,
            oh,
            dlg.terrain.as_ref(),
        ) {
            dlg.error = None;
            let b = dlg
                .sel
                .block_bbox(ow, oh)
                .unwrap_or(ops::Rect::new(0, 0, 0, 0));
            dlg.x0 = b.x0;
            dlg.z0 = b.z0;
            dlg.x1 = b.x1;
            dlg.z1 = b.z1;
        }
        ui.add_space(4.0);

        let btn_h = 40.0;
        let rest_h = (ui.available_height() - btn_h).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("cut_dialog_scroll")
            .max_height(rest_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // Typed bounds: the chunks touched by the block rectangle are selected
                // (snapped outward to whole chunks, matching the grid).
                let mut bounds_edited = false;
                egui::Grid::new("cut_bounds_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("From X / Z").color(MUTED));
                        ui.horizontal(|ui| {
                            let a = ui
                                .add(egui::DragValue::new(&mut dlg.x0).range(0..=ow).speed(8));
                            ui.label("×");
                            let b = ui
                                .add(egui::DragValue::new(&mut dlg.z0).range(0..=oh).speed(8));
                            bounds_edited |= a.changed() || b.changed();
                        });
                        ui.end_row();
                        ui.label(RichText::new("To X / Z").color(MUTED));
                        ui.horizontal(|ui| {
                            let a = ui
                                .add(egui::DragValue::new(&mut dlg.x1).range(0..=ow).speed(8));
                            ui.label("×");
                            let b = ui
                                .add(egui::DragValue::new(&mut dlg.z1).range(0..=oh).speed(8));
                            bounds_edited |= a.changed() || b.changed();
                        });
                        ui.end_row();
                    });
                if bounds_edited {
                    let r = ops::Rect::new(
                        dlg.x0.min(dlg.x1),
                        dlg.z0.min(dlg.z1),
                        dlg.x0.max(dlg.x1),
                        dlg.z0.max(dlg.z1),
                    );
                    dlg.sel.set_block_rect(ow, oh, r);
                    let b = dlg
                        .sel
                        .block_bbox(ow, oh)
                        .unwrap_or(ops::Rect::new(0, 0, 0, 0));
                    dlg.x0 = b.x0;
                    dlg.z0 = b.z0;
                    dlg.x1 = b.x1;
                    dlg.z1 = b.z1;
                    dlg.error = None;
                }
                ui.add_space(4.0);
                ui.label(RichText::new("Action").color(MUTED));
                ui.horizontal(|ui| {
                    let rect_ok = dlg.sel.as_rect().is_some();
                    for (mode, tip) in [
                        (
                            ops::CutMode::Crop,
                            "Keep only the chunk box around the selection; unselected chunks inside it are flattened to flat ground",
                        ),
                        (
                            ops::CutMode::CloseGap,
                            "Remove the selection and slide the rest together so no gap remains; only for a single rectangle of chunks",
                        ),
                        (
                            ops::CutMode::FillHole,
                            "Keep the map size and flatten the selection to the fill height",
                        ),
                    ] {
                        let enabled = mode != ops::CutMode::CloseGap || rect_ok;
                        ui.add_enabled_ui(enabled, |ui| {
                            ui.selectable_value(&mut dlg.mode, mode, mode.label())
                        })
                        .inner
                        .on_hover_text(tip)
                        .on_disabled_hover_text(
                            "Close gap needs a single rectangular block of chunks — select a rectangle, or pick Crop / Fill hole",
                        );
                    }
                });
                ui.label(RichText::new(dlg.mode.hint()).color(MUTED).small());
                if dlg.mode != ops::CutMode::CloseGap {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Fill height").color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut dlg.fill_height)
                                .range(min_y..=max_y)
                                .speed(1)
                                .suffix(" Y"),
                        )
                        .on_hover_text("Height of the flat ground left where chunks are removed");
                    });
                }
                ui.add_space(4.0);
                let summary = match (dlg.sel.chunk_bbox(), dlg.sel.block_bbox(ow, oh)) {
                    (Some(_), Some(bb)) => format!(
                        "Selection: {} of {} chunks ({}, {} × {} blocks at x {}..{}, z {}..{}).",
                        dlg.sel.count(),
                        dlg.sel.total(),
                        if dlg.sel.as_rect().is_some() {
                            "one rectangle"
                        } else {
                            "free shape"
                        },
                        bb.width(),
                        bb.height(),
                        bb.x0,
                        bb.x1,
                        bb.z0,
                        bb.z1
                    ),
                    _ => "Selection: empty — click or drag on the grid to pick chunks."
                        .to_string(),
                };
                ui.label(RichText::new(summary).small().color(MUTED));
                match ops::cut_chunks_size(ow, oh, &dlg.sel, dlg.mode) {
                    Ok((rw, rh)) => {
                        ui.label(
                            RichText::new(format!("Resulting map: {rw} × {rh} blocks."))
                                .small()
                                .color(GREEN),
                        );
                    }
                    Err(e) => {
                        ui.label(RichText::new(e).color(RED).small());
                    }
                }
                if let Some(err) = &dlg.error {
                    ui.label(RichText::new(err).color(RED).small());
                }
            });
        ui.add_space(4.0);
        ui.separator();
        let can_apply = ops::cut_chunks_size(ow, oh, &dlg.sel, dlg.mode).is_ok();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    can_apply,
                    egui::Button::new(RichText::new("Apply").strong()),
                )
                .clicked()
            {
                apply = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
        if cancel {
            self.dlg_cut = None;
            return;
        }
        if apply {
            match self.op_cut_chunks(&dlg.sel, dlg.mode, dlg.fill_height) {
                Ok(()) => self.dlg_cut = None,
                Err(e) => {
                    dlg.error = Some(e);
                    self.dlg_cut = Some(dlg);
                }
            }
        } else {
            self.dlg_cut = Some(dlg);
        }
    }

    fn ui_smooth_dialog(&mut self, ctx: &egui::Context) {
        if self.dlg_smooth.is_none() {
            return;
        }
        let closed = dialog_viewport(
            ctx,
            "merna_smooth_dialog",
            "Smooth / global operations",
            [520.0, 320.0],
            [420.0, 240.0],
            |ui, _ctx| self.smooth_dialog_body(ui),
        );
        if closed {
            self.dlg_smooth = None;
        }
    }

    fn smooth_dialog_body(&mut self, ui: &mut egui::Ui) {
        let Some(d) = self.dlg_smooth.as_ref() else {
            return;
        };
        let mut dlg = SmoothDialog {
            op: d.op,
            amount: d.amount,
            seed: d.seed,
            error: d.error.clone(),
        };
        let mut apply = false;
        let mut cancel = false;
        ui.set_min_width(440.0);
        ui.label(
                    RichText::new("Whole-map height operations, applied in one undo step. With layers, the operation edits the base map under the layers.")
                        .color(MUTED)
                        .small(),
                );
        ui.add_space(6.0);
        egui::Grid::new("smooth_grid")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Operation").color(MUTED));
                egui::ComboBox::from_id_salt("smooth_op")
                    .width(250.0)
                    .selected_text(dlg.op.label())
                    .show_ui(ui, |ui| {
                        for op in [
                            GlobalOp::Smooth,
                            GlobalOp::Sharpen,
                            GlobalOp::Terrace,
                            GlobalOp::Noise,
                            GlobalOp::Erode,
                        ] {
                            if ui
                                .selectable_value(&mut dlg.op, op, op.label())
                                .on_hover_text(op.hint())
                                .changed()
                            {
                                dlg.amount = SmoothDialog::default_amount(op);
                            }
                        }
                    });
                ui.end_row();
                ui.label(RichText::new("Amount").color(MUTED));
                match dlg.op {
                    GlobalOp::Smooth => {
                        ui.add(
                            egui::Slider::new(&mut dlg.amount, 1.0..=16.0)
                                .integer()
                                .suffix(" passes"),
                        );
                    }
                    GlobalOp::Sharpen => {
                        ui.add(
                            egui::Slider::new(&mut dlg.amount, 0.0..=2.0).suffix(" × high-pass"),
                        );
                    }
                    GlobalOp::Terrace => {
                        ui.add(
                            egui::Slider::new(&mut dlg.amount, 1.0..=32.0).suffix(" blocks/step"),
                        );
                    }
                    GlobalOp::Noise => {
                        ui.add(
                            egui::Slider::new(&mut dlg.amount, 0.1..=32.0)
                                .logarithmic(true)
                                .suffix(" blocks"),
                        );
                    }
                    GlobalOp::Erode => {
                        ui.add(egui::Slider::new(&mut dlg.amount, -16.0..=16.0).suffix(" blocks"));
                    }
                }
                ui.end_row();
                if dlg.op == GlobalOp::Noise {
                    ui.label(RichText::new("Seed").color(MUTED));
                    ui.add(egui::DragValue::new(&mut dlg.seed).speed(1));
                    ui.end_row();
                }
            });
        ui.add_space(4.0);
        ui.label(RichText::new(dlg.op.hint()).color(MUTED).small());
        if let Some(err) = &dlg.error {
            ui.label(RichText::new(err).color(RED).small());
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let ok = dlg.amount.is_finite()
                && dlg.amount != 0.0
                && !(dlg.op == GlobalOp::Smooth && dlg.amount < 1.0);
            if ui
                .add_enabled(ok, egui::Button::new(RichText::new("Apply").strong()))
                .clicked()
            {
                apply = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
        if cancel {
            self.dlg_smooth = None;
            return;
        }
        if apply {
            let (op, amount, seed) = (dlg.op, dlg.amount, dlg.seed);
            match self.op_global(op, amount, seed) {
                Ok(()) => self.dlg_smooth = None,
                Err(e) => {
                    dlg.error = Some(e);
                    self.dlg_smooth = Some(dlg);
                }
            }
        } else {
            self.dlg_smooth = Some(dlg);
        }
    }

    fn ui_scale_dialog(&mut self, ctx: &egui::Context) {
        if self.dlg_scale.is_none() {
            return;
        }
        let closed = dialog_viewport(
            ctx,
            "merna_scale_dialog",
            "Resample map",
            [500.0, 360.0],
            [420.0, 260.0],
            |ui, _ctx| self.scale_dialog_body(ui),
        );
        if closed {
            self.dlg_scale = None;
        }
    }

    fn scale_dialog_body(&mut self, ui: &mut egui::Ui) {
        let Some(d) = self.dlg_scale.as_ref() else {
            return;
        };
        let (ow, oh) = (self.world.width, self.world.height);
        let mut dlg = ScaleDialog {
            width: d.width,
            height: d.height,
            error: d.error.clone(),
        };
        let mut apply = false;
        let mut cancel = false;
        ui.set_min_width(420.0);
        ui.label(
                    RichText::new(format!(
                        "Current size: {ow} × {oh} blocks. Resampling keeps the whole map but changes its resolution: heights are blended (bilinear), materials, biomes and water use the nearest block. Layers are baked into the result because layer paint cannot be resampled.",
                    ))
                    .color(MUTED)
                    .small(),
                );
        ui.add_space(6.0);
        egui::Grid::new("scale_grid")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Width").color(MUTED));
                ui.add(
                    egui::DragValue::new(&mut dlg.width)
                        .range(1..=ops::MAX_SIDE)
                        .speed(8)
                        .suffix(" blocks"),
                );
                ui.end_row();
                ui.label(RichText::new("Height").color(MUTED));
                ui.add(
                    egui::DragValue::new(&mut dlg.height)
                        .range(1..=ops::MAX_SIDE)
                        .speed(8)
                        .suffix(" blocks"),
                );
                ui.end_row();
                ui.label(RichText::new("Quick scale").color(MUTED));
                ui.horizontal(|ui| {
                    for factor in [2.0f64, 4.0] {
                        let label = format!("×{}", factor as u32);
                        if ui.button(label).clicked() {
                            dlg.width =
                                ((ow as f64 * factor).round() as u32).clamp(1, ops::MAX_SIDE);
                            dlg.height =
                                ((oh as f64 * factor).round() as u32).clamp(1, ops::MAX_SIDE);
                        }
                    }
                    if ui
                        .button("÷2")
                        .on_hover_text("Halve the map (downscale by 2)")
                        .clicked()
                    {
                        dlg.width = (ow / 2).max(1);
                        dlg.height = (oh / 2).max(1);
                    }
                });
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!(
                "New size: {} × {} blocks. Memory: about {:.0} MB.{}",
                dlg.width,
                dlg.height,
                dlg.width as f64 * dlg.height as f64 * 10.0 / 1_048_576.0,
                if !self.layers.is_empty() {
                    " Layers will be baked."
                } else {
                    ""
                }
            ))
            .small()
            .color(MUTED),
        );
        if let Some(err) = ops::validate_size(dlg.width, dlg.height).err() {
            ui.label(RichText::new(err).color(RED).small());
        }
        if let Some(err) = &dlg.error {
            ui.label(RichText::new(err).color(RED).small());
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let same = dlg.width == ow && dlg.height == oh;
            let valid = ops::validate_size(dlg.width, dlg.height).is_ok();
            if ui
                .add_enabled(
                    valid && !same,
                    egui::Button::new(RichText::new("Apply resample").strong()),
                )
                .clicked()
            {
                apply = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
        if cancel {
            self.dlg_scale = None;
            return;
        }
        if apply {
            match self.op_scale(dlg.width, dlg.height) {
                Ok(()) => self.dlg_scale = None,
                Err(e) => {
                    dlg.error = Some(e);
                    self.dlg_scale = Some(dlg);
                }
            }
        } else {
            self.dlg_scale = Some(dlg);
        }
    }

    /// Apply one layers-panel action (called after the window closure so `self` is free).
    pub fn layer_act(&mut self, act: LayerPanelAct) {
        match act {
            LayerPanelAct::Add => {
                self.push_undo_labeled("Add layer");
                self.add_layer_at_base();
            }
            LayerPanelAct::Activate(i) => {
                if i < self.layers.len() {
                    self.layers.active = i;
                }
            }
            LayerPanelAct::Duplicate(i) => {
                self.push_undo_labeled("Duplicate layer");
                if self.layers.duplicate(i).is_some() {
                    self.refresh_layers();
                    self.sync_stack_carried();
                    self.mark_dirty();
                } else {
                    self.undo.pop();
                }
            }
            LayerPanelAct::Remove(i) => {
                if i < self.layers.len() {
                    self.push_undo_labeled("Remove layer");
                    self.layers.remove(i);
                    self.after_stack_edit();
                }
            }
            LayerPanelAct::MoveUp(i) => {
                if i + 1 < self.layers.len() {
                    self.layers.move_layer(i, i + 1);
                    self.layers.active = i + 1;
                    self.refresh_layers();
                    self.sync_stack_carried();
                    self.mark_dirty();
                }
            }
            LayerPanelAct::MoveDown(i) => {
                if i > 0 {
                    self.layers.move_layer(i, i - 1);
                    self.layers.active = i - 1;
                    self.refresh_layers();
                    self.sync_stack_carried();
                    self.mark_dirty();
                }
            }
            LayerPanelAct::SetVisible(i, on) => {
                self.layers.set_visible(i, on);
                self.layers.bump();
                self.refresh_layers();
                self.mark_dirty();
            }
            LayerPanelAct::SetOpacity(i, v, done) => {
                self.layers.set_opacity(i, v);
                self.layers.bump();
                if done {
                    self.opacity_drag = None;
                }
                self.refresh_layers();
                self.mark_dirty();
            }
            LayerPanelAct::Clear(i) => {
                if i < self.layers.len() {
                    self.push_undo_labeled("Clear layer");
                    self.layers.clear_layer(i);
                    self.refresh_layers();
                    self.sync_stack_carried();
                    self.mark_dirty();
                }
            }
            LayerPanelAct::MergeDown(i) => {
                if i >= self.layers.len() || self.layers.is_empty() {
                    return;
                }
                if i == 0 {
                    self.op_merge_layer(0);
                } else {
                    self.push_undo_labeled("Merge layer down");
                    let mut base = self.base.as_deref().unwrap_or(&self.world).clone();
                    self.layers.merge_down(i, &mut base);
                    self.refresh_layers();
                    self.sync_stack_carried();
                    self.mark_dirty();
                }
            }
            LayerPanelAct::MergeAll => {
                self.op_merge_visible_layers();
            }
            LayerPanelAct::RemoveAll => {
                self.push_undo_labeled("Remove all layers");
                self.layers.clear();
                if let Some(base) = self.base.take() {
                    self.world = *base;
                }
                self.world.layers = None;
                self.layer_rev = self.layer_rev.wrapping_add(1);
                self.mark_dirty();
            }
            LayerPanelAct::Undo => {
                if self.layers.can_undo() {
                    self.op_layer_undo(false);
                } else if self.undo() {
                    self.sync_stack_carried();
                }
            }
            LayerPanelAct::Redo => {
                if self.layers.can_redo() {
                    self.op_layer_undo(true);
                } else if self.redo() {
                    self.sync_stack_carried();
                }
            }
        }
    }

    /// Floating layers panel: reorder, rename, show/hide, change opacity, duplicate, clear, merge.
    fn ui_layers_panel(&mut self, ctx: &egui::Context) {
        if !self.show_layers {
            return;
        }
        let mut pending: Option<LayerPanelAct> = None;
        let mut opacity_now: Option<(usize, f32, bool)> = None;
        let mut rename: Option<(usize, String)> = None;
        let closed = dialog_viewport(
            ctx,
            "merna_layers_panel",
            "Layers",
            [400.0, 560.0],
            [320.0, 260.0],
            |ui, _ctx| {
                ui.set_min_width(360.0);
                ui.horizontal_wrapped(|ui| {
                    if icon_button(
                        ui,
                        &icons::LAYER_ADD,
                        "New layer: paint on a separate, non-destructive layer above the active one",
                        true,
                    ) {
                        pending = Some(LayerPanelAct::Add);
                    }
                    let has = !self.layers.is_empty();
                    if icon_button(ui, &icons::DUPLICATE, "Duplicate the active layer", has) {
                        pending = Some(LayerPanelAct::Duplicate(self.layers.active));
                    }
                    if icon_button(
                        ui,
                        &icons::MERGE_DOWN,
                        "Merge down: bake the active layer into the layer below (or the bottom layer into the base map)",
                        has,
                    ) {
                        pending = Some(LayerPanelAct::MergeDown(self.layers.active));
                    }
                    if icon_button(
                        ui,
                        &icons::MERGE_ALL,
                        "Merge all: bake every visible layer into the base map; hidden layers stay live",
                        has,
                    ) {
                        pending = Some(LayerPanelAct::MergeAll);
                    }
                });
                ui.separator();
                if self.layers.is_empty() {
                    ui.label(
                        RichText::new(
                            "No layers yet. Add one to paint non-destructively: height, material, biome and water strokes go into the active layer. Layers can be hidden, faded with opacity, reordered, duplicated, merged or deleted, while the base map stays untouched.",
                        )
                        .color(MUTED)
                        .small(),
                    );
                    return;
                }
                let len = self.layers.len();
                let mut row_act: Option<LayerPanelAct> = None;
                let mut vis_toggle: Option<(usize, bool)> = None;
                let mut op_change: Option<(usize, f32, bool)> = None;
                let mut rename_edit: Option<(usize, String)> = None;
                // Top layer first, like an image editor.
                for i in (0..len).rev() {
                    let active = self.layers.active == i;
                    let touching = self.layers.layers[i].touched();
                    let vis = self.layers.is_visible(i);
                    let mut op = self.layers.opacity(i);
                    let mut name = self.layers.layers[i].name.clone();
                    egui::Frame::group(ui.style())
                        .fill(if active {
                            Color32::from_rgb(44, 56, 78)
                        } else {
                            Color32::from_rgb(30, 34, 42)
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (eye, eye_alt) = if vis {
                                    (&icons::EYE, "Hide this layer in the viewports")
                                } else {
                                    (&icons::EYE_OFF, "Show this layer in the viewports")
                                };
                                if icon_button(ui, eye, eye_alt, true) {
                                    vis_toggle = Some((i, !vis));
                                }
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut name)
                                        .desired_width(150.0)
                                        .font(egui::TextStyle::Body),
                                );
                                if resp.changed() {
                                    rename_edit = Some((i, name.clone()));
                                }
                                if active {
                                    ui.label(
                                        RichText::new("editing")
                                            .small()
                                            .color(Color32::from_rgb(150, 220, 170)),
                                    );
                                } else if icon_button(
                                    ui,
                                    &icons::CHECK,
                                    "Make this the layer that brush strokes paint into",
                                    true,
                                ) {
                                    row_act = Some(LayerPanelAct::Activate(i));
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Opacity").color(MUTED).small());
                                let started = self.opacity_drag == Some(i);
                                let r = ui.add(
                                    egui::Slider::new(&mut op, 0.0..=1.0)
                                        .show_value(true)
                                        .fixed_decimals(2),
                                );
                                if r.drag_started() {
                                    self.opacity_drag = Some(i);
                                }
                                let done = r.drag_stopped() || r.lost_focus();
                                if r.changed() || (done && self.opacity_drag == Some(i)) {
                                    op_change = Some((i, op, done));
                                }
                                if started && done {
                                    self.opacity_drag = None;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("{touching} blocks painted"))
                                        .small()
                                        .color(MUTED),
                                );
                                if icon_button(
                                    ui,
                                    &icons::ARROW_UP,
                                    "Move layer up (later / on top)",
                                    i + 1 < len,
                                ) {
                                    row_act = Some(LayerPanelAct::MoveUp(i));
                                }
                                if icon_button(
                                    ui,
                                    &icons::ARROW_DOWN,
                                    "Move layer down (earlier / below)",
                                    i > 0,
                                ) {
                                    row_act = Some(LayerPanelAct::MoveDown(i));
                                }
                                if icon_button(
                                    ui,
                                    &icons::BROOM,
                                    "Clear: erase all paint in this layer",
                                    true,
                                ) {
                                    row_act = Some(LayerPanelAct::Clear(i));
                                }
                                if icon_button(ui, &icons::TRASH, "Delete: remove this layer", true)
                                {
                                    row_act = Some(LayerPanelAct::Remove(i));
                                }
                            });
                        });
                    ui.add_space(2.0);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if icon_button(ui, &icons::LEFT_ARROW, "Undo the last layer edit", true) {
                        pending = Some(LayerPanelAct::Undo);
                    }
                    if icon_button(
                        ui,
                        &icons::RIGHT_ARROW,
                        "Redo the last undone layer edit",
                        true,
                    ) {
                        pending = Some(LayerPanelAct::Redo);
                    }
                });
                ui.label(
                    RichText::new("The base map stays untouched until you merge or save. Saving or exporting bakes every layer into the scene.")
                        .color(MUTED)
                        .small(),
                );
                if pending.is_none() {
                    pending = row_act;
                }
                if let Some((i, on)) = vis_toggle {
                    pending = Some(LayerPanelAct::SetVisible(i, on));
                }
                if let Some(v) = op_change {
                    opacity_now = Some(v);
                }
                if let Some(v) = rename_edit {
                    rename = Some(v);
                }
            },
        );
        if closed {
            self.show_layers = false;
        }
        if let Some((i, v, done)) = opacity_now {
            self.layer_act(LayerPanelAct::SetOpacity(i, v, done));
        } else if let Some((i, name)) = rename {
            self.layers.rename(i, &name);
        } else if let Some(act) = pending {
            self.layer_act(act);
        }
    }

    /// After removing/clearing the last layer, drop back to the base map.
    pub fn after_stack_edit(&mut self) {
        if self.layers.is_empty() {
            if let Some(base) = self.base.take() {
                self.world = *base;
            }
            self.layers = LayerStack::new();
            self.world.layers = None;
        } else {
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.mark_dirty();
    }
}

/// What the layers panel asked for this frame (applied after the window closure).
pub enum LayerPanelAct {
    Add,
    Activate(usize),
    Duplicate(usize),
    Remove(usize),
    MoveUp(usize),
    MoveDown(usize),
    SetVisible(usize, bool),
    SetOpacity(usize, f32, bool),
    Clear(usize),
    MergeDown(usize),
    MergeAll,
    RemoveAll,
    Undo,
    Redo,
}

// Side panel widgets
// ---------------------------------------------------------------------------

fn side_title(ui: &mut egui::Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(
        RichText::new(text)
            .strong()
            .size(12.0)
            .color(Color32::from_rgb(150, 178, 225)),
    );
    ui.add_space(2.0);
}

fn editor_world_ui(ui: &mut egui::Ui, ed: &mut Editor, actions: &mut Vec<Act>) {
    side_title(ui, "WORLD");
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("New world…")
            .on_hover_text("Start a new flat world and paint it from scratch")
            .clicked()
        {
            actions.push(Act::NewWorld);
        }
        if ui
            .button("Open…")
            .on_hover_text("Load a scene folder (four PNG maps + meta.js / meta.json)")
            .clicked()
        {
            actions.push(Act::Open);
        }
        if ui
            .button("Save")
            .on_hover_text(
                "Save the scene: height.png, water.png, materials.png, biomes.png and meta.json",
            )
            .clicked()
        {
            actions.push(Act::Save);
        }
        if ui.button("Save as…").clicked() {
            actions.push(Act::SaveAs);
        }
    });
    let w = &ed.world;
    let name = if w.title.is_empty() || w.title.eq_ignore_ascii_case(&w.id) {
        w.id.clone()
    } else {
        format!("{} — {}", w.id, w.title)
    };
    ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
    let chunks = (w.width as u64).div_ceil(16) * (w.height as u64).div_ceil(16);
    ui.label(
        RichText::new(format!(
            "{} × {} blocks · {} chunks",
            w.width, w.height, chunks
        ))
        .small()
        .color(MUTED),
    );
    let mut hmin = f32::MAX;
    let mut hmax = f32::MIN;
    let mut wet = 0usize;
    for i in 0..w.heights.len() {
        let h = w.heights[i];
        hmin = hmin.min(h);
        hmax = hmax.max(h);
        if w.water[i] > h {
            wet += 1;
        }
    }
    let wet_pct = 100.0 * wet as f32 / w.heights.len().max(1) as f32;
    ui.label(
        RichText::new(format!(
            "height {} to {} Y · water on {:.1}% of columns",
            hmin.round() as i32,
            hmax.round() as i32,
            wet_pct
        ))
        .small()
        .color(MUTED),
    );
    ui.add_space(4.0);
    egui::CollapsingHeader::new(RichText::new("Caves").strong())
        .default_open(ed.world.caves.enabled)
        .show(ui, |ui| {
            let mut changed = false;
            {
                let c = &mut ed.world.caves;
                changed |= ui
                    .checkbox(&mut c.enabled, "Carve caves")
                    .on_hover_text("Deterministic 3D noise caves, written below the surface only")
                    .changed();
                egui::ComboBox::from_id_salt("cave_style")
                    .selected_text(c.style.label())
                    .show_ui(ui, |ui| {
                        for style in CaveStyle::ALL {
                            changed |= ui
                                .selectable_value(&mut c.style, style, style.label())
                                .changed();
                        }
                    });
                changed |= ui
                    .add(
                        egui::Slider::new(&mut c.density, 1..=100)
                            .text("density %")
                            .clamping(egui::SliderClamping::Always),
                    )
                    .changed();
                changed |= ui
                    .add(egui::Slider::new(&mut c.min_y, -64..=250).text("bottom Y"))
                    .changed();
                changed |= ui
                    .add(egui::Slider::new(&mut c.max_y, -63..=250).text("top Y"))
                    .changed();
                if c.max_y <= c.min_y {
                    c.max_y = c.min_y + 1;
                }
                let mut lava = c.lava_level != CaveSettings::NO_LAVA;
                if ui
                    .checkbox(&mut lava, "Lava below Y")
                    .on_hover_text("Fill carved caves at or below this Y with lava")
                    .changed()
                {
                    c.lava_level = if lava { -54 } else { CaveSettings::NO_LAVA };
                    changed = true;
                }
                if lava {
                    changed |= ui
                        .add(egui::Slider::new(&mut c.lava_level, -64..=64).text("lava Y"))
                        .changed();
                }
                ui.label(
                    RichText::new(
                        "Caves keep the top two blocks solid, so heightmaps and trees stay valid. \
                         Underground biomes paint their floor/ceiling blocks on the carved surfaces.",
                    )
                    .small()
                    .color(MUTED),
                );
            }
            if changed {
                ed.mark_dirty();
            }
        });
    if let Some(d) = &ed.saved_dir {
        ui.add(
            egui::Label::new(
                RichText::new(format!("scene folder: {}", d.display()))
                    .small()
                    .color(MUTED),
            )
            .truncate(),
        );
    }
    if let Some((msg, is_err)) = &ed.status {
        ui.add_space(2.0);
        ui.label(
            RichText::new(msg)
                .small()
                .color(if *is_err { RED } else { GREEN }),
        );
    }

    side_title(ui, "HISTORY & VIEW");
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                !ed.undo.is_empty(),
                egui::Button::new(format!("Undo ({})", ed.undo.len())),
            )
            .on_hover_text("Ctrl+Z")
            .clicked()
        {
            actions.push(Act::Undo);
        }
        if ui
            .add_enabled(
                !ed.redo.is_empty(),
                egui::Button::new(format!("Redo ({})", ed.redo.len())),
            )
            .on_hover_text("Ctrl+Y")
            .clicked()
        {
            actions.push(Act::Redo);
        }
        if ui.button("Fit view").clicked() {
            actions.push(Act::Fit);
        }
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut ed.show_3d, "Split view (2D + 3D)")
            .on_hover_text(
                "Paint on the left, orbit the read-only 3D preview on the right; drag the divider to resize",
            );
        if ed.show_3d && ui.button("Reset camera").clicked() {
            ed.cam3d.reset();
        }
        view_settings_menu(ui, ed);
    });
    ui.horizontal(|ui| {
        if ui
            .button("Pack zip...")
            .on_hover_text("Tint imported structure/tree blocks from a resource-pack zip")
            .clicked()
        {
            ed.pick_pack(true);
        }
        if ui
            .button("Pack folder...")
            .on_hover_text("Tint imported blocks from an unzipped resource pack")
            .clicked()
        {
            ed.pick_pack(false);
        }
        if ui
            .button("Use vanilla")
            .on_hover_text("Tint imported blocks from your installed Minecraft client textures")
            .clicked()
        {
            ed.begin_vanilla();
        }
        if ed.pack.is_some() && ui.button("Unload pack").clicked() {
            ed.unload_pack();
        }
    });
    if ed.pack_loading() {
        ui.label(
            RichText::new("Loading resource pack...")
                .small()
                .color(MUTED),
        );
    } else if let Some(p) = &ed.pack {
        ui.label(
            RichText::new(format!("Pack: {}", p.name))
                .small()
                .color(GREEN),
        );
    } else if let Some(src) = &ed.pack_source {
        ui.label(
            RichText::new(format!(
                "Pack: {}",
                src.file_name().unwrap_or_default().to_string_lossy()
            ))
            .small()
            .color(MUTED),
        );
    }
    if let Some(e) = &ed.pack_error {
        ui.label(RichText::new(e).small().color(RED));
    }
    ui.label(
        RichText::new(if ed.show_3d {
            "Left half paints · the 3D half is read-only (drag orbits, right-drag pans, wheel zooms)"
        } else {
            "Left button paints · right/middle drag pans · wheel zooms around the cursor"
        })
        .small()
        .color(MUTED),
    );
}

fn editor_export_ui(
    ui: &mut egui::Ui,
    ed: &mut Editor,
    out: &mut String,
    out_auto: &mut Option<String>,
    force: &mut bool,
    verify_after: &mut bool,
    mc_version: &mut String,
    trees: &mut String,
) {
    side_title(ui, "EXPORT TO MINECRAFT");
    if ui
        .add(
            egui::TextEdit::singleline(out)
                .desired_width(f32::INFINITY)
                .hint_text("output world folder (gets region/*.mca + level.dat)"),
        )
        .changed()
    {
        // Typing or pasting a path makes it the user's choice.
        *out_auto = None;
    }
    ui.horizontal(|ui| {
        if ui
            .button("Minecraft saves")
            .on_hover_text("Set the output to %APPDATA%\\.minecraft\\saves\\<world> so the world shows up in Minecraft")
            .clicked()
        {
            if let Some(saves) = crate::minecraft_saves_dir() {
                *out = saves
                    .join(crate::sanitize_folder_name(&ed.world.id))
                    .display()
                    .to_string();
                *out_auto = None;
            }
        }
        if ui.button("Browse…").clicked() {
            let mut dlg = rfd::FileDialog::new().set_title("Choose output world directory");
            if let Some(p) = crate::parent_dir(out) {
                dlg = dlg.set_directory(p);
            }
            if let Some(dir) = dlg.pick_folder() {
                *out = dir.display().to_string();
                *out_auto = None;
            }
        }
    });
    ui.checkbox(force, "Overwrite existing regions")
        .on_hover_text(
            "Without this, regions whose .mca already exists are skipped, so a rerun resumes.",
        );
    ui.checkbox(verify_after, "Verify after export")
        .on_hover_text("Check the written world block-for-block against the maps (and the reference world, if set).");
    ui.horizontal(|ui| {
        ui.label(RichText::new("Minecraft").color(MUTED));
        egui::ComboBox::from_id_salt("editor_mcv_combo")
            .selected_text(mc_version.clone())
            .show_ui(ui, |ui| {
                for v in merna_core::MC_VERSIONS {
                    ui.selectable_value(
                        mc_version,
                        v.name.to_string(),
                        format!("{}  (DataVersion {})", v.name, v.data_version),
                    );
                }
            });
    })
    .response
    .on_hover_text(
        "level.dat target version. A world tagged for an older release opens in that release \
         and every newer one (the game upgrades it on load); newer tags are refused by older games.",
    );
    ui.horizontal(|ui| {
        ui.label(RichText::new("Trees").color(MUTED));
        crate::trees_combo(ui, "editor_trees_combo", trees);
    })
    .response
    .on_hover_text(
        "Deterministic tree scatter over dry, flat grass/podzol columns (oak, birch, spruce or \
         mixed; 4 % by default). Trees are derived from the seed, not painted.",
    );
    if out.trim().is_empty() {
        ui.label(
            RichText::new("Tip: pick an empty folder, or use “Minecraft saves” to export straight into the game.")
                .small()
                .color(MUTED),
        );
    }
}

fn editor_tools_ui(ui: &mut egui::Ui, ed: &mut Editor, actions: &mut Vec<Act>) {
    side_title(ui, "TOOLS");
    ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
    egui::Grid::new("tool_grid")
        .min_col_width(30.0)
        .spacing([3.0, 3.0])
        .show(ui, |ui| {
            for (i, tool) in [
                Tool::Height,
                Tool::Water,
                Tool::Material,
                Tool::Biome,
                Tool::Tree,
                Tool::Structure,
            ]
            .into_iter()
            .enumerate()
            {
                tool_button(ui, ed, tool);
                if i % 6 == 5 {
                    ui.end_row();
                }
            }
        });

    // Radius: whole blocks only, like WorldPainter's brush size.
    ui.horizontal(|ui| {
        ui.label(RichText::new("Radius").small().color(MUTED));
        let mut r = ed.radius.round().clamp(1.0, 128.0) as i32;
        if ui
            .add(
                egui::DragValue::new(&mut r)
                    .range(1..=128)
                    .speed(1.0)
                    .suffix(" b"),
            )
            .changed()
        {
            ed.radius = r as f32;
        }
        ui.add(
            egui::Slider::new(&mut ed.radius, 1.0..=128.0)
                .integer()
                .show_value(false),
        );
    });

    // Brush pattern grid: three built-in shapes plus every mask in `brushes/`.
    ui.label(RichText::new("Brush pattern").small().color(MUTED));
    let thumbs: Vec<egui::TextureId> = ed.brushes.iter_mut().map(|m| m.thumb(ui.ctx())).collect();
    let mut pick: Option<Pattern> = None;
    egui::Grid::new("brush_grid")
        .min_col_width(32.0)
        .spacing([3.0, 3.0])
        .show(ui, |ui| {
            let builtins = [
                (Builtin::Round, Pattern::Round, "Round brush"),
                (Builtin::Square, Pattern::Square, "Square brush"),
                (Builtin::Diamond, Pattern::Diamond, "Diamond brush"),
            ];
            for (i, (kind, pat, tip)) in builtins.into_iter().enumerate() {
                if pattern_cell(ui, ed.pattern == pat, tip, |p, r, c| {
                    let bmp = match kind {
                        Builtin::Round => &icons::ROUND,
                        Builtin::Square => &icons::SQUARE,
                        Builtin::Diamond => &icons::DIAMOND,
                    };
                    icons::draw_mask(p, r, bmp, c);
                })
                .clicked()
                {
                    pick = Some(pat);
                }
                if i == 2 {
                    ui.end_row();
                }
            }
            for (i, tex) in thumbs.iter().enumerate() {
                let name = ed.brushes[i].name.clone();
                if pattern_cell(ui, ed.pattern == Pattern::Custom(i), &name, |p, r, _| {
                    p.image(
                        *tex,
                        r,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                })
                .clicked()
                {
                    pick = Some(Pattern::Custom(i));
                }
                if (i + 1) % 6 == 0 {
                    ui.end_row();
                }
            }
            if ed.brushes.is_empty() {
                ui.label(
                    RichText::new("drop PNG/SVG masks in brushes/")
                        .small()
                        .color(MUTED),
                );
                ui.end_row();
            }
        });
    if let Some(p) = pick {
        ed.pattern = p;
    }
    if ui
        .small_button("Reload brushes")
        .on_hover_text(
            "Rescan the scene's brushes/ folder, the working directory and the app folder",
        )
        .clicked()
    {
        ed.reload_brushes();
    }

    match ed.tool {
        Tool::Height => {
            ui.horizontal_wrapped(|ui| {
                for (mode, label) in [
                    (HeightMode::Raise, "Raise"),
                    (HeightMode::Lower, "Lower"),
                    (HeightMode::Flatten, "Flatten"),
                    (HeightMode::Smooth, "Smooth"),
                ] {
                    if ui.selectable_label(ed.height_mode == mode, label).clicked() {
                        ed.height_mode = mode;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Strength").small().color(MUTED));
                ui.add(egui::Slider::new(&mut ed.strength_pct, 5.0..=100.0).suffix(" %"));
            });
            match ed.height_mode {
                HeightMode::Raise | HeightMode::Lower => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Blocks/dab").small().color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut ed.height_step)
                                .range(0.1..=8.0)
                                .speed(0.1)
                                .suffix(" b"),
                        );
                    });
                }
                HeightMode::Flatten => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Target").small().color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut ed.flatten_level)
                                .speed(0.5)
                                .range(ed.world.min_y() as f32..=ed.world.max_y() as f32)
                                .suffix(" Y"),
                        );
                    });
                }
                HeightMode::Smooth => {
                    ui.label(
                        RichText::new("Averages the terrain under the brush.")
                            .small()
                            .color(MUTED),
                    );
                }
            }
        }
        Tool::Water => {
            ui.horizontal(|ui| {
                for (mode, label) in [(WaterMode::Fill, "Fill"), (WaterMode::Dry, "Dry")] {
                    if ui.selectable_label(ed.water_mode == mode, label).clicked() {
                        ed.water_mode = mode;
                    }
                }
                let max = ed.world.max_y() as f32;
                let min = ed.world.min_y() as f32;
                ui.label(RichText::new("level").small().color(MUTED));
                ui.add(
                    egui::DragValue::new(&mut ed.water_level)
                        .speed(0.5)
                        .range(min..=max)
                        .suffix(" Y"),
                );
            });
        }
        Tool::Material => {
            let items: Vec<(usize, String, [f32; 3])> = ed
                .world
                .terrain
                .iter()
                .enumerate()
                .map(|(i, key)| {
                    (
                        i,
                        world::terrain_label(i, key),
                        world::material_color(i as u8, 64),
                    )
                })
                .collect();
            swatch_grid(ui, &items, &mut ed.material, 10);
        }
        Tool::Biome => {
            let items: Vec<(usize, String, [f32; 3])> = ed
                .world
                .biomes
                .iter()
                .enumerate()
                .map(|(i, b)| (i, format!("{} ({})", b.name, b.id), b.style.grass_rgb()))
                .collect();
            swatch_grid(ui, &items, &mut ed.biome, 10);
            ui.horizontal(|ui| {
                if ui
                    .button("Biome editor...")
                    .on_hover_text(
                        "Show the biome editor in the main window to create, copy, delete or edit biomes",
                    )
                    .clicked()
                {
                    actions.push(Act::OpenBiomeEditor);
                }
            });
        }
        Tool::Tree => {
            ui.label(RichText::new("Tree area preset").small().color(MUTED));
            let mut codes: Vec<(u8, String, [f32; 3])> =
                vec![(0, "Eraser".into(), [0.45, 0.45, 0.45])];
            for p in &ed.world.tree_presets {
                codes.push((
                    p.code,
                    p.name.clone(),
                    [
                        p.color[0] as f32 / 255.0,
                        p.color[1] as f32 / 255.0,
                        p.color[2] as f32 / 255.0,
                    ],
                ));
            }
            let mut sel = ed.tree_kind;
            swatch_grid_codes(ui, &codes, &mut sel, 8);
            ed.tree_kind = sel;

            let next_code = |presets: &[merna_core::meta::TreePreset]| -> Option<u8> {
                (1u8..=255).find(|c| presets.iter().all(|p| p.code != *c))
            };
            ui.horizontal(|ui| {
                if ui.small_button("+ New preset").clicked() {
                    if let Some(code) = next_code(&ed.world.tree_presets) {
                        ed.world.tree_presets.push(merna_core::meta::TreePreset {
                            code,
                            name: format!("Custom {code}"),
                            color: [68, 160, 88],
                            spacing: 4,
                            density: 70,
                            trunk: 0,
                            canopy: 0,
                            entries: vec![merna_core::meta::TreePresetEntry {
                                kind: "oak".into(),
                                weight: 1,
                            }],
                        });
                        ed.tree_kind = code;
                        ed.mark_dirty();
                    }
                }
                let sel_idx = ed
                    .world
                    .tree_presets
                    .iter()
                    .position(|p| p.code == ed.tree_kind);
                if ui
                    .add_enabled(sel_idx.is_some(), egui::Button::new("Duplicate").small())
                    .clicked()
                {
                    if let (Some(idx), Some(code)) = (sel_idx, next_code(&ed.world.tree_presets)) {
                        let mut copy = ed.world.tree_presets[idx].clone();
                        copy.code = code;
                        copy.name = format!("{} copy", copy.name);
                        ed.world.tree_presets.push(copy);
                        ed.tree_kind = code;
                        ed.mark_dirty();
                    }
                }
                let can_del = sel_idx.is_some() && ed.world.tree_presets.len() > 1;
                if ui
                    .add_enabled(can_del, egui::Button::new("Delete").small())
                    .clicked()
                {
                    if let Some(idx) = sel_idx {
                        let removed = ed.world.tree_presets.remove(idx).code;
                        for t in &mut ed.world.tree {
                            if *t == removed {
                                *t = 0;
                            }
                        }
                        ed.tree_kind = ed.world.tree_presets[0].code;
                        ed.mark_dirty();
                    }
                }
            });

            if let Some(p_idx) = ed
                .world
                .tree_presets
                .iter()
                .position(|p| p.code == ed.tree_kind)
            {
                let mut tree_choices: Vec<(String, String)> = vec![
                    ("oak".into(), "Oak".into()),
                    ("birch".into(), "Birch".into()),
                    ("spruce".into(), "Spruce".into()),
                    ("mixed".into(), "Mixed (oak/birch/spruce)".into()),
                ];
                for e in &ed.world.schematics {
                    if e.is_tree() {
                        tree_choices.push((e.def.key.clone(), e.def.label()));
                    }
                }
                let mut changed = false;
                let p = &mut ed.world.tree_presets[p_idx];
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Name").small().color(MUTED));
                    if ui
                        .add(egui::TextEdit::singleline(&mut p.name).desired_width(120.0))
                        .changed()
                    {
                        changed = true;
                    }
                    if egui::color_picker::color_edit_button_srgb(ui, &mut p.color).changed() {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Spacing").small().color(MUTED));
                    if ui
                        .add(
                            egui::DragValue::new(&mut p.spacing)
                                .range(1..=16)
                                .speed(1.0)
                                .custom_formatter(|n, _| {
                                    if n <= 1.0 {
                                        "off".into()
                                    } else {
                                        format!("{n:.0} blocks")
                                    }
                                }),
                        )
                        .on_hover_text("Export-time grid cell in blocks between trees")
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(RichText::new("Density").small().color(MUTED));
                    if ui
                        .add(
                            egui::DragValue::new(&mut p.density)
                                .range(1..=100)
                                .speed(1.0)
                                .suffix("%"),
                        )
                        .on_hover_text(
                            "Share of cells inside the painted area that generate a tree on export",
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Trunk").small().color(MUTED));
                    if ui
                        .add(
                            egui::DragValue::new(&mut p.trunk)
                                .range(0..=16)
                                .speed(1.0)
                                .custom_formatter(|n, _| {
                                    if n <= 0.0 {
                                        "auto".into()
                                    } else {
                                        format!("{n:.0}")
                                    }
                                }),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(RichText::new("Canopy").small().color(MUTED));
                    if ui
                        .add(
                            egui::DragValue::new(&mut p.canopy)
                                .range(0..=3)
                                .speed(1.0)
                                .custom_formatter(|n, _| {
                                    if n <= 0.0 {
                                        "auto".into()
                                    } else {
                                        format!("{n:.0}")
                                    }
                                }),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.label(
                    RichText::new("Tree mix (generated on export)")
                        .small()
                        .color(MUTED),
                );
                let mut remove_entry: Option<usize> = None;
                let can_remove = p.entries.len() > 1;
                for (ei, entry) in p.entries.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let shown = tree_choices
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case(&entry.kind))
                            .map(|(_, l)| l.clone())
                            .unwrap_or_else(|| entry.kind.clone());
                        egui::ComboBox::from_id_salt(("tree_preset_entry", p_idx, ei))
                            .selected_text(shown)
                            .width(120.0)
                            .show_ui(ui, |ui| {
                                for (k, l) in &tree_choices {
                                    if ui.selectable_value(&mut entry.kind, k.clone(), l).changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                        ui.label(RichText::new("w").small().color(MUTED));
                        if ui
                            .add(egui::DragValue::new(&mut entry.weight).range(1..=100))
                            .changed()
                        {
                            changed = true;
                        }
                        if can_remove && ui.small_button("×").clicked() {
                            remove_entry = Some(ei);
                        }
                    });
                }
                if let Some(ei) = remove_entry {
                    p.entries.remove(ei);
                    changed = true;
                }
                if ui.small_button("+ Add tree kind").clicked() {
                    p.entries.push(merna_core::meta::TreePresetEntry {
                        kind: "oak".into(),
                        weight: 1,
                    });
                    changed = true;
                }
                if changed {
                    ed.mark_dirty();
                }
            }

            if ui
                .button("Import tree model…")
                .on_hover_text(
                    "Schematic (.schem, .nbt, .schematic, .litematic) added as a tree preset",
                )
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Import a schematic as a tree")
                    .add_filter("Schematic", &["schem", "nbt", "schematic", "litematic"])
                    .pick_file()
                {
                    match ed.import_schematic(&path, "tree") {
                        Ok(key) => {
                            if let Some(code) = next_code(&ed.world.tree_presets) {
                                ed.world.tree_presets.push(merna_core::meta::TreePreset {
                                    code,
                                    name: key.clone(),
                                    color: [86, 128, 76],
                                    spacing: 5,
                                    density: 65,
                                    trunk: 0,
                                    canopy: 0,
                                    entries: vec![merna_core::meta::TreePresetEntry {
                                        kind: key.clone(),
                                        weight: 1,
                                    }],
                                });
                                ed.tree_kind = code;
                            }
                            ed.mark_dirty();
                            ed.status = Some((format!("Imported tree {key}."), false));
                        }
                        Err(e) => ed.status = Some((e, true)),
                    }
                }
            }
        }
        Tool::Structure => {
            ui.label(RichText::new("Structure model").small().color(MUTED));
            let models: Vec<usize> = ed
                .world
                .schematics
                .iter()
                .enumerate()
                .filter(|(_, e)| !e.is_tree())
                .map(|(i, _)| i)
                .collect();
            if models.is_empty() {
                ui.label(
                    RichText::new("No structure models yet: import one below.")
                        .small()
                        .color(MUTED),
                );
            } else {
                if !ed
                    .structure_sel
                    .map(|i| models.contains(&i))
                    .unwrap_or(false)
                {
                    ed.structure_sel = models.first().copied();
                }
                egui::Grid::new("structure_grid")
                    .min_col_width(120.0)
                    .spacing([4.0, 2.0])
                    .show(ui, |ui| {
                        for (n, &i) in models.iter().enumerate() {
                            let label = ed.world.schematics[i].def.label();
                            let size = ed.world.schematics[i].bp.size;
                            if ui
                                .selectable_label(ed.structure_sel == Some(i), label)
                                .on_hover_text(format!("{}x{}x{}", size[0], size[1], size[2]))
                                .clicked()
                            {
                                ed.structure_sel = Some(i);
                            }
                            if n % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Offset").small().color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut ed.structure_offset)
                            .range(-64..=64)
                            .speed(1.0)
                            .suffix(" Y"),
                    );
                    if ui
                        .small_button("Clear placed")
                        .on_hover_text("Remove every stamped structure")
                        .clicked()
                    {
                        ed.world.structures.clear();
                        ed.mark_dirty();
                    }
                });
                ui.label(
                    RichText::new(format!(
                        "{} placed - click on the map to stamp",
                        ed.world.structures.len()
                    ))
                    .small()
                    .color(MUTED),
                );
            }
            if ui
                .button("Import structure model…")
                .on_hover_text(
                    "Schematic (.schem, .nbt, .schematic, .litematic) stamped as a building",
                )
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Import a schematic as a structure")
                    .add_filter("Schematic", &["schem", "nbt", "schematic", "litematic"])
                    .pick_file()
                {
                    match ed.import_schematic(&path, "structure") {
                        Ok(key) => {
                            ed.structure_sel =
                                ed.world.schematics.iter().position(|e| e.def.key == key);
                            ed.status = Some((format!("Imported structure {key}."), false));
                        }
                        Err(e) => ed.status = Some((e, true)),
                    }
                }
            }
        }
    }
}

const ACCENT: Color32 = Color32::from_rgb(122, 170, 245);

/// Sampling for the 2D map preview: hard, pixel-aligned squares when zoomed in, smooth when the
/// whole world is shrunk to fit. Keeps the painted raster looking like the blocks it represents.
const PIXELATED: egui::TextureOptions = egui::TextureOptions {
    magnification: egui::TextureFilter::Nearest,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: None,
};

/// Small square icon button drawn from a pixel-art bitmap (`crate::icons`). `alt` is the hover
/// tooltip and the accessible alt text announced for the button.
fn icon_button(
    ui: &mut egui::Ui,
    bmp: &'static [&'static str; 16],
    alt: &str,
    enabled: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(26.0, 26.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let (bg, border) = if !enabled {
        (Color32::from_rgb(32, 35, 40), Color32::from_rgb(48, 52, 58))
    } else if resp.hovered() {
        (Color32::from_rgb(52, 64, 86), ACCENT)
    } else {
        (Color32::from_rgb(42, 46, 55), Color32::from_rgb(64, 70, 80))
    };
    let p = ui.painter();
    p.rect_filled(rect, 4.0, bg);
    p.rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    icons::draw(p, rect.shrink(4.0), bmp);
    if !enabled {
        // Fade the bitmap on a disabled button.
        p.rect_filled(
            rect.shrink(1.0),
            3.0,
            Color32::from_rgba_unmultiplied(32, 35, 40, 150),
        );
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, alt));
    let resp = resp.on_hover_text(alt);
    enabled && resp.clicked()
}

fn tool_button(ui: &mut egui::Ui, ed: &mut Editor, tool: Tool) {
    let selected = ed.tool == tool;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    let bg = if selected {
        Color32::from_rgb(54, 84, 138)
    } else if resp.hovered() {
        Color32::from_rgb(48, 53, 62)
    } else {
        Color32::from_rgb(36, 40, 47)
    };
    ui.painter().rect_filled(rect, 0.0, bg);
    ui.painter().rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(
            1.0_f32,
            if selected {
                ACCENT
            } else {
                Color32::from_rgb(58, 63, 72)
            },
        ),
        egui::StrokeKind::Inside,
    );
    draw_tool_glyph(ui.painter(), rect.shrink(3.0), tool);
    let resp = resp.on_hover_text(tool_label(tool));
    if resp.clicked() {
        ed.tool = tool;
    }
}

fn tool_label(tool: Tool) -> &'static str {
    match tool {
        Tool::Height => "Height: raise, lower, flatten or smooth",
        Tool::Water => "Water: fill to a level or dry",
        Tool::Material => "Material: paint the surface material",
        Tool::Biome => "Biome: paint the biome",
        Tool::Tree => "Trees: plant or erase trees",
        Tool::Structure => "Structures: stamp a schematic model",
    }
}

/// 16x16 pixel-art glyph for a tool (see crate::icons).
fn draw_tool_glyph(p: &egui::Painter, r: egui::Rect, tool: Tool) {
    let bmp = match tool {
        Tool::Height => &icons::HEIGHT,
        Tool::Water => &icons::WATER,
        Tool::Material => &icons::MATERIAL,
        Tool::Biome => &icons::BIOME,
        Tool::Tree => &icons::TREE,
        Tool::Structure => &icons::STRUCTURE,
    };
    icons::draw(p, r, bmp);
}

/// Split a scene biome key into `(namespace, path)`. Bare keys belong to `minecraft`, which is
/// what the exporter prefixes when a key has no namespace.
fn split_biome_key(key: &str) -> (String, String) {
    match key.split_once(':') {
        Some((ns, path)) => (ns.to_string(), path.to_string()),
        None => ("minecraft".to_string(), key.to_string()),
    }
}

/// Join a namespace and path back into the scene key form: `minecraft` stays bare (the exporter
/// prefixes it), any other namespace is stored as `namespace:path`.
fn join_biome_key(ns: &str, path: &str) -> String {
    let ns = ns.trim().trim_matches(':');
    let path = path.trim().trim_matches(':');
    if ns.is_empty() || ns.eq_ignore_ascii_case("minecraft") {
        path.to_string()
    } else {
        format!("{ns}:{path}")
    }
}

/// True when the key names one of the fixed vanilla 1.18.2 biomes. Their namespace and key are
/// locked in the editor; only the display name, id and style stay editable.
fn is_vanilla_biome(key: &str) -> bool {
    let (ns, path) = split_biome_key(key);
    ns.eq_ignore_ascii_case("minecraft") && vanilla_biome(&path).is_some()
}

/// First key in `ns` derived from `base` not used by any biome yet: `base`, `base_2`, ...
fn unique_biome_key(world: &WorldMap, ns: &str, base: &str) -> String {
    let taken = |path: &str| {
        world.biomes.iter().any(|b| {
            let (bns, bpath) = split_biome_key(&b.key);
            bns.eq_ignore_ascii_case(ns) && bpath.eq_ignore_ascii_case(path)
        })
    };
    if !taken(base) {
        return base.to_string();
    }
    for n in 2u32.. {
        let candidate = format!("{base}_{n}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    base.to_string()
}

/// A numeric biome id no scene biome uses yet.
fn next_biome_id(world: &WorldMap) -> u16 {
    let max = world.biomes.iter().map(|b| b.id).max().unwrap_or(0);
    match max.checked_add(1) {
        Some(id) if !world.biomes.iter().any(|b| b.id == id) => id,
        _ => (0..=u16::MAX)
            .find(|id| !world.biomes.iter().any(|b| b.id == *id))
            .unwrap_or(u16::MAX),
    }
}

/// Add a fresh custom biome with an editable key/namespace and select it. Returns its index.
fn add_biome(ed: &mut Editor) -> Result<usize, String> {
    if ed.world.biomes.len() >= 256 {
        return Err("A scene can hold at most 256 biomes.".into());
    }
    let key = unique_biome_key(&ed.world, "minecraft", "new_biome");
    let id = next_biome_id(&ed.world);
    let style = BiomeStyle::for_key(&key);
    ed.world.biomes.push(world::BiomeRow {
        key,
        id,
        name: "New biome".into(),
        style,
    });
    let idx = ed.world.biomes.len() - 1;
    ed.biome = idx;
    ed.mark_dirty();
    Ok(idx)
}

/// Add a ready-made underground biome: the two vanilla 1.18.2 cave biomes, a 1.19-style deep
/// dark, or a blank custom cave biome.
#[derive(Clone, Copy, PartialEq, Eq)]
enum CavePreset {
    LushCaves,
    DripstoneCaves,
    DeepDark,
    Custom,
}

impl CavePreset {
    fn key(self) -> &'static str {
        match self {
            CavePreset::LushCaves => "lush_caves",
            CavePreset::DripstoneCaves => "dripstone_caves",
            CavePreset::DeepDark => "deep_dark",
            CavePreset::Custom => "cave_biome",
        }
    }

    fn label(self) -> &'static str {
        match self {
            CavePreset::LushCaves => "Lush caves (vanilla 1.18.2)",
            CavePreset::DripstoneCaves => "Dripstone caves (vanilla 1.18.2)",
            CavePreset::DeepDark => "Deep dark (1.19+ style)",
            CavePreset::Custom => "Blank cave biome",
        }
    }

    /// Short button label used by the Underground tab.
    fn short_label(self) -> &'static str {
        match self {
            CavePreset::LushCaves => "Lush caves",
            CavePreset::DripstoneCaves => "Dripstone caves",
            CavePreset::DeepDark => "Deep dark",
            CavePreset::Custom => "Blank",
        }
    }

    /// Hover text explaining what the preset writes into the biome.
    fn hint(self) -> &'static str {
        match self {
            CavePreset::LushCaves => {
                "Vanilla lush caves: id 50, Y -64..32, moss block floor on 65% of the cave surfaces"
            }
            CavePreset::DripstoneCaves => {
                "Vanilla dripstone caves: id 49, Y -64..40, dripstone floor on 45% of the surfaces"
            }
            CavePreset::DeepDark => {
                "Deep dark: dark colours, Y -64..-8 deepslate range, no sculk floor (1.18.2-safe)"
            }
            CavePreset::Custom => {
                "Keep this biome's look and only turn it into an underground biome"
            }
        }
    }
}

/// Apply an underground preset to the selected biome. The vanilla cave biomes take their fixed
/// key, id, name and colours; the deep dark becomes a custom `deep_dark` biome; the blank preset
/// leaves the biome's look alone and only enables the underground placement.
fn apply_cave_preset(
    world: &mut WorldMap,
    sel: usize,
    preset: CavePreset,
) -> Result<String, String> {
    if sel >= world.biomes.len() {
        return Err("No biome selected.".into());
    }
    match preset {
        CavePreset::LushCaves | CavePreset::DripstoneCaves => {
            if !apply_vanilla_biome(world, sel, preset.key()) {
                return Err("That vanilla cave biome is not available.".into());
            }
        }
        CavePreset::DeepDark => {
            let key = if world.biomes[sel].key.eq_ignore_ascii_case("deep_dark") {
                world.biomes[sel].key.clone()
            } else {
                unique_biome_key(world, "minecraft", "deep_dark")
            };
            let row = &mut world.biomes[sel];
            row.key = key;
            row.name = "Deep Dark (1.19+ style)".into();
            row.style = BiomeStyle::deep_dark();
        }
        CavePreset::Custom => {
            // Keep the colours, ground mix and features; only make the biome underground.
            world.biomes[sel].style.under = BiomeStyle::for_key("cave_biome").under;
        }
    }
    Ok(world.biomes[sel].name.clone())
}

fn add_underground_biome(ed: &mut Editor, preset: CavePreset) -> Result<usize, String> {
    if ed.world.biomes.len() >= 256 {
        return Err("A scene can hold at most 256 biomes.".into());
    }
    let base = preset.key();
    // Vanilla keys must keep their fixed id when it is free; everything else takes the next id.
    let vanilla = vanilla_biome(base).filter(|v| {
        !ed.world
            .biomes
            .iter()
            .any(|b| b.key == base || b.id == v.id)
    });
    let (key, id) = match vanilla {
        Some(v) => (base.to_string(), v.id),
        None => (
            unique_biome_key(&ed.world, "minecraft", base),
            next_biome_id(&ed.world),
        ),
    };
    let style = BiomeStyle::for_key(base);
    let name = match preset {
        CavePreset::LushCaves => "Lush Caves".to_string(),
        CavePreset::DripstoneCaves => "Dripstone Caves".to_string(),
        CavePreset::DeepDark => "Deep Dark (1.19+ style)".to_string(),
        CavePreset::Custom => "Cave biome".to_string(),
    };
    ed.world.biomes.push(world::BiomeRow {
        key,
        id,
        name,
        style,
    });
    let idx = ed.world.biomes.len() - 1;
    ed.biome = idx;
    ed.biome_tab = BiomeTab::Underground;
    ed.mark_dirty();
    Ok(idx)
}

/// Duplicate the selected biome (colours, features and ground mix) under a new editable key.
fn duplicate_biome(ed: &mut Editor, sel: usize) -> Result<usize, String> {
    if ed.world.biomes.len() >= 256 {
        return Err("A scene can hold at most 256 biomes.".into());
    }
    if ed.world.biomes.is_empty() {
        return Err("No biome to copy.".into());
    }
    let sel = sel.min(ed.world.biomes.len() - 1);
    let src = ed.world.biomes[sel].clone();
    let (ns, path) = split_biome_key(&src.key);
    let base = format!("{path}_copy");
    let new_path = unique_biome_key(&ed.world, &ns, &base);
    let key = join_biome_key(&ns, &new_path);
    let id = next_biome_id(&ed.world);
    ed.world.biomes.push(world::BiomeRow {
        key,
        id,
        name: format!("{} copy", src.name),
        style: src.style,
    });
    let idx = ed.world.biomes.len() - 1;
    ed.biome = idx;
    ed.mark_dirty();
    Ok(idx)
}

/// Point the selected biome at a fixed vanilla 1.18.2 biome: its resource name becomes the
/// vanilla key (which locks namespace and key in the editor), its numeric id is the vanilla id
/// when no other biome uses it (else the next free id), and its style becomes the exact vanilla
/// colours with an empty feature list.
fn apply_vanilla_biome(world: &mut WorldMap, sel: usize, resource: &str) -> bool {
    if sel >= world.biomes.len() {
        return false;
    }
    let Some(v) = vanilla_biome(resource) else {
        return false;
    };
    let taken = world
        .biomes
        .iter()
        .enumerate()
        .any(|(i, b)| i != sel && b.id == v.id);
    let new_id = if taken { next_biome_id(world) } else { v.id };
    let row = &mut world.biomes[sel];
    row.key = v.key.to_string();
    row.id = new_id;
    row.name = v.name.to_string();
    row.style = v.style();
    true
}

/// Remove a biome and remap the painted columns: columns that used it fall back to biome 0, and
/// columns after it shift down one. Refuses to remove the last remaining biome.
fn remove_biome(ed: &mut Editor, sel: usize) -> bool {
    if ed.world.biomes.len() <= 1 {
        return false;
    }
    let sel = sel.min(ed.world.biomes.len() - 1);
    ed.world.biomes.remove(sel);
    for b in ed.world.biome.iter_mut() {
        if *b as usize == sel {
            *b = 0;
        } else if *b as usize > sel {
            *b -= 1;
        }
    }
    ed.biome = ed.biome.min(ed.world.biomes.len() - 1);
    ed.mark_dirty();
    true
}

/// Textures and lighting switches shared by both editors.
fn view_settings_menu(ui: &mut egui::Ui, ed: &mut Editor) {
    ui.menu_button("View settings", |ui| {
        ui.checkbox(&mut ed.view_textures, "Minecraft textures")
            .on_hover_text(
                "Use the loaded resource pack's real block textures on terrain and water",
            );
        ui.checkbox(&mut ed.view_lighting, "Lighting")
            .on_hover_text("Shade faces by direction; off draws flat, evenly lit colours");
        ui.separator();
        ui.label(
            RichText::new(if ed.pack.is_some() {
                "Textures come from the loaded pack."
            } else {
                "Load a pack or use vanilla textures to enable texturing."
            })
            .small()
            .color(MUTED),
        );
    });
}

/// Picker label for a biome, marking underground (cave) biomes.
fn biome_label(b: &world::BiomeRow) -> String {
    if b.style.under.enabled {
        format!("{} ({}, underground)", b.name, b.id)
    } else {
        format!("{} ({})", b.name, b.id)
    }
}

/// The biome editor body: pick, create, duplicate and delete biomes, then edit the selected
/// biome's identity (name, namespace/key, numeric id), colours, features and ground mix. It is
/// shared by the Biome editor view in the main window (side menu, welcome screen and Biome tool).
fn biome_editor_panel(ui: &mut egui::Ui, ctx: &egui::Context, ed: &mut Editor) {
    if ed.world.biomes.is_empty() {
        ui.label("This scene has no biomes to edit.");
        return;
    }
    let sel = ed.biome.min(ed.world.biomes.len() - 1);
    ui.horizontal_wrapped(|ui| {
        let mut pick = sel;
        egui::ComboBox::from_id_salt("biome_pick")
            .width(170.0)
            .selected_text(biome_label(&ed.world.biomes[sel]))
            .show_ui(ui, |ui| {
                for (i, b) in ed.world.biomes.iter().enumerate() {
                    ui.selectable_value(&mut pick, i, biome_label(b));
                }
            });
        if pick != sel {
            ed.biome = pick;
        }
        if ui
            .button("New biome")
            .on_hover_text("Add a custom biome and edit it here")
            .clicked()
        {
            match add_biome(ed) {
                Ok(idx) => {
                    let name = ed.world.biomes[idx].name.clone();
                    ed.status = Some((format!("Created biome {name}."), false));
                }
                Err(e) => ed.status = Some((e, true)),
            }
        }
        let mut add_cave: Option<CavePreset> = None;
        ui.menu_button("Add underground...", |ui| {
            ui.label(RichText::new("Cave biomes").small().color(MUTED));
            for preset in [
                CavePreset::LushCaves,
                CavePreset::DripstoneCaves,
                CavePreset::DeepDark,
                CavePreset::Custom,
            ] {
                if ui.button(preset.label()).clicked() {
                    add_cave = Some(preset);
                    ui.close_menu();
                }
            }
        })
        .response
        .on_hover_text("Add a cave biome with its Y range, floor block and surface biome ready to edit");
        if let Some(preset) = add_cave {
            match add_underground_biome(ed, preset) {
                Ok(idx) => {
                    let name = ed.world.biomes[idx].name.clone();
                    ed.status = Some((format!("Added underground biome {name}."), false));
                }
                Err(e) => ed.status = Some((e, true)),
            }
        }
        if ui
            .button("Duplicate")
            .on_hover_text("Copy the selected biome's colours, features and ground mix")
            .clicked()
        {
            let sel = ed.biome.min(ed.world.biomes.len() - 1);
            match duplicate_biome(ed, sel) {
                Ok(idx) => {
                    let name = ed.world.biomes[idx].name.clone();
                    ed.status = Some((format!("Duplicated biome as {name}."), false));
                }
                Err(e) => ed.status = Some((e, true)),
            }
        }
        if ed.world.biomes.len() > 1
            && ui
                .button("Delete biome")
                .on_hover_text(
                    "Remove the selected biome; columns painted with it fall back to the first biome.",
                )
                .clicked()
        {
            let sel = ed.biome.min(ed.world.biomes.len() - 1);
            let name = ed.world.biomes[sel].name.clone();
            if remove_biome(ed, sel) {
                ed.status = Some((format!("Deleted biome {name}."), false));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Save map scene")
            .on_hover_text(
                "Save a paintable map scene (height, water, materials, biomes, meta.json, custom textures and schematics) that exports to Minecraft like any other merna scene",
            )
            .clicked()
        {
            save_map_scene_from_biome(ed);
        }
        if ui
            .button("Save datapack")
            .on_hover_text(
                "Write a Minecraft Java 1.18.2 datapack (pack.mcmeta, data/, README.txt) that generates with these biomes, colours and patch/tree features; custom block textures go into resourcepack/ and the painted water level and surface materials shape each dimension's noise settings",
            )
            .clicked()
        {
            save_datapack_from_biome(ed);
        }
    });
    ui.separator();

    // The tabbed settings pane is reserved first (a resizable bottom panel), so the 3D
    // viewport above fills whatever height is left.
    let avail_h = ui.available_height();
    let min_tabs = 190.0_f32.min(avail_h);
    let max_tabs = (avail_h - 140.0).max(min_tabs);
    let default_tabs = (avail_h * 0.5).clamp(min_tabs, max_tabs);
    egui::TopBottomPanel::bottom("biome_editor_tabs")
        .resizable(true)
        .default_height(default_tabs)
        .height_range(min_tabs..=max_tabs)
        .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(6, 4)))
        .show_inside(ui, |ui| {
            if let Some((msg, is_err)) = &ed.status {
                egui::TopBottomPanel::bottom("biome_editor_status")
                    .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(0, 4)))
                    .show_inside(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(msg).small().color(if *is_err {
                                RED
                            } else {
                                GREEN
                            }))
                            .truncate(),
                        );
                    });
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for tab in BiomeTab::ALL {
                    let selected = ed.biome_tab == tab;
                    if ui
                        .add(egui::SelectableLabel::new(
                            selected,
                            RichText::new(tab.label()),
                        ))
                        .clicked()
                    {
                        ed.biome_tab = tab;
                    }
                }
            });
            let tab = ed.biome_tab;
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(("biome_tab_scroll", tab as u8))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    biome_editor(ui, ed);
                });
        });

    // Top half: the selected structure on the Structures tab, otherwise the seeded 3D generation
    // preview. Either fills the remaining space.
    let structure_idx = if ed.biome_tab == BiomeTab::Structures {
        ed.structure_sel
            .filter(|&i| ed.world.schematics.get(i).is_some_and(|e| !e.is_tree()))
    } else {
        None
    };
    let sel = ed.biome.min(ed.world.biomes.len() - 1);
    let style = ed.world.biomes[sel].style.clone();
    let view_h = ui.available_height().max(120.0);
    let opts = ed.render_opts();
    let atlas = ed.ensure_atlas(ctx);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), view_h),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            if let Some(i) = structure_idx {
                ed.structure_preview.ui(
                    ui,
                    ctx,
                    &ed.world,
                    &ed.world.schematics[i],
                    ed.pack.as_ref(),
                    opts,
                    atlas,
                );
            } else {
                ed.biome_preview
                    .ui(ui, ctx, &ed.world, &style, ed.pack.as_ref(), opts, atlas);
            }
        },
    );
}

/// Native folder picker used by the biome editor's save buttons.
fn pick_folder(title: &str, start: Option<PathBuf>) -> Option<PathBuf> {
    let mut dlg = rfd::FileDialog::new().set_title(title);
    if let Some(d) = start {
        if d.is_dir() {
            dlg = dlg.set_directory(d);
        }
    }
    dlg.pick_folder()
}

/// Save the world edited in the biome editor view as a paintable map scene folder. Reuses the known
/// scene folder when there is one; otherwise asks for a folder.
fn save_map_scene_from_biome(ed: &mut Editor) {
    let dir = match ed.saved_dir.clone() {
        Some(d) => d,
        None => match pick_folder(
            "Choose a folder to save the map scene into (height.png, water.png, materials.png, biomes.png, meta.json, textures)",
            None,
        ) {
            Some(d) => d,
            None => return,
        },
    };
    match ed.world.save(&dir) {
        Ok(()) => {
            ed.saved_dir = Some(dir.clone());
            ed.world.source_dir = Some(dir.clone());
            ed.dirty = false;
            ed.status = Some((format!("Saved map scene to {}", dir.display()), false));
        }
        Err(e) => ed.status = Some((format!("Save failed: {e}"), true)),
    }
}

/// Write the biome definitions as a Minecraft Java 1.18.2 datapack into a folder the user picks.
/// Custom textures go into `resourcepack/` and the painted rasters feed per-dimension noise
/// settings (sea level + surface material rules).
fn save_datapack_from_biome(ed: &mut Editor) {
    let start = ed.saved_dir.clone().or_else(|| ed.world.source_dir.clone());
    let Some(dir) = pick_folder(
        "Choose an empty folder for the biome datapack (pack.mcmeta, data/, resourcepack/, README.txt)",
        start,
    ) else {
        return;
    };
    let meta = ed.world.to_scene_meta();
    let pixels = ed.world.texture_pixels();
    let fidelity = ed.world.fidelity();
    let opts = merna_core::DatapackOptions {
        scene_dir: ed.world.source_dir.as_deref(),
        pixels: Some(&pixels),
        fidelity: Some(&fidelity),
    };
    match merna_core::write_datapack_with(&dir, &meta, &opts) {
        Ok(report) => {
            let mut msg = format!(
                "Wrote datapack to {}: {} biome(s), {} feature(s), {} dimension(s)",
                dir.display(),
                report.biomes,
                report.features,
                report.dimensions
            );
            if report.fidelity_dimensions > 0 {
                msg.push_str(&format!(
                    ", {} with painted fidelity",
                    report.fidelity_dimensions
                ));
            }
            if report.resource_pack > 0 {
                msg.push_str(&format!(
                    ", {} texture(s) in resourcepack/",
                    report.resource_pack
                ));
            }
            if !report.skipped.is_empty() {
                msg.push_str(&format!(
                    ", {} skipped (see README.txt)",
                    report.skipped.len()
                ));
            }
            msg.push('.');
            ed.status = Some((msg, false));
        }
        Err(e) => ed.status = Some((format!("Datapack failed: {e}"), true)),
    }
}

/// Biome editor: colours, environmental colours, feature densities and ground composition for the
/// biome currently selected in the swatch grid.
fn biome_editor(ui: &mut egui::Ui, ed: &mut Editor) {
    if ed.world.biomes.is_empty() {
        return;
    }
    let tab = ed.biome_tab;
    let sel = ed.biome.min(ed.world.biomes.len() - 1);
    let mats: Vec<(String, String)> = ed
        .world
        .terrain
        .iter()
        .enumerate()
        .map(|(i, k)| (k.clone(), world::terrain_label(i, k)))
        .collect();

    if tab == BiomeTab::Structures {
        biome_structures_tab(ui, ed);
        return;
    }

    if tab == BiomeTab::Blocks {
        let list: Vec<(String, [u8; 3])> = ed
            .world
            .textures
            .iter()
            .map(|t| (t.def.name.clone(), t.def.color))
            .collect();
        let mut edit_idx: Option<usize> = None;
        let mut delete_idx: Option<usize> = None;
        egui::CollapsingHeader::new("Custom blocks (pixel editor)")
            .default_open(true)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(
                        "16 x 16 textures painted here become custom:<name> blocks you can use in patch features.",
                    )
                    .small()
                    .color(MUTED),
                );
                if list.is_empty() {
                    ui.label(RichText::new("No custom blocks yet.").small().color(MUTED));
                }
                for (i, (name, rgb)) in list.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                        ui.painter().rect_filled(
                            r,
                            0.0,
                            Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                        );
                        ui.label(RichText::new(format!("custom:{name}")).monospace());
                        if ui.small_button("Edit").clicked() {
                            edit_idx = Some(i);
                        }
                        if ui.small_button("Delete").clicked() {
                            delete_idx = Some(i);
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if ui
                        .button("New 16 x 16 texture")
                        .on_hover_text("Open the pixel editor with a blank canvas")
                        .clicked()
                    {
                        crate::pixel::open_new(ed);
                    }
                    if let Some(i) = ed.pixel.editing {
                        if i < list.len() && ui.button("Edit open texture").clicked() {
                            ed.pixel.open = true;
                        }
                    }
                });
            });
        if let Some(i) = edit_idx {
            crate::pixel::open_existing(ed, i);
        }
        if let Some(i) = delete_idx {
            if i < ed.world.textures.len() {
                let name = ed.world.textures[i].def.name.clone();
                ed.world.textures.remove(i);
                ed.dirty = true;
                if ed.pixel.editing == Some(i) {
                    ed.pixel.editing = None;
                } else if let Some(e) = ed.pixel.editing.as_mut() {
                    if *e > i {
                        *e -= 1;
                    }
                }
                ed.status = Some((format!("Deleted custom block {name}."), false));
                ed.biome_preview.new_seed();
            }
        }
    }

    let mut do_ground = false;
    let mut do_trees = false;
    let mut do_features = false;
    let mut do_expand = false;
    let mut do_identity = false;
    let mut do_preset: Option<String> = None;
    let mut do_cave_preset: Option<CavePreset> = None;
    let catalog: Vec<FeatureDef> = ed.world.features.clone();
    // Surface biome choices for the "above" picker of underground biomes.
    let above_choices: Vec<(String, String)> = ed
        .world
        .biomes
        .iter()
        .enumerate()
        .filter(|(i, b)| *i != sel && !b.style.under.enabled)
        .map(|(_, b)| (b.key.clone(), b.name.clone()))
        .collect();
    {
        let row = &mut ed.world.biomes[sel];
        ensure_ground_blocks(&mut row.style.ground.blocks, &mats);

        if tab == BiomeTab::Identity {
            ui.add_space(4.0);
            egui::CollapsingHeader::new("Identity")
            .default_open(true)
            .show(ui, |ui| {
                let vanilla = is_vanilla_biome(&row.key);
                let (mut ns, mut key) = split_biome_key(&row.key);
                let mut changed = false;

                egui::Grid::new("biome_identity")
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        ui.label("Name");
                        changed |= ui
                            .add(egui::TextEdit::singleline(&mut row.name).desired_width(190.0))
                            .changed();
                        ui.end_row();

                        ui.label("Namespace");
                        changed |= ui
                            .add_enabled(
                                !vanilla,
                                egui::TextEdit::singleline(&mut ns)
                                    .desired_width(190.0)
                                    .hint_text("minecraft"),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("Key");
                        changed |= ui
                            .add_enabled(
                                !vanilla,
                                egui::TextEdit::singleline(&mut key)
                                    .desired_width(190.0)
                                    .hint_text("custom_biome"),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("Resource name");
                        let joined = join_biome_key(&ns, &key);
                        let (pns, ppath) = split_biome_key(&joined);
                        ui.label(RichText::new(format!("{pns}:{ppath}")).monospace().color(MUTED));
                        ui.end_row();

                        ui.label("Numeric id");
                        changed |= ui
                            .add(egui::DragValue::new(&mut row.id).range(0..=65535))
                            .changed();
                        ui.end_row();
                    });

                if changed {
                    row.key = join_biome_key(&ns, &key);
                    do_identity = true;
                }
                if vanilla {
                    ui.label(
                        RichText::new(
                            "Vanilla biomes keep their fixed namespace and resource key. Rename the display name or hit Duplicate to edit a copy.",
                        )
                        .small()
                        .color(MUTED),
                    );
                }

                egui::ComboBox::from_id_salt("biome_vanilla_preset")
                    .selected_text("Use vanilla biome...")
                    .show_ui(ui, |ui| {
                        for v in vanilla_biomes() {
                            if ui
                                .selectable_label(
                                    false,
                                    format!("{} {} ({})", v.id, v.name, v.category),
                                )
                                .clicked()
                            {
                                do_preset = Some(v.resource());
                            }
                        }
                    });
            });
        }

        if tab == BiomeTab::Underground {
            ui.add_space(4.0);
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label("Preset");
                for preset in [
                    CavePreset::LushCaves,
                    CavePreset::DripstoneCaves,
                    CavePreset::DeepDark,
                    CavePreset::Custom,
                ] {
                    if ui
                        .button(preset.short_label())
                        .on_hover_text(preset.hint())
                        .clicked()
                    {
                        do_cave_preset = Some(preset);
                    }
                }
            });
            egui::CollapsingHeader::new("Underground placement")
                .default_open(true)
                .show(ui, |ui| {
                    changed |= ui
                        .checkbox(
                            &mut row.style.under.enabled,
                            "Write this biome underground only",
                        )
                        .on_hover_text(
                            "Paint it on the map like any biome: its id goes into the chunk \
                             sections between the two Y levels, and the chosen surface biome \
                             above them.",
                        )
                        .changed();
                    ui.add_enabled_ui(row.style.under.enabled, |ui| {
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut row.style.under.min_y, -64..=250)
                                    .text("bottom Y"),
                            )
                            .changed();
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut row.style.under.max_y, -63..=250)
                                    .text("top Y"),
                            )
                            .changed();
                        if row.style.under.max_y <= row.style.under.min_y {
                            row.style.under.max_y = row.style.under.min_y + 1;
                        }
                        ui.horizontal(|ui| {
                            ui.label("Cave surface");
                            let shown = if row.style.under.floor.trim().is_empty() {
                                "(stone / deepslate)".to_string()
                            } else {
                                row.style.under.floor.clone()
                            };
                            egui::ComboBox::from_id_salt("under_floor")
                                .selected_text(shown)
                                .show_ui(ui, |ui| {
                                    for (value, label) in [
                                        ("", "(stone / deepslate)"),
                                        ("MOSS_BLOCK", "Moss block"),
                                        ("DRIPSTONE_BLOCK", "Dripstone block"),
                                        ("SCULK", "Sculk (1.19+)"),
                                        ("DEEPSLATE", "Deepslate"),
                                        ("STONE", "Stone"),
                                        ("GRAVEL", "Gravel"),
                                        ("SAND", "Sand"),
                                    ] {
                                        changed |= ui
                                            .selectable_value(
                                                &mut row.style.under.floor,
                                                value.to_string(),
                                                label,
                                            )
                                            .changed();
                                    }
                                });
                        });
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut row.style.under.coverage, 0..=100)
                                    .text("surface coverage %"),
                            )
                            .changed();
                        ui.horizontal(|ui| {
                            ui.label("Above this biome");
                            let shown = if row.style.under.above.trim().is_empty() {
                                "first surface biome".to_string()
                            } else {
                                row.style.under.above.clone()
                            };
                            egui::ComboBox::from_id_salt("under_above")
                                .selected_text(shown)
                                .show_ui(ui, |ui| {
                                    changed |= ui
                                        .selectable_value(
                                            &mut row.style.under.above,
                                            String::new(),
                                            "First surface biome",
                                        )
                                        .changed();
                                    for (key, name) in &above_choices {
                                        changed |= ui
                                            .selectable_value(
                                                &mut row.style.under.above,
                                                key.clone(),
                                                name.clone(),
                                            )
                                            .changed();
                                    }
                                });
                        });
                    });
                });
            if changed {
                do_identity = true;
            }
        }

        if tab == BiomeTab::Colours {
            ui.add_space(4.0);
            ui.label(RichText::new("Surface").strong());
            egui::Grid::new("biome_colors_surface")
                .num_columns(2)
                .spacing([8.0, 3.0])
                .show(ui, |ui| {
                    let fields: [(&str, &mut [u8; 3]); 3] = [
                        ("Grass", &mut row.style.grass),
                        ("Foliage", &mut row.style.foliage),
                        ("Water", &mut row.style.water),
                    ];
                    for (label, c) in fields {
                        ui.label(label);
                        ui.color_edit_button_srgb(c);
                        ui.end_row();
                    }
                });
            ui.add_space(10.0);
            ui.label(RichText::new("Ambience").strong());
            egui::Grid::new("biome_colors_ambience")
                .num_columns(2)
                .spacing([8.0, 3.0])
                .show(ui, |ui| {
                    let fields: [(&str, &mut [u8; 3]); 3] = [
                        ("Water fog", &mut row.style.water_fog),
                        ("Fog", &mut row.style.fog),
                        ("Sky", &mut row.style.sky),
                    ];
                    for (label, c) in fields {
                        ui.label(label);
                        ui.color_edit_button_srgb(c);
                        ui.end_row();
                    }
                });
        }

        if tab == BiomeTab::Features {
            egui::CollapsingHeader::new("Features in game")
            .default_open(true)
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Percent of columns; trees can be scattered now, plants and flowers are saved as biome metadata.")
                        .small()
                        .color(MUTED),
                );
                for (label, v) in [
                    ("Plants / foliage", &mut row.style.plants),
                    ("Flowers", &mut row.style.flowers),
                    ("Small trees", &mut row.style.small_trees),
                    ("Trees", &mut row.style.trees),
                ] {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(v)
                                .range(0..=100)
                                .speed(1.0)
                                .suffix(" %"),
                        );
                        ui.label(label);
                    });
                }
            });

            egui::CollapsingHeader::new("Baked features")
                .default_open(true)
                .show(ui, |ui| {
                    let res = baked_features_ui(ui, &mut row.style.features, &catalog);
                    if res.changed {
                        do_features = true;
                    }
                    if res.expand {
                        do_expand = true;
                    }
                });
        }

        if tab == BiomeTab::Ground {
            egui::CollapsingHeader::new("Ground mix")
                .default_open(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Pattern");
                        egui::ComboBox::from_id_salt("ground_mode")
                            .selected_text(match row.style.ground.mode {
                                GroundMode::Smooth => "Smooth clumps",
                                GroundMode::Rough => "Rough mix",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut row.style.ground.mode,
                                    GroundMode::Smooth,
                                    "Smooth clumps",
                                );
                                ui.selectable_value(
                                    &mut row.style.ground.mode,
                                    GroundMode::Rough,
                                    "Rough mix",
                                );
                            });
                    });
                    ui.add(
                        egui::Slider::new(&mut row.style.ground.scale, 1..=48)
                            .text("clump size (blocks)"),
                    );
                    ui.label(RichText::new("Block weights").small().color(MUTED));
                    for b in &mut row.style.ground.blocks {
                        let label = mats
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case(&b.name))
                            .map(|(_, l)| l.clone())
                            .unwrap_or_else(|| b.name.clone());
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut b.weight)
                                    .range(0..=100)
                                    .speed(1.0),
                            );
                            ui.label(label);
                        });
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Apply ground mix").clicked() {
                            do_ground = true;
                        }
                        if ui.button("Scatter trees").clicked() {
                            do_trees = true;
                        }
                    });
                });
        }
    }

    if tab == BiomeTab::Catalog {
        ui.add_space(8.0);
        ui.separator();
        egui::CollapsingHeader::new("Scene feature catalog")
            .default_open(true)
            .show(ui, |ui| {
                let custom_names: Vec<String> = ed
                    .world
                    .textures
                    .iter()
                    .map(|t| format!("custom:{}", t.def.name))
                    .collect();
                let (changed, removed) = feature_catalog_ui(
                    ui,
                    &mut ed.world.features,
                    &ed.world.schematics,
                    &custom_names,
                );
                if changed {
                    do_features = true;
                }
                if let Some(id) = removed {
                    for b in &mut ed.world.biomes {
                        b.style.features.retain(|u| u.feature != id);
                    }
                    do_features = true;
                }
            });
    }

    if let Some(resource) = do_preset {
        if apply_vanilla_biome(&mut ed.world, sel, &resource) {
            do_identity = true;
        }
    }
    if let Some(preset) = do_cave_preset {
        match apply_cave_preset(&mut ed.world, sel, preset) {
            Ok(name) => {
                do_identity = true;
                ed.status = Some((format!("Applied the {name} preset to this biome."), false));
            }
            Err(e) => ed.status = Some((e, true)),
        }
    }
    if do_identity {
        ed.mark_dirty();
    }
    if do_ground {
        let mix = ed.world.biomes[sel].style.ground.clone();
        let n = ed.world.apply_ground_mix(sel, &mix);
        ed.mark_dirty();
        let name = ed.world.biomes[sel].name.clone();
        ed.status = Some((
            format!("Ground mix applied to {n} columns of {name}."),
            false,
        ));
    }
    if do_trees {
        let st = ed.world.biomes[sel].style.clone();
        let name = ed.world.biomes[sel].name.clone();
        let density = st.trees.max(st.small_trees).clamp(1, 100);
        let n = ed
            .world
            .scatter_biome_trees(sel, st.trees, st.small_trees, 4, density);
        ed.mark_dirty();
        let msg = if st.trees == 0 && st.small_trees == 0 {
            format!("No tree density set for {name}.")
        } else {
            format!("Planted {n} trees in {name} (spacing 4, density {density}%).")
        };
        ed.status = Some((msg, false));
    }
    if do_expand {
        let (plants, flowers, small, trees) = {
            let st = &ed.world.biomes[sel].style;
            (st.plants, st.flowers, st.small_trees, st.trees)
        };
        let mut added = 0usize;
        let mut updated = 0usize;
        for (id, pct) in [
            ("grass", plants),
            ("flowers", flowers),
            ("small_trees", small),
            ("trees", trees),
        ] {
            if pct == 0 {
                continue;
            }
            let _ = ensure_builtin(&mut ed.world.features, id);
            let pct = pct.min(100);
            let uses = &mut ed.world.biomes[sel].style.features;
            if let Some(u) = uses.iter_mut().find(|u| u.feature == id) {
                if u.density != Some(pct) {
                    u.density = Some(pct);
                    updated += 1;
                }
            } else {
                uses.push(FeatureUse {
                    feature: id.to_string(),
                    density: Some(pct),
                    spacing: None,
                    weight: None,
                    offset: None,
                });
                added += 1;
            }
        }
        let name = ed.world.biomes[sel].name.clone();
        let msg = if added == 0 && updated == 0 {
            format!("No densities set for {name} (or they are already expanded).")
        } else {
            format!(
                "Expanded densities into baked features for {name}: {added} added, {updated} updated."
            )
        };
        ed.status = Some((msg, false));
        do_features = true;
    }
    if do_features {
        ed.mark_dirty();
    }
}

/// True for file names the schematic loader understands.
fn is_schematic_file(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("schem" | "schematic" | "litematic" | "nbt")
    )
}

/// Import every readable schematic in `paths` as a structure; returns `(imported, errors)`.
fn import_structure_files(ed: &mut Editor, paths: &[PathBuf]) -> (usize, Vec<String>) {
    let mut imported = 0usize;
    let mut errors = Vec::new();
    for path in paths {
        match ed.import_schematic(path, "structure") {
            Ok(key) => {
                imported += 1;
                if ed.structure_sel.is_none() {
                    ed.structure_sel = ed.world.schematics.iter().position(|e| e.def.key == key);
                }
            }
            Err(e) => errors.push(format!(
                "{}: {e}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    (imported, errors)
}

/// Summary status for a structures import batch.
fn report_structure_import(ed: &mut Editor, imported: usize, errors: &[String]) {
    let (msg, is_err) = if errors.is_empty() {
        (format!("Imported {imported} structures."), false)
    } else if imported == 0 && errors.len() == 1 {
        (format!("Import failed: {}", errors[0]), true)
    } else {
        (
            format!(
                "Imported {imported} structures; {} failed ({}).",
                errors.len(),
                errors[0]
            ),
            imported == 0,
        )
    };
    ed.status = Some((msg, is_err));
}

/// Structures tab: the scene's imported schematics with single-file and whole-folder import.
/// Previewing a structure in the viewport and its per-biome placement settings come next.
fn biome_structures_tab(ui: &mut egui::Ui, ed: &mut Editor) {
    ui.add_space(4.0);
    ui.label(RichText::new("Imported structures").strong());
    ui.label(
        RichText::new(
            "Structures are stored in the scene under schematics/ and can be placed by Model features in any biome.",
        )
        .small()
        .color(MUTED),
    );
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Import files...")
            .on_hover_text(
                "Import one or more .schem, .schematic, .litematic or .nbt models as structures",
            )
            .clicked()
        {
            if let Some(paths) = rfd::FileDialog::new()
                .set_title("Import structures")
                .add_filter("Schematic", &["schem", "nbt", "schematic", "litematic"])
                .pick_files()
            {
                let (imported, errors) = import_structure_files(ed, &paths);
                report_structure_import(ed, imported, &errors);
            }
        }
        if ui
            .button("Import folder...")
            .on_hover_text("Import every schematic file directly inside a folder (copy-on-import)")
            .clicked()
        {
            let start = ed.structure_dir.clone().or_else(|| ed.saved_dir.clone());
            let mut dlg = rfd::FileDialog::new().set_title("Import structures folder");
            if let Some(d) = start {
                dlg = dlg.set_directory(d);
            }
            if let Some(dir) = dlg.pick_folder() {
                ed.structure_dir = Some(dir.clone());
                let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
                    .map(|rd| {
                        rd.filter_map(|e| e.ok())
                            .map(|e| e.path())
                            .filter(|p| p.is_file() && is_schematic_file(p))
                            .collect()
                    })
                    .unwrap_or_default();
                paths.sort();
                if paths.is_empty() {
                    ed.status = Some((
                        format!("No schematic files directly inside {}.", dir.display()),
                        true,
                    ));
                } else {
                    let (imported, errors) = import_structure_files(ed, &paths);
                    report_structure_import(ed, imported, &errors);
                }
            }
        }
    });
    if let Some(dir) = &ed.structure_dir {
        ui.label(
            RichText::new(format!("Last import folder: {}", dir.display()))
                .small()
                .color(MUTED),
        );
    }

    ui.add_space(6.0);
    ui.separator();
    let rows: Vec<(usize, String, [i32; 3], bool)> = ed
        .world
        .schematics
        .iter()
        .enumerate()
        .map(|(i, e)| (i, e.def.label(), e.bp.size, e.is_tree()))
        .collect();
    let structures: Vec<_> = rows.iter().filter(|r| !r.3).collect();
    let trees: Vec<_> = rows.iter().filter(|r| r.3).collect();
    if structures.is_empty() {
        ui.label(
            RichText::new("No structures imported yet.")
                .small()
                .color(MUTED),
        );
    }
    let mut sel = ed.structure_sel;
    for (i, label, size, _) in &structures {
        let text = format!(
            "{label}  ({} x {} x {})",
            size[0].max(0),
            size[1].max(0),
            size[2].max(0)
        );
        if ui.selectable_label(sel == Some(*i), text).clicked() {
            sel = Some(*i);
        }
    }
    if sel != ed.structure_sel {
        ed.structure_sel = sel;
    }
    if let Some(sel) = ed
        .structure_sel
        .filter(|i| structures.iter().any(|r| r.0 == *i))
    {
        let (_, label, size, _) = rows.iter().find(|r| r.0 == sel).unwrap();
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "Selected: {label} - {} x {} x {} blocks, {} blocks placed, file {}",
                size[0].max(0),
                size[1].max(0),
                size[2].max(0),
                ed.world.schematics[sel].bp.blocks.len(),
                ed.world.schematics[sel].def.file
            ))
            .small()
            .color(MUTED),
        );
        ui.label(
            RichText::new(
                "The viewport above previews the selected structure. Enable it in this biome below; the feature catalog entry is created automatically.",
            )
            .small()
            .color(MUTED),
        );
        let biome_idx = ed.biome.min(ed.world.biomes.len() - 1);
        structure_placement_ui(ui, ed, biome_idx, sel);
    }
    if !trees.is_empty() {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "{} tree models are painted with the Tree tool in the World editor.",
                trees.len()
            ))
            .small()
            .color(MUTED),
        );
    }
}

/// Stable feature id for the Model feature that places `key`/`label` from the Structures tab.
fn structure_feature_id(key: &str, label: &str) -> String {
    let base = if key.trim().is_empty() { label } else { key };
    let mut slug = String::new();
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('_') {
            slug.push('_');
        }
    }
    let slug = slug.trim_matches('_');
    if slug.is_empty() {
        "structure_model".to_string()
    } else {
        format!("structure_{slug}")
    }
}

/// Per-biome placement controls for one structure: enable it here, tune density/spacing/offset
/// overrides, and edit the shared Model feature knobs (rotation, surfaces, water rule, slope).
fn structure_placement_ui(ui: &mut egui::Ui, ed: &mut Editor, biome_idx: usize, entry_idx: usize) {
    let (key, label) = {
        let e = &ed.world.schematics[entry_idx];
        (e.def.key.clone(), e.def.label())
    };
    let fid = structure_feature_id(&key, &label);
    let biome_name = ed.world.biomes[biome_idx].name.clone();
    let use_idx = ed.world.biomes[biome_idx]
        .style
        .features
        .iter()
        .position(|u| u.feature == fid);

    ui.add_space(6.0);
    ui.separator();
    ui.label(RichText::new(format!("Placement in {biome_name}")).strong());

    if use_idx.is_none() {
        ui.label(
            RichText::new(
                "Not placed in this biome yet. Adding it creates a Model feature for this structure and enables it here with editable density, spacing and offset.",
            )
            .small()
            .color(MUTED),
        );
        if ui.button(format!("Add to {biome_name}")).clicked() {
            if !ed.world.features.iter().any(|d| d.id == fid) {
                ed.world.features.push(FeatureDef {
                    id: fid.clone(),
                    label: format!("Structure: {label}"),
                    kind: FeatureKind::Model,
                    models: vec![FeatureBlock {
                        name: key.clone(),
                        weight: 100,
                    }],
                    density: 8,
                    spacing: 24,
                    weight: 100,
                    rotate: true,
                    ..FeatureDef::default()
                });
            }
            ed.world.biomes[biome_idx].style.features.push(FeatureUse {
                feature: fid.clone(),
                ..FeatureUse::default()
            });
            ed.mark_dirty();
            ed.status = Some((format!("Placed {label} in {biome_name}."), false));
        }
        return;
    }
    let use_idx = use_idx.unwrap();

    let Some(def_idx) = ed.world.features.iter().position(|d| d.id == fid) else {
        ui.label(
            RichText::new(
                "This structure's feature is missing from the catalog; remove it and add it again.",
            )
            .small()
            .color(RED),
        );
        if ui.button(format!("Remove from {biome_name}")).clicked() {
            ed.world.biomes[biome_idx].style.features.remove(use_idx);
            ed.mark_dirty();
        }
        return;
    };

    let mut def = ed.world.features[def_idx].clone();
    let mut use_ = ed.world.biomes[biome_idx].style.features[use_idx].clone();

    // Per-biome overrides; the sliders show the resolved value and write it as an override.
    let mut use_changed = false;
    let mut density = def.density_for(&use_);
    let mut spacing = def.spacing_for(&use_);
    let mut weight = def.weight_for(&use_);
    let mut offset = def.offset_for(&use_);
    ui.label(RichText::new("Per-biome overrides").small().color(MUTED));
    egui::Grid::new(("structure_use_grid", entry_idx, biome_idx))
        .num_columns(2)
        .spacing([8.0, 3.0])
        .show(ui, |ui| {
            ui.label("Density");
            if ui
                .add(egui::Slider::new(&mut density, 0..=100).suffix(" %"))
                .changed()
            {
                use_.density = Some(density);
                use_changed = true;
            }
            ui.end_row();

            ui.label("Spacing");
            if ui
                .add(egui::Slider::new(&mut spacing, 1..=64).suffix(" blocks"))
                .changed()
            {
                use_.spacing = Some(spacing);
                use_changed = true;
            }
            ui.end_row();

            ui.label("Priority");
            if ui
                .add(egui::DragValue::new(&mut weight).range(0..=1000))
                .changed()
            {
                use_.weight = Some(weight);
                use_changed = true;
            }
            ui.end_row();

            ui.label("Offset");
            if ui
                .add(
                    egui::DragValue::new(&mut offset)
                        .range(-32..=32)
                        .suffix(" blocks"),
                )
                .changed()
            {
                use_.offset = Some(offset);
                use_changed = true;
            }
            ui.end_row();
        });
    ui.horizontal(|ui| {
        if ui
            .button("Reset overrides")
            .on_hover_text(
                "Fall back to the catalog feature's own density, spacing, priority and offset",
            )
            .clicked()
        {
            use_ = FeatureUse {
                feature: fid.clone(),
                ..FeatureUse::default()
            };
            use_changed = true;
        }
    });
    if use_changed {
        ed.world.biomes[biome_idx].style.features[use_idx] = use_;
        ed.mark_dirty();
    }

    // Shared feature knobs. The feature is dedicated to this structure, so these read as
    // per-structure placement settings while still applying wherever the feature is used.
    let mut def_changed = false;
    ui.add_space(6.0);
    ui.label(
        RichText::new("Feature placement (shared wherever this structure feature is used)")
            .small()
            .color(MUTED),
    );
    egui::Grid::new(("structure_def_grid", entry_idx))
        .num_columns(2)
        .spacing([8.0, 3.0])
        .show(ui, |ui| {
            ui.label("Rotation");
            def_changed |= ui
                .checkbox(&mut def.rotate, "Random 90-degree steps")
                .changed();
            ui.end_row();

            ui.label("Mirror");
            def_changed |= ui.checkbox(&mut def.mirror, "Randomly mirrored").changed();
            ui.end_row();

            ui.label("Surfaces");
            let mut surfaces = def.surfaces.join(", ");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut surfaces)
                        .desired_width(200.0)
                        .hint_text("grass, stone (empty = any)"),
                )
                .changed()
            {
                def.surfaces = surfaces
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                def_changed = true;
            }
            ui.end_row();

            ui.label("Max slope");
            def_changed |= ui
                .add(egui::DragValue::new(&mut def.max_slope).range(0..=8))
                .changed();
            ui.end_row();

            ui.label("Water");
            egui::ComboBox::from_id_salt(("structure_water", entry_idx))
                .selected_text(match def.water {
                    WaterRule::Dry => "Dry ground",
                    WaterRule::Any => "Any column",
                    WaterRule::Submerged => "Submerged only",
                })
                .show_ui(ui, |ui| {
                    def_changed |= ui
                        .selectable_value(&mut def.water, WaterRule::Dry, "Dry ground")
                        .changed();
                    def_changed |= ui
                        .selectable_value(&mut def.water, WaterRule::Any, "Any column")
                        .changed();
                    def_changed |= ui
                        .selectable_value(&mut def.water, WaterRule::Submerged, "Submerged only")
                        .changed();
                });
            ui.end_row();
        });
    if def_changed {
        ed.world.features[def_idx] = def;
        ed.mark_dirty();
    }

    ui.add_space(4.0);
    if ui.button(format!("Remove from {biome_name}")).clicked() {
        ed.world.biomes[biome_idx].style.features.remove(use_idx);
        ed.mark_dirty();
        ed.status = Some((format!("Removed {label} from {biome_name}."), false));
    }
}

/// Outcome of [`baked_features_ui`]: whether anything changed (mark the scene dirty) and whether
/// the user asked to expand the legacy density percentages into baked features.
#[derive(Default)]
struct FeatureUiResult {
    changed: bool,
    expand: bool,
}

/// One-line description of what a catalog feature stamps.
fn feature_summary(def: &FeatureDef) -> String {
    let short = |s: &str| s.strip_prefix("minecraft:").unwrap_or(s).to_string();
    match def.kind {
        FeatureKind::Patch => {
            let names: Vec<String> = def
                .blocks
                .iter()
                .filter(|b| b.weight > 0 && !b.name.trim().is_empty())
                .map(|b| short(&b.name))
                .collect();
            if names.is_empty() {
                "Patch: no blocks".to_string()
            } else {
                format!("Patch: {}", names.join(", "))
            }
        }
        FeatureKind::Model => {
            let names: Vec<String> = def
                .models
                .iter()
                .filter(|b| b.weight > 0 && !b.name.trim().is_empty())
                .map(|b| b.name.clone())
                .collect();
            if names.is_empty() {
                "Model: no models".to_string()
            } else {
                format!("Model: {}", names.join(", "))
            }
        }
        FeatureKind::Tree => format!("Tree: {}", def.tree),
    }
}

/// Scene-wide feature catalog editor: create, tune and delete the features biomes can reference.
/// Returns `(changed, deleted_id)`; the caller drops the deleted feature from every biome and marks
/// the scene dirty.
fn feature_catalog_ui(
    ui: &mut egui::Ui,
    catalog: &mut Vec<FeatureDef>,
    schematics: &[world::SchematicEntry],
    custom_names: &[String],
) -> (bool, Option<String>) {
    let mut changed = false;
    let mut removed: Option<String> = None;
    let mut remove_at: Option<usize> = None;
    ui.label(
        RichText::new(
            "The catalog is shared by every biome. Add \"to biome\" under Baked features once a feature exists here. Patches place weighted blocks on the surface, models stamp a schematic, trees grow a built-in shape.",
        )
        .small()
        .color(MUTED),
    );
    if catalog.is_empty() {
        ui.label(RichText::new("The catalog is empty.").small().color(MUTED));
    }
    for (i, def) in catalog.iter_mut().enumerate() {
        egui::CollapsingHeader::new(def.label())
            .id_salt(("feature_def", i))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!("id: {}", def.id))
                        .small()
                        .color(MUTED),
                );
                ui.horizontal(|ui| {
                    ui.label("Label");
                    if ui
                        .add(egui::TextEdit::singleline(&mut def.label).desired_width(180.0))
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Kind");
                    egui::ComboBox::from_id_salt(("feat_kind", i))
                        .selected_text(match def.kind {
                            FeatureKind::Patch => "Patch",
                            FeatureKind::Model => "Model",
                            FeatureKind::Tree => "Tree",
                        })
                        .show_ui(ui, |ui| {
                            for (kind, text) in [
                                (FeatureKind::Patch, "Patch"),
                                (FeatureKind::Model, "Model"),
                                (FeatureKind::Tree, "Tree"),
                            ] {
                                if ui.selectable_value(&mut def.kind, kind, text).changed() {
                                    changed = true;
                                }
                            }
                        });
                });

                // Kind-specific payloads.
                match def.kind {
                    FeatureKind::Patch => {
                        ui.label("Blocks (block state + weight)");
                        let mut remove_block: Option<usize> = None;
                        for (bi, b) in def.blocks.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut b.name)
                                            .desired_width(170.0)
                                            .hint_text("minecraft:grass"),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut b.weight)
                                            .range(1..=1000)
                                            .speed(1.0),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                                if ui.small_button("Remove").clicked() {
                                    remove_block = Some(bi);
                                }
                            });
                        }
                        if let Some(bi) = remove_block {
                            def.blocks.remove(bi);
                            changed = true;
                        }
                        if ui.button("Add block").clicked() {
                            def.blocks.push(FeatureBlock {
                                name: "minecraft:grass".into(),
                                weight: 10,
                            });
                            changed = true;
                        }
                        if !custom_names.is_empty() {
                            ui.label(
                                RichText::new(format!(
                                    "Custom blocks from the pixel editor (use as custom:<name>): {}",
                                    custom_names.join(", ")
                                ))
                                .small()
                                .color(MUTED),
                            );
                        }
                    }
                    FeatureKind::Model => {
                        ui.label("Models (schematic + weight)");
                        let mut remove_model: Option<usize> = None;
                        for (mi, m) in def.models.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                let current = if m.name.trim().is_empty() {
                                    "(pick a schematic)".to_string()
                                } else {
                                    m.name.clone()
                                };
                                egui::ComboBox::from_id_salt(("feat_model", i, mi))
                                    .selected_text(current)
                                    .width(160.0)
                                    .show_ui(ui, |ui| {
                                        for s in schematics {
                                            let label = s.def.label();
                                            if ui
                                                .selectable_value(&mut m.name, label.clone(), label)
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        }
                                    });
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut m.weight)
                                            .range(1..=1000)
                                            .speed(1.0),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                                if ui.small_button("Remove").clicked() {
                                    remove_model = Some(mi);
                                }
                            });
                        }
                        if let Some(mi) = remove_model {
                            def.models.remove(mi);
                            changed = true;
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Add model").clicked() {
                                def.models.push(FeatureBlock {
                                    name: schematics
                                        .first()
                                        .map(|s| s.def.label())
                                        .unwrap_or_default(),
                                    weight: 10,
                                });
                                changed = true;
                            }
                            if schematics.is_empty() {
                                ui.label(
                                    RichText::new("No schematics imported yet.")
                                        .small()
                                        .color(MUTED),
                                );
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut def.rotate, "Random rotation").changed() {
                                changed = true;
                            }
                            if ui.checkbox(&mut def.mirror, "Random mirror").changed() {
                                changed = true;
                            }
                        });
                    }
                    FeatureKind::Tree => {
                        ui.horizontal(|ui| {
                            ui.label("Tree");
                            egui::ComboBox::from_id_salt(("feat_tree", i))
                                .selected_text(def.tree.clone())
                                .show_ui(ui, |ui| {
                                    for t in ["oak", "birch", "spruce", "mixed"] {
                                        if ui
                                            .selectable_value(&mut def.tree, t.to_string(), t)
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label("Trunk");
                            if ui
                                .add(egui::DragValue::new(&mut def.trunk).range(0..=16))
                                .changed()
                            {
                                changed = true;
                            }
                            ui.label("Canopy");
                            if ui
                                .add(egui::DragValue::new(&mut def.canopy).range(0..=3))
                                .changed()
                            {
                                changed = true;
                            }
                        });
                    }
                }

                // Scatter knobs shared by every kind.
                ui.horizontal(|ui| {
                    ui.label("Density");
                    if ui
                        .add(
                            egui::DragValue::new(&mut def.density)
                                .range(0..=100)
                                .speed(1.0)
                                .suffix(" %"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label("Spacing");
                    if ui
                        .add(
                            egui::DragValue::new(&mut def.spacing)
                                .range(1..=32)
                                .speed(0.2)
                                .suffix(" blocks"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Priority");
                    if ui
                        .add(egui::DragValue::new(&mut def.weight).range(0..=9999))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label("Offset");
                    if ui
                        .add(
                            egui::DragValue::new(&mut def.offset)
                                .range(-32..=64)
                                .speed(0.2)
                                .suffix(" blocks"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label("Max slope");
                    if ui
                        .add(egui::DragValue::new(&mut def.max_slope).range(0..=32))
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Surfaces");
                    let mut surfaces = def.surfaces.join(", ");
                    if ui
                        .add(
                            egui::TextEdit::singleline(&mut surfaces)
                                .desired_width(200.0)
                                .hint_text("grass, stone (empty = any)"),
                        )
                        .changed()
                    {
                        def.surfaces = surfaces
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Water");
                    egui::ComboBox::from_id_salt(("feat_water", i))
                        .selected_text(match def.water {
                            WaterRule::Dry => "Dry ground",
                            WaterRule::Any => "Any column",
                            WaterRule::Submerged => "Submerged only",
                        })
                        .show_ui(ui, |ui| {
                            for (rule, text) in [
                                (WaterRule::Dry, "Dry ground"),
                                (WaterRule::Any, "Any column"),
                                (WaterRule::Submerged, "Submerged only"),
                            ] {
                                if ui.selectable_value(&mut def.water, rule, text).changed() {
                                    changed = true;
                                }
                            }
                        });
                });

                // Advanced: height band, clustering and scatter salt.
                egui::CollapsingHeader::new("Advanced")
                    .id_salt(("feature_adv", i))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let mut ranged = def.y_min.is_some() || def.y_max.is_some();
                            if ui.checkbox(&mut ranged, "Height range").changed() {
                                def.y_min = if ranged { Some(-64) } else { None };
                                def.y_max = if ranged { Some(320) } else { None };
                                changed = true;
                            }
                            if let (Some(min), Some(max)) = (def.y_min.as_mut(), def.y_max.as_mut())
                            {
                                if ui
                                    .add(egui::DragValue::new(min).range(-64..=320).suffix(" min"))
                                    .changed()
                                {
                                    changed = true;
                                }
                                if ui
                                    .add(egui::DragValue::new(max).range(-64..=320).suffix(" max"))
                                    .changed()
                                {
                                    changed = true;
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Cluster size");
                            if ui
                                .add(
                                    egui::DragValue::new(&mut def.cluster_scale)
                                        .range(0..=64)
                                        .suffix(" blocks"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            ui.label("Threshold");
                            if ui
                                .add(
                                    egui::DragValue::new(&mut def.cluster_threshold)
                                        .range(0..=100)
                                        .suffix(" %"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Salt");
                            if ui
                                .add(
                                    egui::DragValue::new(&mut def.salt)
                                        .range(0..=1_000_000u32)
                                        .speed(1.0),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            ui.label(
                                RichText::new("distinct values decorrelate identical features")
                                    .small()
                                    .color(MUTED),
                            );
                        });
                    });

                if ui.button("Delete feature").clicked() {
                    remove_at = Some(i);
                }
            });
    }
    if let Some(i) = remove_at {
        let id = catalog[i].id.clone();
        catalog.remove(i);
        removed = Some(id);
        changed = true;
    }
    if ui.button("New feature").clicked() {
        let mut n = catalog.len() + 1;
        let id = loop {
            let candidate = format!("feature_{n}");
            if catalog.iter().all(|f| f.id != candidate) {
                break candidate;
            }
            n += 1;
        };
        catalog.push(FeatureDef {
            id,
            label: "New feature".into(),
            ..Default::default()
        });
        changed = true;
    }
    (changed, removed)
}

/// Baked features section of the biome editor: the biome's list of catalog features and the
/// optional per-biome overrides for density, spacing, priority and offset.
fn baked_features_ui(
    ui: &mut egui::Ui,
    uses: &mut Vec<FeatureUse>,
    catalog: &[FeatureDef],
) -> FeatureUiResult {
    let mut out = FeatureUiResult::default();
    ui.label(
        RichText::new(
            "Stamped into the world on export. Density is the percent of candidate columns, spacing is the grid size in blocks, priority decides who wins overlaps, and a negative offset sinks models into the ground.",
        )
        .small()
        .color(MUTED),
    );
    if uses.is_empty() {
        ui.label(
            RichText::new("No baked features in this biome.")
                .small()
                .color(MUTED),
        );
    }
    let mut remove: Option<usize> = None;
    for (i, use_) in uses.iter_mut().enumerate() {
        let def = catalog.iter().find(|d| d.id == use_.feature);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let current = match def {
                    Some(d) => d.label(),
                    None if use_.feature.is_empty() => "(pick a feature)".to_string(),
                    None => format!("{} (missing)", use_.feature),
                };
                egui::ComboBox::from_id_salt(("baked_feature", i))
                    .selected_text(current)
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for d in catalog {
                            if ui
                                .selectable_value(&mut use_.feature, d.id.clone(), d.label())
                                .changed()
                            {
                                out.changed = true;
                            }
                        }
                    });
                if ui.small_button("Remove").clicked() {
                    remove = Some(i);
                }
            });
            let Some(def) = def else {
                return;
            };
            ui.label(RichText::new(feature_summary(def)).small().color(MUTED));

            // Density override (percent of candidates).
            ui.horizontal(|ui| {
                let mut on = use_.density.is_some();
                if ui.checkbox(&mut on, "Density").changed() {
                    use_.density = if on { Some(def.density) } else { None };
                    out.changed = true;
                }
                if let Some(v) = use_.density.as_mut() {
                    if ui
                        .add(
                            egui::DragValue::new(v)
                                .range(0..=100)
                                .speed(1.0)
                                .suffix(" %"),
                        )
                        .changed()
                    {
                        out.changed = true;
                    }
                } else {
                    ui.label(
                        RichText::new(format!("{} % (from catalog)", def.density))
                            .small()
                            .color(MUTED),
                    );
                }
            });

            // Spacing override (grid size in blocks).
            ui.horizontal(|ui| {
                let mut on = use_.spacing.is_some();
                if ui.checkbox(&mut on, "Spacing").changed() {
                    use_.spacing = if on { Some(def.spacing.max(1)) } else { None };
                    out.changed = true;
                }
                if let Some(v) = use_.spacing.as_mut() {
                    if ui
                        .add(
                            egui::DragValue::new(v)
                                .range(1..=32)
                                .speed(0.2)
                                .suffix(" blocks"),
                        )
                        .changed()
                    {
                        out.changed = true;
                    }
                } else {
                    ui.label(
                        RichText::new(format!("{} blocks (from catalog)", def.spacing.max(1)))
                            .small()
                            .color(MUTED),
                    );
                }
            });

            // Priority override (higher wins overlaps).
            ui.horizontal(|ui| {
                let mut on = use_.weight.is_some();
                if ui.checkbox(&mut on, "Priority").changed() {
                    use_.weight = if on { Some(def.weight) } else { None };
                    out.changed = true;
                }
                if let Some(v) = use_.weight.as_mut() {
                    if ui
                        .add(egui::DragValue::new(v).range(0..=9999).speed(1.0))
                        .changed()
                    {
                        out.changed = true;
                    }
                } else {
                    ui.label(
                        RichText::new(format!("{} (from catalog)", def.weight))
                            .small()
                            .color(MUTED),
                    );
                }
            });

            // Offset override (negative sinks).
            ui.horizontal(|ui| {
                let mut on = use_.offset.is_some();
                if ui.checkbox(&mut on, "Offset").changed() {
                    use_.offset = if on { Some(def.offset) } else { None };
                    out.changed = true;
                }
                if let Some(v) = use_.offset.as_mut() {
                    if ui
                        .add(
                            egui::DragValue::new(v)
                                .range(-32..=64)
                                .speed(0.2)
                                .suffix(" blocks"),
                        )
                        .changed()
                    {
                        out.changed = true;
                    }
                } else {
                    ui.label(
                        RichText::new(format!("{} blocks (from catalog)", def.offset))
                            .small()
                            .color(MUTED),
                    );
                }
            });
        });
    }
    if let Some(i) = remove {
        uses.remove(i);
        out.changed = true;
    }
    ui.horizontal(|ui| {
        if ui
            .button("Add to biome")
            .on_hover_text("Add a catalog feature to this biome.")
            .clicked()
        {
            uses.push(FeatureUse {
                feature: catalog.first().map(|d| d.id.clone()).unwrap_or_default(),
                ..Default::default()
            });
            out.changed = true;
        }
        if ui
            .button("Add from densities")
            .on_hover_text(
                "Turn the Plants / Flowers / Small trees / Trees percentages above into baked features with matching density overrides.",
            )
            .clicked()
        {
            out.expand = true;
        }
    });
    out
}

/// Make sure every terrain material appears in the ground mix so its weight can be edited.
fn ensure_ground_blocks(blocks: &mut Vec<GroundBlock>, mats: &[(String, String)]) {
    for (key, _) in mats {
        if !blocks.iter().any(|b| b.name.eq_ignore_ascii_case(key)) {
            blocks.push(GroundBlock {
                name: key.clone(),
                weight: 0,
            });
        }
    }
}

/// Draw one pattern cell (32x32) and return its click response.
fn pattern_cell(
    ui: &mut egui::Ui,
    selected: bool,
    tip: &str,
    draw: impl FnOnce(&egui::Painter, egui::Rect, Color32),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::click());
    let bg = if selected {
        Color32::from_rgb(54, 84, 138)
    } else if resp.hovered() {
        Color32::from_rgb(48, 53, 62)
    } else {
        Color32::from_rgb(30, 33, 39)
    };
    let p = ui.painter();
    p.rect_filled(rect, 0.0, bg);
    p.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(
            1.0_f32,
            if selected {
                ACCENT
            } else {
                Color32::from_rgb(58, 63, 72)
            },
        ),
        egui::StrokeKind::Inside,
    );
    draw(p, rect.shrink(5.0), Color32::from_rgb(196, 202, 214));
    resp.on_hover_text(tip)
}

fn swatch_grid(
    ui: &mut egui::Ui,
    items: &[(usize, String, [f32; 3])],
    selected: &mut usize,
    cols: usize,
) {
    egui::Grid::new(egui::Id::new(("swatch", items.len())))
        .min_col_width(22.0)
        .spacing([3.0, 3.0])
        .show(ui, |ui| {
            for (i, item) in items.iter().enumerate() {
                let (idx, name, rgb) = item;
                if swatch(ui, *selected == *idx, *rgb, 22.0)
                    .on_hover_text(name)
                    .clicked()
                {
                    *selected = *idx;
                }
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
}

fn swatch_grid_codes(
    ui: &mut egui::Ui,
    items: &[(u8, String, [f32; 3])],
    selected: &mut u8,
    cols: usize,
) {
    egui::Grid::new(egui::Id::new(("codes", items.len())))
        .min_col_width(22.0)
        .spacing([3.0, 3.0])
        .show(ui, |ui| {
            for (i, item) in items.iter().enumerate() {
                let (code, name, rgb) = item;
                if swatch(ui, *selected == *code, *rgb, 22.0)
                    .on_hover_text(name)
                    .clicked()
                {
                    *selected = *code;
                }
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
}

fn swatch(ui: &mut egui::Ui, selected: bool, rgb: [f32; 3], size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    let col = Color32::from_rgb(
        (rgb[0] * 255.0) as u8,
        (rgb[1] * 255.0) as u8,
        (rgb[2] * 255.0) as u8,
    );
    let p = ui.painter();
    p.rect_filled(rect, 0.0, col);
    p.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(
            if selected { 2.0_f32 } else { 1.0_f32 },
            if selected {
                ACCENT
            } else {
                Color32::from_rgb(60, 65, 74)
            },
        ),
        egui::StrokeKind::Inside,
    );
    resp
}

/// Run a background export job (shared by the editor and the "Export a maps folder" tab).
pub fn spawn_export_job(
    ctx: &egui::Context,
    opts: merna_core::ExportOptions,
    reference: Option<PathBuf>,
    do_verify: bool,
    cancel: CancelToken,
    tx: std::sync::mpsc::Sender<crate::JobMsg>,
) {
    let ctx_p = ctx.clone();
    let ctx_d = ctx.clone();
    std::thread::spawn(move || {
        let tx_p = tx.clone();
        let cb = move |p: &Progress| {
            let _ = tx_p.send(crate::JobMsg::Progress(p.clone()));
            ctx_p.request_repaint();
        };
        let t0 = Instant::now();
        let res = merna_core::export(&opts, Some(&cb), Some(&cancel));
        let mut outcome = Outcome {
            kind: JobKind::Export,
            cancelled: false,
            error: None,
            report: None,
            verify: None,
            elapsed_ms: 0.0,
        };
        match res {
            Ok(report) => {
                outcome.report = Some(report);
                if do_verify {
                    let vo = merna_core::VerifyOptions {
                        maps: opts.maps.clone(),
                        world: opts.out.clone(),
                        reference,
                        seed: opts.seed,
                    };
                    match merna_core::verify(&vo) {
                        Ok(v) => outcome.verify = Some(v),
                        Err(e) => {
                            outcome.error = Some(format!(
                                "export finished, but verification failed to run: {e}"
                            ))
                        }
                    }
                }
            }
            Err(e) => {
                let msg = e.to_string();
                if msg == "cancelled" {
                    outcome.cancelled = true;
                } else {
                    outcome.error = Some(msg);
                }
            }
        }
        outcome.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let _ = tx.send(crate::JobMsg::Done(outcome));
        ctx_d.request_repaint();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn editor(tool: Tool) -> Editor {
        let w = WorldMap::new_flat("t", "T", 64, 64, 70, 0, 0);
        let mut ed = Editor::from_world(w, None);
        ed.tool = tool;
        ed.radius = 12.0;
        ed.strength_pct = 100.0;
        ed.pattern = Pattern::Round;
        ed
    }

    /// The tree brush paints continuous preset areas (expanded at export time, not in editor).
    #[test]
    fn tree_brush_paints_preset_area_and_eraser_clears() {
        let mut ed = editor(Tool::Tree);
        ed.tree_kind = 2;
        ed.apply_dab(32.0, 32.0, 0.0);

        let painted = ed.world.tree.iter().filter(|&&t| t == 2).count();
        assert!(
            painted > 300,
            "expected continuous preset area, got {painted}"
        );

        ed.tree_kind = 0;
        ed.apply_dab(32.0, 32.0, 0.0);
        assert!(ed.world.tree.iter().all(|&t| t == 0));
    }

    #[test]
    fn new_biome_is_added_and_paintable() {
        let mut ed = editor(Tool::Biome);
        let before = ed.world.biomes.len();
        let idx = add_biome(&mut ed).unwrap();
        assert_eq!(idx, before);
        assert_eq!(ed.world.biomes.len(), before + 1);
        assert_eq!(ed.biome, idx);
        // New biomes start as editable custom biomes, not locked vanilla ones.
        let row = &ed.world.biomes[idx];
        assert_eq!(row.key, "new_biome");
        assert_eq!(row.name, "New biome");
        assert!(!is_vanilla_biome(&row.key));
        assert!(ed.world.biomes[..before].iter().all(|b| b.id != row.id));

        // A second new biome gets a free key and id too.
        let idx2 = add_biome(&mut ed).unwrap();
        assert_ne!(ed.world.biomes[idx2].key, "new_biome");
        assert_ne!(ed.world.biomes[idx2].id, ed.world.biomes[idx].id);

        // Paint the new biome and check the map stores its index.
        ed.biome = idx2;
        ed.apply_dab(32.0, 32.0, 0.0);
        assert!(ed.world.biome.iter().any(|&b| b as usize == idx2));
    }

    #[test]
    fn duplicate_biome_copies_the_style_under_an_editable_key() {
        let mut ed = editor(Tool::Biome);
        ed.world.biomes[0].style.trees = 42;
        ed.world.biomes[0].key = "plains".into();
        ed.biome = 0;
        let idx = duplicate_biome(&mut ed, 0).unwrap();
        assert_eq!(ed.biome, idx);
        assert_eq!(ed.world.biomes[idx].style.trees, 42);
        assert_eq!(ed.world.biomes[idx].name, "Plains copy");
        assert_eq!(ed.world.biomes[idx].key, "plains_copy");
        assert!(!is_vanilla_biome(&ed.world.biomes[idx].key));
    }

    #[test]
    fn vanilla_keys_are_locked_and_custom_namespaces_are_not() {
        // Bare vanilla keys and full `minecraft:` names are fixed vanilla biomes.
        assert!(is_vanilla_biome("plains"));
        assert!(is_vanilla_biome("minecraft:plains"));
        assert!(is_vanilla_biome("windswept_hills"));
        // Custom keys and non-vanilla namespaces stay editable.
        assert!(!is_vanilla_biome("new_biome"));
        assert!(!is_vanilla_biome("mypack:meadow"));
        assert!(!is_vanilla_biome("mypack:plains"));

        assert_eq!(
            split_biome_key("plains"),
            ("minecraft".into(), "plains".into())
        );
        assert_eq!(
            split_biome_key("mypack:meadow"),
            ("mypack".into(), "meadow".into())
        );
        // `minecraft` is stored bare (the exporter adds it); other namespaces are kept.
        assert_eq!(join_biome_key("minecraft", "plains"), "plains");
        assert_eq!(join_biome_key(" mypack ", " meadow "), "mypack:meadow");
        assert_eq!(join_biome_key("", "plains"), "plains");
    }

    #[test]
    fn vanilla_preset_sets_a_locked_key_and_a_free_id() {
        let mut ed = editor(Tool::Biome);
        let n = ed.world.biomes.len();
        // snowy_taiga (id 15) is not one of the default scene biomes.
        assert!(apply_vanilla_biome(
            &mut ed.world,
            0,
            "minecraft:snowy_taiga"
        ));
        assert_eq!(ed.world.biomes[0].key, "snowy_taiga");
        assert_eq!(ed.world.biomes[0].id, 15);
        assert!(is_vanilla_biome(&ed.world.biomes[0].key));
        // The preset uses the vanilla display name and exact vanilla colours.
        assert_eq!(ed.world.biomes[0].name, "Snowy Taiga");
        let snowy = vanilla_biome("snowy_taiga").unwrap();
        assert_eq!(ed.world.biomes[0].style.grass, snowy.grass);
        assert_eq!(ed.world.biomes[0].style.foliage, snowy.foliage);
        assert_eq!(ed.world.biomes[0].style.water, snowy.water);
        assert_eq!(ed.world.biomes[0].style.sky, snowy.sky);
        assert!(ed.world.biomes[0].style.features.is_empty());

        // forest (id 7) is already used by the default forest biome, so the preset takes the next
        // free id instead of creating a duplicate numeric id.
        assert!(apply_vanilla_biome(&mut ed.world, 0, "minecraft:forest"));
        assert_eq!(ed.world.biomes[0].key, "forest");
        assert_eq!(ed.world.biomes[0].name, "Forest");
        assert_ne!(ed.world.biomes[0].id, 7);
        assert!(ed.world.biomes[1..]
            .iter()
            .all(|b| b.id != ed.world.biomes[0].id));
        // Every biome still has a distinct numeric id.
        let mut ids: Vec<u16> = ed.world.biomes.iter().map(|b| b.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), ed.world.biomes.len());
        assert_eq!(ed.world.biomes.len(), n);
        // An unknown resource is ignored.
        assert!(!apply_vanilla_biome(&mut ed.world, 0, "mypack:meadow"));
    }

    #[test]
    fn deleting_a_biome_remaps_painted_columns() {
        let mut ed = editor(Tool::Biome);
        let n = ed.world.biomes.len();
        let last = n - 1;
        // Every column uses the last biome: removing an earlier one shifts it down by one.
        ed.world.biome.iter_mut().for_each(|b| *b = last as u8);
        assert!(remove_biome(&mut ed, 0));
        assert_eq!(ed.world.biomes.len(), n - 1);
        assert!(ed.world.biome.iter().all(|&b| b as usize == last - 1));

        // Columns painted with the removed biome fall back to biome 0.
        ed.world.biome.iter_mut().for_each(|b| *b = 0);
        assert!(remove_biome(&mut ed, 0));
        assert!(ed.world.biome.iter().all(|&b| b == 0));
    }

    #[test]
    fn cannot_delete_the_last_biome() {
        let mut ed = editor(Tool::Biome);
        while ed.world.biomes.len() > 1 {
            assert!(remove_biome(&mut ed, 0));
        }
        assert!(!remove_biome(&mut ed, 0));
        assert_eq!(ed.world.biomes.len(), 1);
    }

    #[test]
    fn cave_presets_fill_the_selected_biome() {
        let mut ed = editor(Tool::Biome);
        let n = ed.world.biomes.len();
        let sel = 0;

        // Lush caves become the real vanilla biome: fixed key/id, moss floor and a Y range.
        apply_cave_preset(&mut ed.world, sel, CavePreset::LushCaves).unwrap();
        let row = &ed.world.biomes[sel];
        assert_eq!(row.key, "lush_caves");
        assert_eq!(row.id, 50);
        assert!(row.style.under.enabled);
        assert_eq!(row.style.under.floor, "MOSS_BLOCK");
        assert_eq!(row.style.under.coverage, 65);
        assert_eq!((row.style.under.min_y, row.style.under.max_y), (-64, 32));

        // Dripstone caves keep id 49 and a dripstone floor.
        apply_cave_preset(&mut ed.world, sel, CavePreset::DripstoneCaves).unwrap();
        let row = &ed.world.biomes[sel];
        assert_eq!(row.key, "dripstone_caves");
        assert_eq!(row.id, 49);
        assert_eq!(row.style.under.floor, "DRIPSTONE_BLOCK");
        assert_eq!(row.style.under.max_y, 40);

        // The deep dark is a custom deep_dark biome restricted to the deepslate layer.
        apply_cave_preset(&mut ed.world, sel, CavePreset::DeepDark).unwrap();
        let row = &ed.world.biomes[sel];
        assert_eq!(row.key, "deep_dark");
        assert!(row.style.under.enabled);
        assert_eq!((row.style.under.min_y, row.style.under.max_y), (-64, -8));

        // Blank only enables the placement and leaves the rest of the biome alone.
        apply_cave_preset(&mut ed.world, sel, CavePreset::Custom).unwrap();
        let row = &ed.world.biomes[sel];
        assert_eq!(row.key, "deep_dark");
        assert!(row.style.under.enabled);
        assert_eq!(row.style.under.floor, "STONE");

        // No biome is added: the preset filled the selected one.
        assert_eq!(ed.world.biomes.len(), n);
    }

    #[test]
    fn add_underground_biome_appends_a_preset_biome() {
        let mut ed = editor(Tool::Biome);
        let n = ed.world.biomes.len();
        let idx = add_underground_biome(&mut ed, CavePreset::DripstoneCaves).unwrap();
        assert_eq!(ed.world.biomes.len(), n + 1);
        assert_eq!(idx, n);
        let row = &ed.world.biomes[idx];
        assert_eq!(row.key, "dripstone_caves");
        assert!(row.style.under.enabled);
        assert_eq!(BiomeTab::Underground, ed.biome_tab);
        assert_eq!(ed.biome, idx);
    }

    // -- global operations + layers along the editor boundary ---------------

    #[test]
    fn op_resize_keeps_layers_and_undo_restores_size() {
        let mut ed = editor(Tool::Height);
        // Add a layer and paint a height stroke into it.
        ed.layer_act(LayerPanelAct::Add);
        assert_eq!(ed.layers.len(), 1);
        ed.apply_dab(20.0, 20.0, 0.0);
        let painted = ed.layers.layers[0].height_at(20 * 64 + 20);
        assert!(painted.abs() > 0.5, "height delta {painted}");
        let h0 = ed.world.heights[20 * 64 + 20];
        assert!(
            (h0 - 70.0).abs() > 0.5,
            "composite did not show the stroke: {h0}"
        );

        // Resize bigger: the map carries layers, the old painter column stays at its new index.
        let spec = ResizeSpec {
            width: 96,
            height: 64,
            offset_x: 0,
            offset_z: 0,
            fill: FillMode::Constant,
            fill_height: 50,
            fill_material: 3,
            fill_biome: 1,
        };
        ed.op_resize(&spec).unwrap();
        assert_eq!((ed.world.width, ed.world.height), (96, 64));
        assert_eq!(ed.layers.len(), 1);
        let k_new = 20 * 96 + 20;
        assert!(ed.layers.layers[0].height_at(k_new as u32).abs() > 0.5);
        assert!((ed.world.heights[k_new] - 70.0).abs() > 0.5);
        // The grown area (x >= 64) is the constant fill in the base map.
        assert_eq!(ed.base_world().heights[20 * 96 + 80], 50.0);
        assert_eq!(ed.world.heights[20 * 96 + 80], 50.0);

        // Undo restores size, base map and the live layer stack.
        assert!(ed.undo());
        assert_eq!((ed.world.width, ed.world.height), (64, 64));
        assert_eq!(ed.layers.len(), 1);
        assert!(ed.layers.layers[0].height_at(20 * 64 + 20).abs() > 0.5);
        assert!(ed.undo(), "second undo removes the layer add");
        assert_eq!(ed.layers.len(), 0);
        assert!(!ed.layers_shown());
    }

    #[test]
    fn layer_water_and_material_strokes_composite_over_the_base() {
        let mut ed = editor(Tool::Water);
        ed.layer_act(LayerPanelAct::Add);
        ed.water_level = 90.0;
        ed.water_mode = WaterMode::Fill;
        ed.apply_dab(32.0, 32.0, 0.0);
        let k = 32 * 64 + 32;
        assert!(
            ed.layers.layers[0].water.contains_key(&(k as u32)),
            "water stroke did not land in the layer"
        );
        assert!(
            ed.world.water[k] > 70.5,
            "composite water = {}",
            ed.world.water[k]
        );
        // The base stays dry: hiding the layer removes the water.
        ed.layer_act(LayerPanelAct::SetVisible(0, false));
        assert!(
            ed.world.water[k] <= 70.0,
            "hidden layer still visible: {}",
            ed.world.water[k]
        );
        ed.layer_act(LayerPanelAct::SetVisible(0, true));

        // Material stroke into a second layer over the active one.
        ed.layer_act(LayerPanelAct::Add);
        assert_eq!(ed.layers.len(), 2);
        ed.tool = Tool::Material;
        ed.material = 3;
        ed.apply_dab(10.0, 10.0, 0.0);
        let km = 10 * 64 + 10;
        assert_eq!(ed.world.mat[km], 3);
        assert_eq!(ed.layers.layers[1].materials.get(&(km as u32)), Some(&3));
        // Opacity 0 on the top layer shows the layer below / the base.
        ed.layer_act(LayerPanelAct::SetOpacity(1, 0.0, true));
        assert_ne!(ed.world.mat[km], 3);
        ed.layer_act(LayerPanelAct::SetOpacity(1, 1.0, true));
        assert_eq!(ed.world.mat[km], 3);
    }

    #[test]
    fn op_cut_crop_and_close_gap_preserve_layers() {
        let mut ed = editor(Tool::Material);
        ed.layer_act(LayerPanelAct::Add);
        ed.material = 2;
        ed.apply_dab(48.0, 30.0, 0.0);
        let painted = |ed: &Editor, w: u32, x: u32, z: u32| {
            ed.layers.layers[0].materials.contains_key(&(z * w + x))
        };
        assert!(!ed.layers.layers[0].materials.is_empty());

        // Crop to the right half (x 32..64): the paint at x=48 moves to x=16.
        ed.op_cut(ops::Rect::new(32, 0, 64, 64), ops::CutMode::Crop, false, 70)
            .unwrap();
        assert_eq!((ed.world.width, ed.world.height), (32, 64));
        assert_eq!(ed.world.mat[30 * 32 + 16], 2);
        assert!(painted(&ed, 32, 16, 30));
        assert!(ed.undo());
        assert_eq!((ed.world.width, ed.world.height), (64, 64));

        // CloseGap a 16-wide vertical band at x 24..40: paint right of the band slides left.
        ed.op_cut(
            ops::Rect::new(24, 0, 40, 64),
            ops::CutMode::CloseGap,
            false,
            70,
        )
        .unwrap();
        assert_eq!((ed.world.width, ed.world.height), (48, 64));
        assert_eq!(ed.world.mat[30 * 48 + 32], 2, "paint should slide 16 left");
        assert!(painted(&ed, 48, 32, 30));
        // The band itself is gone.
        let band_col = 30 * 48 + 20;
        assert_ne!(ed.world.mat[band_col], 2);
        assert!(!ed.layers.layers[0].materials.values().any(|_| false));
        assert!(ed.undo());
        assert_eq!((ed.world.width, ed.world.height), (64, 64));
        assert!(painted(&ed, 64, 48, 30));
    }

    #[test]
    fn op_cut_chunks_is_one_undo_step_and_carries_layers() {
        let mut ed = editor(Tool::Material);
        ed.layer_act(LayerPanelAct::Add);
        // Paint in chunk (3,1) and chunk (1,1) on a 64 x 64 map (4 x 4 chunks).
        ed.layers.layers[0].materials.insert(30 * 64 + 48, 2);
        ed.layers.layers[0].materials.insert(30 * 64 + 20, 3);
        ed.refresh_layers();
        let paints = |ed: &Editor, k: u32| ed.layers.layers[0].materials.contains_key(&k);

        // Fill hole on a free-shape selection: chunks (3,1) and (0,0).
        let mut sel = ops::ChunkSel::for_map(64, 64);
        sel.set(3, 1, true);
        sel.set(0, 0, true);
        let undos = ed.undo.len();
        ed.op_cut_chunks(&sel, ops::CutMode::FillHole, 55).unwrap();
        assert_eq!(ed.undo.len(), undos + 1, "cut must be a single undo step");
        assert_eq!((ed.world.width, ed.world.height), (64, 64));
        assert_eq!(ed.base_world().heights[30 * 64 + 48], 55.0);
        assert_eq!(ed.base_world().heights[30 * 64 + 20], 70.0);
        assert!(
            !paints(&ed, 30 * 64 + 48),
            "paint in a removed chunk is gone"
        );
        assert!(paints(&ed, 30 * 64 + 20), "paint outside the cut stays");
        assert!(ed.undo());
        assert_eq!(ed.base_world().heights[30 * 64 + 48], 70.0);
        assert!(paints(&ed, 30 * 64 + 48));

        // Close gap on a chunk band (x 16..32, full height): the map gets 16 blocks narrower
        // and the paint at x=48 slides left to x=32.
        let mut band = ops::ChunkSel::for_map(64, 64);
        band.set_chunk_rect(1, 0, 2, 4);
        ed.op_cut_chunks(&band, ops::CutMode::CloseGap, 70).unwrap();
        assert_eq!((ed.world.width, ed.world.height), (48, 64));
        assert!(paints(&ed, 30 * 48 + 32), "paint should slide 16 left");
        assert_eq!(ed.world.mat[30 * 48 + 32], 2);
        assert!(ed.undo());
        assert_eq!((ed.world.width, ed.world.height), (64, 64));
        assert!(paints(&ed, 30 * 64 + 48));
        assert_eq!(ed.world.mat[30 * 64 + 48], 2);

        // Non-rectangular Close gap is refused without leaving an undo step behind.
        let mut free = ops::ChunkSel::for_map(64, 64);
        free.set(0, 0, true);
        free.set(1, 0, true);
        free.set(0, 1, true);
        let undos = ed.undo.len();
        assert!(ed.op_cut_chunks(&free, ops::CutMode::CloseGap, 70).is_err());
        assert_eq!(ed.undo.len(), undos);
        // Inverting a single-chunk selection selects the other 15 chunks (still not a rectangle).
        free.clear();
        free.set(1, 1, true);
        free.invert();
        assert_eq!(free.count(), 15);
        assert!(free.as_rect().is_none());
    }

    #[test]
    fn op_cut_and_resize_cuts_first_then_resizes_as_one_undo_step() {
        let mut ed = editor(Tool::Material);
        ed.layer_act(LayerPanelAct::Add);
        ed.layers.layers[0].materials.insert(5 * 64 + 5, 2); // chunk (0,0) - cut
        ed.layers.layers[0].materials.insert(20 * 64 + 20, 3); // chunk (1,1) - kept
        ed.refresh_layers();
        let paints = |ed: &Editor, k: u32| ed.layers.layers[0].materials.contains_key(&k);

        let mut sel = ops::ChunkSel::for_map(64, 64);
        sel.set(0, 0, true);
        let spec = ResizeSpec {
            width: 32,
            height: 32,
            offset_x: 0,
            offset_z: 0,
            fill: FillMode::Clamp,
            fill_height: 70,
            fill_material: 0,
            fill_biome: 0,
        };
        let undos = ed.undo.len();
        ed.op_cut_and_resize(&sel, ops::CutMode::FillHole, 55, &spec)
            .unwrap();
        assert_eq!(ed.undo.len(), undos + 1, "cut + resize is one undo step");
        assert_eq!((ed.world.width, ed.world.height), (32, 32));
        // Chunk (0,0) was flattened to 55 before the resize kept the top-left 32 x 32.
        assert_eq!(ed.base_world().heights[5 * 32 + 5], 55.0);
        assert_eq!(ed.base_world().heights[20 * 32 + 20], 70.0);
        assert!(!paints(&ed, 5 * 32 + 5), "paint in the cut chunk is gone");
        assert!(paints(&ed, 20 * 32 + 20), "paint in the kept area stays");

        // One undo restores both the cut and the resize (size, height and layer paint).
        assert!(ed.undo());
        assert_eq!((ed.world.width, ed.world.height), (64, 64));
        assert_eq!(ed.base_world().heights[5 * 64 + 5], 70.0);
        assert!(paints(&ed, 5 * 64 + 5));
        assert!(paints(&ed, 20 * 64 + 20));

        // With an empty selection the op is a plain resize.
        let empty = ops::ChunkSel::for_map(64, 64);
        let spec48 = ResizeSpec {
            width: 48,
            height: 48,
            ..spec.clone()
        };
        ed.op_cut_and_resize(&empty, ops::CutMode::FillHole, 55, &spec48)
            .unwrap();
        assert_eq!((ed.world.width, ed.world.height), (48, 48));
        assert_eq!(ed.base_world().heights[5 * 48 + 5], 70.0);
        assert!(paints(&ed, 5 * 48 + 5));

        // Cutting every chunk is refused before any undo snapshot is taken.
        let mut all = ops::ChunkSel::for_map(48, 48);
        all.select_all();
        let undos = ed.undo.len();
        assert!(ed
            .op_cut_and_resize(&all, ops::CutMode::FillHole, 55, &spec48)
            .is_err());
        assert_eq!(ed.undo.len(), undos);
    }

    #[test]
    fn op_global_edits_the_base_under_layers_and_undoes() {
        let mut ed = editor(Tool::Height);
        // Build a spike in the base map.
        for z in 30..34 {
            for x in 30..34 {
                ed.world.heights[z * 64 + x] = 120.0;
            }
        }
        let before = ed.world.heights.clone();
        ed.op_global(GlobalOp::Smooth, 4.0, 1).unwrap();
        let peak = ed.world.heights[31 * 64 + 31];
        assert!(peak < 115.0, "smooth did not lower the spike: {peak}");
        assert_ne!(before, ed.world.heights);
        assert!(ed.undo());
        assert_eq!(ed.world.heights, before);
    }

    fn river_deltas_for_test(water: f32, mat: u8) -> merna_build::rivers::RiverDeltas {
        use merna_build::rivers::{RiverDeltas, RiverStats};
        let mut d = RiverDeltas::default();
        // A 10-cell channel on row 5: cells 10..15 carry water, 15..20 are a dry bed.
        for x in 10..20u32 {
            let i = 5 * 64 + x;
            d.heights.push((i, 60.0));
            d.water.push((i, if x < 15 { water } else { f32::NAN }));
            d.mat.push((i, mat));
            d.biome.push((i, 3));
        }
        d.stats = RiverStats {
            water_cells: 5,
            stream_bed_cells: 5,
            ..Default::default()
        };
        d
    }

    #[test]
    fn op_river_apply_is_one_undo_step_per_dialog_session() {
        let mut ed = editor(Tool::Height);
        ed.dlg_river = Some(crate::river::RiverDialog::new(
            &egui::Context::default(),
            &ed.saved_dir,
        ));
        let before = (
            ed.world.heights.clone(),
            ed.world.water.clone(),
            ed.world.mat.clone(),
            ed.world.biome.clone(),
        );
        ed.op_river_apply(&river_deltas_for_test(61.0, 2));
        assert_eq!(ed.world.heights[5 * 64 + 10], 60.0);
        assert_eq!(ed.world.water[5 * 64 + 10], 61.0);
        // Dry stream bed cells are not water: their water level sits at the new ground.
        assert_eq!(ed.world.water[5 * 64 + 16], 60.0);
        assert_eq!(ed.world.mat[5 * 64 + 10], 2);
        assert_eq!(ed.world.biome[5 * 64 + 10], 3);
        assert_eq!(ed.undo.len(), 1);
        // A second Apply in the same dialog session rewrites the same cells instead of
        // stacking on top, and does not push another undo step.
        ed.op_river_apply(&river_deltas_for_test(62.0, 4));
        assert_eq!(ed.world.water[5 * 64 + 10], 62.0);
        assert_eq!(ed.world.mat[5 * 64 + 10], 4);
        assert_eq!(ed.undo.len(), 1);
        // The single undo step restores the map as it was before the first Apply.
        assert!(ed.undo());
        assert_eq!(ed.world.heights, before.0);
        assert_eq!(ed.world.water, before.1);
        assert_eq!(ed.world.mat, before.2);
        assert_eq!(ed.world.biome, before.3);
    }

    #[test]
    fn op_river_apply_edits_the_base_under_layers() {
        let mut ed = editor(Tool::Height);
        ed.dlg_river = Some(crate::river::RiverDialog::new(
            &egui::Context::default(),
            &ed.saved_dir,
        ));
        ed.layer_act(LayerPanelAct::Add);
        assert!(ed.base.is_some());
        let base_row_before: Vec<f32> = (10..20)
            .map(|x| ed.base.as_ref().unwrap().heights[5 * 64 + x])
            .collect();
        let rev = ed.layer_rev;
        ed.op_river_apply(&river_deltas_for_test(61.0, 2));
        let base = ed.base.as_ref().unwrap();
        for x in 10..20usize {
            assert_eq!(base.heights[5 * 64 + x], 60.0);
            assert_eq!(base.mat[5 * 64 + x], 2);
        }
        assert_ne!(
            (10..20)
                .map(|x| base.heights[5 * 64 + x])
                .collect::<Vec<f32>>(),
            base_row_before
        );
        // The composite was refreshed and the views were told to redraw.
        assert!(rev != ed.layer_rev);
        assert_eq!(ed.world.heights[5 * 64 + 10], 60.0);
        assert!(ed.undo());
        assert_eq!(ed.layers.len(), 1);
        assert_eq!(
            (10..20)
                .map(|x| ed.base.as_ref().unwrap().heights[5 * 64 + x])
                .collect::<Vec<f32>>(),
            base_row_before
        );
    }

    #[test]
    fn saving_bakes_layers_and_loading_keeps_the_scene_self_contained() {
        let mut ed = editor(Tool::Height);
        ed.layer_act(LayerPanelAct::Add);
        ed.apply_dab(16.0, 16.0, 0.0);
        ed.layer_act(LayerPanelAct::Add);
        ed.tool = Tool::Material;
        ed.material = 4;
        ed.apply_dab(48.0, 48.0, 0.0);
        let shown_peak = ed.world.heights[16 * 64 + 16];
        let shown_mat = ed.world.mat[48 * 64 + 48];
        assert_eq!(ed.layers.len(), 2);
        assert!(shown_peak > 70.5, "height stroke shown: {shown_peak}");

        let dir =
            std::env::temp_dir().join(format!("merna_layers_bake_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // Saving bakes every layer into the rasters: the scene on disk is always
        // self-contained (the core exporter only reads the PNGs, so layers never live in
        // meta.json).
        let merged = ed.bake_layers_for_save();
        assert_eq!(merged, 2);
        assert!(!ed.layers_shown());
        assert!(ed.layers.is_empty());
        ed.world.save(&dir).unwrap();
        let back = WorldMap::load(&dir).unwrap();
        assert!(
            back.layers.is_none(),
            "layers must not persist in meta.json"
        );
        // 8-bit PNG quantisation rounds heights slightly, so compare with a small tolerance.
        assert!(
            (back.heights[16 * 64 + 16] - shown_peak).abs() < 0.1,
            "baked height {} vs shown {shown_peak}",
            back.heights[16 * 64 + 16]
        );
        assert_eq!(back.mat[48 * 64 + 48], shown_mat);

        // Export stages a baked copy without destroying the editor's live layers.
        let mut ed2 = editor(Tool::Height);
        ed2.layer_act(LayerPanelAct::Add);
        ed2.apply_dab(16.0, 16.0, 0.0);
        let peak2 = ed2.world.heights[16 * 64 + 16];
        let (stage, baked) = ed2.baked_save_map();
        assert_eq!(baked, 1);
        assert!(stage.layers.is_none());
        assert!(
            (stage.heights[16 * 64 + 16] - peak2).abs() < 0.1,
            "staged height {} vs shown {peak2}",
            stage.heights[16 * 64 + 16]
        );
        // The editor itself still has the layer live and shown.
        assert_eq!(ed2.layers.len(), 1);
        assert!(ed2.layers_shown());
        stage.save(&dir).unwrap();
        let staged = WorldMap::load(&dir).unwrap();
        assert!(staged.layers.is_none());
        assert!(
            (staged.heights[16 * 64 + 16] - peak2).abs() < 0.1,
            "staged reload {} vs shown {peak2}",
            staged.heights[16 * 64 + 16]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn layer_merge_and_duplicate_round_trip() {
        let mut ed = editor(Tool::Height);
        ed.layer_act(LayerPanelAct::Add);
        ed.apply_dab(20.0, 20.0, 0.0);
        let peak = ed.world.heights[20 * 64 + 20];
        ed.layer_act(LayerPanelAct::Duplicate(0));
        assert_eq!(ed.layers.len(), 2);
        // Two identical layers add up: the composite is taller than one.
        assert!(ed.world.heights[20 * 64 + 20] > peak + 0.5);
        // Merging all visible layers bakes both into the base and empties the stack.
        ed.layer_act(LayerPanelAct::MergeAll);
        assert_eq!(ed.layers.len(), 0);
        assert!(!ed.layers_shown());
        assert!(ed.world.heights[20 * 64 + 20] > peak + 0.5);
        // The merge was one undo step.
        assert!(ed.undo());
        assert_eq!(ed.layers.len(), 2);
    }
}
