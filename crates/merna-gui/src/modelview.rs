//! Review tab: a rotatable textured 3D view of an imported structure or tree.
//!
//! Loads any format [`merna_core::schem`] understands (`.schem`, `.nbt`, `.schematic`,
//! `.litematic`) with the viewer's looser size caps, so a build far too large to stamp into a scene
//! can still be reviewed. Very large models are drawn at a reduced detail (one cell per `N` blocks)
//! so a 3.4-million-block build stays interactive; the cell size is shown in the overlay.
//!
//! Faces are hidden-face culled once at load; the per-frame work is projecting the remaining quads
//! and drawing them through a resource-pack atlas. Without a pack the blocks fall back to the flat
//! colours from [`crate::world::block_color`].

use crate::textures::{self, FaceTex, TexturePack};
use crate::view3d::{self, Basis, Camera3d, Quad, V3};
use eframe::egui::{self, Align2, Color32, FontId, Rect, RichText, Sense, Shape, Vec2};
use merna_core::schem::{self, Blueprint};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver, TryRecvError};

/// Coarse cells a model is decimated towards before rendering (higher = sharper, slower).
const CELL_TARGET: i64 = 240_000;
/// Hard cap on visible faces so a pathological model cannot stall the frame.
const MAX_FACES: usize = 900_000;

/// One visible voxel face, in coarse-cell coordinates.
#[derive(Clone, Copy)]
pub struct Face {
    pub cell: [i32; 3],
    pub block: u16,
    /// Box index within the palette block's [`Geom::boxes`].
    pub sub: u16,
    /// 0 = up, 1 = down, 2 = +x, 3 = -x, 4 = +z, 5 = -z; 6/7 = the two crossed quads.
    pub dir: u8,
}

/// A unit-cube box: minimum and maximum corners in `0..1` cell space.
pub type Box3 = ([f32; 3], [f32; 3]);

/// How a palette block is drawn. Non-cube blocks are approximations of the vanilla block model so
/// lanterns, plants, slabs and stairs do not appear as solid cubes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BlockShape {
    /// A full opaque cube (the default).
    Cube,
    /// A full cube with alpha cutout (leaves, azalea): drawn double-sided and not culled against
    /// other cutout blocks, so the canopy shows depth through the transparent pixels.
    Cutout,
    /// Two crossed quads (grass, ferns, flowers, saplings, chains, torches).
    Cross,
    /// A small centred box (lanterns, candles).
    Lantern,
    /// A thin floor layer (carpets, lily pads).
    Carpet,
    /// A half-height slab (bottom, top or double).
    Slab,
    /// A stair: the lower half plus an upper half on one side.
    Stairs,
    /// A thin full-height post (walls, fences).
    Post,
    /// A thin box (closed trapdoors).
    Trapdoor,
}

/// Per-palette drawing geometry: the shape and its boxes in unit-cube coordinates.
#[derive(Clone)]
pub struct Geom {
    pub shape: BlockShape,
    pub boxes: Vec<Box3>,
    /// Optional per-box face UV rectangles (`[u0, v0, u1, v1]` in `0..1` texture space), indexed by
    /// box then by direction (0 = up, 1 = down, 2 = +x, 3 = -x, 4 = +z, 5 = -z). Used by blocks
    /// whose texture packs several parts into one image (the lantern). `None` = the whole tile.
    pub uvs: Option<Vec<[[f32; 4]; 6]>>,
}

impl Geom {
    /// Classify a block state name and its properties into drawable geometry.
    fn for_block(name: &str, props: &[(String, String)]) -> Geom {
        let n = strip_ns(name);
        let shape = shape_of(&n, props);
        let mut uvs = None;
        let boxes = match shape {
            // The azalea bushes are shorter than a full block: their leaves start above the roots.
            BlockShape::Cutout if n == "azalea" || n == "flowering_azalea" => {
                vec![([0.0, 5.0 / 16.0, 0.0], [1.0, 1.0, 1.0])]
            }
            BlockShape::Cube | BlockShape::Cutout => vec![([0.0, 0.0, 0.0], [1.0, 1.0, 1.0])],
            BlockShape::Lantern => {
                // Vanilla `template_lantern`: a 6x7x6 body, a 4x2 cap and a small hook, each face
                // sampling its own region of the lantern texture (the texture packs the body, the
                // cap and the hook into one 16x16 image). A hanging lantern sits one pixel higher
                // and its hook reaches up to the ceiling.
                let s = 1.0 / 16.0;
                let side_body = [0.0, 2.0 * s, 6.0 * s, 9.0 * s];
                let end_body = [0.0, 9.0 * s, 6.0 * s, 15.0 * s];
                let side_cap = [1.0 * s, 0.0, 5.0 * s, 2.0 * s];
                let end_cap = [1.0 * s, 10.0 * s, 5.0 * s, 14.0 * s];
                let (dy, hook_lo, hook_hi, hook_uv) = if prop(props, "hanging") == "true" {
                    (1.0, 10.0, 16.0, [11.0 * s, 6.0 * s, 14.0 * s, 12.0 * s])
                } else {
                    (0.0, 9.0, 11.0, [11.0 * s, 1.0 * s, 14.0 * s, 5.0 * s])
                };
                uvs = Some(vec![
                    [
                        end_body, end_body, side_body, side_body, side_body, side_body,
                    ],
                    [end_cap, end_cap, side_cap, side_cap, side_cap, side_cap],
                    [hook_uv, hook_uv, hook_uv, hook_uv, hook_uv, hook_uv],
                ]);
                vec![
                    (
                        [5.0 * s, dy * s, 5.0 * s],
                        [11.0 * s, (dy + 7.0) * s, 11.0 * s],
                    ),
                    (
                        [6.0 * s, (dy + 7.0) * s, 6.0 * s],
                        [10.0 * s, (dy + 9.0) * s, 10.0 * s],
                    ),
                    (
                        [6.5 * s, hook_lo * s, 6.5 * s],
                        [9.5 * s, hook_hi * s, 9.5 * s],
                    ),
                ]
            }
            BlockShape::Carpet => vec![([0.0, 0.0, 0.0], [1.0, 1.0 / 16.0, 1.0])],
            BlockShape::Slab => match prop(props, "type") {
                "top" => vec![([0.0, 0.5, 0.0], [1.0, 1.0, 1.0])],
                "double" => vec![([0.0, 0.0, 0.0], [1.0, 1.0, 1.0])],
                _ => vec![([0.0, 0.0, 0.0], [1.0, 0.5, 1.0])],
            },
            BlockShape::Stairs => stairs_boxes(props),
            BlockShape::Post => vec![(
                [4.0 / 16.0, 0.0, 4.0 / 16.0],
                [12.0 / 16.0, 1.0, 12.0 / 16.0],
            )],
            BlockShape::Trapdoor => {
                if prop(props, "half") == "top" {
                    vec![([0.0, 13.0 / 16.0, 0.0], [1.0, 1.0, 1.0])]
                } else {
                    vec![([0.0, 0.0, 0.0], [1.0, 3.0 / 16.0, 1.0])]
                }
            }
            BlockShape::Cross => Vec::new(),
        };
        Geom { shape, boxes, uvs }
    }

    /// Leaves and crossed quads are drawn from both sides.
    fn double_sided(&self) -> bool {
        matches!(self.shape, BlockShape::Cutout | BlockShape::Cross)
    }

    /// The atlas sub-rectangle for one box face, when the block's texture packs several parts into
    /// one image (the lantern). `None` = sample the whole tile.
    fn face_uv(&self, sub: usize, dir: u8) -> Option<[f32; 4]> {
        let uvs = self.uvs.as_ref()?;
        uvs.get(sub).map(|faces| faces[(dir as usize).min(5)])
    }

    /// Full cubes are the only blocks that hide their neighbours' faces.
    fn opaque(&self) -> bool {
        self.shape == BlockShape::Cube
    }
}

/// A model prepared for drawing: decimated face list plus the info the overlay shows.
pub struct RenderModel {
    pub name: String,
    pub size: [i32; 3],
    pub blocks: usize,
    /// Blocks per render cell (1 = full detail).
    pub stride: i32,
    pub center: [f32; 3],
    pub half: f32,
    /// Block name per palette entry (used to look up pack textures).
    pub palette: Vec<String>,
    /// Drawing geometry per palette entry (parallel to `palette`).
    pub geom: Vec<Geom>,
    pub faces: Vec<Face>,
    pub truncated: bool,
}

impl RenderModel {
    /// Decimate and face-cull a parsed blueprint once, so the frame loop only projects quads.
    fn build(bp: Blueprint) -> RenderModel {
        let [w, h, l] = bp.size;
        let mut stride = 1i32;
        while (w as i64 / stride as i64) * (h as i64 / stride as i64) * (l as i64 / stride as i64)
            > CELL_TARGET
        {
            stride += 1;
            if stride >= 64 {
                break;
            }
        }
        let stride = stride.max(1);

        let geom: Vec<Geom> = bp
            .palette
            .iter()
            .map(|d| Geom::for_block(&d.name, &d.props))
            .collect();
        // 0 = air/partial, 1 = opaque cube, 2 = cutout foliage.
        let class: Vec<u8> = geom
            .iter()
            .map(|g| {
                if g.opaque() {
                    1
                } else if g.shape == BlockShape::Cutout {
                    2
                } else {
                    0
                }
            })
            .collect();

        // Coarse occupancy: the first block that lands in a cell colours it.
        let mut occ: HashMap<(i32, i32, i32), u16> = HashMap::new();
        for b in &bp.blocks {
            let key = (
                b.x as i32 / stride,
                b.y as i32 / stride,
                b.z as i32 / stride,
            );
            occ.entry(key).or_insert(b.block);
        }

        const DIRS: [[i32; 3]; 6] = [
            [0, 1, 0],
            [0, -1, 0],
            [1, 0, 0],
            [-1, 0, 0],
            [0, 0, 1],
            [0, 0, -1],
        ];
        let mut faces = Vec::with_capacity(occ.len().min(MAX_FACES));
        let mut truncated = false;
        'outer: for (&(x, y, z), &blk) in &occ {
            let g = &geom[blk as usize];
            let c = class[blk as usize];
            if g.shape == BlockShape::Cross {
                // Two crossed quads per plant, drawn from both sides.
                for dir in 6..8u8 {
                    faces.push(Face {
                        cell: [x, y, z],
                        block: blk,
                        sub: 0,
                        dir,
                    });
                    if faces.len() >= MAX_FACES {
                        truncated = true;
                        break 'outer;
                    }
                }
                continue;
            }
            for (sub, (lo, hi)) in g.boxes.iter().enumerate() {
                for (dir, d) in DIRS.iter().enumerate() {
                    // Only faces sitting on a cell boundary can be hidden by a neighbour.
                    let boundary = match dir {
                        0 => hi[1] >= 0.999,
                        1 => lo[1] <= 0.001,
                        2 => hi[0] >= 0.999,
                        3 => lo[0] <= 0.001,
                        4 => hi[2] >= 0.999,
                        _ => lo[2] <= 0.001,
                    };
                    if boundary {
                        if let Some(&nblk) = occ.get(&(x + d[0], y + d[1], z + d[2])) {
                            let nc = class[nblk as usize];
                            // Cull behind opaque cubes, and between two cutout blocks (avoids
                            // doubled interior faces while letting leaves show depth).
                            if nc == 1 || (c == 2 && nc == 2) {
                                continue;
                            }
                        }
                    }
                    faces.push(Face {
                        cell: [x, y, z],
                        block: blk,
                        sub: sub as u16,
                        dir: dir as u8,
                    });
                    if faces.len() >= MAX_FACES {
                        truncated = true;
                        break 'outer;
                    }
                }
            }
        }

        let center = [w as f32 / 2.0, h as f32 / 2.0, l as f32 / 2.0];
        let half = ((w.max(h).max(l)) as f32 / 2.0).max(1.0);
        RenderModel {
            name: bp.name,
            size: bp.size,
            blocks: bp.blocks.len(),
            stride,
            center,
            half,
            palette: bp.palette.iter().map(|d| d.name.clone()).collect(),
            geom,
            faces,
            truncated,
        }
    }
}

/// Strip `minecraft:` and any block-state suffix.
fn strip_ns(name: &str) -> String {
    name.split('[')
        .next()
        .unwrap_or(name)
        .trim()
        .trim_start_matches("minecraft:")
        .to_ascii_lowercase()
}

/// A block-state property value (`""` when absent).
fn prop<'a>(props: &'a [(String, String)], key: &str) -> &'a str {
    props
        .iter()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
        .unwrap_or("")
}

/// Classify a base block name (no namespace) into a drawable shape.
fn shape_of(n: &str, props: &[(String, String)]) -> BlockShape {
    if n.ends_with("_leaves")
        || n.ends_with("_wart_block")
        || n == "azalea"
        || n == "flowering_azalea"
    {
        return BlockShape::Cutout;
    }
    if n.ends_with("_lantern") || n == "lantern" {
        return BlockShape::Lantern;
    }
    if n.ends_with("_chain") || n == "chain" {
        return BlockShape::Cross;
    }
    if n.ends_with("_carpet") || n == "lily_pad" {
        return BlockShape::Carpet;
    }
    if n.ends_with("_slab") {
        return BlockShape::Slab;
    }
    if n.ends_with("_stairs") {
        return BlockShape::Stairs;
    }
    if n.ends_with("_wall") || (n.ends_with("_fence") && !n.ends_with("_fence_gate")) {
        return BlockShape::Post;
    }
    if n.ends_with("_trapdoor") {
        return BlockShape::Trapdoor;
    }
    if is_cross(n) {
        return BlockShape::Cross;
    }
    let _ = props;
    BlockShape::Cube
}

/// Plants and other blocks drawn as two crossed quads.
fn is_cross(n: &str) -> bool {
    matches!(
        n,
        "short_grass"
            | "tall_grass"
            | "fern"
            | "large_fern"
            | "dead_bush"
            | "seagrass"
            | "tall_seagrass"
            | "kelp"
            | "kelp_plant"
            | "sugar_cane"
            | "sweet_berry_bush"
            | "bamboo"
            | "wheat"
            | "carrots"
            | "potatoes"
            | "beetroots"
            | "torch"
            | "wall_torch"
            | "soul_torch"
            | "soul_wall_torch"
            | "redstone_torch"
            | "redstone_wall_torch"
            | "dandelion"
            | "poppy"
            | "blue_orchid"
            | "allium"
            | "azure_bluet"
            | "oxeye_daisy"
            | "cornflower"
            | "lily_of_the_valley"
            | "wither_rose"
            | "torchflower"
    ) || n.ends_with("_sapling")
        || n.ends_with("_tulip")
        || n.ends_with("_flower")
        || n.ends_with("_bush")
        || n.ends_with("_petals")
}

/// The two boxes of a stair: a full lower half and an upper half on one side (`half=top` flips it).
fn stairs_boxes(props: &[(String, String)]) -> Vec<Box3> {
    // (x0, x1, z0, z1) of the tall half, opposite the facing direction.
    let (x0, x1, z0, z1) = match prop(props, "facing") {
        "south" => (0.0, 1.0, 0.0, 0.5),
        "east" => (0.0, 0.5, 0.0, 1.0),
        "west" => (0.5, 1.0, 0.0, 1.0),
        _ => (0.0, 1.0, 0.5, 1.0), // north (default)
    };
    if prop(props, "half") == "top" {
        vec![
            ([0.0, 0.5, 0.0], [1.0, 1.0, 1.0]),
            ([x0, 0.0, z0], [x1, 0.5, z1]),
        ]
    } else {
        vec![
            ([0.0, 0.0, 0.0], [1.0, 0.5, 1.0]),
            ([x0, 0.5, z0], [x1, 1.0, z1]),
        ]
    }
}

/// State of the Models review tab.
pub struct ModelViewer {
    pub model: Option<RenderModel>,
    model_rx: Option<Receiver<Result<RenderModel, String>>>,
    pub model_error: Option<String>,
    pub source: Option<PathBuf>,

    pub pack: Option<TexturePack>,
    pack_rx: Option<Receiver<Result<TexturePack, String>>>,
    pub pack_error: Option<String>,
    pub pack_source: Option<PathBuf>,
    /// Try the installed vanilla client jar once, on first use of the tab.
    vanilla_tried: bool,
    /// Show a vanilla-loading failure (set only for a manual "Use vanilla", not the auto try).
    vanilla_report: bool,
    atlas: Option<egui::TextureHandle>,
    face_tex: Vec<FaceTex>,
    pub show_textures: bool,

    pub cam: Camera3d,
}

impl Default for ModelViewer {
    fn default() -> Self {
        ModelViewer {
            model: None,
            model_rx: None,
            model_error: None,
            source: None,
            pack: None,
            pack_rx: None,
            pack_error: None,
            pack_source: None,
            vanilla_tried: false,
            vanilla_report: false,
            atlas: None,
            face_tex: Vec::new(),
            show_textures: true,
            cam: Camera3d::default(),
        }
    }
}

impl ModelViewer {
    fn begin_model(&mut self, path: PathBuf) {
        let (tx, rx) = channel();
        let p = path.clone();
        std::thread::spawn(move || {
            let out = schem::load_model(&p).map(RenderModel::build);
            let _ = tx.send(out);
        });
        self.source = Some(path);
        self.model_rx = Some(rx);
        self.model_error = None;
        self.model = None;
        self.face_tex.clear();
    }

    fn begin_pack(&mut self, path: PathBuf) {
        let (tx, rx) = channel();
        let p = path.clone();
        std::thread::spawn(move || {
            let _ = tx.send(textures::load_pack(&p));
        });
        self.pack_source = Some(path);
        self.pack_rx = Some(rx);
        self.pack_error = None;
        self.vanilla_report = false;
    }

    /// Load the installed vanilla client textures (they are not shipped with merna).
    fn begin_vanilla(&mut self, report: bool) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(textures::load_vanilla());
        });
        self.pack_source = None;
        self.pack_rx = Some(rx);
        self.pack_error = None;
        self.vanilla_report = report;
    }

    fn pick_model(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open a structure or tree to review")
            .add_filter("Schematic", &["schem", "nbt", "schematic", "litematic"])
            .pick_file()
        {
            self.begin_model(path);
        }
    }

    fn pick_pack_file(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open a resource-pack zip")
            .add_filter("Resource pack", &["zip"])
            .pick_file()
        {
            self.begin_pack(path);
        }
    }

    fn pick_pack_dir(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Open a resource-pack folder")
            .pick_folder()
        {
            self.begin_pack(path);
        }
    }

    /// Drain the background loaders and upload a freshly decoded pack as a nearest-sampled atlas.
    fn poll(&mut self, ctx: &egui::Context) {
        // Vanilla textures are the default: try the installed client jar once, when this tab is
        // first drawn. If none is found, the flat colours stay and no error is shown.
        if !self.vanilla_tried && self.pack.is_none() && self.pack_rx.is_none() {
            self.vanilla_tried = true;
            self.begin_vanilla(false);
        }
        if let Some(rx) = self.model_rx.take() {
            match rx.try_recv() {
                Ok(Ok(m)) => {
                    self.model = Some(m);
                    self.model_error = None;
                    self.cam.reset();
                    self.rebuild_faces();
                }
                Ok(Err(e)) => self.model_error = Some(e),
                Err(TryRecvError::Empty) => self.model_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.model_error = Some("the model loader stopped unexpectedly".into())
                }
            }
        }
        if let Some(rx) = self.pack_rx.take() {
            match rx.try_recv() {
                Ok(Ok(pack)) => {
                    self.atlas = Some(ctx.load_texture(
                        "merna_pack_atlas",
                        pack.atlas.clone(),
                        egui::TextureOptions::NEAREST,
                    ));
                    self.pack = Some(pack);
                    self.pack_error = None;
                    self.vanilla_report = false;
                    self.rebuild_faces();
                }
                Ok(Err(e)) => {
                    if self.vanilla_report || self.pack_source.is_some() {
                        self.pack_error = Some(e);
                    }
                    self.vanilla_report = false;
                }
                Err(TryRecvError::Empty) => self.pack_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    self.pack_error = Some("the pack loader stopped unexpectedly".into())
                }
            }
        }
    }

    /// Resolve each palette entry to a pack texture (or a flat fallback colour).
    fn rebuild_faces(&mut self) {
        let Some(m) = &self.model else {
            self.face_tex.clear();
            return;
        };
        self.face_tex = m
            .palette
            .iter()
            .map(|name| match &self.pack {
                Some(p) => p.face(name),
                None => flat_face(name),
            })
            .collect();
    }

    /// Draw the tab: toolbar, then the rotatable viewport.
    pub fn ui(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.poll(ctx);
        self.accept_drops(ctx);

        ui.horizontal_wrapped(|ui| {
            if ui.button("Open model...").clicked() {
                self.pick_model();
            }
            if ui.button("Reset view").clicked() {
                self.cam.reset();
            }
            ui.separator();
            if ui.button("Pack zip...").clicked() {
                self.pick_pack_file();
            }
            if ui.button("Pack folder...").clicked() {
                self.pick_pack_dir();
            }
            if ui
                .button("Use vanilla")
                .on_hover_text("Use the block textures from your installed Minecraft client")
                .clicked()
            {
                self.begin_vanilla(true);
            }
            ui.add_enabled(
                self.pack.is_some(),
                egui::Checkbox::new(&mut self.show_textures, "Textures"),
            );
            if self.pack.is_some() && ui.button("Unload pack").clicked() {
                self.pack = None;
                self.atlas = None;
                self.pack_source = None;
                self.pack_error = None;
                self.rebuild_faces();
            }
        });

        if self.pack_rx.is_some() && self.model.is_some() {
            ui.label(
                RichText::new("Loading textures...")
                    .small()
                    .color(crate::MUTED),
            );
        }

        if let Some(m) = &self.model {
            ui.horizontal_wrapped(|ui| {
                let mut info = format!(
                    "{} - {}x{}x{} - {} blocks",
                    m.name, m.size[0], m.size[1], m.size[2], m.blocks
                );
                if m.stride > 1 {
                    info.push_str(&format!(" - viewing at 1:{} detail", m.stride));
                }
                if m.truncated {
                    info.push_str(" - face limit reached");
                }
                ui.label(RichText::new(info).color(crate::MUTED));
                if let Some(p) = &self.pack {
                    ui.separator();
                    ui.label(RichText::new(format!("pack: {}", p.name)).color(crate::MUTED));
                }
            });
        } else if let Some(path) = &self.source {
            ui.label(
                RichText::new(format!(
                    "Loading {}...",
                    path.file_name().unwrap_or_default().to_string_lossy()
                ))
                .color(crate::MUTED),
            );
        }

        if let Some(e) = &self.model_error {
            ui.colored_label(crate::RED, e);
        }
        if let Some(e) = &self.pack_error {
            ui.colored_label(crate::RED, e);
        }

        ui.separator();
        let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
        if !rect.is_positive() {
            return;
        }
        self.handle_camera(&resp, ctx);
        self.paint(ui, rect);

        if self.model.is_none() && self.model_rx.is_none() {
            let p = ui.painter();
            p.text(
                rect.center(),
                Align2::CENTER_CENTER,
                "Open a .schem, .nbt, .schematic or .litematic model to review it here",
                FontId::proportional(15.0),
                crate::MUTED,
            );
            p.text(
                rect.center() + Vec2::new(0.0, 24.0),
                Align2::CENTER_CENTER,
                "Drag a file onto this tab, or use \"Open model...\"",
                FontId::proportional(12.0),
                Color32::from_rgb(120, 128, 140),
            );
        }
    }

    fn accept_drops(&mut self, ctx: &egui::Context) {
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        for f in dropped {
            let Some(path) = f.path else { continue };
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            match ext.as_str() {
                "schem" | "nbt" | "schematic" | "litematic" => self.begin_model(path),
                "zip" => self.begin_pack(path),
                _ => {}
            }
        }
    }

    fn handle_camera(&mut self, resp: &egui::Response, ctx: &egui::Context) {
        // Left-drag orbits; right-drag (or middle-drag) slides the target to pan.
        let (primary, pan_btn, pointer_delta, pointer_pos) = ctx.input(|i| {
            (
                i.pointer.primary_down(),
                i.pointer.secondary_down() || i.pointer.middle_down(),
                i.pointer.delta(),
                i.pointer.hover_pos(),
            )
        });
        let over = pointer_pos.map(|p| resp.rect.contains(p)).unwrap_or(false) || resp.dragged();
        if over {
            if pan_btn {
                self.cam
                    .pan(pointer_delta.x, pointer_delta.y, resp.rect.height());
            } else if primary {
                self.cam.yaw -= pointer_delta.x * 0.008;
                self.cam.pitch = (self.cam.pitch + pointer_delta.y * 0.008).clamp(0.06, 1.52);
            }
        }
        if resp.hovered() {
            let (scroll, zoom) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
            if scroll.abs() > 0.01 || (zoom - 1.0).abs() > 0.001 {
                let factor = (-scroll * 0.0018).exp() / zoom.max(0.01);
                self.cam.dist = (self.cam.dist * factor).clamp(0.15, 6.0);
            }
        }
        if resp.double_clicked() || (resp.hovered() && ctx.input(|i| i.key_pressed(egui::Key::R))) {
            self.cam.reset();
        }
    }

    fn paint(&self, ui: &mut egui::Ui, rect: Rect) {
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(22, 25, 30));
        let Some(m) = &self.model else {
            return;
        };

        let basis = Basis::new(&self.cam);
        let step = m.stride as f32 / m.half;
        let origin = [
            -m.center[0] / m.half,
            -m.center[1] / m.half,
            -m.center[2] / m.half,
        ];
        let atlas = self.atlas.as_ref().map(|t| t.id());

        let mut textured: Vec<Quad> = Vec::new();
        let mut flat: Vec<Quad> = Vec::new();
        for f in &m.faces {
            let geom = m.geom.get(f.block as usize);
            let (lo, hi) = geom
                .and_then(|g| g.boxes.get(f.sub as usize))
                .copied()
                .unwrap_or(([0.0, 0.0, 0.0], [1.0, 1.0, 1.0]));
            let cell = [
                origin[0] + f.cell[0] as f32 * step,
                origin[1] + f.cell[1] as f32 * step,
                origin[2] + f.cell[2] as f32 * step,
                origin[0] + (f.cell[0] + 1) as f32 * step,
                origin[1] + (f.cell[1] + 1) as f32 * step,
                origin[2] + (f.cell[2] + 1) as f32 * step,
            ];
            let (corners, normal, double) = if f.dir >= 6 {
                crossed_quad(f.dir, cell)
            } else {
                let (corners, normal) = face_quad(f.dir, lo, hi, cell);
                (corners, normal, geom.is_some_and(|g| g.double_sided()))
            };
            // Backface culling: drop faces whose outward normal points away from the camera.
            // Leaves and crossed plants are double-sided, so they are kept from either side.
            if !double {
                let c = V3::new(
                    (corners[0].x + corners[1].x + corners[2].x + corners[3].x) * 0.25,
                    (corners[0].y + corners[1].y + corners[2].y + corners[3].y) * 0.25,
                    (corners[0].z + corners[1].z + corners[2].z + corners[3].z) * 0.25,
                );
                if normal.dot(basis.eye.sub(c)) <= 0.0 {
                    continue;
                }
            }

            let ft = self
                .face_tex
                .get(f.block as usize)
                .copied()
                .unwrap_or(FaceTex {
                    top: u32::MAX,
                    side: u32::MAX,
                    avg: [150, 150, 150],
                });
            let s = view3d::shade_scale(normal);
            let up = f.dir == 0;
            if self.show_textures {
                if let (Some(slot), Some(_), Some(pack)) = (ft.slot(up), atlas, self.pack.as_ref())
                {
                    let tile = match geom.and_then(|g| g.face_uv(f.sub as usize, f.dir)) {
                        Some(uv) => pack.tile_sub_rect(slot, uv),
                        None => pack.tile_rect(slot),
                    };
                    let tint = Color32::from_gray((s.min(1.0) * 255.0) as u8);
                    view3d::push_quad_uv(&mut textured, &basis, rect, corners, tint, Some(tile));
                    continue;
                }
            }
            view3d::push_quad(
                &mut flat,
                &basis,
                rect,
                corners,
                textures::flat_color(&ft, s),
            );
        }

        let drawn = flat.len() + textured.len();
        if !flat.is_empty() {
            painter.add(Shape::mesh(view3d::mesh_from(
                &mut flat,
                egui::TextureId::default(),
            )));
        }
        if let (Some(id), false) = (atlas, textured.is_empty()) {
            painter.add(Shape::mesh(view3d::mesh_from(&mut textured, id)));
        }

        overlay(&painter, rect, m, drawn);
    }
}

/// The four corners and outward normal of one box face inside `cell` (`[x0,y0,z0,x1,y1,z1]`).
fn face_quad(dir: u8, lo: [f32; 3], hi: [f32; 3], cell: [f32; 6]) -> ([V3; 4], V3) {
    let sx = cell[3] - cell[0];
    let sy = cell[4] - cell[1];
    let sz = cell[5] - cell[2];
    let x0 = cell[0] + lo[0] * sx;
    let x1 = cell[0] + hi[0] * sx;
    let y0 = cell[1] + lo[1] * sy;
    let y1 = cell[1] + hi[1] * sy;
    let z0 = cell[2] + lo[2] * sz;
    let z1 = cell[2] + hi[2] * sz;
    match dir {
        0 => (
            [
                V3::new(x0, y1, z0),
                V3::new(x1, y1, z0),
                V3::new(x1, y1, z1),
                V3::new(x0, y1, z1),
            ],
            V3::new(0.0, 1.0, 0.0),
        ),
        1 => (
            [
                V3::new(x0, y0, z0),
                V3::new(x1, y0, z0),
                V3::new(x1, y0, z1),
                V3::new(x0, y0, z1),
            ],
            V3::new(0.0, -1.0, 0.0),
        ),
        2 => (
            [
                V3::new(x1, y1, z0),
                V3::new(x1, y1, z1),
                V3::new(x1, y0, z1),
                V3::new(x1, y0, z0),
            ],
            V3::new(1.0, 0.0, 0.0),
        ),
        3 => (
            [
                V3::new(x0, y1, z1),
                V3::new(x0, y1, z0),
                V3::new(x0, y0, z0),
                V3::new(x0, y0, z1),
            ],
            V3::new(-1.0, 0.0, 0.0),
        ),
        4 => (
            [
                V3::new(x0, y1, z1),
                V3::new(x1, y1, z1),
                V3::new(x1, y0, z1),
                V3::new(x0, y0, z1),
            ],
            V3::new(0.0, 0.0, 1.0),
        ),
        _ => (
            [
                V3::new(x1, y1, z0),
                V3::new(x0, y1, z0),
                V3::new(x0, y0, z0),
                V3::new(x1, y0, z0),
            ],
            V3::new(0.0, 0.0, -1.0),
        ),
    }
}

/// The two diagonal quads of a crossed plant, drawn double-sided.
fn crossed_quad(dir: u8, cell: [f32; 6]) -> ([V3; 4], V3, bool) {
    let (x0, y0, z0, x1, y1, z1) = (cell[0], cell[1], cell[2], cell[3], cell[4], cell[5]);
    if dir == 6 {
        (
            [
                V3::new(x0, y1, z0),
                V3::new(x1, y1, z1),
                V3::new(x1, y0, z1),
                V3::new(x0, y0, z0),
            ],
            V3::new(-1.0, 0.0, 1.0).normalized(),
            true,
        )
    } else {
        (
            [
                V3::new(x1, y1, z0),
                V3::new(x0, y1, z1),
                V3::new(x0, y0, z1),
                V3::new(x1, y0, z0),
            ],
            V3::new(1.0, 0.0, 1.0).normalized(),
            true,
        )
    }
}

/// Flat fallback when no pack is loaded.
fn flat_face(name: &str) -> FaceTex {
    let c = crate::world::block_color(name);
    FaceTex {
        top: u32::MAX,
        side: u32::MAX,
        avg: [
            (c[0].clamp(0.0, 1.0) * 255.0) as u8,
            (c[1].clamp(0.0, 1.0) * 255.0) as u8,
            (c[2].clamp(0.0, 1.0) * 255.0) as u8,
        ],
    }
}

fn overlay(p: &egui::Painter, rect: Rect, m: &RenderModel, drawn: usize) {
    p.text(
        rect.left_top() + Vec2::new(10.0, 8.0),
        Align2::LEFT_TOP,
        "Model review (rotatable)",
        FontId::proportional(13.0),
        Color32::from_rgb(212, 218, 230),
    );
    p.text(
        rect.left_top() + Vec2::new(10.0, 26.0),
        Align2::LEFT_TOP,
        format!(
            "{} of {} faces after culling - drag to orbit - right-drag to pan - wheel zooms - double-click or R resets",
            drawn,
            m.faces.len()
        ),
        FontId::proportional(11.0),
        Color32::from_rgb(150, 158, 172),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use merna_core::palette::BlockDef;

    fn bp(side: i32) -> Blueprint {
        let mut blocks = Vec::new();
        for y in 0..side {
            for z in 0..side {
                for x in 0..side {
                    blocks.push(schem::SchemBlock {
                        x: x as i16,
                        y: y as i16,
                        z: z as i16,
                        block: 0,
                    });
                }
            }
        }
        Blueprint {
            name: "cube".into(),
            size: [side, side, side],
            palette: vec![BlockDef {
                name: "minecraft:stone".into(),
                props: Vec::new(),
            }],
            blocks,
        }
    }

    #[test]
    fn hides_internal_faces_of_a_solid() {
        let m = RenderModel::build(bp(4));
        assert_eq!(m.stride, 1);
        // A 4x4x4 solid has 6 faces * 4*4 = 96 visible faces.
        assert_eq!(m.faces.len(), 96);
        assert!(!m.truncated);
    }

    #[test]
    fn decimates_large_models() {
        let m = RenderModel::build(bp(80));
        assert!(m.stride > 1);
        assert!(m.faces.len() <= MAX_FACES);
    }

    #[test]
    fn palette_names_are_kept() {
        let m = RenderModel::build(bp(2));
        assert_eq!(m.palette, vec!["minecraft:stone".to_string()]);
    }
    fn one(name: &str, props: &[(&str, &str)]) -> RenderModel {
        RenderModel::build(Blueprint {
            name: "block".into(),
            size: [1, 1, 1],
            palette: vec![BlockDef {
                name: format!("minecraft:{name}"),
                props: props
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            }],
            blocks: vec![schem::SchemBlock {
                x: 0,
                y: 0,
                z: 0,
                block: 0,
            }],
        })
    }

    #[test]
    fn lantern_is_a_small_box_with_packed_uvs() {
        let m = one("lantern", &[]);
        assert_eq!(m.geom[0].shape, BlockShape::Lantern);
        // A 6x7x6 body, a 4x2 cap and a hook, each with six visible faces.
        assert_eq!(m.geom[0].boxes.len(), 3);
        assert_eq!(m.faces.len(), 18);
        let (lo, hi) = m.geom[0].boxes[0];
        assert!((lo[0] - 5.0 / 16.0).abs() < 1e-4);
        assert!((hi[1] - 7.0 / 16.0).abs() < 1e-4);
        // Faces sample their own region of the lantern texture (the side body is v 2/16..9/16).
        let side = m.geom[0].face_uv(0, 4).unwrap();
        assert!((side[1] - 2.0 / 16.0).abs() < 1e-4);
        assert!((side[3] - 9.0 / 16.0).abs() < 1e-4);
    }

    #[test]
    fn hanging_lantern_sits_higher() {
        let m = one("lantern", &[("hanging", "true")]);
        // The body starts one pixel up and the hook reaches the top of the cell.
        assert!((m.geom[0].boxes[0].0[1] - 1.0 / 16.0).abs() < 1e-4);
        assert!((m.geom[0].boxes[2].1[1] - 1.0).abs() < 1e-4);
    }

    #[test]
    fn short_grass_is_crossed() {
        let m = one("short_grass", &[]);
        assert_eq!(m.geom[0].shape, BlockShape::Cross);
        // Two diagonal quads per plant.
        assert_eq!(m.faces.len(), 2);
        assert!(m.faces.iter().all(|f| f.dir >= 6));
    }

    #[test]
    fn azalea_is_cutout() {
        let m = one("azalea", &[]);
        assert_eq!(m.geom[0].shape, BlockShape::Cutout);
        assert_eq!(m.faces.len(), 6);
    }

    #[test]
    fn bottom_slab_is_half_height() {
        let m = one("dark_oak_slab", &[("type", "bottom")]);
        assert_eq!(m.geom[0].shape, BlockShape::Slab);
        let (_, hi) = m.geom[0].boxes[0];
        assert!((hi[1] - 0.5).abs() < 1e-4);
        assert_eq!(m.faces.len(), 6);
    }

    #[test]
    fn stairs_have_two_boxes() {
        let m = one(
            "cobblestone_stairs",
            &[("facing", "east"), ("half", "bottom")],
        );
        assert_eq!(m.geom[0].shape, BlockShape::Stairs);
        assert_eq!(m.geom[0].boxes.len(), 2);
    }
}
