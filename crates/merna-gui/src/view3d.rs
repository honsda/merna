//! Read-only 3D preview of the edited world.
//!
//! The four editable rasters are decimated to a grid of at most [`MAX_SAMPLES`] cells per side and
//! drawn as flat-shaded blocks: one top face per cell, plus only the side faces where the neighbour
//! column is lower (hidden-face culling) and whose outward normal points at the camera (backface
//! culling). Painted trees become a trunk and a canopy cube. No GPU buffers, shaders or extra
//! dependencies: the whole view is one `egui::Mesh`, rebuilt from the live rasters each frame, so
//! an edit is visible as soon as the camera moves (painting stays in the 2D viewport).
//!
//! The camera orbits the world centre: drag to rotate, wheel/pinch to zoom, double-click or `R`
//! to return to the default three-quarter view.

use crate::editor::Editor;
use crate::world::{self, WorldMap};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Vec2};
use egui::epaint::{Mesh, Vertex, WHITE_UV};

/// Heightfield resolution cap (cells per side). A 512x512 world becomes 128x128 cells.
const MAX_SAMPLES: usize = 128;
/// Upper bound on quads per frame, so a fully tree-painted map cannot stall the preview.
const MAX_QUADS: usize = 200_000;
/// Vertical field of view of the perspective projection.
const FOV: f32 = 52.0 * std::f32::consts::PI / 180.0;

/// Orbit camera for the 3D view (angles in radians).
#[derive(Clone, Copy)]
pub struct Camera3d {
    pub yaw: f32,
    pub pitch: f32,
    /// Distance from the world centre, in world radii.
    pub dist: f32,
}

impl Default for Camera3d {
    fn default() -> Self {
        Camera3d {
            yaw: -0.85,
            pitch: 0.62,
            dist: 1.0,
        }
    }
}

impl Camera3d {
    /// Back to the default three-quarter view.
    pub fn reset(&mut self) {
        *self = Camera3d::default();
    }
}

#[derive(Clone, Copy, Default)]
struct V3 {
    x: f32,
    y: f32,
    z: f32,
}

impl V3 {
    fn new(x: f32, y: f32, z: f32) -> V3 {
        V3 { x, y, z }
    }
    fn sub(self, o: V3) -> V3 {
        V3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
    fn scale(self, s: f32) -> V3 {
        V3::new(self.x * s, self.y * s, self.z * s)
    }
    fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    fn cross(self, o: V3) -> V3 {
        V3::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    fn normalized(self) -> V3 {
        let l = self.dot(self).sqrt().max(1e-6);
        self.scale(1.0 / l)
    }
}

/// Orthonormal camera basis (eye position plus forward/right/up axes).
struct Basis {
    eye: V3,
    f: V3,
    r: V3,
    u: V3,
}

impl Basis {
    fn new(cam: &Camera3d) -> Basis {
        let dir = V3::new(
            cam.pitch.cos() * cam.yaw.cos(),
            cam.pitch.sin(),
            cam.pitch.cos() * cam.yaw.sin(),
        );
        let eye = dir.scale(cam.dist * 2.55);
        let f = eye.scale(-1.0).normalized();
        let r = f.cross(V3::new(0.0, 1.0, 0.0)).normalized();
        let u = r.cross(f).normalized();
        Basis { eye, f, r, u }
    }

    /// Perspective-project a view-space point, returning screen position and depth.
    fn project(&self, p: V3, rect: Rect) -> Option<(Pos2, f32)> {
        let d = p.sub(self.eye);
        let z = d.dot(self.f);
        if z <= 0.08 {
            return None;
        }
        let x = d.dot(self.r);
        let y = d.dot(self.u);
        let scale = rect.height() * 0.5 / (FOV * 0.5).tan();
        Some((
            Pos2::new(
                rect.center().x + x / z * scale,
                rect.center().y - y / z * scale,
            ),
            z,
        ))
    }
}

struct Quad {
    depth: f32,
    pts: [Pos2; 4],
    color: Color32,
}

fn push_quad(quads: &mut Vec<Quad>, basis: &Basis, rect: Rect, corners: [V3; 4], color: Color32) {
    let mut pts = [Pos2::ZERO; 4];
    let mut depth = 0.0;
    for (i, v) in corners.iter().enumerate() {
        match basis.project(*v, rect) {
            Some((sp, z)) => {
                pts[i] = sp;
                depth += z;
            }
            None => return, // partially behind the camera: drop the cell rather than wrap it
        }
    }
    quads.push(Quad {
        depth: depth * 0.25,
        pts,
        color,
    });
}

/// Flat-shade a base colour for one face orientation (|dot| because winding is not tracked).
fn shade(base: [f32; 3], normal: V3) -> Color32 {
    let light = V3::new(0.42, 0.80, 0.32).normalized();
    let s = (0.46 + 0.58 * normal.dot(light).abs()).clamp(0.34, 1.12);
    let c = |v: f32| (v * s * 255.0).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(c(base[0]), c(base[1]), c(base[2]))
}

/// Project one face, keeping it only when its outward normal faces the camera (backface culling).
fn push_face(
    quads: &mut Vec<Quad>,
    basis: &Basis,
    rect: Rect,
    corners: [V3; 4],
    normal: V3,
    color: Color32,
) {
    let mut c = V3::new(0.0, 0.0, 0.0);
    for p in &corners {
        c.x += p.x * 0.25;
        c.y += p.y * 0.25;
        c.z += p.z * 0.25;
    }
    // Faces turned away from the eye can never be seen, so they cost nothing to drop here.
    if normal.dot(basis.eye.sub(c)) <= 0.0 {
        return;
    }
    push_quad(quads, basis, rect, corners, color);
}

/// Emit the four culled side faces of an axis-aligned box, plus its top when `top` is set.
#[allow(clippy::too_many_arguments)]
fn push_box(
    quads: &mut Vec<Quad>,
    basis: &Basis,
    rect: Rect,
    nrm: &dyn Fn(f32, f32, f32) -> V3,
    cx: f32,
    cz: f32,
    half: f32,
    y0: f32,
    y1: f32,
    sides: [f32; 3],
    top: Option<[f32; 3]>,
) {
    let (x0, x1, z0, z1) = (cx - half, cx + half, cz - half, cz + half);
    for (n, corners) in [
        (
            V3::new(1.0, 0.0, 0.0),
            [
                nrm(x1, y0, z0),
                nrm(x1, y0, z1),
                nrm(x1, y1, z1),
                nrm(x1, y1, z0),
            ],
        ),
        (
            V3::new(-1.0, 0.0, 0.0),
            [
                nrm(x0, y0, z1),
                nrm(x0, y0, z0),
                nrm(x0, y1, z0),
                nrm(x0, y1, z1),
            ],
        ),
        (
            V3::new(0.0, 0.0, 1.0),
            [
                nrm(x1, y0, z1),
                nrm(x0, y0, z1),
                nrm(x0, y1, z1),
                nrm(x1, y1, z1),
            ],
        ),
        (
            V3::new(0.0, 0.0, -1.0),
            [
                nrm(x0, y0, z0),
                nrm(x1, y0, z0),
                nrm(x1, y1, z0),
                nrm(x0, y1, z0),
            ],
        ),
    ] {
        push_face(quads, basis, rect, corners, n, shade(sides, n));
    }
    if let Some(t) = top {
        let up = V3::new(0.0, 1.0, 0.0);
        push_face(
            quads,
            basis,
            rect,
            [
                nrm(x0, y1, z0),
                nrm(x1, y1, z0),
                nrm(x1, y1, z1),
                nrm(x0, y1, z1),
            ],
            up,
            shade(t, up),
        );
    }
}

/// Trunk and leaf colours for a painted tree code (`trees.png`).
fn tree_colors(kind: u8) -> ([f32; 3], [f32; 3]) {
    match kind {
        2 => ([0.45, 0.35, 0.24], [0.66, 0.76, 0.44]), // birch
        3 => ([0.30, 0.22, 0.16], [0.17, 0.38, 0.26]), // spruce
        4 => ([0.42, 0.31, 0.21], [0.24, 0.48, 0.26]), // mixed
        _ => ([0.45, 0.34, 0.22], [0.30, 0.55, 0.24]), // oak
    }
}

/// Decimate the rasters into block columns and project the visible faces into screen-space quads.
fn build_quads(w: &WorldMap, cam: &Camera3d, rect: Rect) -> Vec<Quad> {
    let width = w.width as usize;
    let height = w.height as usize;
    if width == 0 || height == 0 {
        return Vec::new();
    }

    let step = width.max(height).div_ceil(MAX_SAMPLES).max(1);
    let cols = width.div_ceil(step);
    let rows = height.div_ceil(step);
    let n = cols * rows;

    let basis = Basis::new(cam);
    let ext = (width.max(height) as f32 * 0.5).max(1.0);
    let inv = 1.0 / ext;
    let (cx, cz) = (width as f32 * 0.5, height as f32 * 0.5);
    let cy = (w.min_y() + w.max_y()) as f32 * 0.5;
    // Normalised world position; slight vertical exaggeration reads better at this scale.
    let nrm =
        |x: f32, y: f32, z: f32| V3::new((x - cx) * inv, (y - cy) * inv * 1.15, (z - cz) * inv);

    // One sample per cell: the surface height (rounded to whole blocks so the top sits on a block
    // boundary), the water level for wet columns, the surface material and any painted tree.
    let mut top = vec![0f32; n];
    let mut wet = vec![f32::NEG_INFINITY; n];
    let mut mat = vec![0u8; n];
    let mut tree = vec![0u8; n];
    let mut lowest = f32::MAX;
    for j in 0..rows {
        let z = (j * step + step / 2).min(height - 1);
        for i in 0..cols {
            let x = (i * step + step / 2).min(width - 1);
            let s = z * width + x;
            let k = j * cols + i;
            let h = w.heights[s].round();
            top[k] = h;
            lowest = lowest.min(h);
            if w.water[s] > w.heights[s] {
                wet[k] = w.water[s].round().max(h + 1.0);
            }
            mat[k] = w.mat[s];
            tree[k] = w.tree.get(s).copied().unwrap_or(0);
        }
    }
    if lowest == f32::MAX {
        return Vec::new();
    }

    let mut quads: Vec<Quad> = Vec::with_capacity(n * 3);
    for j in 0..rows {
        let (z0, z1) = (j * step, ((j + 1) * step).min(height));
        for i in 0..cols {
            let (x0, x1) = (i * step, ((i + 1) * step).min(width));
            let k = j * cols + i;
            let h = top[k];
            let base = world::material_color(mat[k], h as i32);
            let (x0f, x1f, z0f, z1f) = (x0 as f32, x1 as f32, z0 as f32, z1 as f32);

            let up = V3::new(0.0, 1.0, 0.0);
            push_face(
                &mut quads,
                &basis,
                rect,
                [
                    nrm(x0f, h, z0f),
                    nrm(x1f, h, z0f),
                    nrm(x1f, h, z1f),
                    nrm(x0f, h, z1f),
                ],
                up,
                shade(base, up),
            );

            // Exposed sides only: the wall between this top and a lower neighbour, or the slab
            // edge at the map border (drawn down to the lowest surface so the world reads solid).
            for (nh, dx, dz) in [
                (if i + 1 < cols { top[k + 1] } else { lowest }, 1i32, 0i32),
                (if i > 0 { top[k - 1] } else { lowest }, -1, 0),
                (if j + 1 < rows { top[k + cols] } else { lowest }, 0, 1i32),
                (if j > 0 { top[k - cols] } else { lowest }, 0, -1),
            ] {
                if nh >= h {
                    continue;
                }
                let corners = if dx != 0 {
                    let xf = if dx > 0 { x1f } else { x0f };
                    [
                        nrm(xf, nh, z0f),
                        nrm(xf, nh, z1f),
                        nrm(xf, h, z1f),
                        nrm(xf, h, z0f),
                    ]
                } else {
                    let zf = if dz > 0 { z1f } else { z0f };
                    [
                        nrm(x0f, nh, zf),
                        nrm(x1f, nh, zf),
                        nrm(x1f, h, zf),
                        nrm(x0f, h, zf),
                    ]
                };
                let normal = V3::new(dx as f32, 0.0, dz as f32);
                push_face(
                    &mut quads,
                    &basis,
                    rect,
                    corners,
                    normal,
                    shade(base, normal),
                );
            }

            // Water: a translucent sheet at the surface level of a wet column.
            let level = wet[k];
            if level > h {
                push_face(
                    &mut quads,
                    &basis,
                    rect,
                    [
                        nrm(x0f, level, z0f),
                        nrm(x1f, level, z0f),
                        nrm(x1f, level, z1f),
                        nrm(x0f, level, z1f),
                    ],
                    up,
                    Color32::from_rgba_unmultiplied(58, 112, 196, 200),
                );
            }
        }
    }

    // Painted trees: a trunk column plus a canopy cube, sized in cells so they stay readable when
    // the preview is decimated (a one-block trunk would be sub-pixel on a large world).
    let sw = step as f32;
    'trees: for j in 0..rows {
        for i in 0..cols {
            let k = j * cols + i;
            let kind = tree[k];
            if kind == 0 {
                continue;
            }
            if quads.len() >= MAX_QUADS {
                break 'trees;
            }
            let h = top[k];
            let (tx, tz) = (i as f32 * sw + sw * 0.5, j as f32 * sw + sw * 0.5);
            let (log, leaf) = tree_colors(kind);
            let trunk_top = h + (2.0 + sw * 0.35).min(6.0);
            let canopy_top = trunk_top + (1.6 + sw * 0.25).min(3.0);
            let trunk_half = (sw * 0.16).max(0.35);
            let canopy_half = (sw * 0.44).max(0.6);
            push_box(
                &mut quads, &basis, rect, &nrm, tx, tz, trunk_half, h, trunk_top, log, None,
            );
            push_box(
                &mut quads,
                &basis,
                rect,
                &nrm,
                tx,
                tz,
                canopy_half,
                trunk_top,
                canopy_top,
                leaf,
                Some(leaf),
            );
        }
    }
    quads
}
/// Sort far to near (painter's algorithm) and pack the quads into one mesh.
fn quads_to_mesh(quads: &mut [Quad]) -> Mesh {
    quads.sort_by(|a, b| {
        b.depth
            .partial_cmp(&a.depth)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut mesh = Mesh::default();
    mesh.texture_id = egui::TextureId::default();
    for q in quads {
        let base = mesh.vertices.len() as u32;
        for p in q.pts {
            mesh.vertices.push(Vertex {
                pos: p,
                uv: WHITE_UV,
                color: q.color,
            });
        }
        mesh.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    mesh
}

/// Draw the 3D preview into the whole available viewport area.
pub fn ui_viewport(ui: &mut egui::Ui, ctx: &egui::Context, ed: &mut Editor) {
    let (rect, resp) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    if !rect.is_positive() {
        return;
    }

    // -- camera input -------------------------------------------------------
    if resp.dragged() {
        let d = resp.drag_delta();
        ed.cam3d.yaw -= d.x * 0.008;
        ed.cam3d.pitch = (ed.cam3d.pitch + d.y * 0.008).clamp(0.06, 1.52);
    }
    if resp.hovered() {
        let (scroll, zoom) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta()));
        if scroll.abs() > 0.01 || (zoom - 1.0).abs() > 0.001 {
            let factor = (-scroll * 0.0018).exp() / zoom.max(0.01);
            ed.cam3d.dist = (ed.cam3d.dist * factor).clamp(0.15, 6.0);
        }
    }
    if resp.double_clicked() || (resp.hovered() && ctx.input(|i| i.key_pressed(egui::Key::R))) {
        ed.cam3d.reset();
    }

    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        egui::CornerRadius::ZERO,
        Color32::from_rgb(18, 22, 30),
    );

    let mut quads = build_quads(&ed.world, &ed.cam3d, rect);
    if !quads.is_empty() {
        painter.add(Shape::mesh(quads_to_mesh(&mut quads)));
    }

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
            "{} x {} blocks - drag to orbit - wheel zooms - double-click or R resets",
            ed.world.width, ed.world.height
        ),
        FontId::proportional(11.0),
        Color32::from_rgb(150, 158, 172),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn view_rect() -> Rect {
        Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(800.0, 600.0))
    }

    #[test]
    fn flat_world_projects_to_visible_quads() {
        let w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        let mut quads = build_quads(&w, &Camera3d::default(), view_rect());
        assert!(!quads.is_empty(), "expected a non-empty terrain mesh");
        assert!(quads.iter().all(|q| q.depth > 0.0));
        // A flat 64x48 world decimates to 64x48 cells, one top quad each, no walls or water.
        assert_eq!(quads.len(), 64 * 48);
        let n = quads.len();
        let mesh = quads_to_mesh(&mut quads);
        assert_eq!(mesh.vertices.len(), n * 4);
        assert_eq!(mesh.indices.len(), n * 6);
    }

    #[test]
    fn water_and_big_worlds_add_cells_but_stay_bounded() {
        let mut w = WorldMap::new_flat("t", "Test", 1024, 1024, 80, 3, 0);
        // Flood the middle third: those cells must get a translucent water quad too.
        for z in 300..700 {
            for x in 300..700 {
                let i = w.index(x, z);
                w.water[i] = 90.0;
                w.heights[i] = 70.0;
            }
        }
        let quads = build_quads(&w, &Camera3d::default(), view_rect());
        // 1024 blocks / 128 samples = 8-block cells -> 128x128 ground quads, plus water.
        assert!(quads.len() > 128 * 128);
        assert!(quads.len() <= 2 * 128 * 128);
    }

    #[test]
    fn flat_cells_emit_only_a_top_face() {
        // Equal neighbours mean the side walls are hidden: a flat world is exactly one quad per
        // cell, so hidden-face culling costs nothing on flat terrain.
        let w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        let quads = build_quads(&w, &Camera3d::default(), view_rect());
        assert_eq!(quads.len(), 64 * 48);
    }

    #[test]
    fn raised_block_shows_only_the_sides_facing_the_camera() {
        let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        let i = w.index(10, 10);
        w.heights[i] = 74.0;
        let quads = build_quads(&w, &Camera3d::default(), view_rect());
        // Four exposed walls, but the default camera sees just the +x and -z pair.
        assert_eq!(quads.len(), 64 * 48 + 2);

        // Turning the camera around reveals the opposite pair and still hides the near ones.
        let mut cam = Camera3d::default();
        cam.yaw += std::f32::consts::PI;
        let quads = build_quads(&w, &cam, view_rect());
        assert_eq!(quads.len(), 64 * 48 + 2);
    }

    #[test]
    fn painted_trees_draw_a_trunk_and_a_canopy() {
        let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        let i = w.index(20, 20);
        w.tree[i] = 1; // oak
        let quads = build_quads(&w, &Camera3d::default(), view_rect());
        // Two visible trunk sides, two visible canopy sides and the canopy top.
        assert_eq!(quads.len(), 64 * 48 + 5);
    }

    #[test]
    fn camera_reset_restores_defaults() {
        let mut cam = Camera3d::default();
        cam.yaw = 2.0;
        cam.dist = 4.0;
        cam.reset();
        assert_eq!(cam.yaw, Camera3d::default().yaw);
        assert_eq!(cam.pitch, Camera3d::default().pitch);
        assert_eq!(cam.dist, Camera3d::default().dist);
    }
}
