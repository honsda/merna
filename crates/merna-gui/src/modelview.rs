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
    /// 0 = up, 1 = down, 2 = +x, 3 = -x, 4 = +z, 5 = -z.
    pub dir: u8,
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
            for (dir, d) in DIRS.iter().enumerate() {
                if !occ.contains_key(&(x + d[0], y + d[1], z + d[2])) {
                    faces.push(Face {
                        cell: [x, y, z],
                        block: blk,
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
            faces,
            truncated,
        }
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
        if resp.dragged() {
            let d = resp.drag_delta();
            self.cam.yaw -= d.x * 0.008;
            self.cam.pitch = (self.cam.pitch + d.y * 0.008).clamp(0.06, 1.52);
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
            let x0 = origin[0] + f.cell[0] as f32 * step;
            let y0 = origin[1] + f.cell[1] as f32 * step;
            let z0 = origin[2] + f.cell[2] as f32 * step;
            let (x1, y1, z1) = (x0 + step, y0 + step, z0 + step);
            let (corners, normal, up) = match f.dir {
                0 => (
                    [
                        V3::new(x0, y1, z0),
                        V3::new(x1, y1, z0),
                        V3::new(x1, y1, z1),
                        V3::new(x0, y1, z1),
                    ],
                    V3::new(0.0, 1.0, 0.0),
                    true,
                ),
                1 => (
                    [
                        V3::new(x0, y0, z0),
                        V3::new(x1, y0, z0),
                        V3::new(x1, y0, z1),
                        V3::new(x0, y0, z1),
                    ],
                    V3::new(0.0, -1.0, 0.0),
                    false,
                ),
                2 => (
                    [
                        V3::new(x1, y1, z0),
                        V3::new(x1, y1, z1),
                        V3::new(x1, y0, z1),
                        V3::new(x1, y0, z0),
                    ],
                    V3::new(1.0, 0.0, 0.0),
                    false,
                ),
                3 => (
                    [
                        V3::new(x0, y1, z1),
                        V3::new(x0, y1, z0),
                        V3::new(x0, y0, z0),
                        V3::new(x0, y0, z1),
                    ],
                    V3::new(-1.0, 0.0, 0.0),
                    false,
                ),
                4 => (
                    [
                        V3::new(x0, y1, z1),
                        V3::new(x1, y1, z1),
                        V3::new(x1, y0, z1),
                        V3::new(x0, y0, z1),
                    ],
                    V3::new(0.0, 0.0, 1.0),
                    false,
                ),
                _ => (
                    [
                        V3::new(x1, y1, z0),
                        V3::new(x0, y1, z0),
                        V3::new(x0, y0, z0),
                        V3::new(x1, y0, z0),
                    ],
                    V3::new(0.0, 0.0, -1.0),
                    false,
                ),
            };
            // Backface culling: drop faces whose outward normal points away from the camera.
            let center = V3::new((x0 + x1) * 0.5, (y0 + y1) * 0.5, (z0 + z1) * 0.5);
            if normal.dot(basis.eye.sub(center)) <= 0.0 {
                continue;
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
            if self.show_textures {
                if let (Some(slot), Some(_), Some(pack)) = (ft.slot(up), atlas, self.pack.as_ref())
                {
                    let tint = Color32::from_gray((s.min(1.0) * 255.0) as u8);
                    view3d::push_quad_uv(
                        &mut textured,
                        &basis,
                        rect,
                        corners,
                        tint,
                        Some(pack.tile_rect(slot)),
                    );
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
            "{} of {} faces after culling - drag to orbit - wheel zooms - double-click or R resets",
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
}
