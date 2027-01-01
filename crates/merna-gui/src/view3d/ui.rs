use super::build::build_quads_pack_ext;
use super::mesh::{draw_quads, quads_mesh, view3d_cache_key, QuadExtras, View3dCache};
use super::*;
use crate::editor::Editor;
use crate::world;
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Vec2};
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use std::collections::HashMap;
use std::time::{Duration, Instant};

pub(crate) fn camera_input(
    ctx: &egui::Context,
    rect: Rect,
    resp: &egui::Response,
    cam: &mut Camera3d,
) {
    // Left-drag orbits; right-drag (or middle-drag) slides the target to pan.
    let (primary, pan_btn, pointer_delta, pointer_pos) = ctx.input(|i| {
        (
            i.pointer.primary_down(),
            i.pointer.secondary_down() || i.pointer.middle_down(),
            i.pointer.delta(),
            i.pointer.hover_pos(),
        )
    });
    let over = pointer_pos.map(|p| rect.contains(p)).unwrap_or(false) || resp.dragged();
    if over {
        if pan_btn {
            cam.pan(pointer_delta.x, pointer_delta.y, rect.height());
        } else if primary {
            cam.yaw -= pointer_delta.x * 0.008;
            cam.pitch = (cam.pitch + pointer_delta.y * 0.008).clamp(0.06, 1.52);
        }
    }
    if resp.hovered() {
        let (scroll, zoom) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        if scroll.abs() > 0.01 || (zoom - 1.0).abs() > 0.001 {
            let factor = (-scroll * 0.004).exp() / zoom.max(0.01);
            cam.dist = (cam.dist * factor).clamp(0.004, 6.0);
        }
    }
    if resp.double_clicked() || (resp.hovered() && ctx.input(|i| i.key_pressed(egui::Key::R))) {
        cam.reset();
    }
}

pub fn ui_viewport(ui: &mut egui::Ui, ctx: &egui::Context, ed: &mut Editor) {
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    if !rect.is_positive() {
        return;
    }

    camera_input(ctx, rect, &resp, &mut ed.cam3d);

    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        egui::CornerRadius::ZERO,
        Color32::from_rgb(18, 22, 30),
    );

    let key = ed.feature_cache_key();
    let now = Instant::now();
    let stale = ed
        .feature_cache
        .as_ref()
        .map(|(k, _)| *k != key)
        .unwrap_or(true);
    if stale {
        let due = ed
            .last_feature_build
            .map(|t| now.duration_since(t) >= Duration::from_millis(200))
            .unwrap_or(true);
        if due {
            let vox = crate::features3d::build_feature_voxels(&ed.world, ed.feature_seed());
            ed.feature_cache = Some((key, vox));
            ed.last_feature_build = Some(now);
        } else {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
    }
    let opts = ed.render_opts();
    let atlas = ed.ensure_atlas(ctx);
    let empty = HashMap::new();
    let vox = ed.feature_cache.as_ref().map(|(_, v)| v).unwrap_or(&empty);
    let extras = QuadExtras {
        vox,
        tint: None,
        center_y: None,
    };
    let cache_key = view3d_cache_key(ed, rect, opts, atlas, key);
    let mesh = match ed.view3d_cache.as_mut() {
        Some(c) if c.key == cache_key => {
            let delta = rect.min - c.origin;
            if delta != Vec2::ZERO {
                std::sync::Arc::make_mut(&mut c.mesh).translate(delta);
                c.origin = rect.min;
            }
            c.mesh.clone()
        }
        _ => {
            let mut quads = build_quads_pack_ext(
                &ed.world,
                &ed.cam3d,
                rect,
                ed.pack.as_ref(),
                Some(&extras),
                opts,
            );
            let mesh = std::sync::Arc::new(quads_mesh(&mut quads, opts, atlas, ed.pack.as_ref()));
            ed.view3d_cache = Some(View3dCache {
                key: cache_key,
                origin: rect.min,
                mesh: mesh.clone(),
            });
            mesh
        }
    };
    painter.add(Shape::mesh(mesh));

    // -- overlay ------------------------------------------------------------
    painter.text(
        rect.left_top() + Vec2::new(10.0, 8.0),
        Align2::LEFT_TOP,
        "3D preview (read-only)",
        FontId::proportional(13.0),
        Color32::from_rgb(212, 218, 230),
    );
    painter.text(
        rect.left_top() + Vec2::new(10.0, 26.0),
        Align2::LEFT_TOP,
        format!(
            "{} x {} blocks - 1:1:1 - drag to orbit - right-drag to pan - wheel zooms - double-click or R resets",
            ed.world.width, ed.world.height
        ),
        FontId::proportional(11.0),
        Color32::from_rgb(150, 158, 172),
    );
}

pub(crate) fn ui_plot(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    plot: &crate::biomepreview::Plot,
    cam: &mut Camera3d,
    pack: Option<&crate::textures::TexturePack>,
    title: &str,
    hint: &str,
    height: f32,
    opts: RenderOpts,
    atlas: Option<egui::TextureId>,
) -> egui::Response {
    let width = ui.available_width().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), Sense::click_and_drag());
    if !rect.is_positive() {
        return resp;
    }
    camera_input(ctx, rect, &resp, cam);
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        egui::CornerRadius::ZERO,
        Color32::from_rgb(18, 22, 30),
    );
    let extras = QuadExtras {
        vox: &plot.vox,
        tint: Some(&plot.top_tint),
        center_y: Some(plot.center_y),
    };
    let mut quads = build_quads_pack_ext(&plot.world, cam, rect, pack, Some(&extras), opts);
    draw_quads(&painter, &mut quads, opts, atlas, pack);
    painter.text(
        rect.left_top() + Vec2::new(8.0, 6.0),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(12.0),
        Color32::from_rgb(212, 218, 230),
    );
    painter.text(
        rect.left_top() + Vec2::new(8.0, 22.0),
        Align2::LEFT_TOP,
        hint,
        FontId::proportional(10.0),
        Color32::from_rgb(150, 158, 172),
    );
    resp
}

pub(crate) fn ui_plot_2d(
    ui: &mut egui::Ui,
    plot: &crate::biomepreview::Plot,
    title: &str,
    hint: &str,
) -> egui::Response {
    let width = ui.available_width().max(120.0);
    let height = ui.available_height().max(120.0);
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), Sense::hover());
    if !rect.is_positive() {
        return resp;
    }
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        egui::CornerRadius::ZERO,
        Color32::from_rgb(18, 22, 30),
    );
    let w = plot.world.width as usize;
    let h = plot.world.height as usize;
    if w == 0 || h == 0 || plot.world.heights.len() < w * h {
        return resp;
    }
    // Keep the mesh light on large structure pads; the 3D view still shows the full detail.
    let step = w.max(h).div_ceil(160).max(1);
    let cols = w.div_ceil(step);
    let rows = h.div_ceil(step);

    // Topmost voxel per cell (features, trees and stamped model blocks).
    let mut vox_top: HashMap<(usize, usize), (i32, [f32; 3])> = HashMap::new();
    for (&(bx, by, bz), colour) in &plot.vox {
        if bx < 0 || bz < 0 {
            continue;
        }
        let (ci, cj) = (bx as usize / step, bz as usize / step);
        if ci >= cols || cj >= rows {
            continue;
        }
        let e = vox_top.entry((ci, cj)).or_insert((by, *colour));
        if by >= e.0 {
            *e = (by, *colour);
        }
    }

    let cell_w = rect.width() / cols as f32;
    let cell_h = rect.height() / rows as f32;
    let mut mesh = Mesh::default();
    mesh.texture_id = egui::TextureId::default();
    for j in 0..rows {
        for i in 0..cols {
            let x = (i * step + step / 2).min(w - 1);
            let z = (j * step + step / 2).min(h - 1);
            let s = z * w + x;
            let surface = plot.world.heights[s];
            let wet = plot.world.water.get(s).copied().unwrap_or(f32::MIN) > surface;
            let mut rgb = plot
                .top_tint
                .get(s)
                .copied()
                .flatten()
                .unwrap_or_else(|| world::material_color(plot.world.mat[s], surface as i32));
            let mut shade = 1.0;
            if wet {
                let biome = plot.world.biome.get(s).copied().unwrap_or(0);
                let water = plot
                    .world
                    .biomes
                    .get(biome as usize)
                    .map(|b| b.style.water)
                    .unwrap_or([58, 112, 196]);
                let water = [
                    water[0] as f32 / 255.0,
                    water[1] as f32 / 255.0,
                    water[2] as f32 / 255.0,
                ];
                let depth = (plot.world.water[s] - surface).clamp(0.0, 8.0) / 8.0;
                rgb = [
                    rgb[0] * 0.2 + water[0] * (0.8 - 0.2 * depth),
                    rgb[1] * 0.2 + water[1] * (0.8 - 0.2 * depth),
                    rgb[2] * 0.2 + water[2] * (0.8 - 0.2 * depth),
                ];
            } else {
                // Hillshade from the west and north samples, so ridges read at a glance.
                let hw = plot.world.heights[z * w + x.saturating_sub(step)];
                let hn = plot.world.heights[z.saturating_sub(step) * w + x];
                shade = (1.0
                    + (surface - hw).clamp(-6.0, 6.0) * 0.035
                    + (surface - hn).clamp(-6.0, 6.0) * 0.02)
                    .clamp(0.55, 1.3);
            }
            if let Some((_, colour)) = vox_top.get(&(i, j)) {
                // Decorations keep their flat block colour, lifted a touch for contrast.
                rgb = *colour;
                shade = 1.05;
            }
            let c = |v: f32| (v * shade * 255.0).clamp(0.0, 255.0) as u8;
            let colour = Color32::from_rgb(c(rgb[0]), c(rgb[1]), c(rgb[2]));
            let x0 = rect.left() + i as f32 * cell_w;
            let y0 = rect.top() + j as f32 * cell_h;
            let base = mesh.vertices.len() as u32;
            for (dx, dy) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
                mesh.vertices.push(Vertex {
                    pos: Pos2::new(x0 + dx * cell_w, y0 + dy * cell_h),
                    uv: WHITE_UV,
                    color: colour,
                });
            }
            mesh.indices
                .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
    }
    painter.add(Shape::mesh(mesh));
    painter.text(
        rect.left_top() + Vec2::new(8.0, 6.0),
        Align2::LEFT_TOP,
        title,
        FontId::proportional(12.0),
        Color32::from_rgb(212, 218, 230),
    );
    painter.text(
        rect.left_top() + Vec2::new(8.0, 22.0),
        Align2::LEFT_TOP,
        hint,
        FontId::proportional(10.0),
        Color32::from_rgb(150, 158, 172),
    );
    resp
}
