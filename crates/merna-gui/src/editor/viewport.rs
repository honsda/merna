use super::*;

pub const PREVIEW_MAX_SIDE: usize = 2048;

pub fn preview_key_of(
    x0: u32,
    z0: u32,
    x1: u32,
    z1: u32,
    stride: usize,
) -> (u32, u32, u32, u32, u32) {
    (x0, z0, x1, z1, stride as u32)
}

pub fn sync_preview(
    ed: &mut Editor,
    ctx: &egui::Context,
    rect: egui::Rect,
    frame: &mut eframe::Frame,
) {
    let w = ed.world.width.max(1);
    let h = ed.world.height.max(1);
    let zoom = ed.zoom.max(1e-4);
    let half_w = rect.width() * 0.5 / zoom;
    let half_h = rect.height() * 0.5 / zoom;
    let fx0 = (ed.center.x - half_w).floor().clamp(0.0, w as f32);
    let fx1 = (ed.center.x + half_w).ceil().clamp(0.0, w as f32);
    let fz0 = (ed.center.y - half_h).floor().clamp(0.0, h as f32);
    let fz1 = (ed.center.y + half_h).ceil().clamp(0.0, h as f32);
    if fx1 <= fx0 || fz1 <= fz0 {
        return; // the whole map is outside the viewport
    }
    let (x0, x1) = (fx0 as u32, fx1 as u32);
    let (z0, z1) = (fz0 as u32, fz1 as u32);
    let (vx0, vz0, vx1, vz1) = (x0, z0, x1, z1);
    let vw = (vx1 - vx0) as usize;
    let vh = (vz1 - vz0) as usize;
    let cap_w = (rect.width().ceil() as usize).clamp(1, PREVIEW_MAX_SIDE);
    let cap_h = (rect.height().ceil() as usize).clamp(1, PREVIEW_MAX_SIDE);
    let mut stride = if zoom >= 1.0 {
        1
    } else {
        (1.0 / zoom).ceil() as usize
    };
    stride = stride
        .max(vw.div_ceil(cap_w))
        .max(vh.div_ceil(cap_h))
        .max(1);
    let cached_covers = ed.preview_key.is_some_and(|(cx0, cz0, cx1, cz1, cs)| {
        cs as usize == stride && cx0 <= vx0 && cz0 <= vz0 && cx1 >= vx1 && cz1 >= vz1
    });
    let (x0, z0, x1, z1, key) = if cached_covers {
        let k = ed
            .preview_key
            .unwrap_or(preview_key_of(vx0, vz0, vx1, vz1, stride));
        (k.0, k.1, k.2, k.3, k)
    } else {
        // Keep the padded region within the preview texture cap.
        let max_blocks = PREVIEW_MAX_SIDE * stride;
        let pad_x =
            ((vw as f32 * 0.25).ceil() as usize).min(max_blocks.saturating_sub(vw) / 2) as u32;
        let pad_z =
            ((vh as f32 * 0.25).ceil() as usize).min(max_blocks.saturating_sub(vh) / 2) as u32;
        let rx0 = vx0.saturating_sub(pad_x);
        let rz0 = vz0.saturating_sub(pad_z);
        let rx1 = (vx1 + pad_x).min(w);
        let rz1 = (vz1 + pad_z).min(h);
        let key = preview_key_of(rx0, rz0, rx1, rz1, stride);
        (rx0, rz0, rx1, rz1, key)
    };
    let key_changed = ed.preview_key != Some(key);
    if !key_changed && !ed.preview_dirty {
        return;
    }
    if !key_changed {
        let due = ed
            .last_render
            .map(|t| t.elapsed() >= Duration::from_millis(33))
            .unwrap_or(true);
        if !due {
            return;
        }
    }
    let content_changed = ed.preview_dirty;
    if content_changed {
        // A content change also invalidates the cached 3D preview mesh.
        ed.content_rev = ed.content_rev.wrapping_add(1);
    }

    // --- GPU path: compute shader on a discrete GPU, texture stays on the GPU ------------------
    if !matches!(ed.gpu, crate::gpu::Gpu::Off(_)) {
        if matches!(ed.gpu, crate::gpu::Gpu::Pending) {
            ed.gpu = match frame.gl().cloned() {
                Some(gl) => {
                    let mut register =
                        |tex: eframe::glow::Texture| frame.register_native_glow_texture(tex);
                    match crate::gpu::GpuPreview::new(gl, &mut register) {
                        Ok(g) => crate::gpu::Gpu::On(g),
                        Err(why) => crate::gpu::Gpu::Off(why),
                    }
                }
                None => crate::gpu::Gpu::Off("no OpenGL context".into()),
            };
        }
        if let crate::gpu::Gpu::On(g) = &mut ed.gpu {
            match g.render(&ed.world, x0, z0, x1, z1, stride as u32, content_changed) {
                Ok(pt) => {
                    ed.preview_gpu = Some(pt);
                    ed.preview_tex = None;
                    ed.preview_dims = (pt.pw, pt.ph);
                    ed.preview_key = Some(key);
                    ed.preview_rect = (x0, z0, x1, z1);
                    ed.preview_dirty = false;
                    ed.last_render = Some(Instant::now());
                    return;
                }
                Err(why) => {
                    // Drop to the CPU path for the rest of the session.
                    ed.gpu = crate::gpu::Gpu::Off(why);
                    ed.preview_gpu = None;
                }
            }
        }
    }

    // --- CPU path ------------------------------------------------------------------------------
    let p = world::render_preview_region(&ed.world, x0, z0, x1, z1, stride as u32);
    if p.width == 0 || p.height == 0 {
        return;
    }
    let img = egui::ColorImage::from_rgba_unmultiplied([p.width, p.height], &p.pixels);
    if let Some(tex) = ed.preview_tex.as_mut() {
        tex.set(img, PIXELATED);
    } else {
        ed.preview_tex = Some(ctx.load_texture("editor_preview", img, PIXELATED));
    }
    ed.preview_gpu = None;
    ed.preview_dims = (p.width, p.height);
    ed.preview_key = Some(key);
    ed.preview_rect = (x0, z0, x1, z1);
    ed.preview_dirty = false;
    ed.last_render = Some(Instant::now());
}

pub fn screen_to_world(ed: &Editor, rect: egui::Rect, p: egui::Pos2) -> egui::Vec2 {
    egui::vec2(
        ed.center.x + (p.x - rect.center().x) / ed.zoom,
        ed.center.y + (p.y - rect.center().y) / ed.zoom,
    )
}

pub fn world_to_screen(ed: &Editor, rect: egui::Rect, wx: f32, wz: f32) -> egui::Pos2 {
    egui::pos2(
        rect.center().x + (wx - ed.center.x) * ed.zoom,
        rect.center().y + (wz - ed.center.y) * ed.zoom,
    )
}

impl MernaApp {
    pub fn ui_viewport(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
    ) {
        if self.editor.is_none() {
            return;
        }
        if self.editor.as_ref().map(|e| e.show_3d).unwrap_or(false) {
            let total = ui.available_width();
            let default_w = (total * 0.5).clamp(180.0, (total - 160.0).max(180.0));
            let max_w = (total - 140.0).max(140.0);
            egui::SidePanel::left("world_viewport_2d")
                .resizable(true)
                .default_width(default_w)
                .width_range(140.0..=max_w)
                .frame(egui::Frame::default().inner_margin(egui::Margin::ZERO))
                .show_inside(ui, |ui| self.ui_viewport_2d(ui, ctx, frame));
            if let Some(ed) = self.editor.as_mut() {
                crate::view3d::ui_viewport(ui, ctx, ed);
            }
            return;
        }
        self.ui_viewport_2d(ui, ctx, frame);
    }
    pub fn ui_viewport_2d(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        frame: &mut eframe::Frame,
    ) {
        if self.editor.is_none() {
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
        let modal =
            self.new_dialog.is_some() || self.editor.as_ref().is_some_and(|e| e.ops_dialog_open());
        let painting = primary_down && resp.is_pointer_button_down_on() && !modal;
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
                ed.end_stroke();
            }
        }

        if let Some(ed) = self.editor.as_mut() {
            sync_preview(ed, ctx, rect, frame);
        }

        // ---- draw ----
        let ed = self.editor.as_ref().unwrap();
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, Color32::from_rgb(20, 22, 26));
        let tl = world_to_screen(ed, rect, 0.0, 0.0);
        let br = world_to_screen(ed, rect, ed.world.width as f32, ed.world.height as f32);
        let wrect = egui::Rect::from_min_max(tl, br);
        let (px0, pz0, px1, pz1) = ed.preview_rect;
        match (&ed.preview_gpu, &ed.preview_tex) {
            (Some(g), _) if px1 > px0 && pz1 > pz0 => {
                let ptl = world_to_screen(ed, rect, px0 as f32, pz0 as f32);
                let pbr = world_to_screen(ed, rect, px1 as f32, pz1 as f32);
                let prect = egui::Rect::from_min_max(ptl, pbr);
                painter.image(
                    g.id,
                    prect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), g.uv_max()),
                    Color32::WHITE,
                );
            }
            (_, Some(tex)) if px1 > px0 && pz1 > pz0 => {
                let ptl = world_to_screen(ed, rect, px0 as f32, pz0 as f32);
                let pbr = world_to_screen(ed, rect, px1 as f32, pz1 as f32);
                let prect = egui::Rect::from_min_max(ptl, pbr);
                painter.image(
                    tex.id(),
                    prect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            _ => {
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
                    Tool::Structure => Color32::from_rgb(240, 180, 110),
                };
                let fill = Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 24);
                let edge = egui::Stroke::new(1.5_f32, col);
                if ed.brush_scatter_reach() > 0.0 {
                    let reach = rpx * (1.0 + ed.brush_scatter_reach());
                    painter.circle_stroke(
                        c,
                        reach,
                        egui::Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), 120),
                        ),
                    );
                }
                match ed.pattern {
                    Pattern::Round | Pattern::Custom(_) => {
                        painter.circle_filled(c, rpx, fill);
                        painter.circle_stroke(c, rpx, edge);
                    }
                    Pattern::Square => {
                        let r = egui::Rect::from_center_size(c, egui::vec2(rpx * 2.0, rpx * 2.0));
                        painter.rect_filled(r, 0.0, fill);
                        painter.rect_stroke(r, 0.0, edge, egui::StrokeKind::Inside);
                    }
                    Pattern::Diamond => {
                        let d = |dx: f32, dy: f32| c + egui::vec2(dx, dy);
                        painter.add(egui::Shape::convex_polygon(
                            vec![d(0.0, -rpx), d(rpx, 0.0), d(0.0, rpx), d(-rpx, 0.0)],
                            fill,
                            edge,
                        ));
                    }
                }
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
        if ed.preview_dirty {
            // A content refresh was throttled; come back when the 33 ms window has passed.
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }
}
