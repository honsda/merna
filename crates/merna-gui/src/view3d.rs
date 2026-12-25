//! Read-only 3D preview of the edited world.
//!
//! The four editable rasters are decimated to a heightfield of at most [`MAX_SAMPLES`] cells per
//! side and drawn as coloured quads with a painter's-algorithm depth sort. No GPU buffers, shaders
//! or extra dependencies: the whole view is one `egui::Mesh`, rebuilt from the live rasters each
//! frame, so an edit is visible as soon as the camera moves (painting stays in the 2D viewport).
//!
//! The camera orbits the world centre: drag to rotate, wheel/pinch to zoom, double-click or `R`
//! to return to the default three-quarter view.

use crate::editor::Editor;
use crate::world::{self, WorldMap};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Vec2};
use egui::epaint::{Mesh, Vertex, WHITE_UV};

/// Heightfield resolution cap (cells per side). A 512x512 world becomes 128x128 cells.
const MAX_SAMPLES: usize = 128;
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

/// Decimate the rasters, light the cells and project them into screen-space quads.
fn build_quads(w: &WorldMap, cam: &Camera3d, rect: Rect) -> Vec<Quad> {
    let width = w.width as usize;
    let height = w.height as usize;
    if width == 0 || height == 0 {
        return Vec::new();
    }

    let step = width.max(height).div_ceil(MAX_SAMPLES).max(1);
    let band = width.div_ceil(step);
    let rows = height.div_ceil(step);

    let basis = Basis::new(cam);
    let ext = (width.max(height) as f32 * 0.5).max(1.0);
    let inv = 1.0 / ext;
    let (cx, cz) = (width as f32 * 0.5, height as f32 * 0.5);
    let cy = (w.min_y() + w.max_y()) as f32 * 0.5;
    // Normalised world position; slight vertical exaggeration reads better at this scale.
    let nrm =
        |x: f32, y: f32, z: f32| V3::new((x - cx) * inv, (y - cy) * inv * 1.15, (z - cz) * inv);

    let light = V3::new(0.42, 0.80, 0.32).normalized();
    let mut quads: Vec<Quad> = Vec::with_capacity(band * rows * 2);

    for j in 0..rows {
        let z0 = (j * step).min(height - 1);
        let z1 = ((j + 1) * step).min(height - 1);
        for i in 0..band {
            let x0 = (i * step).min(width - 1);
            let x1 = ((i + 1) * step).min(width - 1);
            let i00 = z0 * width + x0;
            let i10 = z0 * width + x1;
            let i01 = z1 * width + x0;
            let i11 = z1 * width + x1;
            let h00 = w.heights[i00];
            let h10 = w.heights[i10];
            let h01 = w.heights[i01];
            let h11 = w.heights[i11];

            let p00 = nrm(x0 as f32, h00, z0 as f32);
            let p10 = nrm(x1 as f32, h10, z0 as f32);
            let p01 = nrm(x0 as f32, h01, z1 as f32);
            let p11 = nrm(x1 as f32, h11, z1 as f32);

            // Flat lambert shading from the surface normal (winding is not guaranteed, so |dot|).
            let normal = p10.sub(p00).cross(p01.sub(p00)).normalized();
            let shade = (0.45 + 0.62 * normal.dot(light).abs()).clamp(0.35, 1.18);
            let base = world::material_color(w.mat[i00], h00.round() as i32);
            let col = Color32::from_rgb(
                (base[0] * shade * 255.0).clamp(0.0, 255.0) as u8,
                (base[1] * shade * 255.0).clamp(0.0, 255.0) as u8,
                (base[2] * shade * 255.0).clamp(0.0, 255.0) as u8,
            );
            push_quad(&mut quads, &basis, rect, [p00, p10, p11, p01], col);

            // Water: a translucent sheet at the highest wet corner's level, drawn only where the
            // cell is mostly submerged so shorelines stay visible.
            let mut level = f32::NEG_INFINITY;
            for (h, wt) in [
                (h00, w.water[i00]),
                (h10, w.water[i10]),
                (h01, w.water[i01]),
                (h11, w.water[i11]),
            ] {
                if wt > h {
                    level = level.max(wt);
                }
            }
            if level > (h00 + h10 + h01 + h11) * 0.25 {
                let w00 = nrm(x0 as f32, level, z0 as f32);
                let w10 = nrm(x1 as f32, level, z0 as f32);
                let w11 = nrm(x1 as f32, level, z1 as f32);
                let w01 = nrm(x0 as f32, level, z1 as f32);
                push_quad(
                    &mut quads,
                    &basis,
                    rect,
                    [w00, w10, w11, w01],
                    Color32::from_rgba_unmultiplied(58, 112, 196, 200),
                );
            }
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
        // A flat 64x48 world decimates to 64x48 cells, one quad each, no water.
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
