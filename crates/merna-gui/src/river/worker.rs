use super::preview::render_preview_image;
use super::state::{BusyKind, Done, Job, PreviewInfo, RiverDialog, TEX_OPTS};
use eframe::egui;
use merna_build::rivers::{self, PrepareCache, RiverDeltas};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::Arc;
use std::time::Instant;
pub(super) fn spawn_worker(
    ctx: egui::Context,
    cancel: Arc<AtomicBool>,
) -> (Sender<Job>, Receiver<Done>) {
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

pub(super) fn poll_worker(
    ctx: &egui::Context,
    d: &mut RiverDialog,
    pending: &mut Option<RiverDeltas>,
) {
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
