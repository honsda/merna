//! Per-chunk selection grid shared by the map dialogs (Cut / Crop and Resize).
//!
//! The grid shows the whole map as 16 x 16-block chunks. Clicking a chunk toggles it; holding
//! the primary button and dragging paints the same state (select or deselect) over every chunk
//! the pointer crosses. A row of buttons selects everything, clears the selection or inverts it.

use crate::ops::{ChunkSel, CHUNK};
use crate::MUTED;
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};

const BG: Color32 = Color32::from_rgb(22, 26, 33);
const OFF_A: Color32 = Color32::from_rgb(42, 48, 58);
const OFF_B: Color32 = Color32::from_rgb(50, 57, 69);
const ON_A: Color32 = Color32::from_rgb(66, 140, 242);
const ON_B: Color32 = Color32::from_rgb(86, 158, 252);
const HOVER: Color32 = Color32::from_rgb(255, 214, 102);
const PARTIAL: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 96);
const BORDER: Color32 = Color32::from_rgb(92, 102, 118);

/// Largest viewport of the grid in the dialog (the rest scrolls when zoomed in).
const VIEW_MAX_W: f32 = 600.0;
const VIEW_MAX_H: f32 = 260.0;
/// Cell size limits in pixels.
const MIN_CELL: f32 = 2.0;
const MAX_CELL: f32 = 48.0;
/// Below this cell size the checkerboard is skipped and selected runs are drawn instead, so a
/// map with hundreds of chunks stays cheap to draw.
const CHECKER_CELL: f32 = 6.0;

/// Interaction state of one grid widget (zoom and the active drag paint).
#[derive(Clone, Debug)]
pub struct ChunkGridState {
    /// Zoom multiplier on the fitted cell size (1.0 = fit to the viewport).
    pub zoom: f32,
    /// Paint value (`true` = select, `false` = deselect) while the primary button is held on
    /// the grid; `None` when no drag is active.
    drag: Option<bool>,
    /// Last cell painted during the current drag (for interpolating fast pointer moves).
    last: Option<(u32, u32)>,
}

impl Default for ChunkGridState {
    fn default() -> Self {
        ChunkGridState {
            zoom: 1.0,
            drag: None,
            last: None,
        }
    }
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

/// Draw the chunk grid for a `map_w` x `map_h` block map and let the user edit `sel`.
///
/// Returns `true` when the selection changed this frame (click, drag or a button).
pub fn grid_ui(
    ui: &mut egui::Ui,
    id: &str,
    state: &mut ChunkGridState,
    sel: &mut ChunkSel,
    map_w: u32,
    map_h: u32,
) -> bool {
    let cols = sel.cols.max(1);
    let rows = sel.rows.max(1);
    let mut changed = false;

    // --- header: title + zoom controls ------------------------------------------------
    let view_w = ui.available_width().clamp(240.0, VIEW_MAX_W);
    let fit = ((view_w - 2.0) / cols as f32).min((VIEW_MAX_H - 2.0) / rows as f32);
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!(
                "Chunk grid: {cols} × {rows} chunks (16 × 16 blocks). Click a chunk or drag to select."
            ))
            .small()
            .color(MUTED),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Fit")
                .on_hover_text("Fit the whole map in the view")
                .clicked()
            {
                state.zoom = 1.0;
            }
            if ui
                .small_button("+")
                .on_hover_text("Zoom in")
                .clicked()
            {
                state.zoom = (state.zoom * 1.5).min(32.0);
            }
            if ui
                .small_button("−")
                .on_hover_text("Zoom out")
                .clicked()
            {
                state.zoom = (state.zoom / 1.5).max(0.5);
            }
            let cell = (fit * state.zoom).clamp(MIN_CELL, MAX_CELL);
            ui.label(
                RichText::new(format!("{:.0}%", state.zoom * 100.0))
                    .small()
                    .color(MUTED),
            )
            .on_hover_text(format!("Cell size: {cell:.1} px"));
        });
    });

    let cell = (fit * state.zoom).clamp(MIN_CELL, MAX_CELL);
    let grid_w = cols as f32 * cell;
    let grid_h = rows as f32 * cell;
    let view_h = (grid_h + 1.0).clamp(48.0, VIEW_MAX_H);

    // --- scrollable grid viewport -----------------------------------------------------
    egui::ScrollArea::both()
        .id_salt(format!("{id}_scroll"))
        .max_width(view_w)
        .max_height(view_h)
        .auto_shrink([false, false])
        .drag_to_scroll(false)
        .show(ui, |ui| {
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(grid_w, grid_h), Sense::click_and_drag());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, BG);

            // Visible cell range (culled against the scroll viewport clip rect).
            let clip = ui.clip_rect();
            let cx0 =
                (((clip.min.x - rect.min.x) / cell).floor() as i64).clamp(0, cols as i64) as u32;
            let cx1 =
                (((clip.max.x - rect.min.x) / cell).ceil() as i64).clamp(0, cols as i64) as u32;
            let cy0 =
                (((clip.min.y - rect.min.y) / cell).floor() as i64).clamp(0, rows as i64) as u32;
            let cy1 =
                (((clip.max.y - rect.min.y) / cell).ceil() as i64).clamp(0, rows as i64) as u32;

            let cell_rect = |cx: u32, cy: u32| -> Rect {
                Rect::from_min_size(
                    rect.min + Vec2::new(cx as f32 * cell, cy as f32 * cell),
                    Vec2::splat(cell),
                )
            };

            if cell >= CHECKER_CELL {
                let shrink = if cell >= 10.0 { 0.5 } else { 0.25 };
                for cy in cy0..cy1 {
                    for cx in cx0..cx1 {
                        let on = sel.get(cx, cy);
                        let color = match (on, (cx + cy) % 2 == 0) {
                            (true, true) => ON_A,
                            (true, false) => ON_B,
                            (false, true) => OFF_A,
                            (false, false) => OFF_B,
                        };
                        painter.rect_filled(cell_rect(cx, cy).shrink(shrink), 0.0, color);
                    }
                }
            } else {
                // Tiny cells: merge each row's selected chunks into runs.
                for cy in cy0..cy1 {
                    let mut run: Option<u32> = None;
                    for cx in cx0..=cx1 {
                        let on = cx < cx1 && sel.get(cx, cy);
                        match (run, on) {
                            (None, true) => run = Some(cx),
                            (Some(start), false) => {
                                let r = Rect::from_min_max(
                                    Pos2::new(
                                        rect.min.x + start as f32 * cell,
                                        rect.min.y + cy as f32 * cell,
                                    ),
                                    Pos2::new(
                                        rect.min.x + cx as f32 * cell,
                                        rect.min.y + (cy + 1) as f32 * cell,
                                    ),
                                );
                                painter.rect_filled(r, 0.0, ON_A);
                                run = None;
                            }
                            _ => {}
                        }
                    }
                }
            }

            // Shade the part of the last column/row that lies outside the real map (the map
            // size is not always a multiple of 16 blocks).
            let rem_x = map_w % CHUNK;
            if rem_x != 0 && cols > 0 {
                let x =
                    rect.min.x + (cols - 1) as f32 * cell + cell * (rem_x as f32 / CHUNK as f32);
                let shade = Rect::from_min_max(
                    Pos2::new(x, rect.min.y),
                    Pos2::new(rect.min.x + grid_w, rect.min.y + grid_h),
                );
                painter.rect_filled(shade, 0.0, PARTIAL);
            }
            let rem_z = map_h % CHUNK;
            if rem_z != 0 && rows > 0 {
                let z =
                    rect.min.y + (rows - 1) as f32 * cell + cell * (rem_z as f32 / CHUNK as f32);
                let shade = Rect::from_min_max(
                    Pos2::new(rect.min.x, z),
                    Pos2::new(rect.min.x + grid_w, rect.min.y + grid_h),
                );
                painter.rect_filled(shade, 0.0, PARTIAL);
            }

            painter.rect_stroke(rect, 0.0, Stroke::new(1.0_f32, BORDER), StrokeKind::Inside);

            // --- pointer interaction ---------------------------------------------------
            let (pos, pressed, down) = ui.input(|i| {
                (
                    i.pointer.latest_pos(),
                    i.pointer.primary_pressed(),
                    i.pointer.primary_down(),
                )
            });
            let cell_at = |p: Pos2| -> (u32, u32) {
                let cx = ((p.x - rect.min.x) / cell)
                    .floor()
                    .clamp(0.0, (cols - 1) as f32) as u32;
                let cy = ((p.y - rect.min.y) / cell)
                    .floor()
                    .clamp(0.0, (rows - 1) as f32) as u32;
                (cx, cy)
            };

            if !down {
                state.drag = None;
                state.last = None;
            }
            if pressed {
                if let Some(p) = pos {
                    if rect.contains(p) && resp.hovered() {
                        let (cx, cy) = cell_at(p);
                        let on = !sel.get(cx, cy);
                        if sel.get(cx, cy) != on {
                            sel.set(cx, cy, on);
                            changed = true;
                        }
                        state.drag = Some(on);
                        state.last = Some((cx, cy));
                    }
                }
            } else if down {
                if let (Some(on), Some(p)) = (state.drag, pos) {
                    let clamped = Pos2::new(
                        p.x.clamp(rect.min.x, rect.max.x - 0.001),
                        p.y.clamp(rect.min.y, rect.max.y - 0.001),
                    );
                    let cur = cell_at(clamped);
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

            // Hover outline + tooltip for the chunk under the pointer.
            let mut tip = None;
            if let Some(p) = pos {
                if rect.contains(p) && resp.hovered() {
                    let (cx, cy) = cell_at(p);
                    let hover = cell_rect(cx, cy);
                    painter.rect_stroke(
                        hover,
                        0.0,
                        Stroke::new(1.5_f32, HOVER),
                        StrokeKind::Inside,
                    );
                    let bx0 = cx * CHUNK;
                    let bz0 = cy * CHUNK;
                    let bx1 = (bx0 + CHUNK).min(map_w);
                    let bz1 = (bz0 + CHUNK).min(map_h);
                    tip = Some(format!(
                        "Chunk ({cx}, {cy}) · blocks x {bx0}..{bx1}, z {bz0}..{bz1} — {}",
                        if sel.get(cx, cy) {
                            "selected (click to deselect)"
                        } else {
                            "not selected (click to select)"
                        }
                    ));
                }
            }
            if let Some(t) = tip {
                resp.on_hover_text(t);
            }
        });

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
