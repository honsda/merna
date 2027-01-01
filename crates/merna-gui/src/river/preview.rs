use super::state::{BusyKind, RiverDialog, Sampled, PREVIEW_CAP};
use crate::world::{self, WorldMap};
use crate::MUTED;
use eframe::egui::{self, Color32, ColorImage, RichText};
use merna_build::rivers::{Dataset, Georef, GridCtx};
pub(super) fn sample_region(w: &WorldMap, g: &Georef) -> Result<Sampled, String> {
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

pub(super) fn render_preview_image(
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

pub(super) fn preview_ui(ui: &mut egui::Ui, d: &mut RiverDialog, resolved: Dataset) {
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
        ui.label(
            RichText::new(hint)
                .small()
                .color(Color32::from_rgb(230, 200, 120)),
        );
    }
}
