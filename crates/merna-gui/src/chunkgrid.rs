//! Per-chunk selection grid shared by the map dialogs (Cut / Crop and Resize).
//!
//! The grid draws the actual top-down terrain preview of the map with a 16 x 16-block chunk
//! grid on top. Left click toggles a chunk; holding the left button and dragging paints the
//! same state (select or deselect) over every chunk the pointer crosses. The mouse wheel zooms
//! around the pointer, right-drag (or middle-drag) pans, and a row of buttons selects
//! everything, clears the selection or inverts it.

use crate::ops::{ChunkSel, CHUNK};
use crate::world::WorldMap;
use crate::MUTED;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};

const BG: Color32 = Color32::from_rgb(16, 19, 25);
const OFF_A: Color32 = Color32::from_rgb(42, 48, 58);
const OFF_B: Color32 = Color32::from_rgb(50, 57, 69);
const SELECT: Color32 = Color32::from_rgba_premultiplied(36, 96, 190, 120);
const SELECT_EDGE: Color32 = Color32::from_rgb(120, 190, 255);
const HOVER: Color32 = Color32::from_rgb(255, 214, 102);
const GRID_LINE: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 38);
const BORDER: Color32 = Color32::from_rgb(92, 102, 118);

/// Largest size of the map view in the dialog.
const VIEW_MAX_W: f32 = 660.0;
const VIEW_MAX_H: f32 = 380.0;
const VIEW_MIN_H: f32 = 180.0;
/// Zoom limits relative to "fit the whole map in the view" (1.0 = fit).
const ZOOM_MIN: f32 = 0.5;
const ZOOM_MAX: f32 = 64.0;
/// Below this chunk cell size the checkerboard fallback is skipped and grid lines hidden.
const CHECKER_CELL: f32 = 6.0;
const GRID_LINES_MIN_CELL: f32 = 3.0;

/// Interaction state of one grid widget (zoom, pan and the active drag paint).
#[derive(Clone, Debug)]
pub struct ChunkGridState {
    /// Zoom multiplier on the fitted scale (1.0 = the whole map fits in the view).
    pub zoom: f32,
    /// Pan offset of the map centre from the view centre, in screen pixels.
    pub pan: Vec2,
    /// Paint value (`true` = select, `false` = deselect) while the primary button is held on
    /// the grid; `None` when no drag is active.
    drag: Option<bool>,
    /// Last cell painted during the current drag (for interpolating fast pointer moves).
    last: Option<(u32, u32)>,
    /// Right/middle button pan in progress.
    panning: bool,
}

impl Default for ChunkGridState {
    fn default() -> Self {
        ChunkGridState {
            zoom: 1.0,
            pan: Vec2::ZERO,
            drag: None,
            last: None,
            panning: false,
        }
    }
}

impl ChunkGridState {
    /// Reset zoom and pan so the whole map fits the view again.
    pub fn fit(&mut self) {
        self.zoom = 1.0;
        self.pan = Vec2::ZERO;
    }
}

/// Render the current map into a texture for the chunk grid background.
pub fn terrain_texture(ctx: &egui::Context, world: &WorldMap, name: &str) -> egui::TextureHandle {
    let p = crate::world::render_preview(world, 1536);
    let img =
        egui::ColorImage::from_rgba_unmultiplied([p.width.max(1), p.height.max(1)], &p.pixels);
    ctx.load_texture(name, img, egui::TextureOptions::LINEAR)
}

/// Cells on the line from `a` to `b` (Bresenham), so a fast drag does not skip chunks.
fn line_cells(a: (u32, u32), b: (u32, u32)) -> Vec<(u32, u32)> {
    let (mut x0, mut y0) = (a.0 as i32, a.1 as i32);
    let (x1, y1) = (b.0 as i32, b.1 as i32);
    let dx = (x1 - x0).abs();
    let sx = if x0 < x1 { 1 } else { -1 };
    let dy = -(y1 - y0).abs();
    let sy = if y0 < y1 { 1 } else { -1 };
    let mut err = dx + dy;
    let mut out = Vec::new();
    loop {
        out.push((x0 as u32, y0 as u32));
        if x0 == x1 && y0 == y1 {
            break;
        }
        let e2 = 2 * err;
        if e2 >= dy {
            err += dy;
            x0 += sx;
        }
        if e2 <= dx {
            err += dx;
            y0 += sy;
        }
    }
    out
}

fn clamp_zoom(z: f32) -> f32 {
    z.clamp(ZOOM_MIN, ZOOM_MAX)
}

/// Draw the chunk grid for a `map_w` x `map_h` block map and let the user edit `sel`.
///
/// `terrain` is the map preview texture drawn under the grid (when `None`, chunk cells show a
/// plain checkerboard). Returns `true` when the selection changed this frame (click, drag or a
/// button).
pub fn grid_ui(
    ui: &mut egui::Ui,
    id: &str,
    state: &mut ChunkGridState,
    sel: &mut ChunkSel,
    map_w: u32,
    map_h: u32,
    terrain: Option<&egui::TextureHandle>,
) -> bool {
    let cols = sel.cols.max(1);
    let rows = sel.rows.max(1);
    let (mw, mh) = (map_w.max(1) as f32, map_h.max(1) as f32);
    let mut changed = false;

    // --- header: hint + zoom controls --------------------------------------------------
    let view_w = ui.available_width().clamp(240.0, VIEW_MAX_W);
    let view_h = (view_w * mh / mw).clamp(VIEW_MIN_H, VIEW_MAX_H);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "Chunk grid: {cols} × {rows} chunks (16 × 16 blocks). Click or drag to select; wheel zooms, right-drag pans."
            ))
            .small()
            .color(MUTED),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Fit")
                .on_hover_text("Fit the whole map in the view (reset zoom and pan)")
                .clicked()
            {
                state.fit();
            }
            if ui.small_button("+").on_hover_text("Zoom in").clicked() {
                state.zoom = clamp_zoom(state.zoom * 1.5);
            }
            if ui.small_button("−").on_hover_text("Zoom out").clicked() {
                state.zoom = clamp_zoom(state.zoom / 1.5);
            }
            ui.label(
                RichText::new(format!("{:.0}%", state.zoom * 100.0))
                    .small()
                    .color(MUTED),
            )
            .on_hover_text("Zoom relative to the whole map fitting the view");
        });
    });

    let (view_rect, resp) = ui
        .push_id(id, |ui| {
            ui.allocate_exact_size(Vec2::new(view_w, view_h), Sense::click_and_drag())
        })
        .inner;
    let painter = ui.painter_at(view_rect);
    painter.rect_filled(view_rect, 0.0, BG);

    // --- frame input --------------------------------------------------------------------
    let (
        pointer,
        primary_pressed,
        primary_down,
        secondary_pressed,
        secondary_down,
        middle_pressed,
        middle_down,
        delta,
        scroll,
    ) = ui.input(|i| {
        (
            i.pointer.latest_pos(),
            i.pointer.primary_pressed(),
            i.pointer.primary_down(),
            i.pointer.secondary_pressed(),
            i.pointer.secondary_down(),
            i.pointer.button_pressed(egui::PointerButton::Middle),
            i.pointer.button_down(egui::PointerButton::Middle),
            i.pointer.delta(),
            if i.raw_scroll_delta.y != 0.0 {
                i.raw_scroll_delta.y
            } else {
                i.smooth_scroll_delta.y
            },
        )
    });
    let over = pointer.map(|p| view_rect.contains(p)).unwrap_or(false);

    let fit = ((view_w - 8.0) / mw).min((view_h - 8.0) / mh).max(0.0001);
    let center = view_rect.center();
    let map_c = Vec2::new(mw * 0.5, mh * 0.5);
    let mut scale = fit * state.zoom;
    let block_at = |p: Pos2, pan: Vec2, scale: f32| -> (f32, f32) {
        let q = p - center - pan;
        (map_c.x + q.x / scale, map_c.y + q.y / scale)
    };

    // Mouse wheel zooms around the pointer.
    if over && scroll != 0.0 && !state.panning {
        if let Some(p) = pointer {
            let (bx, bz) = block_at(p, state.pan, scale);
            state.zoom = clamp_zoom(state.zoom * (scroll * 0.0035).exp());
            scale = fit * state.zoom;
            // Keep the block under the pointer where it is.
            state.pan = p - center - Vec2::new((bx - map_c.x) * scale, (bz - map_c.y) * scale);
        }
    }

    // Right-drag (or middle-drag) pans the map.
    if (secondary_pressed || middle_pressed) && over && !primary_down {
        state.panning = true;
    }
    if state.panning {
        if secondary_down || middle_down {
            state.pan += delta;
        } else {
            state.panning = false;
        }
    }
    // Keep at least a sliver of the map inside the view.
    let max_pan_x = (mw * scale * 0.5 + view_w * 0.5 - 32.0).max(0.0);
    let max_pan_y = (mh * scale * 0.5 + view_h * 0.5 - 32.0).max(0.0);
    state.pan.x = state.pan.x.clamp(-max_pan_x, max_pan_x);
    state.pan.y = state.pan.y.clamp(-max_pan_y, max_pan_y);

    // --- left-drag selection ------------------------------------------------------------
    let pan = state.pan;
    let to_screen = |bx: f32, bz: f32| -> Pos2 {
        center + pan + Vec2::new((bx - map_c.x) * scale, (bz - map_c.y) * scale)
    };
    let chunk_of_block = |bx: f32, bz: f32| -> (u32, u32) {
        (
            ((bx / CHUNK as f32).floor() as i64).clamp(0, cols as i64 - 1) as u32,
            ((bz / CHUNK as f32).floor() as i64).clamp(0, rows as i64 - 1) as u32,
        )
    };
    if !primary_down {
        state.drag = None;
        state.last = None;
    }
    if primary_pressed && !state.panning {
        if let Some(p) = pointer {
            if view_rect.contains(p) {
                let (bx, bz) = block_at(p, state.pan, scale);
                if bx >= 0.0 && bz >= 0.0 && bx < mw && bz < mh {
                    let (cx, cy) = chunk_of_block(bx, bz);
                    let on = !sel.get(cx, cy);
                    sel.set(cx, cy, on);
                    changed = true;
                    state.drag = Some(on);
                    state.last = Some((cx, cy));
                }
            }
        }
    } else if primary_down {
        if let (Some(on), Some(p)) = (state.drag, pointer) {
            if view_rect.contains(p) {
                let (bx, bz) = block_at(p, state.pan, scale);
                let (cx, cy) = chunk_of_block(bx, bz);
                let cur = (cx, cy);
                if state.last != Some(cur) {
                    let from = state.last.unwrap_or(cur);
                    for (cx, cy) in line_cells(from, cur) {
                        if cx < cols && cy < rows && sel.get(cx, cy) != on {
                            sel.set(cx, cy, on);
                            changed = true;
                        }
                    }
                    state.last = Some(cur);
                }
            }
        }
    }

    // --- drawing ------------------------------------------------------------------------
    let map_rect = Rect::from_min_max(to_screen(0.0, 0.0), to_screen(mw, mh));

    // Visible chunk range from the corners of the view.
    let (vx0, vz0) = block_at(view_rect.min, state.pan, scale);
    let (vx1, vz1) = block_at(view_rect.max, state.pan, scale);
    let c = CHUNK as f32;
    let cx0 = (vx0 / c).floor().clamp(0.0, cols as f32) as u32;
    let cx1 = (vx1 / c).ceil().clamp(0.0, cols as f32) as u32;
    let cy0 = (vz0 / c).floor().clamp(0.0, rows as f32) as u32;
    let cy1 = (vz1 / c).ceil().clamp(0.0, rows as f32) as u32;
    let chunk_rect = |cx: u32, cy: u32| -> Rect {
        Rect::from_min_max(
            to_screen(cx as f32 * c, cy as f32 * c),
            to_screen((cx + 1) as f32 * c, (cy + 1) as f32 * c),
        )
    };
    let cell = scale * c;

    // Terrain preview under the grid.
    if let Some(tex) = terrain {
        let uv = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0));
        painter.image(tex.id(), map_rect, uv, Color32::WHITE);
    } else {
        // No preview yet: a plain checkerboard so unselected chunks are still visible.
        let shrink = if cell >= 10.0 { 0.5 } else { 0.25 };
        if cell >= CHECKER_CELL {
            for cy in cy0..cy1 {
                for cx in cx0..cx1 {
                    let on = sel.get(cx, cy);
                    let color = match (on, (cx + cy) % 2 == 0) {
                        (true, true) => Color32::from_rgb(66, 140, 242),
                        (true, false) => Color32::from_rgb(86, 158, 252),
                        (false, true) => OFF_A,
                        (false, false) => OFF_B,
                    };
                    painter.rect_filled(chunk_rect(cx, cy).shrink(shrink), 0.0, color);
                }
            }
        } else {
            for cy in cy0..cy1 {
                for cx in cx0..cx1 {
                    if sel.get(cx, cy) {
                        painter.rect_filled(
                            chunk_rect(cx, cy),
                            0.0,
                            Color32::from_rgb(66, 140, 242),
                        );
                    }
                }
            }
        }
    }

    // Selected chunks: translucent blue wash plus a bright outline around the selection.
    for cy in cy0..cy1 {
        for cx in cx0..cx1 {
            if !sel.get(cx, cy) {
                continue;
            }
            let r = chunk_rect(cx, cy).intersect(map_rect).intersect(view_rect);
            if r.width() > 0.0 && r.height() > 0.0 {
                painter.rect_filled(r, 0.0, SELECT);
            }
            // Outline the outer edges of the selection (where the neighbour is not selected).
            let line = Stroke::new(1.5_f32, SELECT_EDGE);
            let edges = [
                (
                    cx == 0 || !sel.get(cx - 1, cy),
                    [r.left_top(), r.left_bottom()],
                ),
                (
                    cx + 1 >= cols || !sel.get(cx + 1, cy),
                    [r.right_top(), r.right_bottom()],
                ),
                (
                    cy == 0 || !sel.get(cx, cy - 1),
                    [r.left_top(), r.right_top()],
                ),
                (
                    cy + 1 >= rows || !sel.get(cx, cy + 1),
                    [r.left_bottom(), r.right_bottom()],
                ),
            ];
            for (on_edge, pts) in edges {
                if on_edge && r.width() > 0.0 && r.height() > 0.0 {
                    painter.line_segment(pts, line);
                }
            }
        }
    }

    // Chunk grid lines over the map.
    if cell >= GRID_LINES_MIN_CELL {
        let stroke = Stroke::new(1.0_f32, GRID_LINE);
        let y0 = map_rect.min.y.max(view_rect.min.y);
        let y1 = map_rect.max.y.min(view_rect.max.y);
        for cx in cx0..=cx1 {
            let x = to_screen(cx as f32 * c, 0.0).x;
            if x >= view_rect.min.x && x <= view_rect.max.x {
                painter.line_segment([Pos2::new(x, y0), Pos2::new(x, y1)], stroke);
            }
        }
        let x0 = map_rect.min.x.max(view_rect.min.x);
        let x1 = map_rect.max.x.min(view_rect.max.x);
        for cy in cy0..=cy1 {
            let y = to_screen(0.0, cy as f32 * c).y;
            if y >= view_rect.min.y && y <= view_rect.max.y {
                painter.line_segment([Pos2::new(x0, y), Pos2::new(x1, y)], stroke);
            }
        }
    }
    // Highlight the real map edge (last chunks can be partial).
    let edge_rect = map_rect.intersect(view_rect);
    if edge_rect.width() > 0.0 && edge_rect.height() > 0.0 {
        painter.rect_stroke(
            edge_rect,
            0.0,
            Stroke::new(1.5_f32, BORDER),
            StrokeKind::Inside,
        );
    }

    // Hover outline + tooltip for the chunk under the pointer.
    if let Some(p) = pointer {
        if over && !state.panning && state.drag.is_none() {
            let (bx, bz) = block_at(p, state.pan, scale);
            if bx >= 0.0 && bz >= 0.0 && bx < mw && bz < mh {
                let (cx, cy) = chunk_of_block(bx, bz);
                let hover = chunk_rect(cx, cy).intersect(map_rect).intersect(view_rect);
                if hover.width() > 0.0 && hover.height() > 0.0 {
                    painter.rect_stroke(
                        hover,
                        0.0,
                        Stroke::new(2.0_f32, HOVER),
                        StrokeKind::Inside,
                    );
                }
                let bx0 = cx * CHUNK;
                let bz0 = cy * CHUNK;
                let bx1 = (bx0 + CHUNK).min(map_w);
                let bz1 = (bz0 + CHUNK).min(map_h);
                resp.on_hover_text(format!(
                    "Chunk ({cx}, {cy}) · blocks x {bx0}..{bx1}, z {bz0}..{bz1} — {}",
                    if sel.get(cx, cy) {
                        "selected (click to deselect)"
                    } else {
                        "not selected (click to select)"
                    }
                ));
            }
        }
    }

    // --- selection buttons -------------------------------------------------------------
    ui.horizontal(|ui| {
        if ui
            .button("Select all")
            .on_hover_text("Select every chunk of the map")
            .clicked()
        {
            sel.select_all();
            changed = true;
        }
        if ui
            .button("Clear")
            .on_hover_text("Deselect every chunk")
            .clicked()
        {
            sel.clear();
            changed = true;
        }
        if ui
            .button("Invert selection")
            .on_hover_text("Swap selected and unselected chunks")
            .clicked()
        {
            sel.invert();
            changed = true;
        }
        let count = sel.count();
        ui.label(
            RichText::new(format!("{count} of {} chunks selected", sel.total()))
                .small()
                .color(if count > 0 { crate::GREEN } else { MUTED }),
        );
    });

    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_cells_walks_horizontally_vertically_and_diagonally() {
        assert_eq!(
            line_cells((2, 1), (5, 1)),
            vec![(2, 1), (3, 1), (4, 1), (5, 1)]
        );
        assert_eq!(line_cells((1, 3), (1, 1)), vec![(1, 3), (1, 2), (1, 1)]);
        let diag = line_cells((0, 0), (3, 3));
        assert_eq!(diag, vec![(0, 0), (1, 1), (2, 2), (3, 3)]);
    }
}
