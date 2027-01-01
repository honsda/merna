use super::apply::AppliedSession;
use super::georef::prefill_georef;
use super::preview::sample_region;
use super::worker::spawn_worker;
use crate::world::{self, WorldMap};
use eframe::egui::{self, ColorImage, TextureHandle, TextureOptions};
use merna_build::rivers::{Dataset, GridCtx, RiverConfig, RiverDeltas, RiverStats, StampOpts};
use std::path::PathBuf;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
pub(super) const PREVIEW_CAP: usize = 640;
pub(super) const TEX_OPTS: TextureOptions = TextureOptions::LINEAR;

pub(super) struct Sampled {
    pub(super) ctx: GridCtx,
    pub(super) stride: u32,
    pub(super) pw: usize,
    pub(super) ph: usize,
    pub(super) heights: Vec<f32>,
    pub(super) water: Vec<f32>,
    pub(super) mat: Vec<u8>,
    pub(super) biome: Vec<u8>,
    pub(super) tree: Vec<u8>,
}

pub(super) enum Job {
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

pub(super) enum Done {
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

pub(super) fn resolve_material(view: &RiverView, name: &str) -> Option<u8> {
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

pub(super) fn resolve_biome(view: &RiverView, name: &str) -> Option<u8> {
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

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BusyKind {
    Preview,
    Apply,
}

pub(super) struct PreviewInfo {
    pub(super) stats: RiverStats,
    pub(super) warnings: Vec<String>,
    pub(super) ms: f64,
    pub(super) stride: u32,
}

pub struct RiverDialog {
    pub cfg: RiverConfig,
    pub(super) resolved: (Dataset, Option<String>),
    pub(super) auto_note: String,
    pub(super) detect_sig: String,
    pub(super) tx: Sender<Job>,
    pub(super) rx: Receiver<Done>,
    pub(super) cancel: Arc<AtomicBool>,
    pub(crate) busy: Option<(BusyKind, u64)>,
    pub(super) rev: u64,
    pub(super) sent_key: String,
    pub(crate) need_job: bool,
    pub(super) world_rev: u64,
    pub(super) tex: Option<TextureHandle>,
    pub(super) preview: Option<PreviewInfo>,
    pub(super) apply_info: Option<(RiverStats, Vec<String>, f64)>,
    pub apply_requested: bool,
    pub close_requested: bool,
    pub applied: Option<AppliedSession>,
    pub(super) error: Option<String>,
    pub(super) note: Option<String>,
    pub(super) pick_dir: Option<PathBuf>,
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

    pub(super) fn param_key(&self) -> String {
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
