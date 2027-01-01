#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

#[cfg(target_os = "windows")]
#[no_mangle]
#[used]
pub static NvOptimusEnablement: u32 = 1;
#[cfg(target_os = "windows")]
#[no_mangle]
#[used]
pub static AmdPowerXpressRequestHighPerformance: u32 = 1;

mod app;
mod app_dialogs;
mod app_jobs;
mod app_ui;
mod app_widgets;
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
mod startup;
mod textures;
mod view3d;
mod win;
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

pub(crate) use app::{
    JobHandle, JobKind, JobMsg, MernaApp, Outcome, SceneMsg, SceneState, AMBER, GREEN, MUTED, RED,
};
pub(crate) use app_widgets::{
    fmt_bytes, minecraft_saves_dir, open_folder, outcome_body, parent_dir, sanitize_folder_name,
    section, trees_combo,
};
pub(crate) use startup::{logo_image, window_icon, Args};
pub(crate) use win::{flush_square_windows, request_square_windows};

pub(crate) const TREE_CHOICES: [(&str, &str); 7] = [
    ("", "scene default"),
    ("none", "none"),
    ("oak", "oak (4%)"),
    ("oak:8", "oak (8%)"),
    ("birch", "birch (4%)"),
    ("spruce", "spruce (4%)"),
    ("mixed", "mixed (4%)"),
];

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
