//! `merna-gui` — graphical world editor and exporter for merna.
//!
//! A side menu over the same `merna-core` functions the CLI and HTTP API use:
//!
//! * **World editor** — create a flat world or load a scene folder into memory, paint heights,
//!   water, materials and biomes with brushes on a zoomable viewport (undo/redo, live preview),
//!   save the scene back to a folder, and export it straight to a Minecraft world.
//! * **Export a maps folder** — the classic shell: pick a maps folder and an output world,
//!   tune the export options, run `export` / `verify` with live progress and cancellation.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// Ask the NVIDIA Optimus and AMD PowerXpress drivers to run the window on the discrete GPU
// instead of the integrated one (the drivers look for these exported symbols). The 2D preview
// still checks `GL_RENDERER` and only uses the GPU compute path on a discrete, GL 4.3+ device.
#[cfg(target_os = "windows")]
#[no_mangle]
#[used]
pub static NvOptimusEnablement: u32 = 1;
#[cfg(target_os = "windows")]
#[no_mangle]
#[used]
pub static AmdPowerXpressRequestHighPerformance: u32 = 1;

mod biomepreview;
mod brush;
mod chunkgrid;
mod editor;
mod features3d;
mod gpu;
mod icons;
mod modelview;
mod ops;
mod pixel;
mod recovery;
mod river;
mod scene;
mod textures;
mod view3d;
mod world;

use clap::Parser;
use editor::{Editor, Mode, NewWorldForm, WorldLoad};
use eframe::egui;
use egui::{Color32, RichText};
use merna_core::{
    verify, CancelToken, ExportOptions, ExportReport, Progress, VerifyOptions, VerifyReport,
    VERSION,
};
use modelview::ModelViewer;
use scene::{build_preview, load_scene, Preview, SceneInfo};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

#[derive(Parser, Debug)]
#[command(name = "merna-gui", version = VERSION, about = "Graphical front end for merna")]
struct Args {
    /// Maps directory to open on start
    #[arg(long, value_name = "DIR")]
    maps: Option<PathBuf>,
    /// Output world directory to prefill
    #[arg(long, value_name = "DIR")]
    out: Option<PathBuf>,
    /// WorldPainter reference world to prefill
    #[arg(long, value_name = "DIR")]
    reference: Option<PathBuf>,
}

/// The app icon (`assets/merna-256.png`: the white mark on a dark green rounded square),
/// box-filtered down to 64 × 64 for the window / taskbar icon.
fn window_icon() -> Option<egui::IconData> {
    const PNG: &[u8] = include_bytes!("../../../assets/merna-256.png");
    const SIZE: usize = 64;
    let mut dec = png::Decoder::new(std::io::Cursor::new(PNG));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let (w, h) = (info.width as usize, info.height as usize);
    let src = &buf[..info.buffer_size()];
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (x0, x1) = (
                x * w / SIZE,
                ((x + 1) * w / SIZE).max(x * w / SIZE + 1).min(w),
            );
            let (y0, y1) = (
                y * h / SIZE,
                ((y + 1) * h / SIZE).max(y * h / SIZE + 1).min(h),
            );
            let mut acc = [0u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = (sy * w + sx) * 4;
                    for k in 0..4 {
                        acc[k] += src[i + k] as u32;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)).max(1) as u32;
            let o = (y * SIZE + x) * 4;
            for k in 0..4 {
                rgba[o + k] = (acc[k] / n) as u8;
            }
        }
    }
    Some(egui::IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    })
}

/// The shipped mark (`docs/mernaiconnotext.png`), box-filtered to `size` x `size` for the side menu.
fn logo_image(size: usize) -> Option<egui::ColorImage> {
    const PNG: &[u8] = include_bytes!("../../../docs/mernaiconnotext.png");
    let mut dec = png::Decoder::new(std::io::Cursor::new(PNG));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let (w, h) = (info.width as usize, info.height as usize);
    let src = &buf[..info.buffer_size()];
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let (x0, x1) = (
                x * w / size,
                ((x + 1) * w / size).max(x * w / size + 1).min(w),
            );
            let (y0, y1) = (
                y * h / size,
                ((y + 1) * h / size).max(y * h / size + 1).min(h),
            );
            let mut acc = [0u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = (sy * w + sx) * 4;
                    for k in 0..4 {
                        acc[k] += src[i + k] as u32;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)).max(1) as u32;
            let o = (y * size + x) * 4;
            for k in 0..4 {
                rgba[o + k] = (acc[k] / n) as u8;
            }
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [size, size],
        &rgba,
    ))
}

fn main() {
    let args = match Args::try_parse() {
        Ok(a) => a,
        Err(e) => {
            let msg = e.to_string();
            eprintln!("{msg}");
            rfd::MessageDialog::new()
                .set_title("merna")
                .set_description(msg)
                .set_level(rfd::MessageLevel::Error)
                .show();
            std::process::exit(2);
        }
    };
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("merna")
        .with_inner_size([980.0, 760.0])
        .with_min_inner_size([760.0, 560.0]);
    if let Some(icon) = window_icon() {
        viewport = viewport.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    let result = eframe::run_native(
        "merna",
        options,
        Box::new(move |cc| Ok(Box::new(MernaApp::new(cc, args)))),
    );
    if let Err(e) = result {
        rfd::MessageDialog::new()
            .set_title("merna")
            .set_description(format!("merna-gui could not start: {e}"))
            .set_level(rfd::MessageLevel::Error)
            .show();
        std::process::exit(1);
    }
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

enum SceneState {
    Empty,
    Loading,
    Loaded(SceneInfo),
    Failed(String),
}

enum SceneMsg {
    Info(Result<SceneInfo, String>),
    Preview(Result<Preview, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum JobKind {
    Export,
    Verify,
}

enum JobMsg {
    Progress(Progress),
    Done(Outcome),
}

struct Outcome {
    kind: JobKind,
    cancelled: bool,
    error: Option<String>,
    report: Option<ExportReport>,
    verify: Option<VerifyReport>,
    elapsed_ms: f64,
}

struct JobHandle {
    kind: JobKind,
    can_cancel: bool,
    cancel: CancelToken,
    rx: Receiver<JobMsg>,
}

const GREEN: Color32 = Color32::from_rgb(110, 200, 120);
const RED: Color32 = Color32::from_rgb(235, 110, 110);
const AMBER: Color32 = Color32::from_rgb(220, 180, 90);
const MUTED: Color32 = Color32::from_rgb(150, 155, 165);

struct MernaApp {
    maps: String,
    out: String,
    reference: String,
    threads: String,
    compression: i32,
    force: bool,
    verify_after: bool,
    seed: String,
    level_name: String,
    mc_version: String,
    trees: String,
    no_level: bool,

    scene: SceneState,
    scene_rx: Option<Receiver<SceneMsg>>,
    preview_tex: Option<egui::TextureHandle>,
    preview_dims: (usize, usize),
    preview_error: Option<String>,
    last_maps_checked: String,

    job: Option<JobHandle>,
    progress: Option<Progress>,
    outcome: Option<Outcome>,
    started: Option<Instant>,

    // -- world editor --
    mode: Mode,
    editor: Option<Editor>,
    /// Rotatable review view for imported models (own tab, kept across tab switches).
    models: ModelViewer,
    world_rx: Option<Receiver<WorldLoad>>,
    world_loading: bool,
    world_error: Option<String>,
    new_dialog: Option<NewWorldForm>,
    /// Scratch scene folder holding the last world staged for export from the editor.
    editor_work: Option<PathBuf>,
    /// Maps folder used by the last export ("Verify only" checks the world against it).
    last_export_maps: Option<PathBuf>,
    /// The output path we suggested (Minecraft saves), so it can be re-suggested for a new world
    /// without clobbering a folder the user typed.
    out_auto: Option<String>,
    /// The merna mark shown at the top of the side menu.
    logo: Option<egui::TextureHandle>,
    /// Whether the left side menu is collapsed to a compact toggle strip.
    nav_collapsed: bool,
    /// Pending unsaved-changes close confirmation modal.
    confirm_close: bool,
    /// Set once the user confirms Save & Close or Discard & Close.
    allow_close: bool,
    /// Directory holding crash-recovery backups and `session.lock`.
    recovery_root: PathBuf,
    /// Crash-recovery backup found at startup, awaiting the user's choice.
    recovery_prompt: Option<recovery::RecoveryInfo>,
    /// Error message shown inside the recovery dialog if loading/saving fails.
    recovery_error: Option<String>,
    /// Background recovery-backup writer.
    backup_rx: Option<Receiver<Result<(), String>>>,
    /// When the last recovery backup was started.
    last_backup_at: Option<Instant>,
    /// `Editor::edit_rev` of the last recovery backup.
    last_backup_rev: u64,
}

impl MernaApp {
    fn new(cc: &eframe::CreationContext<'_>, args: Args) -> MernaApp {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        cc.egui_ctx.style_mut(|s| {
            // Compact, square-cornered tool UI in the spirit of WorldPainter.
            s.spacing.item_spacing = egui::vec2(5.0, 4.0);
            s.spacing.button_padding = egui::vec2(7.0, 3.0);
            let z = egui::CornerRadius::ZERO;
            s.visuals.widgets.noninteractive.corner_radius = z;
            s.visuals.widgets.inactive.corner_radius = z;
            s.visuals.widgets.hovered.corner_radius = z;
            s.visuals.widgets.active.corner_radius = z;
            s.visuals.widgets.open.corner_radius = z;
            s.visuals.window_corner_radius = z;
            s.visuals.menu_corner_radius = z;
        });
        request_square_windows();
        let recovery_root = recovery::default_root();
        let recovery_prompt = recovery::check_recovery(&recovery_root);
        let mut app = MernaApp {
            maps: args
                .maps
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            out: args
                .out
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            reference: args
                .reference
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            threads: String::new(),
            compression: 6,
            force: true,
            verify_after: false,
            seed: String::new(),
            level_name: String::new(),
            mc_version: merna_core::DEFAULT_MCV.to_string(),
            trees: String::new(),
            no_level: false,
            scene: SceneState::Empty,
            scene_rx: None,
            preview_tex: None,
            preview_dims: (0, 0),
            preview_error: None,
            last_maps_checked: String::new(),
            job: None,
            progress: None,
            outcome: None,
            started: None,
            mode: Mode::Editor,
            editor: None,
            models: ModelViewer::default(),
            world_rx: None,
            world_loading: false,
            world_error: None,
            new_dialog: None,
            editor_work: None,
            last_export_maps: None,
            out_auto: None,
            logo: None,
            nav_collapsed: false,
            confirm_close: false,
            allow_close: false,
            recovery_root,
            recovery_prompt,
            recovery_error: None,
            backup_rx: None,
            last_backup_at: None,
            last_backup_rev: 0,
        };
        app.logo = logo_image(256).map(|img| {
            cc.egui_ctx
                .load_texture("merna_logo", img, egui::TextureOptions::LINEAR)
        });
        // `merna gui --maps DIR` (or `merna` with a maps folder) opens that scene in the editor.
        let start = app.maps.trim().to_string();
        if !start.is_empty() && Path::new(&start).join("height.png").is_file() {
            app.editor_start_load(&cc.egui_ctx, PathBuf::from(start));
        }
        app
    }

    fn poll_backup(&mut self) {
        let Some(rx) = self.backup_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(_) | Err(TryRecvError::Disconnected) => {}
            Err(TryRecvError::Empty) => self.backup_rx = Some(rx),
        }
    }

    fn maybe_start_backup(&mut self, ctx: &egui::Context) {
        if self.backup_rx.is_some() || self.recovery_prompt.is_some() {
            return;
        }
        let Some(ed) = self.editor.as_ref() else {
            return;
        };
        if !ed.dirty {
            return;
        }
        if self.last_backup_rev == ed.edit_rev {
            return;
        }
        if self
            .last_backup_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(20))
        {
            return;
        }
        let (baked, _) = ed.baked_save_map();
        let saved_dir = ed.saved_dir.clone();
        let root = self.recovery_root.clone();
        self.last_backup_rev = ed.edit_rev;
        self.last_backup_at = Some(Instant::now());
        let (tx, rx) = channel();
        self.backup_rx = Some(rx);
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let res = recovery::write_backup(&root, &baked, saved_dir.as_deref());
            let _ = tx.send(res);
            ctx2.request_repaint();
        });
    }

    fn processing_status(&self) -> Option<(Option<f32>, String)> {
        if let Some(job) = &self.job {
            return match job.kind {
                JobKind::Export => {
                    let frac = self
                        .progress
                        .as_ref()
                        .map(|p| {
                            if p.regions_total == 0 {
                                1.0
                            } else {
                                (p.regions_done as f32 / p.regions_total as f32).clamp(0.0, 1.0)
                            }
                        })
                        .unwrap_or(0.0);
                    let text = match &self.progress {
                        Some(p) => format!(
                            "Exporting: regions {}/{} · {} chunks · {:.1} MB · {:.1} s",
                            p.regions_done,
                            p.regions_total,
                            p.chunks_done,
                            p.bytes_written as f64 / (1024.0 * 1024.0),
                            p.elapsed_ms / 1000.0
                        ),
                        None => "Exporting: starting…".into(),
                    };
                    Some((Some(frac), text))
                }
                JobKind::Verify => Some((None, "Verifying world against the maps…".into())),
            };
        }
        if self.world_loading {
            return Some((None, "Loading world…".into()));
        }
        if self.scene_rx.is_some() {
            return Some((None, "Scanning maps folder…".into()));
        }
        if self.editor.as_ref().is_some_and(|e| e.pack_loading()) {
            return Some((None, "Loading resource pack…".into()));
        }
        if self.backup_rx.is_some() {
            return Some((None, "Saving recovery backup…".into()));
        }
        None
    }

    fn ui_processing_bar(&self, ctx: &egui::Context) -> bool {
        let Some((frac, label)) = self.processing_status() else {
            return false;
        };
        egui::TopBottomPanel::top("processing_bar")
            .frame(
                egui::Frame::default()
                    .fill(Color32::from_rgb(24, 34, 48))
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let bar = match frac {
                        Some(f) => egui::ProgressBar::new(f).show_percentage().text(label),
                        None => egui::ProgressBar::new(1.0).animate(true).text(label),
                    };
                    ui.add(bar);
                });
            });
        true
    }

    fn ui_confirm_close(&mut self, ctx: &egui::Context) {
        if !self.confirm_close {
            return;
        }
        let mut save_close = false;
        let mut discard_close = false;
        let mut cancel = false;
        let saved_dir = self
            .editor
            .as_ref()
            .and_then(|e| e.saved_dir.as_ref())
            .map(|p| p.display().to_string());
        let closed = crate::editor::dialog_viewport(
            ctx,
            "merna_confirm_close",
            "Unsaved changes",
            [420.0, 170.0],
            [320.0, 130.0],
            |ui, _ctx| {
                ui.label("You have unsaved changes. Save before closing?");
                if let Some(dir) = &saved_dir {
                    ui.label(RichText::new(dir).small().color(MUTED));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Save & Close").strong()).clicked() {
                        save_close = true;
                    }
                    if ui.button("Discard & Close").clicked() {
                        discard_close = true;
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
        if save_close {
            if self.editor_save(false) {
                recovery::clear_recovery(&self.recovery_root);
                self.confirm_close = false;
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else if discard_close {
            recovery::clear_recovery(&self.recovery_root);
            self.confirm_close = false;
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if cancel {
            self.confirm_close = false;
        }
    }

    fn ui_recovery_prompt(&mut self, ctx: &egui::Context) {
        let Some(info) = self.recovery_prompt.clone() else {
            return;
        };
        let mut act: Option<&str> = None;
        crate::editor::dialog_viewport(
            ctx,
            "merna_recovery_prompt",
            "Recover unsaved session",
            [540.0, 230.0],
            [380.0, 160.0],
            |ui, _ctx| {
                ui.label(format!(
                    "merna closed unexpectedly while editing \"{}\" ({} × {} blocks).",
                    info.title, info.width, info.height
                ));
                if let Some(dir) = &info.saved_dir {
                    ui.label(
                        RichText::new(format!("Original folder: {}", dir.display()))
                            .small()
                            .color(MUTED),
                    );
                }
                if let Some(err) = &self.recovery_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).color(RED).small());
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Load backup").strong()).clicked() {
                        act = Some("load");
                    }
                    if ui.button("Save backup…").clicked() {
                        act = Some("save");
                    }
                    if ui.button("Open backup folder").clicked() {
                        act = Some("open");
                    }
                    if ui.button("Discard").clicked() {
                        act = Some("discard");
                    }
                });
            },
        );
        match act {
            Some("load") => match crate::world::WorldMap::load(&info.scene_dir) {
                Ok(w) => {
                    self.editor_set_world(w, info.saved_dir.clone(), ctx);
                    if let Some(ed) = self.editor.as_mut() {
                        ed.dirty = true;
                        ed.status = Some(("Recovered unsaved backup.".into(), false));
                    }
                    self.recovery_prompt = None;
                    self.recovery_error = None;
                }
                Err(e) => self.recovery_error = Some(format!("Could not load backup: {e}")),
            },
            Some("save") => {
                if let Some(dst) = rfd::FileDialog::new()
                    .set_title("Choose a folder to save the recovered backup into")
                    .pick_folder()
                {
                    match recovery::copy_dir_all(&info.scene_dir, &dst) {
                        Ok(()) => {
                            recovery::clear_recovery(&self.recovery_root);
                            self.recovery_prompt = None;
                            self.recovery_error = None;
                        }
                        Err(e) => self.recovery_error = Some(format!("Could not save backup: {e}")),
                    }
                }
            }
            Some("open") => open_folder(&info.scene_dir),
            Some("discard") => {
                recovery::clear_recovery(&self.recovery_root);
                self.recovery_prompt = None;
                self.recovery_error = None;
            }
            _ => {}
        }
    }

    // -- background scene loading -------------------------------------------

    fn start_scene_load(&mut self, ctx: &egui::Context) {
        let dir = PathBuf::from(self.maps.trim());
        if dir.as_os_str().is_empty() {
            self.scene = SceneState::Empty;
            self.scene_rx = None;
            self.preview_tex = None;
            self.last_maps_checked.clear();
            return;
        }
        self.last_maps_checked = dir.display().to_string();
        self.scene = SceneState::Loading;
        self.preview_tex = None;
        self.preview_error = None;
        self.preview_dims = (0, 0);
        let (tx, rx): (Sender<SceneMsg>, Receiver<SceneMsg>) = channel();
        self.scene_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let info = load_scene(&dir);
            let hoff = info.as_ref().map(|i| i.hoff).unwrap_or(0);
            let _ = tx.send(SceneMsg::Info(info));
            ctx.request_repaint();
            if hoff != 0 || dir.join("height.png").is_file() {
                let prev = build_preview(&dir, hoff);
                let _ = tx.send(SceneMsg::Preview(prev));
                ctx.request_repaint();
            }
        });
    }

    fn poll_scene(&mut self, ctx: &egui::Context) {
        let mut msgs = Vec::new();
        let mut disconnected = false;
        if let Some(rx) = &self.scene_rx {
            loop {
                match rx.try_recv() {
                    Ok(m) => msgs.push(m),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.scene_rx = None;
        }
        for m in msgs {
            match m {
                SceneMsg::Info(Ok(info)) => {
                    // Suggest an output folder in the Minecraft saves directory (the world shows
                    // up in the game's world list) unless the user typed their own path.
                    let is_auto = self.out_auto.as_deref() == Some(self.out.trim());
                    if self.out.trim().is_empty() || is_auto {
                        self.out_auto = None;
                        match minecraft_saves_dir().filter(|d| d.is_dir()) {
                            Some(saves) => {
                                let suggested = saves
                                    .join(sanitize_folder_name(&info.id))
                                    .display()
                                    .to_string();
                                self.out = suggested.clone();
                                self.out_auto = Some(suggested);
                            }
                            None => self.out = info.id.clone(),
                        }
                    }
                    self.scene = SceneState::Loaded(info);
                }
                SceneMsg::Info(Err(e)) => {
                    self.scene = SceneState::Failed(e);
                    self.preview_tex = None;
                }
                SceneMsg::Preview(Ok(p)) => {
                    let img =
                        egui::ColorImage::from_rgba_unmultiplied([p.width, p.height], &p.pixels);
                    let tex = ctx.load_texture("preview", img, egui::TextureOptions::LINEAR);
                    self.preview_dims = (p.width, p.height);
                    self.preview_tex = Some(tex);
                    self.preview_error = None;
                }
                SceneMsg::Preview(Err(e)) => {
                    self.preview_error = Some(e);
                }
            }
        }
    }

    // -- background jobs ----------------------------------------------------

    fn build_options(&self) -> Result<(ExportOptions, Option<PathBuf>, bool), String> {
        self.build_options_for(Path::new(self.maps.trim()))
    }

    fn build_options_for(
        &self,
        maps: &Path,
    ) -> Result<(ExportOptions, Option<PathBuf>, bool), String> {
        let maps = maps.to_path_buf();
        let out = PathBuf::from(self.out.trim());
        if maps.as_os_str().is_empty() {
            return Err("Choose a maps directory first.".into());
        }
        if out.as_os_str().is_empty() {
            return Err("Choose an output world directory first.".into());
        }
        if !maps.is_dir() {
            return Err(format!("maps directory not found: {}", maps.display()));
        }
        let mut opts = ExportOptions::new(&maps, &out);
        opts.compression = self.compression;
        opts.force = self.force;
        opts.no_level = self.no_level;
        if !self.threads.trim().is_empty() {
            let n: usize = self
                .threads
                .trim()
                .parse()
                .map_err(|_| format!("threads: {:?} is not a number", self.threads.trim()))?;
            if n == 0 || n > 512 {
                return Err("threads must be between 1 and 512".into());
            }
            opts.threads = Some(n);
        }
        if !self.seed.trim().is_empty() {
            opts.seed = Some(
                self.seed
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("seed: {:?} is not an integer", self.seed.trim()))?,
            );
        }
        if !self.level_name.trim().is_empty() {
            opts.level_name = Some(self.level_name.trim().to_string());
        }
        opts.mc_version = Some(self.mc_version.clone());
        let trees = self.trees.trim();
        // Empty = the scene's own `meta.trees` default; `none` turns trees off.
        opts.trees = if trees.is_empty() {
            None
        } else {
            Some(trees.to_string())
        };
        let reference = if self.reference.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(self.reference.trim()))
        };
        let has_ref = reference.is_some();
        Ok((opts, reference, self.verify_after || has_ref))
    }

    fn start_export(&mut self, ctx: &egui::Context) {
        let (opts, reference, do_verify) = match self.build_options() {
            Ok(v) => v,
            Err(e) => {
                self.outcome = Some(Outcome {
                    kind: JobKind::Export,
                    cancelled: false,
                    error: Some(e),
                    report: None,
                    verify: None,
                    elapsed_ms: 0.0,
                });
                return;
            }
        };
        self.last_export_maps = Some(opts.maps.clone());
        self.spawn_export(ctx, opts, reference, do_verify);
    }

    /// Run an export (with optional follow-up verification) on a background thread.
    fn spawn_export(
        &mut self,
        ctx: &egui::Context,
        opts: ExportOptions,
        reference: Option<PathBuf>,
        do_verify: bool,
    ) {
        self.outcome = None;
        self.progress = None;
        self.started = Some(Instant::now());
        let cancel = CancelToken::default();
        let (tx, rx) = channel();
        self.job = Some(JobHandle {
            kind: JobKind::Export,
            can_cancel: true,
            cancel: cancel.clone(),
            rx,
        });
        editor::spawn_export_job(ctx, opts, reference, do_verify, cancel, tx);
    }

    fn start_verify(&mut self, ctx: &egui::Context) {
        let built = if matches!(self.mode, Mode::Editor | Mode::Biome) {
            match self.last_export_maps.clone() {
                Some(m) => self.build_options_for(&m),
                None => Err("Nothing has been exported from the editor yet - use “Export world” first, or verify from the “Export a maps folder” tab.".to_string()),
            }
        } else {
            self.build_options()
        };
        let (opts, reference, _) = match built {
            Ok(v) => v,
            Err(e) => {
                self.outcome = Some(Outcome {
                    kind: JobKind::Verify,
                    cancelled: false,
                    error: Some(e),
                    report: None,
                    verify: None,
                    elapsed_ms: 0.0,
                });
                return;
            }
        };
        if !opts.out.is_dir() {
            self.outcome = Some(Outcome {
                kind: JobKind::Verify,
                cancelled: false,
                error: Some(format!("world directory not found: {}", opts.out.display())),
                report: None,
                verify: None,
                elapsed_ms: 0.0,
            });
            return;
        }
        self.outcome = None;
        self.progress = None;
        self.started = Some(Instant::now());
        let (tx, rx) = channel();
        self.job = Some(JobHandle {
            kind: JobKind::Verify,
            can_cancel: false,
            cancel: CancelToken::default(),
            rx,
        });
        let ctx_d = ctx.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let vo = VerifyOptions {
                maps: opts.maps.clone(),
                world: opts.out.clone(),
                reference,
                seed: opts.seed,
            };
            let mut outcome = Outcome {
                kind: JobKind::Verify,
                cancelled: false,
                error: None,
                report: None,
                verify: None,
                elapsed_ms: 0.0,
            };
            match verify(&vo) {
                Ok(v) => outcome.verify = Some(v),
                Err(e) => outcome.error = Some(e.to_string()),
            }
            outcome.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let _ = tx.send(JobMsg::Done(outcome));
            ctx_d.request_repaint();
        });
    }

    fn poll_job(&mut self) {
        let mut done = false;
        let mut finished: Option<Outcome> = None;
        if let Some(job) = &self.job {
            loop {
                match job.rx.try_recv() {
                    Ok(JobMsg::Progress(p)) => self.progress = Some(p),
                    Ok(JobMsg::Done(o)) => {
                        finished = Some(o);
                        done = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
        }
        if let Some(o) = finished {
            self.outcome = Some(o);
        }
        if done {
            // The job's channel and progress snapshot are dropped with the handle; keeping the
            // last progress around would show a finished job as still running.
            self.job = None;
            self.progress = None;
        }
    }

    // -- UI -----------------------------------------------------------------

    /// Drop the preview texture of the tab the user just left. Both previews can be several MB;
    /// the editor one is re-rendered on demand, the export one is rebuilt when the maps change.
    fn release_hidden_previews(&mut self) {
        match self.mode {
            Mode::Editor => {
                self.preview_tex = None;
                self.preview_dims = (0, 0);
            }
            Mode::Biome => {
                self.preview_tex = None;
                self.preview_dims = (0, 0);
                if let Some(ed) = self.editor.as_mut() {
                    ed.release_preview();
                }
            }
            Mode::Export => {
                if let Some(ed) = self.editor.as_mut() {
                    ed.release_preview();
                }
            }
            Mode::Models => {}
        }
    }

    fn ui_form(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.ui_maps(ui, ctx);
        self.ui_out(ui);
        self.ui_options(ui);
    }

    fn ui_maps(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        section(ui, "1 · Input maps", |ui| {
            let mut load_now = false;
            ui.horizontal(|ui| {
                let buttons_w = 168.0;
                let resp = ui.add_sized(
                    [ui.available_width() - buttons_w, 24.0],
                    egui::TextEdit::singleline(&mut self.maps).hint_text(
                        "maps folder: height.png, water.png, materials.png, biomes.png, meta.js",
                    ),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    load_now = true;
                }
                if ui.button("Browse…").clicked() {
                    let mut dlg = rfd::FileDialog::new().set_title("Choose maps directory");
                    if let Some(p) = parent_dir(&self.maps) {
                        dlg = dlg.set_directory(p);
                    }
                    if let Some(dir) = dlg.pick_folder() {
                        self.maps = dir.display().to_string();
                        load_now = true;
                    }
                }
                if ui.button("Reload").clicked() {
                    load_now = true;
                }
            });
            if load_now {
                self.start_scene_load(ctx);
            }
            ui.add_space(4.0);
            match &self.scene {
                SceneState::Empty => {
                    ui.label(
                        RichText::new("Pick a maps folder (or drop one on this window).")
                            .color(MUTED),
                    );
                }
                SceneState::Loading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Reading scene…");
                    });
                }
                SceneState::Failed(e) => {
                    ui.label(RichText::new(format!("FAILED: {e}")).color(RED));
                }
                SceneState::Loaded(info) => {
                    self.ui_scene_info(ui, info);
                }
            }
            if let Some(e) = &self.preview_error {
                ui.label(RichText::new(format!("preview: {e}")).color(MUTED).small());
            }
        });
    }

    fn ui_scene_info(&self, ui: &mut egui::Ui, info: &SceneInfo) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width(430.0);
                egui::Grid::new("scene_info")
                    .num_columns(2)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        let title = if info.title.is_empty() {
                            info.id.clone()
                        } else {
                            format!("{} — {}", info.id, info.title)
                        };
                        ui.label(RichText::new("Scene").color(MUTED));
                        ui.add(egui::Label::new(RichText::new(title).strong()).truncate());
                        ui.end_row();

                        ui.label(RichText::new("Size").color(MUTED));
                        ui.label(format!(
                            "{} × {} blocks · {} chunks · {} region{}",
                            info.width,
                            info.height,
                            info.chunks,
                            info.regions,
                            if info.regions == 1 { "" } else { "s" }
                        ));
                        ui.end_row();

                        ui.label(RichText::new("Height").color(MUTED));
                        ui.label(format!(
                            "world Y {}..{} · hoff {}",
                            info.hmin, info.hmax, info.hoff
                        ));
                        ui.end_row();

                        if !info.terrain.is_empty() {
                            ui.label(RichText::new("Terrain").color(MUTED));
                            let t = info.terrain.join(", ").to_lowercase();
                            ui.add(egui::Label::new(t).truncate());
                            ui.end_row();
                        }
                        if !info.biomes.is_empty() {
                            ui.label(RichText::new("Biomes").color(MUTED));
                            let text = info
                                .biomes
                                .iter()
                                .map(|b| format!("{}={}", b.key, b.id))
                                .collect::<Vec<_>>()
                                .join(", ");
                            let full = info
                                .biomes
                                .iter()
                                .map(|b| format!("{} = {} ({})", b.key, b.id, b.name))
                                .collect::<Vec<_>>()
                                .join("\n");
                            ui.add(egui::Label::new(text).truncate())
                                .on_hover_text(full);
                            ui.end_row();
                        }
                        ui.label(RichText::new("Maps").color(MUTED));
                        let maps = info
                            .files
                            .iter()
                            .map(|f| format!("{} {}", f.name, fmt_bytes(f.bytes)))
                            .collect::<Vec<_>>()
                            .join(" · ");
                        ui.add(egui::Label::new(maps).truncate());
                        ui.end_row();
                    });
            });
            if let Some(tex) = &self.preview_tex {
                let (pw, ph) = self.preview_dims;
                if pw > 0 && ph > 0 {
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        let avail = ui
                            .available_width()
                            .min(scene::PREVIEW_MAX as f32)
                            .max(120.0);
                        let scale = (avail / pw as f32).min(1.0);
                        let size = egui::vec2(pw as f32 * scale, ph as f32 * scale);
                        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        let uv =
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                        ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
                        ui.label(
                            RichText::new("material colours · water depth · hillshade")
                                .small()
                                .color(MUTED),
                        );
                    });
                }
            }
        });
    }

    fn ui_out(&mut self, ui: &mut egui::Ui) {
        section(ui, "2 · Output world", |ui| {
            ui.horizontal(|ui| {
                let buttons_w = 268.0;
                ui.add_sized(
                    [ui.available_width() - buttons_w, 24.0],
                    egui::TextEdit::singleline(&mut self.out)
                        .hint_text("output world folder (gets region/*.mca + level.dat)"),
                );
                if ui
                    .button("Minecraft saves")
                    .on_hover_text("Set the output to %APPDATA%\\.minecraft\\saves\\<scene> so the world shows up in Minecraft")
                    .clicked()
                {
                    if let Some(saves) = minecraft_saves_dir() {
                        let name = self.world_folder_name();
                        self.out = saves.join(name).display().to_string();
                    }
                }
                if ui.button("Browse…").clicked() {
                    let mut dlg = rfd::FileDialog::new().set_title("Choose output world directory");
                    if let Some(p) = parent_dir(&self.out) {
                        dlg = dlg.set_directory(p);
                    }
                    if let Some(dir) = dlg.pick_folder() {
                        self.out = dir.display().to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.force, "Overwrite existing regions")
                    .on_hover_text("Without this, regions whose .mca already exists are skipped, so a rerun resumes.");
                ui.checkbox(&mut self.verify_after, "Verify after export")
                    .on_hover_text("Check the written world block-for-block against the maps (and the reference world, if set).");
            });
            if self.out.trim().is_empty() {
                ui.label(RichText::new("Tip: pick an empty folder, or use “Minecraft saves” to export straight into the game.").small().color(MUTED));
            } else if Path::new(self.out.trim()).join("region").is_dir() && !self.force {
                ui.label(RichText::new("This folder already has region files — existing regions will be skipped unless you enable overwrite.").small().color(AMBER));
            }
        });
    }

    fn ui_options(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        egui::CollapsingHeader::new(RichText::new("Export options").strong())
            .default_open(self.mode == Mode::Export)
            .show(ui, |ui| {
                egui::Grid::new("options_grid")
                    .num_columns(2)
                    .spacing([14.0, 8.0])
                    .show(ui, |ui| {
                        let logical = std::thread::available_parallelism()
                            .map(|n| n.get())
                            .unwrap_or(0);
                        ui.label(RichText::new("Threads").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.threads)
                                    .desired_width(70.0)
                                    .hint_text(format!("auto ({logical})")),
                            );
                            ui.label(
                                RichText::new("worker threads; empty = all logical CPUs")
                                    .small()
                                    .color(MUTED),
                            );
                        });
                        ui.end_row();

                        ui.label(RichText::new("Compression").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.add(egui::Slider::new(&mut self.compression, 1..=12));
                            ui.label(
                                RichText::new(
                                    "libdeflate zlib level (1 fastest · 6 default · 12 smallest)",
                                )
                                .small()
                                .color(MUTED),
                            );
                        });
                        ui.end_row();

                        ui.label(RichText::new("Minecraft").color(MUTED));
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt("mcv_combo")
                                .selected_text(self.mc_version.clone())
                                .show_ui(ui, |ui| {
                                    for v in merna_core::MC_VERSIONS {
                                        ui.selectable_value(
                                            &mut self.mc_version,
                                            v.name.to_string(),
                                            format!("{}  (DataVersion {})", v.name, v.data_version),
                                        );
                                    }
                                });
                            ui.label(
                                RichText::new(
                                    "level.dat target; older versions open in newer games",
                                )
                                .small()
                                .color(MUTED),
                            );
                        });
                        ui.end_row();

                        ui.label(RichText::new("Trees").color(MUTED));
                        ui.horizontal(|ui| {
                            trees_combo(ui, "trees_combo", &mut self.trees);
                            ui.label(
                                RichText::new("deterministic scatter above grass/podzol")
                                    .small()
                                    .color(MUTED),
                            );
                        });
                        ui.end_row();

                        ui.label(RichText::new("Seed").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.seed)
                                    .desired_width(180.0)
                                    .hint_text("default: hash of scene id"),
                            );
                            ui.label(RichText::new("written to level.dat").small().color(MUTED));
                        });
                        ui.end_row();

                        ui.label(RichText::new("Level name").color(MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.level_name)
                                .desired_width(220.0)
                                .hint_text("default: scene id"),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Reference world").color(MUTED));
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 84.0).max(120.0);
                            ui.add_sized(
                                [w, 22.0],
                                egui::TextEdit::singleline(&mut self.reference)
                                    .hint_text("optional WorldPainter world to compare against"),
                            );
                            if ui.button("Browse…").clicked() {
                                if let Some(dir) = rfd::FileDialog::new()
                                    .set_title("Choose WorldPainter reference world")
                                    .pick_folder()
                                {
                                    self.reference = dir.display().to_string();
                                }
                            }
                        });
                        ui.end_row();
                    });
                ui.checkbox(&mut self.no_level, "Do not write level.dat")
                    .on_hover_text(
                    "Only useful when the output folder already has a level.dat you want to keep.",
                );
            });
    }

    fn ui_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let busy = self.job.is_some();
        ui.add_space(6.0);
        if self.mode == Mode::Editor {
            let has_ed = self.editor.is_some();
            let ready = has_ed && !self.out.trim().is_empty();
            ui.horizontal(|ui| {
                if ready
                    && ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(RichText::new("Export world").strong()),
                        )
                        .on_hover_text("Stage the edited world and write region/*.mca + level.dat")
                        .clicked()
                {
                    self.start_export_editor(ctx);
                }
                if ui
                    .add_enabled(!busy && has_ed, egui::Button::new("Save scene"))
                    .on_hover_text("Write height.png, water.png, materials.png, biomes.png and meta.json to the scene folder")
                    .clicked()
                {
                    self.editor_save(false);
                }
                if ui
                    .add_enabled(!busy && has_ed && self.last_export_maps.is_some(), egui::Button::new("Verify only"))
                    .on_hover_text("Read the exported world back and compare every column with the maps it was exported from (heights, water, materials, biomes). Writes nothing.")
                    .clicked()
                {
                    self.start_verify(ctx);
                }
                if busy {
                    let can_cancel = self.job.as_ref().map(|j| j.can_cancel).unwrap_or(false);
                    if ui
                        .add_enabled(can_cancel, egui::Button::new("Cancel"))
                        .on_hover_text("Stop after the current region")
                        .clicked()
                    {
                        if let Some(j) = &self.job {
                            j.cancel.cancel();
                        }
                    }
                }
                let out_dir = PathBuf::from(self.out.trim());
                if !out_dir.as_os_str().is_empty() && out_dir.is_dir() && ui.button("Open folder").clicked() {
                    open_folder(&out_dir);
                }
                if let Some(ed) = &self.editor {
                    if ed.dirty {
                        ui.label(RichText::new("unsaved changes").small().color(AMBER));
                    }
                }
            });
            return;
        }
        let ready = !self.maps.trim().is_empty() && !self.out.trim().is_empty();
        ui.horizontal(|ui| {
            if ready
                && ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(RichText::new("Export world").strong()),
                    )
                    .on_hover_text("Write region/*.mca and level.dat")
                    .clicked()
            {
                self.start_export(ctx);
            }
            if ui
                .add_enabled(!busy && ready, egui::Button::new("Verify only"))
                .on_hover_text("Read an already exported world back and compare every column with the maps (heights, water, materials, biomes). Writes nothing.")
                .clicked()
            {
                self.start_verify(ctx);
            }
            if busy {
                let can_cancel = self.job.as_ref().map(|j| j.can_cancel).unwrap_or(false);
                if ui
                    .add_enabled(can_cancel, egui::Button::new("Cancel"))
                    .on_hover_text("Stop after the current region")
                    .clicked()
                {
                    if let Some(j) = &self.job {
                        j.cancel.cancel();
                    }
                }
            }
            let out_dir = PathBuf::from(self.out.trim());
            if !out_dir.as_os_str().is_empty() && out_dir.is_dir() {
                if ui.button("Open folder").clicked() {
                    open_folder(&out_dir);
                }
            }
        });
    }

    fn ui_progress(&mut self, ui: &mut egui::Ui) {
        let Some(job) = &self.job else { return };
        ui.add_space(8.0);
        match job.kind {
            JobKind::Export => {
                let frac = self
                    .progress
                    .as_ref()
                    .map(|p| {
                        if p.regions_total == 0 {
                            1.0
                        } else {
                            (p.regions_done as f32 / p.regions_total as f32).clamp(0.0, 1.0)
                        }
                    })
                    .unwrap_or(0.0);
                let text = match &self.progress {
                    Some(p) => format!(
                        "regions {}/{} · {} chunks · {:.1} MB · {:.2} s",
                        p.regions_done,
                        p.regions_total,
                        p.chunks_done,
                        p.bytes_written as f64 / (1024.0 * 1024.0),
                        p.elapsed_ms / 1000.0
                    ),
                    None => "starting…".into(),
                };
                ui.add(egui::ProgressBar::new(frac).show_percentage().text(text));
            }
            JobKind::Verify => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Verifying world against the maps…");
                });
            }
        }
        if let Some(t0) = self.started {
            ui.label(
                RichText::new(format!("elapsed {:.1} s", t0.elapsed().as_secs_f64()))
                    .small()
                    .color(MUTED),
            );
        }
    }

    fn ui_outcome(&mut self, ui: &mut egui::Ui) {
        let Some(o) = &self.outcome else { return };
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("outcome_scroll")
            .max_height(180.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                outcome_body(ui, o);
            });
    }

    fn world_folder_name(&self) -> String {
        let raw = match (&self.mode, &self.editor) {
            (Mode::Editor | Mode::Biome, Some(ed)) => ed.world.id.clone(),
            _ => match &self.scene {
                SceneState::Loaded(info) => info.id.clone(),
                _ => Path::new(self.maps.trim())
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "merna_world".into()),
            },
        };
        sanitize_folder_name(&raw)
    }
}

impl eframe::App for MernaApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        flush_square_windows();
        let mode_before = self.mode;
        self.poll_scene(ctx);
        self.poll_job();
        self.editor_poll(ctx);

        // First frame with a maps path prefilled (e.g. `merna gui --maps DIR`).
        if self.mode == Mode::Export
            && matches!(self.scene, SceneState::Empty)
            && !self.maps.trim().is_empty()
            && self.last_maps_checked.is_empty()
        {
            self.start_scene_load(ctx);
        }

        self.poll_backup();
        self.maybe_start_backup(ctx);

        if ctx.input(|i| i.viewport().close_requested()) {
            if self.editor.as_ref().is_some_and(|ed| ed.dirty) && !self.allow_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm_close = true;
            }
        }

        // Drag & drop a folder onto the window: scenes open in the editor, other folders load as
        // maps for the export tab.
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        for p in dropped {
            if !p.is_dir() {
                continue;
            }
            if self.mode == Mode::Editor {
                if p.join("height.png").is_file() {
                    self.editor_start_load(ctx, p);
                } else {
                    self.maps = p.display().to_string();
                    self.start_scene_load(ctx);
                    self.mode = Mode::Export;
                }
            } else if p.join("height.png").is_file() {
                // A scene folder dropped on the export tab opens in the editor instead.
                self.editor_start_load(ctx, p);
                self.mode = Mode::Editor;
            } else {
                self.maps = p.display().to_string();
                self.start_scene_load(ctx);
            }
        }

        // Editor shortcuts (only when no text field has focus and no dialog is open).
        let modal_open = self
            .editor
            .as_ref()
            .map(|e| e.ops_dialog_open())
            .unwrap_or(false);
        if self.mode == Mode::Editor
            && self.new_dialog.is_none()
            && !modal_open
            && self.editor.is_some()
            && ctx.memory(|m| m.focused().is_none())
        {
            let (undo_key, redo_key) = ctx.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z),
                    i.consume_key(
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::Z,
                    ) || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y),
                )
            });
            if let Some(ed) = self.editor.as_mut() {
                if undo_key {
                    ed.undo();
                }
                if redo_key {
                    ed.redo();
                }
            }
        }

        // Global operations top bar (editor only): undo/redo, history, resize, cut/crop, smooth/global ops, layers.
        if self.mode == Mode::Editor && self.editor.is_some() {
            egui::TopBottomPanel::top("global_ops")
                .frame(
                    egui::Frame::default()
                        .fill(Color32::from_rgb(26, 30, 38))
                        .inner_margin(egui::Margin::symmetric(10, 6)),
                )
                .show(ctx, |ui| {
                    if let Some(ed) = self.editor.as_mut() {
                        crate::editor::top_bar_ui(ui, ed);
                    }
                });
        }

        let processing = self.ui_processing_bar(ctx);

        let collapsed_panel = egui::SidePanel::left("nav_collapsed")
            .resizable(false)
            .exact_width(56.0)
            .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(6, 12)));
        let expanded_panel = egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(188.0)
            .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(12, 12)));
        let nav_collapsed = self.nav_collapsed;
        egui::SidePanel::show_animated_between(
            ctx,
            !nav_collapsed,
            collapsed_panel,
            expanded_panel,
            |ui, how| {
                if how < 0.5 {
                    ui.vertical_centered(|ui| {
                        if let Some(logo) = &self.logo {
                            if ui
                                .add(
                                    egui::ImageButton::new((logo.id(), egui::Vec2::splat(26.0)))
                                        .frame(false),
                                )
                                .on_hover_text("Show the side menu")
                                .clicked()
                            {
                                self.nav_collapsed = false;
                            }
                        }
                        ui.add_space(6.0);
                        if ui
                            .add_sized([ui.available_width(), 26.0], egui::Button::new(">>"))
                            .on_hover_text("Show the side menu")
                            .clicked()
                        {
                            self.nav_collapsed = false;
                        }
                    });
                    return;
                }

                ui.horizontal(|ui| {
                    if let Some(logo) = &self.logo {
                        ui.image((logo.id(), egui::Vec2::splat(30.0)));
                        ui.add_space(6.0);
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new("merna").heading().strong());
                        ui.label(RichText::new(VERSION).small().color(MUTED));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        if ui
                            .small_button("<<")
                            .on_hover_text("Collapse the side menu")
                            .clicked()
                        {
                            self.nav_collapsed = true;
                        }
                    });
                });
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                for (mode, label) in [
                    (Mode::Editor, "World editor"),
                    (Mode::Models, "Model review"),
                    (Mode::Export, "Export a maps folder"),
                ] {
                    let resp = ui.add_sized(
                        [ui.available_width(), 28.0],
                        egui::SelectableLabel::new(self.mode == mode, RichText::new(label)),
                    );
                    if resp.clicked() {
                        self.mode = mode;
                        if mode == Mode::Editor {
                            self.nav_collapsed = true;
                        }
                    }
                    ui.add_space(2.0);
                }
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                let biome_open = self.mode == Mode::Biome;
                let resp = ui
                    .add_sized(
                        [ui.available_width(), 28.0],
                        egui::SelectableLabel::new(biome_open, RichText::new("Biome editor")),
                    )
                    .on_hover_text(
                        "Show the biome editor in the main window to create, copy, delete and edit biomes - works without loading a world",
                    );
                if resp.clicked() {
                    self.open_biome_workshop(ctx);
                }
            },
        );

        egui::TopBottomPanel::bottom("status")
            .resizable(false)
            .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(16, 10)))
            .show(ctx, |ui| {
                self.ui_actions(ui, ctx);
                self.ui_progress(ui);
                self.ui_outcome(ui);
            });

        match self.mode {
            Mode::Editor => {
                // Tool dialogs are separate OS windows, but eframe still paints them from this
                // parent frame (immediate viewports). Draw them *before* the map previews so a
                // window that is opening or being resized gets its paint in first and is never
                // left waiting behind a preview re-render in the same frame.
                self.ui_new_dialog(ctx);
                if let Some(ed) = self.editor.as_mut() {
                    ed.ui_global_ops(ctx);
                }
                if self.editor.is_some() {
                    self.ui_editor_side(ctx);
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::default().inner_margin(egui::Margin::same(8)))
                    .show(ctx, |ui| {
                        if self.editor.is_some() {
                            self.ui_viewport(ui, ctx, frame);
                        } else {
                            self.ui_welcome(ui, ctx);
                        }
                    });
            }
            Mode::Biome => {
                // Same reasoning as the editor: paint the pixel-editor window before the biome
                // preview so it is not held up by the 3D rebuild.
                if let Some(ed) = self.editor.as_mut() {
                    if ed.pixel.open {
                        crate::pixel::window(ctx, ed);
                    }
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::default().inner_margin(egui::Margin::same(8)))
                    .show(ctx, |ui| {
                        self.ui_biome_editor(ui, ctx);
                    });
            }
            Mode::Models => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::default().inner_margin(egui::Margin::same(8)))
                    .show(ctx, |ui| {
                        self.models.ui(ui, ctx);
                    });
            }
            Mode::Export => {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            self.ui_form(ui, ctx);
                            ui.add_space(12.0);
                        });
                });
            }
        }

        self.ui_confirm_close(ctx);
        self.ui_recovery_prompt(ctx);

        if self.mode != mode_before {
            self.release_hidden_previews();
        }

        if processing {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }
}

impl Drop for MernaApp {
    /// Remove the scratch scene staged for export. Without this, every editor export leaves a
    /// four-PNG scene folder behind in the temp directory.
    fn drop(&mut self) {
        if let Some(dir) = self.editor_work.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
        recovery::clear_recovery(&self.recovery_root);
    }
}

// ---------------------------------------------------------------------------
// Rendering helpers
// ---------------------------------------------------------------------------

/// Tree scatter presets; the stored value is empty (the scene's `meta.trees` default), `none`
/// or `KIND[:PERCENT]`.
pub(crate) const TREE_CHOICES: [(&str, &str); 7] = [
    ("", "scene default"),
    ("none", "none"),
    ("oak", "oak (4%)"),
    ("oak:8", "oak (8%)"),
    ("birch", "birch (4%)"),
    ("spruce", "spruce (4%)"),
    ("mixed", "mixed (4%)"),
];

/// Shared tree dropdown (main export options and the editor export panel).
pub(crate) fn trees_combo(ui: &mut egui::Ui, id: &str, trees: &mut String) {
    let shown = if trees.is_empty() {
        "scene default"
    } else {
        trees.as_str()
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (value, label) in TREE_CHOICES {
                ui.selectable_value(trees, value.to_string(), label);
            }
        });
}

fn section<R>(ui: &mut egui::Ui, title: &str, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    ui.add_space(8.0);
    ui.label(RichText::new(title).strong().size(14.0));
    ui.add_space(2.0);
    let r = egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(10))
        .show(ui, add)
        .inner;
    ui.add_space(2.0);
    r
}

fn outcome_body(ui: &mut egui::Ui, o: &Outcome) {
    if o.cancelled {
        ui.label(
            RichText::new("Cancelled — the export stopped before finishing.")
                .color(AMBER)
                .strong(),
        );
        return;
    }
    if let Some(e) = &o.error {
        ui.label(RichText::new(format!("FAILED: {e}")).color(RED).strong());
        if let Some(r) = &o.report {
            // Export succeeded but the follow-up verification could not run.
            ui.label(
                RichText::new(format!(
                    "Exported {} — {} chunks in {} region(s), {:.2} MB, {:.0} ms",
                    r.scene,
                    r.chunks,
                    r.regions_written,
                    r.bytes_written as f64 / (1024.0 * 1024.0),
                    r.elapsed_ms
                ))
                .color(GREEN),
            );
        }
        return;
    }

    let mut details: Vec<String> = Vec::new();
    if let Some(r) = &o.report {
        ui.label(
            RichText::new(format!(
                "Exported {} — {} chunks in {} region(s), {:.2} MB, {:.0} ms ({:.0} chunks/s)  ·  world: {}",
                r.scene,
                r.chunks,
                r.regions_written,
                r.bytes_written as f64 / (1024.0 * 1024.0),
                r.elapsed_ms,
                r.chunks_per_sec,
                r.out
            ))
            .color(GREEN)
            .strong(),
        );
        details.push(format!(
            "spawn: x {}  y {}  z {}",
            r.spawn.0, r.spawn.1, r.spawn.2
        ));
        details.push(format!("seed: {}", r.seed));
        details.push(format!(
            "threads: {}   compression level: {}",
            r.threads, r.compression
        ));
        if r.bytes_written > 0 {
            details.push(format!(
                "payload: {:.2} MB compressed ({:.1}% of the region files; the rest is headers and 4 KiB sector padding)",
                r.payload_bytes as f64 / (1024.0 * 1024.0),
                r.payload_bytes as f64 * 100.0 / r.bytes_written as f64
            ));
        }
        details.push(format!(
            "level.dat: {}",
            if r.level_dat {
                "written"
            } else {
                "not written"
            }
        ));
        if let Some(t) = &r.trees {
            details.push(format!("trees: {t}"));
        }
        if r.regions_skipped > 0 {
            details.push(format!(
                "{} existing region(s) left untouched (overwrite is off)",
                r.regions_skipped
            ));
        }
    }
    if let Some(v) = &o.verify {
        let (color, title) = match (v.ok, o.kind == JobKind::Export) {
            (true, true) => (GREEN, "Verification passed"),
            (true, false) => (GREEN, "World verified"),
            (false, _) => (RED, "Verification FAILED"),
        };
        ui.label(
            RichText::new(format!(
                "{title} — {} world chunks / {} map chunks, {} missing, {} extra · {} blocks checked, {} mismatches · {} heightmap mismatches · {} biome cells, {} mismatches",
                v.world_chunks,
                v.map_chunks,
                v.missing_chunks,
                v.extra_chunks,
                v.blocks_checked,
                v.block_mismatches,
                v.heightmap_mismatches,
                v.biome_cells_checked,
                v.biome_mismatches
            ))
            .color(color)
            .strong(),
        );
        if let Some(rr) = &v.reference {
            let (rc, verdict) = if rr.ok {
                (GREEN, "OK")
            } else {
                (RED, "FAILED")
            };
            ui.label(
                RichText::new(format!(
                    "vs WorldPainter reference: {verdict} — {} chunks compared · top height mismatches {} · top block mismatches {} (mesa strata skipped {}) · water top mismatches {} (decorated skipped {}) · biome cell mismatches {} · missing {} / {}",
                    rr.chunks_compared,
                    rr.top_height_mismatches,
                    rr.top_block_mismatches,
                    rr.mesa_strata_skipped,
                    rr.water_top_mismatches,
                    rr.water_top_decorated_skipped,
                    rr.biome_cell_mismatches,
                    rr.missing_in_world,
                    rr.missing_in_reference
                ))
                .color(rc),
            );
            details.push(format!("reference world chunks: {}", rr.ref_chunks));
        }
        details.push(format!("verify time: {:.0} ms", v.elapsed_ms));
        details.push(format!("total time: {:.0} ms", o.elapsed_ms));
    }

    if details.is_empty() {
        return;
    }
    let notes = o.verify.as_ref().map(|v| v.meta_errors.len()).unwrap_or(0);
    let samples = o
        .verify
        .as_ref()
        .and_then(|v| v.reference.as_ref())
        .map(|r| r.samples.len())
        .unwrap_or(0);
    egui::CollapsingHeader::new(format!(
        "Details ({notes} notes, {samples} reference samples)"
    ))
    .default_open(false)
    .show(ui, |ui| {
        for d in &details {
            ui.label(RichText::new(d).small().color(MUTED));
        }
        if let Some(v) = &o.verify {
            for s in v.meta_errors.iter().take(20) {
                ui.label(RichText::new(s).monospace().small());
            }
            if let Some(rr) = &v.reference {
                for s in rr.samples.iter().take(12) {
                    ui.label(RichText::new(s).monospace().small());
                }
            }
        }
    });
}

fn fmt_bytes(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.2} MB", n as f64 / (1024.0 * 1024.0))
    } else if n >= 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}

fn parent_dir(path: &str) -> Option<PathBuf> {
    let p = Path::new(path.trim());
    if p.is_dir() {
        Some(p.to_path_buf())
    } else {
        p.parent().filter(|d| d.is_dir()).map(|d| d.to_path_buf())
    }
}

fn sanitize_folder_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() {
        "merna_world".into()
    } else {
        s
    }
}

fn minecraft_saves_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(".minecraft").join("saves"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/minecraft/saves"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".minecraft").join("saves"))
    }
}

/// Set when a new top-level window may have appeared; handled on the next root frame.
static SQUARE_WINDOWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Queue a square-corner pass for the process's windows, done on the next root frame (after a
/// new dialog's OS window actually exists).
pub(crate) fn request_square_windows() {
    SQUARE_WINDOWS.store(true, std::sync::atomic::Ordering::Relaxed);
}

/// Handle a queued square-corner pass. Called once per root frame.
pub(crate) fn flush_square_windows() {
    if SQUARE_WINDOWS.swap(false, std::sync::atomic::Ordering::Relaxed) {
        make_windows_square();
    }
}

/// Ask Windows not to round the corners of this process's top-level windows (Windows 11 rounds
/// them by default). Enumerates our own windows and sets `DWMWA_WINDOW_CORNER_PREFERENCE` to
/// `DWMWCP_DONOTROUND`; a harmless no-op on Windows 10 and earlier. Called at startup and whenever
/// a dialog window first appears.
pub(crate) fn make_windows_square() {
    #[cfg(target_os = "windows")]
    square_windows::apply();
}

#[cfg(target_os = "windows")]
mod square_windows {
    use std::ffi::c_void;

    /// `DWMWA_WINDOW_CORNER_PREFERENCE` (dwmapi.h).
    const WINDOW_CORNER_PREFERENCE: u32 = 33;
    /// `DWMWCP_DONOTROUND` (dwmapi.h).
    const DO_NOT_ROUND: i32 = 1;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            attr: u32,
            value: *const c_void,
            size: u32,
        ) -> i32;
    }

    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: extern "system" fn(*mut c_void, isize) -> i32, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: *mut c_void, pid: *mut u32) -> u32;
        fn GetCurrentProcessId() -> u32;
    }

    extern "system" fn visit(hwnd: *mut c_void, lparam: isize) -> i32 {
        let mut pid = 0u32;
        // SAFETY: `hwnd` comes from `EnumWindows`; `pid` is a valid out-pointer.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid == lparam as u32 {
            let pref = DO_NOT_ROUND;
            // SAFETY: `hwnd` is a live window and the attribute reads one `i32` of the given size.
            unsafe {
                DwmSetWindowAttribute(
                    hwnd,
                    WINDOW_CORNER_PREFERENCE,
                    &pref as *const i32 as *const c_void,
                    std::mem::size_of::<i32>() as u32,
                );
            }
        }
        1 // keep enumerating
    }

    pub(super) fn apply() {
        // SAFETY: `EnumWindows` walks top-level windows and calls `visit` with valid handles.
        unsafe {
            let pid = GetCurrentProcessId();
            EnumWindows(visit, pid as isize);
        }
    }
}

fn open_folder(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn logo_decodes() {
        let img = super::logo_image(64).expect("the shipped logo must decode");
        assert_eq!(img.size, [64, 64]);
    }
}
