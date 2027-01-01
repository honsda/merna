//! River conversion: the "River conversion…" global tool.
//!
//! The dialog runs the shared hydrology engine from `merna_build::rivers` on a
//! background thread. The live preview stamps the whole map downsampled to at
//! most ~640 cells per side (approximate, labelled as such); **Apply** runs the
//! same engine at full resolution and edits the map as one undo step per dialog
//! session — a second Apply restores the cells the first one touched before
//! stamping again. The "Dataset used" dropdown selects a profile (NHDPlus HR,
//! HydroSHEDS/HydroRIVERS, OpenStreetMap, MERIT Hydro, DEM only/derive, Custom)
//! whose field mappings and defaults fill the mapping boxes; Auto-detect inspects
//! the loaded files and picks one, leaving every field editable. Settings that
//! need data the current dataset does not have are shown greyed with a reason,
//! never hidden. The configuration is persisted as `rivers.json` next to the
//! scene.

use crate::world::{self, WorldMap};
use crate::{GREEN, MUTED, RED};
use eframe::egui::{self, Color32, ColorImage, RichText, TextureHandle, TextureOptions};
use merna_build::rivers::{
    self, Dataset, Georef, GridCtx, PrepareCache, Preset, QUnit, RiverConfig, RiverDeltas,
    RiverStats, StampOpts,
};
use merna_core::meta::SceneMeta;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;

/// Longest preview side in cells; the whole map is downsampled to at most this.
const PREVIEW_CAP: usize = 640;
const TEX_OPTS: TextureOptions = TextureOptions::LINEAR;

// ---------------------------------------------------------------------------
// Worker thread
// ---------------------------------------------------------------------------

/// The whole map sampled down to the preview grid: one cell per preview pixel,
/// in world-Y / index units of the map (`block_m * stride` per cell).
struct Sampled {
    ctx: GridCtx,
    stride: u32,
    pw: usize,
    ph: usize,
    heights: Vec<f32>,
    water: Vec<f32>,
    mat: Vec<u8>,
    biome: Vec<u8>,
    tree: Vec<u8>,
}

enum Job {
    Preview {
        rev: u64,
        cfg: RiverConfig,
        dataset: Dataset,
        sample: Sampled,
        opts: StampOpts,
        tints: Vec<[f32; 3]>,
    },
    Apply {
        rev: u64,
        cfg: RiverConfig,
        dataset: Dataset,
        ctx: GridCtx,
        heights: Vec<f32>,
        opts: StampOpts,
    },
}

enum Done {
    Preview {
        rev: u64,
        image: ColorImage,
        stats: RiverStats,
        warnings: Vec<String>,
        ms: f64,
        stride: u32,
    },
    Applied {
        rev: u64,
        deltas: RiverDeltas,
        warnings: Vec<String>,
        ms: f64,
    },
    Failed {
        rev: u64,
        error: String,
    },
}

fn spawn_worker(ctx: egui::Context, cancel: Arc<AtomicBool>) -> (Sender<Job>, Receiver<Done>) {
    let (jt, jr) = std::sync::mpsc::channel();
    let (dt, dr) = std::sync::mpsc::channel();
    std::thread::Builder::new()
        .name("merna-rivers".into())
        .spawn(move || {
            let mut cache = PrepareCache::default();
            while let Ok(job) = jr.recv() {
                cancel.store(false, Ordering::Relaxed);
                let ok = dt.send(run_job(job, &mut cache, &cancel)).is_ok();
                ctx.request_repaint();
                if !ok {
                    break;
                }
            }
        })
        .expect("river worker thread");
    (jt, dr)
}

fn run_job(job: Job, cache: &mut PrepareCache, cancel: &AtomicBool) -> Done {
    let t0 = Instant::now();
    let ms = |t0: Instant| t0.elapsed().as_secs_f64() * 1000.0;
    match job {
        Job::Preview {
            rev,
            cfg,
            dataset,
            sample,
            opts,
            tints,
        } => match rivers::prepare_cached(
            &cfg,
            dataset,
            &sample.ctx,
            &sample.heights,
            cache,
            Some(cancel),
        ) {
            Ok(prep) => {
                let mut h = sample.heights.clone();
                let mut wl = sample.water.clone();
                let mut m = sample.mat.clone();
                let mut b = sample.biome.clone();
                let deltas = rivers::stamp_into(
                    &sample.ctx,
                    &mut h,
                    &prep.vectors.channels,
                    &prep.vectors.pools,
                    &cfg.settings,
                    &opts,
                );
                for &(i, w) in &deltas.water {
                    let k = i as usize;
                    if k < wl.len() {
                        wl[k] = if w.is_nan() { h[k] } else { w };
                    }
                }
                for &(i, v) in &deltas.mat {
                    if (i as usize) < m.len() {
                        m[i as usize] = v;
                    }
                }
                for &(i, v) in &deltas.biome {
                    if (i as usize) < b.len() {
                        b[i as usize] = v;
                    }
                }
                let image = render_preview_image(&sample, &h, &wl, &m, &b, &tints);
                Done::Preview {
                    rev,
                    image,
                    stats: deltas.stats,
                    warnings: prep.vectors.warnings.clone(),
                    ms: ms(t0),
                    stride: sample.stride,
                }
            }
            Err(e) => Done::Failed { rev, error: e },
        },
        Job::Apply {
            rev,
            cfg,
            dataset,
            ctx,
            heights,
            opts,
        } => match rivers::prepare_cached(&cfg, dataset, &ctx, &heights, cache, Some(cancel)) {
            Ok(prep) => {
                let mut h = heights;
                let deltas = rivers::stamp_into(
                    &ctx,
                    &mut h,
                    &prep.vectors.channels,
                    &prep.vectors.pools,
                    &cfg.settings,
                    &opts,
                );
                Done::Applied {
                    rev,
                    deltas,
                    warnings: prep.vectors.warnings.clone(),
                    ms: ms(t0),
                }
            }
            Err(e) => Done::Failed { rev, error: e },
        },
    }
}

// ---------------------------------------------------------------------------
// Preview sampling and rendering (same colours as the 2D viewport)
// ---------------------------------------------------------------------------

fn sample_region(w: &WorldMap, g: &Georef) -> Result<Sampled, String> {
    g.validate()?;
    let (width, height) = (w.width as usize, w.height as usize);
    if width == 0 || height == 0 {
        return Err("The map is empty.".into());
    }
    let stride = width.max(height).div_ceil(PREVIEW_CAP).max(1);
    let pw = width.div_ceil(stride);
    let ph = height.div_ceil(stride);
    let full = GridCtx::from_georef(g, width, height);
    let ctx = full.subregion(0, 0, width, height, stride);
    let n = pw * ph;
    let mut s = Sampled {
        ctx,
        stride: stride as u32,
        pw,
        ph,
        heights: Vec::with_capacity(n),
        water: Vec::with_capacity(n),
        mat: Vec::with_capacity(n),
        biome: Vec::with_capacity(n),
        tree: Vec::with_capacity(n),
    };
    for pr in 0..ph {
        let z = (pr * stride + stride / 2).min(height - 1);
        for pc in 0..pw {
            let x = (pc * stride + stride / 2).min(width - 1);
            let i = z * width + x;
            s.heights.push(w.heights[i]);
            s.water.push(w.water[i]);
            s.mat.push(w.mat[i]);
            s.biome.push(w.biome[i]);
            s.tree.push(w.tree[i]);
        }
    }
    Ok(s)
}

/// Same look as the editor's 2D viewport (`world::render_preview_region`),
/// applied to the stamped preview arrays. `NaN` water cells are dry stream beds.
fn render_preview_image(
    s: &Sampled,
    h: &[f32],
    wl: &[f32],
    m: &[u8],
    b: &[u8],
    tints: &[[f32; 3]],
) -> ColorImage {
    let (pw, ph) = (s.pw, s.ph);
    let mut pixels = vec![0u8; pw * ph * 4];
    let fallback = [0.50, 0.60, 0.40];
    for r in 0..ph {
        for c in 0..pw {
            let i = r * pw + c;
            let y = h[i];
            let water = wl[i];
            let rgb = if water.is_finite() && water > y {
                let depth = ((water - y) / 24.0).clamp(0.0, 1.0);
                let shallow = [0.36, 0.60, 0.92];
                let deep = [0.05, 0.13, 0.34];
                [
                    shallow[0] + (deep[0] - shallow[0]) * depth,
                    shallow[1] + (deep[1] - shallow[1]) * depth,
                    shallow[2] + (deep[2] - shallow[2]) * depth,
                ]
            } else {
                let base = world::material_color(m[i], y.round() as i32);
                let tint = tints.get(b[i] as usize).copied().unwrap_or(fallback);
                [
                    base[0] * 0.62 + tint[0] * 0.38,
                    base[1] * 0.62 + tint[1] * 0.38,
                    base[2] * 0.62 + tint[2] * 0.38,
                ]
            };
            let rgb = if s.tree[i] != 0 {
                [0.20, 0.46, 0.18]
            } else {
                rgb
            };
            let hx = (h[r * pw + (c + 1).min(pw - 1)] - h[r * pw + c.saturating_sub(1)]) * 0.5;
            let hz = (h[(r + 1).min(ph - 1) * pw + c] - h[r.saturating_sub(1) * pw + c]) * 0.5;
            let shade = (0.96 - hx * 0.55 - hz * 0.55).clamp(0.45, 1.30);
            let o = i * 4;
            pixels[o] = (rgb[0] * shade * 255.0).clamp(0.0, 255.0) as u8;
            pixels[o + 1] = (rgb[1] * shade * 255.0).clamp(0.0, 255.0) as u8;
            pixels[o + 2] = (rgb[2] * shade * 255.0).clamp(0.0, 255.0) as u8;
            pixels[o + 3] = 255;
        }
    }
    ColorImage::from_rgba_unmultiplied([pw, ph], &pixels)
}

// ---------------------------------------------------------------------------
// Apply session: cells touched by earlier Applies, with their pre-Apply values
// ---------------------------------------------------------------------------

/// Cells touched by earlier Applies in one dialog session with the values they
/// had before the first Apply. A re-Apply writes these back before stamping the
/// new deltas, so every Apply in the session starts from the original map and
/// only one undo snapshot (taken before the first Apply) is needed.
pub struct AppliedSession {
    h: HashMap<u32, f32>,
    w: HashMap<u32, f32>,
    m: HashMap<u32, u8>,
    b: HashMap<u32, u8>,
}

impl AppliedSession {
    pub fn new() -> AppliedSession {
        AppliedSession {
            h: HashMap::new(),
            w: HashMap::new(),
            m: HashMap::new(),
            b: HashMap::new(),
        }
    }

    /// Restore the originals of earlier Applies, then stamp `deltas` onto `t`.
    /// `NaN` water entries (dry stream beds) sit at the new ground level.
    pub fn apply(&mut self, t: &mut WorldMap, deltas: &RiverDeltas) {
        let n = t.width as usize * t.height as usize;
        let ok = |i: u32| (i as usize) < n;
        // 1. Remember the pre-Apply values of every newly touched cell.
        for &(i, _) in &deltas.heights {
            if ok(i) && !self.h.contains_key(&i) {
                self.h.insert(i, t.heights[i as usize]);
            }
        }
        for &(i, _) in &deltas.water {
            if ok(i) && !self.w.contains_key(&i) {
                self.w.insert(i, t.water[i as usize]);
            }
        }
        for &(i, _) in &deltas.mat {
            if ok(i) && !self.m.contains_key(&i) {
                self.m.insert(i, t.mat[i as usize]);
            }
        }
        for &(i, _) in &deltas.biome {
            if ok(i) && !self.b.contains_key(&i) {
                self.b.insert(i, t.biome[i as usize]);
            }
        }
        // 2. Restore the cells touched by earlier Applies this session.
        for (&i, &v) in &self.h {
            t.heights[i as usize] = v;
        }
        for (&i, &v) in &self.w {
            t.water[i as usize] = v;
        }
        for (&i, &v) in &self.m {
            t.mat[i as usize] = v;
        }
        for (&i, &v) in &self.b {
            t.biome[i as usize] = v;
        }
        // 3. Stamp the new deltas.
        for &(i, y) in &deltas.heights {
            if ok(i) {
                t.heights[i as usize] = y.clamp(0.0, 255.0);
            }
        }
        for &(i, ws) in &deltas.water {
            if ok(i) {
                let k = i as usize;
                t.water[k] = if ws.is_nan() {
                    t.heights[k]
                } else {
                    ws.clamp(0.0, 255.0)
                };
            }
        }
        for &(i, v) in &deltas.mat {
            if ok(i) {
                t.mat[i as usize] = v;
            }
        }
        for &(i, v) in &deltas.biome {
            if ok(i) {
                t.biome[i as usize] = v;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// World view data the dialog needs (kept out of the borrow of `Editor`)
// ---------------------------------------------------------------------------

/// A small snapshot of the map the dialog UI needs: terrain labels, biome names
/// and grass tints, plus the scene directory for persistence.
pub struct RiverView {
    pub terrain_labels: Vec<String>,
    pub biome_names: Vec<String>,
    pub tints: Vec<[f32; 3]>,
    pub saved_dir: Option<PathBuf>,
}

impl RiverView {
    pub fn of(w: &WorldMap, saved_dir: &Option<PathBuf>) -> RiverView {
        let terrain_labels: Vec<String> = (0..w.terrain.len().max(10))
            .map(|i| world::terrain_label(i, w.terrain.get(i).map(|s| s.as_str()).unwrap_or("")))
            .collect();
        let biome_names = w.biomes.iter().map(|b| b.name.clone()).collect();
        let tints = w.biomes.iter().map(|b| b.grass_rgb()).collect();
        RiverView {
            terrain_labels,
            biome_names,
            tints,
            saved_dir: saved_dir.clone(),
        }
    }
}

fn resolve_material(view: &RiverView, name: &str) -> Option<u8> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    view.terrain_labels
        .iter()
        .position(|l| l.eq_ignore_ascii_case(n))
        .or_else(|| {
            world::DEFAULT_TERRAIN
                .iter()
                .position(|k| k.eq_ignore_ascii_case(n))
        })
        .filter(|&i| i < 256)
        .map(|i| i as u8)
}

fn resolve_biome(view: &RiverView, name: &str) -> Option<u8> {
    let n = name.trim();
    if n.is_empty() {
        return None;
    }
    view.biome_names
        .iter()
        .position(|b| b.eq_ignore_ascii_case(n))
        .filter(|&i| i < 256)
        .map(|i| i as u8)
}

// ---------------------------------------------------------------------------
// Georeference prefill from the scene metadata
// ---------------------------------------------------------------------------

fn to_web_mercator(lon: f64, lat: f64) -> (f64, f64) {
    const R: f64 = 6_378_137.0;
    let x = lon * std::f64::consts::PI * R / 180.0;
    let lat = lat.clamp(-85.06, 85.06);
    let y = R
        * ((std::f64::consts::PI / 4.0) + lat * std::f64::consts::PI / 360.0)
            .tan()
            .ln();
    (x, y)
}

/// Prefill the georeference from the scene's `meta.json`/`meta.js`: block size,
/// vertical scale, datum (derived from the sea level when `datum_m` is absent)
/// and the map extent (Web-Mercator; `lon`/`lat` bounds are converted).
pub fn prefill_georef(dir: Option<&Path>) -> Georef {
    let mut g = Georef {
        crs: "EPSG:3857".into(),
        xmin: 0.0,
        ymax: 0.0,
        block_m: 30.0,
        vert_m: 20.0,
        elev_y0: 0.0,
    };
    let Some(dir) = dir else {
        return g;
    };
    let Ok(meta) = SceneMeta::load(dir) else {
        return g;
    };
    let x = &meta.extra;
    let f = |k: &str| x.get(k).and_then(|v| v.as_f64());
    if let Some(b) = f("block_m") {
        g.block_m = b;
    }
    if let Some(b) = f("blockV_m") {
        g.vert_m = b;
    }
    let datum_block = f("datumBlock");
    let datum_m = f("datum_m").or_else(|| {
        // seaM = datum_m + (seaLevelBlock - datumBlock) * blockV
        let db = datum_block?;
        let sea_m = f("seaLevelM")?;
        let sea_b = f("seaLevelBlock")?;
        Some(sea_m - (sea_b - db) * g.vert_m)
    });
    if let Some(dm) = datum_m {
        // Elevation at world Y = 0: encode_y(elev) = (elev - elev_y0) / vert_m.
        g.elev_y0 = dm - datum_block.unwrap_or(0.0) * g.vert_m;
    }
    if let Some(b) = x.get("bounds") {
        let num = |k: &str| b.get(k).and_then(|v| v.as_f64());
        let arr = |k: &str| -> Option<(f64, f64)> {
            let a = b.get(k)?.as_array()?;
            if a.len() != 2 {
                return None;
            }
            Some((a[0].as_f64()?, a[1].as_f64()?))
        };
        let epsg = b.get("epsg").and_then(|v| v.as_i64());
        if let (Some(x0), Some(y1)) = (num("xmin"), num("ymax")) {
            if epsg == Some(4326) {
                g.xmin = to_web_mercator(x0, 0.0).0;
                g.ymax = to_web_mercator(0.0, y1).1;
            } else {
                g.xmin = x0;
                g.ymax = y1;
            }
        } else if let (Some((lon0, _)), Some((_, lat1))) = (arr("lon"), arr("lat")) {
            let (mx, _) = to_web_mercator(lon0, 0.0);
            let (_, my) = to_web_mercator(0.0, lat1);
            g.xmin = mx;
            g.ymax = my;
        }
    }
    g
}

// ---------------------------------------------------------------------------
// Configuration persistence
// ---------------------------------------------------------------------------

fn config_path(dir: &Option<PathBuf>) -> Option<PathBuf> {
    dir.as_ref().map(|d| d.join("rivers.json"))
}

fn load_config(dir: &Option<PathBuf>) -> RiverConfig {
    if let Some(p) = config_path(dir) {
        if let Ok(text) = std::fs::read_to_string(&p) {
            if let Ok(cfg) = serde_json::from_str::<RiverConfig>(&text) {
                return cfg;
            }
        }
    }
    let mut cfg = RiverConfig::default();
    cfg.georef = prefill_georef(dir.as_deref());
    cfg
}

// ---------------------------------------------------------------------------
// The dialog
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BusyKind {
    Preview,
    Apply,
}

struct PreviewInfo {
    stats: RiverStats,
    warnings: Vec<String>,
    ms: f64,
    stride: u32,
}

pub struct RiverDialog {
    pub cfg: RiverConfig,
    resolved: (Dataset, Option<String>),
    auto_note: String,
    detect_sig: String,
    tx: Sender<Job>,
    rx: Receiver<Done>,
    cancel: Arc<AtomicBool>,
    pub(crate) busy: Option<(BusyKind, u64)>,
    rev: u64,
    sent_key: String,
    pub(crate) need_job: bool,
    world_rev: u64,
    tex: Option<TextureHandle>,
    preview: Option<PreviewInfo>,
    apply_info: Option<(RiverStats, Vec<String>, f64)>,
    pub apply_requested: bool,
    pub close_requested: bool,
    /// Cells touched by earlier Applies this session, for one-step undo.
    pub applied: Option<AppliedSession>,
    error: Option<String>,
    note: Option<String>,
    pick_dir: Option<PathBuf>,
}

impl RiverDialog {
    pub fn new(ctx: &egui::Context, saved_dir: &Option<PathBuf>) -> RiverDialog {
        let cfg = load_config(saved_dir);
        let resolved = cfg.resolved_dataset();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = spawn_worker(ctx.clone(), cancel.clone());
        RiverDialog {
            resolved,
            detect_sig: String::new(),
            auto_note: String::new(),
            cfg,
            tx,
            rx,
            cancel,
            busy: None,
            rev: 0,
            sent_key: String::new(),
            need_job: true,
            world_rev: 0,
            tex: None,
            preview: None,
            apply_info: None,
            apply_requested: false,
            close_requested: false,
            applied: None,
            error: None,
            note: None,
            pick_dir: None,
        }
    }

    /// Everything a preview job depends on, including the world revision the
    /// sampled arrays come from.
    fn param_key(&self) -> String {
        serde_json::to_string(&(&self.cfg, self.resolved.0, self.world_rev)).unwrap_or_default()
    }

    fn stamp_opts(&self, view: &RiverView) -> (StampOpts, Vec<String>) {
        let s = &self.cfg.settings;
        let mut warn = Vec::new();
        let bed = match resolve_material(view, &s.bed_material) {
            Some(m) => Some(m),
            None if !s.bed_material.trim().is_empty() => {
                warn.push(format!("Unknown bed material {:?}", s.bed_material));
                None
            }
            None => None,
        };
        let bank = match resolve_material(view, &s.bank_material) {
            Some(m) => Some(m),
            None if !s.bank_material.trim().is_empty() => {
                warn.push(format!("Unknown bank material {:?}", s.bank_material));
                None
            }
            None => None,
        };
        let biome = match resolve_biome(view, &s.river_biome) {
            Some(b) => Some(b),
            None if !s.river_biome.trim().is_empty() => {
                warn.push(format!("Unknown river biome {:?}", s.river_biome));
                None
            }
            None => None,
        };
        (
            StampOpts {
                scale: 1.0,
                bed_material: bed,
                bank_material: bank,
                river_biome: biome,
            },
            warn,
        )
    }

    /// Sample the whole map and send a preview job to the worker.
    pub fn send_preview(&mut self, w: &WorldMap, view: &RiverView) {
        let (mut opts, warn) = self.stamp_opts(view);
        match sample_region(w, &self.cfg.georef) {
            Ok(s) => {
                opts.scale = s.stride as f64;
                self.rev += 1;
                self.busy = Some((BusyKind::Preview, self.rev));
                self.sent_key = self.param_key();
                if !warn.is_empty() {
                    self.note = Some(warn.join(" · "));
                }
                let _ = self.tx.send(Job::Preview {
                    rev: self.rev,
                    cfg: self.cfg.clone(),
                    dataset: self.resolved.0,
                    sample: s,
                    opts,
                    tints: view.tints.clone(),
                });
            }
            Err(e) => {
                self.error = Some(e);
                self.need_job = false;
            }
        }
    }

    /// Send the full-resolution Apply job. Called with the base map when layers
    /// are shown (same rule as the other global operations).
    pub fn send_apply(&mut self, w: &WorldMap, view: &RiverView) {
        if let Err(e) = self.cfg.georef.validate() {
            self.error = Some(e);
            return;
        }
        let (opts, warn) = self.stamp_opts(view);
        let ctx = GridCtx::from_georef(&self.cfg.georef, w.width as usize, w.height as usize);
        self.rev += 1;
        self.busy = Some((BusyKind::Apply, self.rev));
        if !warn.is_empty() {
            self.note = Some(warn.join(" · "));
        }
        let _ = self.tx.send(Job::Apply {
            rev: self.rev,
            cfg: self.cfg.clone(),
            dataset: self.resolved.0,
            ctx,
            heights: w.heights.clone(),
            opts,
        });
    }

    pub fn save_config(&self, dir: &Option<PathBuf>) {
        if let Some(p) = config_path(dir) {
            if let Ok(text) = serde_json::to_string_pretty(&self.cfg) {
                let _ = std::fs::write(p, text);
            }
        }
    }
}

/// Blocking hydrography file picker; remembers the folder for the next pick.
fn pick_hydro_file(pick_dir: &mut Option<PathBuf>) -> Option<PathBuf> {
    let mut dlg =
        rfd::FileDialog::new().add_filter("Hydrography", &["gpkg", "geojson", "json", "shp"]);
    if let Some(d) = pick_dir {
        if d.is_dir() {
            dlg = dlg.set_directory(d);
        }
    }
    let p = dlg.pick_file();
    if let Some(d) = p.as_ref().and_then(|p| p.parent()) {
        *pick_dir = Some(d.to_path_buf());
    }
    p
}

// ---------------------------------------------------------------------------
// Dialog drawing
// ---------------------------------------------------------------------------

/// Draw the River conversion window. Worker results for a finished Apply are
/// handed back through `pending` so the caller can apply them to the map.
pub fn draw(
    ctx: &egui::Context,
    d: &mut RiverDialog,
    view: &RiverView,
    pending: &mut Option<RiverDeltas>,
) {
    poll_worker(ctx, d, pending);

    // Re-run auto-detection when the dataset or the loaded files change.
    let sig = format!(
        "{:?}|{}|{}|{}",
        d.cfg.dataset, d.cfg.flow_path, d.cfg.lakes_path, d.cfg.areas_path
    );
    if sig != d.detect_sig {
        d.detect_sig = sig;
        if d.cfg.dataset == Dataset::Auto {
            match rivers::detect_dataset(&d.cfg) {
                Some((det, why)) => {
                    d.cfg.apply_profile_defaults(det);
                    d.auto_note = format!(
                        "Detected {} ({why}) — its field mappings are filled in below; tweak \
                         them or pick the dataset in the dropdown to switch.",
                        det.label()
                    );
                }
                None => d.auto_note.clear(),
            }
        }
        d.resolved = d.cfg.resolved_dataset();
    }
    let resolved = d.resolved.0;

    // A new preview is needed when the parameters (or the map) changed.
    let key = d.param_key();
    if key != d.sent_key {
        if d.busy.is_none() {
            d.need_job = true;
        } else if matches!(d.busy, Some((BusyKind::Preview, _))) {
            // Cancel the in-flight preview; the new one is sent when it unwinds.
            d.cancel.store(true, Ordering::Relaxed);
        }
    }

    // Size the window to the screen so the footer and buttons stay visible even at
    // 125–150% display scaling; the settings column scrolls in what is left.
    let screen = ctx.screen_rect().size();
    let win_w = (screen.x - 48.0).clamp(460.0, 700.0);
    let win_h = (screen.y - 48.0).clamp(420.0, 720.0);
    let scroll_h = (win_h - 400.0).max(140.0);
    let closed = crate::editor::dialog_viewport(
        ctx,
        "merna_river_dialog",
        "River conversion",
        [win_w, win_h],
        [460.0, 420.0],
        |ui, _ctx| {
            ui.label(
                RichText::new(
                    "Convert real hydrology data (or the terrain itself) into rivers, streams \
                     and lakes across the whole map. The preview is the whole map downsampled; \
                     Apply runs at full resolution and is one undo step per dialog session.",
                )
                .color(MUTED)
                .small(),
            );
            ui.add_space(4.0);
            preview_ui(ui, d, resolved);
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("river_scroll")
                .max_height(scroll_h)
                .show(ui, |ui| {
                    dataset_ui(ui, d, resolved);
                    ui.add_space(6.0);
                    mapping_ui(ui, d, view, resolved);
                    ui.add_space(6.0);
                    georef_ui(ui, d, view);
                    ui.add_space(6.0);
                    channels_ui(ui, d, resolved);
                    ui.add_space(6.0);
                    banks_ui(ui, d, view);
                    ui.add_space(6.0);
                    lakes_ui(ui, d, resolved);
                });
            ui.add_space(4.0);
            footer_ui(ui, d);
            buttons_ui(ui, d, resolved);
        },
    );
    if closed {
        d.close_requested = true;
    }
}

fn poll_worker(ctx: &egui::Context, d: &mut RiverDialog, pending: &mut Option<RiverDeltas>) {
    while let Ok(done) = d.rx.try_recv() {
        match done {
            Done::Preview {
                rev,
                image,
                stats,
                warnings,
                ms,
                stride,
            } => {
                if d.busy == Some((BusyKind::Preview, rev)) {
                    d.busy = None;
                    d.error = None;
                    let tex = d.tex.take();
                    d.tex = Some(match tex {
                        Some(mut t) => {
                            t.set(image, TEX_OPTS);
                            t
                        }
                        None => ctx.load_texture("river_preview", image, TEX_OPTS),
                    });
                    d.preview = Some(PreviewInfo {
                        stats,
                        warnings,
                        ms,
                        stride,
                    });
                }
            }
            Done::Applied {
                rev,
                deltas,
                warnings,
                ms,
            } => {
                if d.busy == Some((BusyKind::Apply, rev)) {
                    d.busy = None;
                    d.world_rev += 1;
                    d.error = None;
                    let stats = deltas.stats.clone();
                    d.apply_info = Some((stats, warnings, ms));
                    *pending = Some(deltas);
                }
            }
            Done::Failed { rev, error } => {
                if d.busy.map(|(_, r)| r) == Some(rev) {
                    d.busy = None;
                    d.cancel.store(false, Ordering::Relaxed);
                    if error != "cancelled" {
                        d.error = Some(error);
                    }
                }
            }
        }
    }
}

fn preview_ui(ui: &mut egui::Ui, d: &mut RiverDialog, resolved: Dataset) {
    let avail = ui.available_width().min(560.0);
    match &d.tex {
        Some(tex) => {
            let sz = tex.size_vec2();
            if sz.x > 0.0 && sz.y > 0.0 {
                let aspect = sz.y / sz.x;
                let h = (avail * aspect).min(180.0);
                let w = h / aspect;
                ui.add(egui::Image::new((tex.id(), egui::Vec2::new(w, h))));
            }
        }
        None => {
            ui.set_min_height(40.0);
            ui.label(
                RichText::new(if d.busy.is_some() {
                    "Preparing preview…"
                } else {
                    "No preview yet."
                })
                .color(MUTED),
            );
        }
    }
    let mut line = String::new();
    if let Some(p) = &d.preview {
        line.push_str(&format!(
            "Preview: whole map at {} block(s)/px — approximate (full width ramps and streams \
             are exact only in Apply). Prepared in {:.0} ms.",
            p.stride, p.ms
        ));
        let s = &p.stats;
        line.push_str(&format!(
            "  {} channel(s), {} stream(s), {} lake(s) · {} water, {} dry stream bed, {} bank, \
             {} ramp, {} carved cells",
            s.channels,
            s.streams,
            s.pools,
            s.water_cells,
            s.stream_bed_cells,
            s.bank_cells,
            s.ramp_cells,
            s.carved_cells
        ));
    }
    if matches!(d.busy, Some((BusyKind::Preview, _))) {
        line.push_str("  (updating…)");
    }
    if !line.is_empty() {
        ui.label(RichText::new(line).small().color(MUTED));
    }
    for w in d.preview.iter().flat_map(|p| p.warnings.iter()) {
        ui.label(
            RichText::new(w)
                .small()
                .color(Color32::from_rgb(230, 200, 120)),
        );
    }
    if d.preview.as_ref().is_some_and(|p| p.stats.channels == 0)
        && !matches!(d.busy, Some((BusyKind::Preview, _)))
    {
        let hint = if d.cfg.is_derived(resolved) {
            format!(
                "No channel reached the {} km² channel threshold — lower \"Channel threshold (km²)\" \
                 in Channels and classification, or load a flowlines file.",
                d.cfg.settings.derive_threshold_km2
            )
        } else if d.cfg.flow_path.trim().is_empty() {
            "No flowlines file loaded — choose one under Data and field mapping, or switch \
             \"Dataset used\" to DEM only (derive)."
                .to_string()
        } else {
            "No channel passed the filters — check the order threshold, \"Skip features (filter)\" \
             and the discharge/order field names."
                .to_string()
        };
        ui.label(RichText::new(hint).small().color(Color32::from_rgb(230, 200, 120)));
    }
}

fn dataset_ui(ui: &mut egui::Ui, d: &mut RiverDialog, resolved: Dataset) {
    egui::Grid::new("river_dataset")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Dataset used");
            let sel = if d.cfg.dataset == Dataset::Auto {
                format!("Auto-detect ({})", resolved.label())
            } else {
                d.cfg.dataset.label().to_string()
            };
            egui::ComboBox::from_id_salt("river_dataset")
                .width(230.0)
                .selected_text(sel)
                .show_ui(ui, |ui| {
                    for ds in Dataset::ALL {
                        ui.selectable_value(&mut d.cfg.dataset, ds, ds.label())
                            .on_hover_text(ds.summary());
                    }
                });
            ui.end_row();
        });
    if let Some(reason) = &d.resolved.1 {
        ui.label(RichText::new(reason.clone()).small().color(MUTED));
    }
    if d.cfg.dataset == Dataset::Auto && !d.auto_note.is_empty() {
        ui.label(RichText::new(d.auto_note.clone()).small().color(MUTED));
    }
    if d.cfg.dataset != Dataset::Auto {
        ui.label(
            RichText::new(d.cfg.dataset.summary().to_string())
                .small()
                .color(MUTED),
        );
    }
    if ui
        .button("Reset to profile defaults")
        .on_hover_text(
            "Re-apply the selected dataset's field mappings and settings defaults \
                        (files and georeference are kept)",
        )
        .clicked()
    {
        let ds = d.cfg.dataset;
        d.cfg.apply_profile_defaults(ds);
        d.detect_sig.clear(); // re-run detection for Auto
        d.resolved = d.cfg.resolved_dataset();
        d.note = Some(format!("{} defaults applied.", ds.label()));
    }
}

fn file_row(ui: &mut egui::Ui, pick_dir: &mut Option<PathBuf>, path: &mut String) {
    let name = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "(none)".into());
    let short: String = name.chars().take(34).collect();
    ui.label(
        RichText::new(if path.is_empty() {
            "(none)".into()
        } else {
            short
        })
        .color(if path.is_empty() {
            MUTED
        } else {
            Color32::PLACEHOLDER
        }),
    )
    .on_hover_text(if path.is_empty() {
        "No file loaded".to_string()
    } else {
        path.clone()
    });
    if ui.button("Browse…").clicked() {
        if let Some(p) = pick_hydro_file(pick_dir) {
            *path = p.to_string_lossy().into_owned();
        }
    }
    if !path.is_empty() && ui.small_button("×").clicked() {
        path.clear();
    }
}

fn field_row(ui: &mut egui::Ui, label: &str, value: &mut String, enabled: bool, reason: &str) {
    ui.label(RichText::new(label).color(MUTED));
    ui.add_enabled(
        enabled,
        egui::TextEdit::singleline(value).desired_width(150.0),
    )
    .on_disabled_hover_text(reason);
    ui.end_row();
}

fn mapping_ui(ui: &mut egui::Ui, d: &mut RiverDialog, view: &RiverView, resolved: Dataset) {
    let derived = d.cfg.is_derived(resolved);
    let has_q = !derived && !d.cfg.q_field.trim().is_empty();
    let no_flow = "Streams are derived from the terrain; there is no flowline data.";
    egui::CollapsingHeader::new("Data and field mapping")
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new("river_mapping")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Flowlines file");
                    file_row(ui, &mut d.pick_dir, &mut d.cfg.flow_path);
                    ui.end_row();
                    field_row(ui, "Discharge field", &mut d.cfg.q_field, !derived, no_flow);
                    ui.label(RichText::new("Unit").color(MUTED));
                    let r = ui
                        .add_enabled_ui(has_q, |ui| {
                            egui::ComboBox::from_id_salt("river_q_unit")
                                .width(150.0)
                                .selected_text(d.cfg.q_unit.label())
                                .show_ui(ui, |ui| {
                                    for u in QUnit::ALL {
                                        ui.selectable_value(&mut d.cfg.q_unit, u, u.label());
                                    }
                                })
                                .response
                        })
                        .inner;
                    r.on_disabled_hover_text("Needs a discharge field.");
                    ui.end_row();
                    field_row(
                        ui,
                        "Strahler order field",
                        &mut d.cfg.order_field,
                        !derived,
                        no_flow,
                    );
                    field_row(
                        ui,
                        "Skip features (filter)",
                        &mut d.cfg.filter,
                        !derived,
                        no_flow,
                    );
                    field_row(
                        ui,
                        "Streams by attribute",
                        &mut d.cfg.stream_filter,
                        !derived,
                        no_flow,
                    );
                    field_row(
                        ui,
                        "Width field (m)",
                        &mut d.cfg.width_field,
                        !derived,
                        no_flow,
                    );
                    ui.label("Lakes file");
                    file_row(ui, &mut d.pick_dir, &mut d.cfg.lakes_path);
                    ui.end_row();
                    field_row(
                        ui,
                        "Lake filter",
                        &mut d.cfg.lakes_filter,
                        !derived,
                        no_flow,
                    );
                    field_row(
                        ui,
                        "Lake surface field",
                        &mut d.cfg.lake_elev_field,
                        !derived,
                        no_flow,
                    );
                    ui.label("Flooded areas file");
                    file_row(ui, &mut d.pick_dir, &mut d.cfg.areas_path);
                    ui.end_row();
                    field_row(
                        ui,
                        "Area filter",
                        &mut d.cfg.areas_filter,
                        !derived,
                        no_flow,
                    );
                    field_row(
                        ui,
                        "Area surface field",
                        &mut d.cfg.area_elev_field,
                        !derived,
                        no_flow,
                    );
                });
            ui.label(
                RichText::new(
                    "Supported: GeoPackage (.gpkg, table picked automatically), GeoJSON and \
                     Shapefile. A GeoPackage with several tables resolves its flowline/lake \
                     table by name.",
                )
                .small()
                .color(MUTED),
            );
            let _ = view;
        });
}

fn georef_ui(ui: &mut egui::Ui, d: &mut RiverDialog, view: &RiverView) {
    egui::CollapsingHeader::new("Map georeference")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "Where the block grid sits in the real world: block (column, row) centres \
                     are at X = Xmin + (c + 0.5)·block, Z = Ymax − (r + 0.5)·block. Elevation at \
                     world Y is elevY0 + Y · vertical.",
                )
                .small()
                .color(MUTED),
            );
            {
                let g = &mut d.cfg.georef;
                egui::Grid::new("river_georef")
                    .num_columns(4)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("CRS");
                        ui.add(egui::TextEdit::singleline(&mut g.crs).desired_width(110.0));
                        ui.label("Block size (m)");
                        ui.add(
                            egui::DragValue::new(&mut g.block_m)
                                .speed(1.0)
                                .range(0.01..=100000.0),
                        );
                        ui.end_row();
                        ui.label("X min");
                        ui.add(egui::DragValue::new(&mut g.xmin).speed(1000.0));
                        ui.label("Y max");
                        ui.add(egui::DragValue::new(&mut g.ymax).speed(1000.0));
                        ui.label("Elev. at Y=0 (m)");
                        ui.add(egui::DragValue::new(&mut g.elev_y0).speed(10.0));
                        ui.end_row();
                        ui.label("Vertical (m/block)");
                        ui.add(
                            egui::DragValue::new(&mut g.vert_m)
                                .speed(0.5)
                                .range(0.01..=1000.0),
                        );
                        ui.end_row();
                    });
                if let Err(e) = g.validate() {
                    ui.label(RichText::new(e).small().color(RED));
                }
            }
            if ui
                .button("Prefill from scene metadata")
                .on_hover_text(
                    "Read block size, vertical scale, datum and extent from the \
                                scene's meta.json / meta.js",
                )
                .clicked()
            {
                d.cfg.georef = prefill_georef(view.saved_dir.as_deref());
                d.note = Some("Georeference prefilled from the scene metadata.".into());
            }
        });
}

fn channels_ui(ui: &mut egui::Ui, d: &mut RiverDialog, resolved: Dataset) {
    let derived = d.cfg.is_derived(resolved);
    let has_q = !derived && !d.cfg.q_field.trim().is_empty();
    let has_order = !d.cfg.order_field.trim().is_empty();
    let upstream = !derived && d.cfg.q_unit == QUnit::UpstreamKm2;
    let runoff_used = derived || upstream;
    let s = &mut d.cfg.settings;
    egui::CollapsingHeader::new("Channels and classification")
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new("river_channels")
                .num_columns(4)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Preset look");
                    egui::ComboBox::from_id_salt("river_preset")
                        .width(150.0)
                        .selected_text("Choose…")
                        .show_ui(ui, |ui| {
                            for p in Preset::ALL {
                                if ui.button(p.label()).clicked() {
                                    p.apply(s);
                                    ui.close_menu();
                                }
                            }
                        });
                    ui.end_row();

                    ui.label(RichText::new("Width scale (√Q)").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.width_scale)
                            .speed(0.1)
                            .range(0.5..=40.0),
                    );
                    ui.label(RichText::new("w = k·√Q metres").small().color(MUTED));
                    ui.end_row();
                    ui.label(RichText::new("Depth scale").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.depth_scale)
                            .speed(0.01)
                            .range(0.05..=2.0),
                    );
                    ui.label(RichText::new("d = k·Q^exp metres").small().color(MUTED));
                    ui.end_row();
                    ui.label(RichText::new("Depth exponent").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.depth_exp)
                            .speed(0.01)
                            .range(0.1..=0.8),
                    );
                    ui.label("");
                    ui.end_row();
                    ui.label(RichText::new("Min width (blocks)").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.min_width_blocks)
                            .speed(0.1)
                            .range(2.0..=16.0),
                    );
                    ui.label(
                        RichText::new("rivers are always ≥ 2 blocks wide")
                            .small()
                            .color(MUTED),
                    );
                    ui.end_row();
                    ui.label(RichText::new("Max width (m, 0 = off)").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.max_width_m)
                            .speed(1.0)
                            .range(0.0..=5000.0),
                    );
                    ui.label(RichText::new("Max depth (m, 0 = off)").color(MUTED).small());
                    ui.add(
                        egui::DragValue::new(&mut s.max_depth_m)
                            .speed(0.5)
                            .range(0.0..=500.0),
                    );
                    ui.end_row();
                    ui.label(RichText::new("Round widths to blocks").color(MUTED));
                    ui.add(egui::Checkbox::new(&mut s.round_width, ""));
                    ui.label(RichText::new("Fixed width (m, 0 = from discharge)").color(MUTED));
                    ui.add_enabled_ui(!has_q && !derived, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.width_m)
                                .speed(0.5)
                                .range(0.0..=1000.0),
                        )
                    })
                    .inner
                    .on_disabled_hover_text(
                        "Width comes from discharge; a fixed width is used \
                                             when the dataset has none.",
                    );
                    ui.end_row();

                    ui.label(RichText::new("Stream cutoff Q (m³/s)").color(MUTED));
                    ui.add_enabled_ui(derived || has_q, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.stream_q_max)
                                .speed(0.5)
                                .range(0.0..=1000.0),
                        )
                    })
                    .inner
                    .on_disabled_hover_text(
                        "No discharge in this dataset — streams are marked \
                                             by the attribute filter instead; smaller channels \
                                             keep their water.",
                    );
                    ui.label(
                        RichText::new("at or below this discharge: dry bed + one source block")
                            .small()
                            .color(MUTED),
                    );
                    ui.end_row();
                    ui.label(RichText::new("Min Strahler order").color(MUTED));
                    ui.add_enabled_ui(has_order, |ui| {
                        ui.add(egui::Slider::new(&mut s.min_order, 0..=12))
                    })
                    .inner
                    .on_disabled_hover_text("Needs an order field (e.g. StreamOrde, ORD_STRA).");
                    ui.end_row();

                    ui.label(RichText::new("Runoff (m³/s per km²)").color(MUTED));
                    ui.add_enabled_ui(runoff_used, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.runoff)
                                .speed(0.005)
                                .range(0.0..=1.0),
                        )
                    })
                    .inner
                    .on_disabled_hover_text(
                        "Only used when discharge is estimated from \
                                             upstream area (or derived from the terrain).",
                    );
                    ui.label(RichText::new("Channel threshold (km²)").color(MUTED));
                    ui.add_enabled_ui(derived, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.derive_threshold_km2)
                                .speed(0.5)
                                .range(0.0..=10000.0),
                        )
                    })
                    .inner
                    .on_disabled_hover_text(
                        "Only used when channels are derived from the \
                                             terrain.",
                    );
                    ui.end_row();
                });
        });
}

fn banks_ui(ui: &mut egui::Ui, d: &mut RiverDialog, view: &RiverView) {
    let s = &mut d.cfg.settings;
    egui::CollapsingHeader::new("Banks, bed material and biome")
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new("river_banks")
                .num_columns(4)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("Bank ramp (blocks, 0 = off)").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.bank_ramp)
                            .speed(0.5)
                            .range(0..=64),
                    );
                    ui.label(RichText::new("Bank slope (blocks per block)").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.bank_slope)
                            .speed(0.05)
                            .range(0.0..=6.0),
                    );
                    ui.end_row();
                    material_combo(
                        ui,
                        "river_bed_mat",
                        "Bed material",
                        view,
                        &mut s.bed_material,
                    );
                    material_combo(
                        ui,
                        "river_bank_mat",
                        "Bank material",
                        view,
                        &mut s.bank_material,
                    );
                    ui.end_row();
                    ui.label(RichText::new("River biome").color(MUTED));
                    let label = if s.river_biome.is_empty() {
                        "Unchanged".to_string()
                    } else {
                        s.river_biome.clone()
                    };
                    egui::ComboBox::from_id_salt("river_biome")
                        .width(170.0)
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut s.river_biome, String::new(), "Unchanged");
                            for name in &view.biome_names {
                                ui.selectable_value(&mut s.river_biome, name.clone(), name);
                            }
                        });
                    ui.end_row();
                });
            ui.label(
                RichText::new(
                    "The dry bank shelf is cut flush with the water surface so the \
                               shore is walkable; steep DEM-to-river transitions become graded \
                               ramps of the given length and slope.",
                )
                .small()
                .color(MUTED),
            );
        });
}

fn material_combo(ui: &mut egui::Ui, id: &str, label: &str, view: &RiverView, value: &mut String) {
    ui.label(RichText::new(label).color(MUTED));
    let selected = if value.is_empty() {
        "Unchanged".to_string()
    } else {
        value.clone()
    };
    egui::ComboBox::from_id_salt(id)
        .width(170.0)
        .selected_text(selected)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), "Unchanged");
            for name in &view.terrain_labels {
                ui.selectable_value(value, name.clone(), name);
            }
        });
}

fn lakes_ui(ui: &mut egui::Ui, d: &mut RiverDialog, resolved: Dataset) {
    let derived = d.cfg.is_derived(resolved);
    let has_slot = d.cfg.has_lakes_slot();
    let usable = has_slot && !derived;
    let s = &mut d.cfg.settings;
    egui::CollapsingHeader::new("Lakes and flooded areas")
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new("river_lakes")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Stamp lakes");
                    ui.add_enabled_ui(usable, |ui| {
                        ui.add(egui::Checkbox::new(&mut s.lakes_enabled, ""))
                    })
                    .inner
                    .on_disabled_hover_text(if derived {
                        "Channels are derived from the terrain; there is no lake data."
                    } else {
                        "Load a waterbodies or flooded-areas file first."
                    });
                    ui.end_row();
                    ui.label(RichText::new("Lake max depth (m, 0 = auto)").color(MUTED));
                    ui.add_enabled_ui(usable, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.lake_max_depth_m)
                                .speed(0.5)
                                .range(0.0..=200.0),
                        )
                    })
                    .inner
                    .on_disabled_hover_text("Load a waterbodies or flooded-areas file first.");
                    ui.end_row();
                });
        });
}

fn footer_ui(ui: &mut egui::Ui, d: &mut RiverDialog) {
    if let Some((stats, warnings, ms)) = &d.apply_info {
        ui.label(
            RichText::new(format!(
                "Applied in {ms:.0} ms: {} water, {} dry stream bed, {} bank, {} ramp cells — \
                 one undo step for the whole session.",
                stats.water_cells, stats.stream_bed_cells, stats.bank_cells, stats.ramp_cells
            ))
            .small()
            .color(GREEN),
        );
        for w in warnings {
            ui.label(
                RichText::new(w.clone())
                    .small()
                    .color(Color32::from_rgb(230, 200, 120)),
            );
        }
    }
    if let Some(n) = &d.note {
        ui.label(RichText::new(n.clone()).small().color(MUTED));
    }
    if let Some(e) = &d.error {
        ui.label(RichText::new(e.clone()).small().color(RED));
    }
    if matches!(d.busy, Some((BusyKind::Apply, _))) {
        ui.label(
            RichText::new("Applying at full resolution… (big maps can take a while)").color(MUTED),
        );
    }
}

fn buttons_ui(ui: &mut egui::Ui, d: &mut RiverDialog, resolved: Dataset) {
    ui.separator();
    ui.horizontal(|ui| {
        let geo_ok = d.cfg.georef.validate().is_ok();
        let applying = matches!(d.busy, Some((BusyKind::Apply, _)));
        let ready = geo_ok && !applying && !apply_not_possible(&d.cfg, resolved);
        let label = if applying {
            "Applying…"
        } else {
            "Apply to map"
        };
        if ui
            .add_enabled(ready, egui::Button::new(label))
            .on_disabled_hover_text(if !geo_ok {
                "Fix the georeference first."
            } else if applying {
                "Already applying."
            } else {
                "Nothing to apply."
            })
            .clicked()
        {
            d.apply_requested = true;
            // A preview in flight is cancelled; Apply runs next on the worker.
            if matches!(d.busy, Some((BusyKind::Preview, _))) {
                d.cancel.store(true, Ordering::Relaxed);
            }
        }
        if ui.button("Close").clicked() {
            d.close_requested = true;
        }
        ui.label(
            RichText::new(if d.applied.is_some() {
                "An Apply was made this session: one undo step."
            } else {
                ""
            })
            .small()
            .color(MUTED),
        );
    });
}

/// True when there is nothing at all to stamp: no data files and no derivation
/// (a Custom without slots, for example).
fn apply_not_possible(cfg: &RiverConfig, resolved: Dataset) -> bool {
    !cfg.is_derived(resolved)
        && cfg.flow_path.trim().is_empty()
        && cfg.lakes_path.trim().is_empty()
        && cfg.areas_path.trim().is_empty()
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(n: u32) -> WorldMap {
        WorldMap::new_flat("t", "Test", n, n, 64, 0, 0)
    }

    #[test]
    fn session_restores_first_apply_before_second() {
        let mut w = WorldMap::new_flat("t", "T", 8, 8, 64, 0, 0);
        let idx = |x: u32, z: u32| (z * 8 + x) as usize;
        // First Apply: carve cell 9 to 50, water 55, mat 2.
        let d1 = RiverDeltas {
            heights: vec![(9, 50.0)],
            water: vec![(9, 55.0)],
            mat: vec![(9, 2)],
            biome: vec![(9, 3)],
            stats: RiverStats::default(),
        };
        let mut session = AppliedSession {
            h: HashMap::new(),
            w: HashMap::new(),
            m: HashMap::new(),
            b: HashMap::new(),
        };
        session.apply(&mut w, &d1);
        assert_eq!(w.heights[idx(1, 1)], 50.0);
        assert_eq!(w.water[idx(1, 1)], 55.0);
        assert_eq!(w.mat[idx(1, 1)], 2);
        assert_eq!(w.biome[idx(1, 1)], 3);
        // Second Apply: different cells; the first Apply's cells revert.
        let d2 = RiverDeltas {
            heights: vec![(10, 40.0)],
            water: vec![(10, f32::NAN), (9, f32::NAN)],
            mat: vec![(10, 4)],
            biome: vec![],
            stats: RiverStats::default(),
        };
        session.apply(&mut w, &d2);
        assert_eq!(w.heights[idx(1, 1)], 64.0, "first-apply cell reverts");
        assert_eq!(w.water[idx(1, 1)], 64.0);
        assert_eq!(w.mat[idx(1, 1)], 0);
        assert_eq!(w.biome[idx(1, 1)], 0);
        assert_eq!(w.heights[idx(2, 1)], 40.0);
        assert_eq!(w.water[idx(2, 1)], 40.0, "NaN water dries at ground level");
        assert_eq!(w.mat[idx(2, 1)], 4);
        // Third Apply touching an untouched cell keeps its pre-Apply value saved.
        let d3 = RiverDeltas {
            heights: vec![(20, 30.0)],
            water: vec![],
            mat: vec![],
            biome: vec![],
            stats: RiverStats::default(),
        };
        session.apply(&mut w, &d3);
        assert_eq!(w.heights[idx(4, 2)], 30.0);
        assert_eq!(w.heights[idx(2, 1)], 64.0, "second-apply cell reverts");
    }

    #[test]
    fn resolve_materials_and_biomes() {
        let w = flat(4);
        let view = RiverView::of(&w, &None);
        assert_eq!(resolve_material(&view, "Sand"), Some(3));
        assert_eq!(resolve_material(&view, "stone"), Some(2));
        assert_eq!(resolve_material(&view, "GRASS"), Some(0));
        assert_eq!(resolve_material(&view, ""), None);
        assert_eq!(resolve_material(&view, "unobtainium"), None);
        assert!(resolve_biome(&view, "plains").is_some());
        assert!(resolve_biome(&view, "nope").is_none());
    }

    #[test]
    fn prefill_georef_reads_meta() {
        let dir = std::env::temp_dir().join(format!("merna_river_meta_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("meta.json"),
            r#"{"id":"x","width":10,"height":4,"block_m":120.0,"blockV_m":20.0,
                "datumBlock":5,"seaLevelBlock":10,"seaLevelM":100.0,
                "bounds":{"lon":[-123.5,-111.0],"lat":[34.0,37.0],"epsg":3857}}"#,
        )
        .unwrap();
        let g = prefill_georef(Some(&dir));
        assert_eq!(g.block_m, 120.0);
        assert_eq!(g.vert_m, 20.0);
        // datum_m = 100 - (10-5)*20 = 0; elev at Y=0 = 0 - 5*20 = -100.
        assert!((g.elev_y0 + 100.0).abs() < 1e-9);
        let (x, _) = to_web_mercator(-123.5, 0.0);
        assert!((g.xmin - x).abs() < 1e-6);
        let (_, y) = to_web_mercator(0.0, 37.0);
        assert!((g.ymax - y).abs() < 1e-6);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sample_and_render_smoke() {
        let w = flat(50);
        let g = Georef {
            block_m: 30.0,
            ..Default::default()
        };
        let s = sample_region(&w, &g).unwrap();
        assert!(s.stride >= 1);
        assert_eq!(s.heights.len(), s.pw * s.ph);
        assert!(s.heights.iter().all(|&h| h == 64.0));
        let view = RiverView::of(&w, &None);
        let img = render_preview_image(&s, &s.heights, &s.water, &s.mat, &s.biome, &view.tints);
        assert_eq!(img.size, [s.pw, s.ph]);
        assert!(img.pixels.iter().any(|p| p.a() != 0));
    }

    #[test]
    fn worker_preview_and_apply_round_trip_on_derived_channels() {
        // A tilted plane draining to one corner so D8 derivation finds a channel network.
        let mut w = flat(64);
        for z in 0..64u32 {
            for x in 0..64u32 {
                w.heights[(z * 64 + x) as usize] =
                    64.0 + (63 - x) as f32 * 0.3 + (63 - z) as f32 * 0.2;
            }
        }
        let ctx = egui::Context::default();
        let mut d = RiverDialog::new(&ctx, &None);
        d.cfg.set_dataset(Dataset::DemOnly);
        d.cfg.georef = Georef {
            crs: "EPSG:3857".into(),
            block_m: 30.0,
            vert_m: 20.0,
            elev_y0: 0.0,
            xmin: 0.0,
            ymax: 64.0 * 30.0,
        };
        d.cfg.settings.derive_threshold_km2 = 0.05;
        d.resolved = d.cfg.resolved_dataset();
        let view = RiverView::of(&w, &None);

        d.send_preview(&w, &view);
        let done = d
            .rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("preview result");
        match done {
            Done::Preview {
                image,
                stats,
                stride,
                ..
            } => {
                assert_eq!(stride, 1);
                assert_eq!(image.size, [64, 64]);
                assert!(stats.channels > 0, "no derived channels: {stats:?}");
                assert!(stats.streams > 0, "no derived streams: {stats:?}");
            }
            Done::Applied { .. } => panic!("preview job answered with an Apply"),
            Done::Failed { error, .. } => panic!("preview failed: {error}"),
        }

        // Apply runs on the worker at full resolution and returns non-empty deltas
        // that a session can stamp into the map (dry beds become ground water).
        d.send_apply(&w, &view);
        let done = d
            .rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("apply result");
        match done {
            Done::Applied { deltas, .. } => {
                assert!(!deltas.heights.is_empty());
                assert!(deltas.stats.channels > 0);
                let mut t = w.clone();
                let mut session = AppliedSession::new();
                session.apply(&mut t, &deltas);
                assert_ne!(t.heights, w.heights);
                assert!(t
                    .water
                    .iter()
                    .zip(&w.water)
                    .any(|(a, b)| a != b));
            }
            _ => panic!("apply job answered with a non-Apply result"),
        }
    }
}
