//! In-app world editor: create, load, paint, save and export a world without leaving the GUI.
//!
//! The editor works on an in-memory [`WorldMap`] (heights, water, materials, biomes). Painting
//! happens on the central viewport: left button paints with the current tool, right/middle drag
//! pans, the wheel zooms around the cursor. "Export world" stages the edited world as a normal
//! scene directory (four PNGs + meta.json) in a scratch folder and runs the same streaming
//! `merna_core::export` the CLI uses.

use crate::view3d::Camera3d;
use crate::world::{self, WorldMap};
use crate::{JobKind, MernaApp, Outcome, GREEN, MUTED, RED};
use eframe::egui::{self, Color32, RichText};
use merna_core::{CancelToken, Progress};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::{Duration, Instant};

/// Result of loading a scene folder on a background thread: the world plus its directory.
pub type WorldLoad = Result<(WorldMap, PathBuf), String>;

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// Top-level view: the world editor, or the classic export-from-folder form.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Editor,
    Export,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Height,
    Water,
    Material,
    Biome,
    Tree,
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

/// Undo snapshot of the four editable rasters.
struct Snapshot {
    heights: Vec<f32>,
    water: Vec<f32>,
    mat: Vec<u8>,
    biome: Vec<u8>,
    tree: Vec<u8>,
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
    /// Tree brush value: 0 erases, 1 oak, 2 birch, 3 spruce.
    tree_kind: u8,

    preview_tex: Option<egui::TextureHandle>,
    preview_dims: (usize, usize),
    preview_dirty: bool,
    last_render: Option<Instant>,

    zoom: f32,
    center: egui::Vec2,
    needs_fit: bool,
    stroke: Option<StrokeState>,
    status: Option<(String, bool)>,

    /// Show the read-only 3D preview instead of the painting viewport.
    pub show_3d: bool,
    pub cam3d: Camera3d,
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
        let radius = ((w.width.min(w.height) as f32) / 24.0).clamp(4.0, 48.0);
        let center = egui::vec2(w_half(w.width), w_half(w.height));
        Editor {
            world: w,
            saved_dir,
            dirty: false,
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
            preview_tex: None,
            preview_dims: (0, 0),
            preview_dirty: true,
            last_render: None,
            zoom: 1.0,
            center,
            needs_fit: true,
            stroke: None,
            status: None,
            show_3d: false,
            cam3d: Camera3d::default(),
        }
    }

    /// Drop the preview texture (called when the editor tab is hidden or the world changes) and
    /// mark it for re-render, so a hidden tab never keeps a full-size texture alive.
    pub fn release_preview(&mut self) {
        self.preview_tex = None;
        self.preview_dims = (0, 0);
        self.preview_dirty = true;
    }

    // -- undo / redo ---------------------------------------------------------

    /// How many undo snapshots to keep, bounded by memory (~192 MB of rasters).
    fn max_undo(&self) -> usize {
        let bytes = (self.world.heights.len() * 10).max(1);
        ((192 * 1024 * 1024) / bytes).clamp(1, 32)
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            heights: self.world.heights.clone(),
            water: self.world.water.clone(),
            mat: self.world.mat.clone(),
            biome: self.world.biome.clone(),
            tree: self.world.tree.clone(),
        }
    }

    fn restore(&mut self, s: Snapshot) {
        self.world.heights = s.heights;
        self.world.water = s.water;
        self.world.mat = s.mat;
        self.world.biome = s.biome;
        self.world.tree = s.tree;
        self.dirty = true;
        self.preview_dirty = true;
    }

    fn push_undo(&mut self) {
        let snap = self.snapshot();
        self.undo.push(snap);
        let max = self.max_undo();
        if self.undo.len() > max {
            self.undo.remove(0);
        }
        self.redo.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else {
            return false;
        };
        let cur = self.snapshot();
        self.redo.push(cur);
        self.restore(s);
        self.status = Some(("Undone.".into(), false));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else {
            return false;
        };
        let cur = self.snapshot();
        self.undo.push(cur);
        self.restore(s);
        self.status = Some(("Redone.".into(), false));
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
        let r = self.radius.max(0.5);
        let strength = (self.strength_pct / 100.0).clamp(0.0, 1.0);
        let tool = self.tool;
        let height_mode = self.height_mode;
        let water_mode = self.water_mode;
        let height_step = self.height_step.max(0.01);
        let water_level = self.water_level;
        let material = self.material;
        let biome = self.biome;
        let tree_kind = self.tree_kind;
        let w = &mut self.world;
        let (ww, wh) = (w.width as i32, w.height as i32);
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
        let min_y = w.min_y() as f32;
        let max_y = w.max_y() as f32;
        let r2 = r * r;
        let wu = w.width as usize;
        let idx = |x: i32, z: i32| -> usize { z as usize * wu + x as usize };
        // Smooth falloff: 1 at the centre, 0 at the rim.
        let falloff = |x: i32, z: i32| -> Option<f32> {
            let dx = x as f32 + 0.5 - cx;
            let dz = z as f32 + 0.5 - cz;
            let d2 = dx * dx + dz * dz;
            if d2 > r2 {
                return None;
            }
            let t = 1.0 - d2.sqrt() / r;
            Some(t * t * (3.0 - 2.0 * t))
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
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        w.tree[idx(x, z)] = tree_kind;
                    }
                }
            }
        }
    }

    /// Continue (or begin) a stroke at world position `(wx, wz)`.
    fn stroke_to(&mut self, wx: f32, wz: f32, now: Instant) {
        let Some(s) = &self.stroke else {
            self.push_undo();
            let ft = self.flatten_level;
            self.apply_dab(wx, wz, ft);
            self.stroke = Some(StrokeState {
                last: egui::vec2(wx, wz),
                last_dab: now,
                flatten_target: ft,
            });
            self.dirty = true;
            self.preview_dirty = true;
            return;
        };
        let (mut lx, mut lz, ft, last_dab) = (s.last.x, s.last.y, s.flatten_target, s.last_dab);
        let spacing = (self.radius * 0.22).max(0.5);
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
            self.dirty = true;
            self.preview_dirty = true;
        }
    }
}

fn w_half(v: u32) -> f32 {
    v as f32 * 0.5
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
                let due = ed
                    .last_render
                    .map(|t| t.elapsed() >= Duration::from_millis(33))
                    .unwrap_or(true);
                if ed.preview_dirty && due {
                    let p = world::render_preview(&ed.world, 1024);
                    let img =
                        egui::ColorImage::from_rgba_unmultiplied([p.width, p.height], &p.pixels);
                    let tex = ctx.load_texture("editor_preview", img, egui::TextureOptions::LINEAR);
                    ed.preview_dims = (p.width, p.height);
                    ed.preview_tex = Some(tex);
                    ed.preview_dirty = false;
                    ed.last_render = Some(Instant::now());
                }
                if ed.preview_dirty || ed.stroke.is_some() {
                    ctx.request_repaint();
                }
            }
        }
    }

    /// Save the edited world as a scene folder (four PNGs + meta.json).
    pub fn editor_save(&mut self, save_as: bool) {
        let Some(ed) = self.editor.as_ref() else {
            return;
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
                    None => return,
                }
            }
        };
        let ed = self.editor.as_mut().unwrap();
        match ed.world.save(&dir) {
            Ok(()) => {
                ed.saved_dir = Some(dir.clone());
                ed.dirty = false;
                ed.status = Some((format!("Saved scene to {}", dir.display()), false));
            }
            Err(e) => {
                ed.status = Some((format!("Save failed: {e}"), true));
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
        let dir = world::work_dir(&ed.world.id);
        if let Err(e) = ed.world.save(&dir) {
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
                        }
                        ui.add_space(10.0);
                    });
            });
        for a in actions {
            match a {
                Act::NewWorld => self.new_dialog = Some(NewWorldForm::default()),
                Act::Open => self.editor_open_picker(ctx),
                Act::Save => self.editor_save(false),
                Act::SaveAs => self.editor_save(true),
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
                    "Tip: drop a maps folder on this window to edit it. The “Export a maps folder” tab still exports an existing scene as-is.",
                )
                .small()
                .color(MUTED),
            );
        });
    }

    pub fn ui_viewport(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if self.editor.is_none() {
            return;
        }
        // The 3D preview is read-only: painting input stays with the 2D viewport.
        if self.editor.as_ref().map(|e| e.show_3d).unwrap_or(false) {
            if let Some(ed) = self.editor.as_mut() {
                crate::view3d::ui_viewport(ui, ctx, ed);
            }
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
        let painting =
            primary_down && resp.is_pointer_button_down_on() && self.new_dialog.is_none();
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
                ed.stroke = None;
            }
        }

        // ---- draw ----
        let ed = self.editor.as_ref().unwrap();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(20, 22, 26));
        let tl = world_to_screen(ed, rect, 0.0, 0.0);
        let br = world_to_screen(ed, rect, ed.world.width as f32, ed.world.height as f32);
        let wrect = egui::Rect::from_min_max(tl, br);
        match &ed.preview_tex {
            Some(tex) => {
                painter.image(
                    tex.id(),
                    wrect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            None => {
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
                };
                painter.circle_filled(
                    c,
                    rpx,
                    Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 24),
                );
                painter.circle_stroke(c, rpx, egui::Stroke::new(1.5_f32, col));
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
    }

    pub fn ui_new_dialog(&mut self, ctx: &egui::Context) {
        if self.new_dialog.is_none() {
            return;
        }
        let mut create = false;
        let mut cancel = false;
        {
            let form = self.new_dialog.as_mut().unwrap();
            egui::Window::new(RichText::new("New world").strong())
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .show(ctx, |ui| {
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
                                    for (i, &(_, id, name)) in
                                        world::DEFAULT_BIOMES.iter().enumerate()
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
                });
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
        ui.checkbox(&mut ed.show_3d, "3D view").on_hover_text(
            "Read-only orbit view of the painted terrain (drag rotates, wheel zooms)",
        );
        if ed.show_3d && ui.button("Reset camera").clicked() {
            ed.cam3d.reset();
        }
    });
    ui.label(
        RichText::new(if ed.show_3d {
            "3D preview is read-only · drag orbits · wheel zooms · switch back to paint"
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

fn editor_tools_ui(ui: &mut egui::Ui, ed: &mut Editor, _actions: &mut Vec<Act>) {
    side_title(ui, "TOOLS");
    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut ed.tool, Tool::Height, "Height")
            .on_hover_text("Raise, lower, flatten or smooth the terrain");
        ui.selectable_value(&mut ed.tool, Tool::Water, "Water")
            .on_hover_text("Fill columns up to a water level, or dry them");
        ui.selectable_value(&mut ed.tool, Tool::Material, "Material")
            .on_hover_text("Paint the surface material");
        ui.selectable_value(&mut ed.tool, Tool::Biome, "Biome")
            .on_hover_text("Paint the biome");
        ui.selectable_value(&mut ed.tool, Tool::Tree, "Trees")
            .on_hover_text("Plant or erase trees; pick the kind below");
    });
    ui.add_space(4.0);
    ui.label(RichText::new("Brush radius").small().color(MUTED));
    ui.add(
        egui::Slider::new(&mut ed.radius, 1.0..=128.0)
            .logarithmic(true)
            .suffix(" blocks"),
    );

    match ed.tool {
        Tool::Height => {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut ed.height_mode, HeightMode::Raise, "Raise");
                ui.selectable_value(&mut ed.height_mode, HeightMode::Lower, "Lower");
                ui.selectable_value(&mut ed.height_mode, HeightMode::Flatten, "Flatten");
                ui.selectable_value(&mut ed.height_mode, HeightMode::Smooth, "Smooth");
            });
            ui.label(RichText::new("Strength").small().color(MUTED));
            ui.add(egui::Slider::new(&mut ed.strength_pct, 5.0..=100.0).suffix(" %"));
            match ed.height_mode {
                HeightMode::Raise | HeightMode::Lower => {
                    ui.label(RichText::new("Blocks per dab").small().color(MUTED));
                    ui.add(
                        egui::Slider::new(&mut ed.height_step, 0.1..=4.0)
                            .logarithmic(true)
                            .suffix(" blocks"),
                    );
                    ui.label(
                        RichText::new(
                            "Hold the button to keep raising or lowering under the brush.",
                        )
                        .small()
                        .color(MUTED),
                    );
                }
                HeightMode::Flatten => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Target height").small().color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut ed.flatten_level)
                                .speed(0.5)
                                .range(ed.world.min_y() as f32..=ed.world.max_y() as f32)
                                .suffix(" Y"),
                        );
                    });
                    ui.label(
                        RichText::new(
                            "Terrain under the brush is pulled towards the target height.",
                        )
                        .small()
                        .color(MUTED),
                    );
                }
                HeightMode::Smooth => {
                    ui.label(
                        RichText::new("Terrain under the brush is averaged with its surroundings.")
                            .small()
                            .color(MUTED),
                    );
                }
            }
        }
        Tool::Water => {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut ed.water_mode, WaterMode::Fill, "Fill to level");
                ui.selectable_value(&mut ed.water_mode, WaterMode::Dry, "Dry");
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Water level").small().color(MUTED));
                ui.add(
                    egui::DragValue::new(&mut ed.water_level)
                        .speed(0.5)
                        .range(ed.world.min_y() as f32..=ed.world.max_y() as f32)
                        .suffix(" Y"),
                );
            });
            ui.label(
                RichText::new("Filled columns hold water wherever the terrain is below the level. Lower terrain with the Height tool to flood it, raise it to make islands.")
                    .small()
                    .color(MUTED),
            );
        }
        Tool::Material => {
            ui.label(RichText::new("Material to paint").small().color(MUTED));
            let n = ed.world.terrain.len().min(10);
            for i in 0..n {
                let key = ed.world.terrain.get(i).map(|s| s.as_str()).unwrap_or("");
                let label = world::terrain_label(i, key);
                let c = world::material_color(i as u8, 64);
                let col = Color32::from_rgb(
                    (c[0] * 255.0) as u8,
                    (c[1] * 255.0) as u8,
                    (c[2] * 255.0) as u8,
                );
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, col);
                    if ui.selectable_label(ed.material == i, label).clicked() {
                        ed.material = i;
                    }
                });
            }
        }
        Tool::Biome => {
            ui.label(RichText::new("Biome to paint").small().color(MUTED));
            let n = ed.world.biomes.len();
            for i in 0..n {
                let (bname, bid, bkey) = {
                    let b = &ed.world.biomes[i];
                    (b.name.clone(), b.id, b.key.clone())
                };
                let t = world::biome_tint(&bkey);
                let col = Color32::from_rgb(
                    (t[0] * 255.0) as u8,
                    (t[1] * 255.0) as u8,
                    (t[2] * 255.0) as u8,
                );
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, col);
                    if ui
                        .selectable_label(ed.biome == i, format!("{bname}  ({bid})"))
                        .clicked()
                    {
                        ed.biome = i;
                    }
                });
            }
        }
        Tool::Tree => {
            ui.label(RichText::new("Tree to plant").small().color(MUTED));
            for (code, name, rgb) in [
                (0u8, "Eraser (no tree)", [0.55, 0.55, 0.55]),
                (1, "Oak", [0.28, 0.52, 0.22]),
                (2, "Birch", [0.62, 0.72, 0.42]),
                (3, "Spruce", [0.16, 0.36, 0.24]),
            ] {
                let col = Color32::from_rgb(
                    (rgb[0] * 255.0) as u8,
                    (rgb[1] * 255.0) as u8,
                    (rgb[2] * 255.0) as u8,
                );
                ui.horizontal(|ui| {
                    let (rect, _) =
                        ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                    ui.painter().rect_filled(rect, 2.0, col);
                    if ui.selectable_label(ed.tree_kind == code, name).clicked() {
                        ed.tree_kind = code;
                    }
                });
            }
            ui.label(
                RichText::new("Painted trees win over the export's scatter setting and are planted on any material. The brush sets one tree per column; a radius of 1-2 gives a sapling-sized dot, larger radii give a small grove.")
                    .small()
                    .color(MUTED),
            );
        }
    }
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
