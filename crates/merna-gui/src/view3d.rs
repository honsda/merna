//! Read-only 3D preview of the edited world.
//!
//! Blocks are drawn at 1:1:1 proportions unless a vertical exaggeration is set. Wide, low maps
//! look like flat slabs at true scale, so by default the height axis is scaled by
//! [`auto_height_scale`] (relief at about a fifth of the map's longer side, capped at
//! [`MAX_HEIGHT_SCALE`]); `View settings` has an **Auto height scale** switch and a manual slider,
//! and the overlay shows the scale in use. The rasters are sampled at up to [`MAX_SAMPLES`] cells
//! per side (one cell per block on worlds up to that size); bigger worlds use wider cells.
//!
//! Each cell emits a top face, the side walls where the neighbour is lower (hidden-face culling)
//! and only faces whose outward normal points at the camera (backface culling). Painted trees,
//! schematic trees and stamped structures are drawn as block-sized boxes on top. No GPU buffers,
//! shaders or extra dependencies: the whole view is one `egui::Mesh`, rebuilt from the live rasters
//! each frame.
//!
//! The camera orbits its target: left-drag to rotate, right-drag (or middle-drag) to pan,
//! wheel/pinch to zoom, double-click or `R` to return to the default three-quarter view.

use crate::editor::Editor;
use crate::world::{self, WorldMap};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Sense, Shape, Vec2};
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use merna_core::schem::{self, Blueprint};
use merna_core::tree::{self, TreeKind};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// Heightfield resolution cap (cells per side). Worlds up to this size render one cell per block.
const MAX_SAMPLES: usize = 256;
/// Upper bound on quads per frame, so a fully tree-painted map cannot stall the preview.
const MAX_QUADS: usize = 400_000;
/// Upper bound on schematic blocks stamped into the decoration map.
const MAX_DECO_BLOCKS: usize = 80_000;
/// Vertical field of view of the perspective projection.
const FOV: f32 = 52.0 * std::f32::consts::PI / 180.0;
/// Height scale value that lets [`auto_height_scale`] pick the vertical exaggeration.
pub const HEIGHT_SCALE_AUTO: f32 = 0.0;
/// Largest vertical exaggeration the 3D preview applies.
pub const MAX_HEIGHT_SCALE: f32 = 8.0;
/// Relief, as a fraction of the map's longer side, that the automatic height scale aims for.
const AUTO_RELIEF_FRACTION: f32 = 0.22;

/// Orbit camera for the 3D view (angles in radians).
#[derive(Clone, Copy)]
pub struct Camera3d {
    pub yaw: f32,
    pub pitch: f32,
    /// Distance from the target, in world radii.
    pub dist: f32,
    /// The point the camera orbits and looks at; shifted by panning.
    pub(crate) target: V3,
}

impl Default for Camera3d {
    fn default() -> Self {
        Camera3d {
            yaw: -0.85,
            pitch: 0.62,
            dist: 1.0,
            target: V3::new(0.0, 0.0, 0.0),
        }
    }
}

impl Camera3d {
    /// Back to the default three-quarter view.
    pub fn reset(&mut self) {
        *self = Camera3d::default();
    }

    /// Slide the orbit target so the model follows a screen-space drag of `(dx, dy)` pixels, in a
    /// view `view_h` pixels tall. Used for right-drag panning.
    pub(crate) fn pan(&mut self, dx: f32, dy: f32, view_h: f32) {
        if view_h <= 0.0 {
            return;
        }
        let basis = Basis::new(self);
        // World units per screen pixel at the target's depth.
        let world_per_px = (self.dist * 2.55) * 2.0 * (FOV * 0.5).tan() / view_h;
        let shift = basis
            .right()
            .scale(-dx * world_per_px)
            .add(basis.up().scale(dy * world_per_px));
        self.target = self.target.add(shift);
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct V3 {
    pub x: f32,
    pub y: f32,
    pub z: f32,
}

impl V3 {
    pub(crate) fn new(x: f32, y: f32, z: f32) -> V3 {
        V3 { x, y, z }
    }
    pub(crate) fn sub(self, o: V3) -> V3 {
        V3::new(self.x - o.x, self.y - o.y, self.z - o.z)
    }
    pub(crate) fn add(self, o: V3) -> V3 {
        V3::new(self.x + o.x, self.y + o.y, self.z + o.z)
    }
    pub(crate) fn scale(self, s: f32) -> V3 {
        V3::new(self.x * s, self.y * s, self.z * s)
    }
    pub(crate) fn dot(self, o: V3) -> f32 {
        self.x * o.x + self.y * o.y + self.z * o.z
    }
    pub(crate) fn cross(self, o: V3) -> V3 {
        V3::new(
            self.y * o.z - self.z * o.y,
            self.z * o.x - self.x * o.z,
            self.x * o.y - self.y * o.x,
        )
    }
    pub(crate) fn normalized(self) -> V3 {
        let l = self.dot(self).sqrt().max(1e-6);
        self.scale(1.0 / l)
    }
}

/// Orthonormal camera basis (eye position plus forward/right/up axes).
pub(crate) struct Basis {
    pub(crate) eye: V3,
    f: V3,
    r: V3,
    u: V3,
}

impl Basis {
    pub(crate) fn new(cam: &Camera3d) -> Basis {
        let dir = V3::new(
            cam.pitch.cos() * cam.yaw.cos(),
            cam.pitch.sin(),
            cam.pitch.cos() * cam.yaw.sin(),
        );
        let eye = cam.target.add(dir.scale(cam.dist * 2.55));
        let f = cam.target.sub(eye).normalized();
        let r = f.cross(V3::new(0.0, 1.0, 0.0)).normalized();
        let u = r.cross(f).normalized();
        Basis { eye, f, r, u }
    }

    /// The camera's right axis (screen +x).
    pub(crate) fn right(&self) -> V3 {
        self.r
    }

    /// The camera's up axis (screen -y).
    pub(crate) fn up(&self) -> V3 {
        self.u
    }

    /// Perspective-project a view-space point, returning screen position and depth.
    pub(crate) fn project(&self, p: V3, rect: Rect) -> Option<(Pos2, f32)> {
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

pub(crate) struct Quad {
    pub(crate) depth: f32,
    pub(crate) pts: [Pos2; 4],
    pub(crate) color: Color32,
    /// Optional atlas rectangle: when set, the four corners sample this region of the mesh texture.
    pub(crate) uv: Option<Rect>,
}

pub(crate) fn push_quad(
    quads: &mut Vec<Quad>,
    basis: &Basis,
    rect: Rect,
    corners: [V3; 4],
    color: Color32,
) {
    push_quad_uv(quads, basis, rect, corners, color, None);
}

/// Project one quad and attach an atlas UV rectangle (used by the textured model viewer).
pub(crate) fn push_quad_uv(
    quads: &mut Vec<Quad>,
    basis: &Basis,
    rect: Rect,
    corners: [V3; 4],
    color: Color32,
    uv: Option<Rect>,
) {
    let mut pts = [Pos2::ZERO; 4];
    let mut depth = 0.0;
    let (mut min_x, mut max_x) = (f32::MAX, f32::MIN);
    let (mut min_y, mut max_y) = (f32::MAX, f32::MIN);
    for (i, v) in corners.iter().enumerate() {
        match basis.project(*v, rect) {
            Some((sp, z)) => {
                pts[i] = sp;
                depth += z;
                min_x = min_x.min(sp.x);
                max_x = max_x.max(sp.x);
                min_y = min_y.min(sp.y);
                max_y = max_y.max(sp.y);
            }
            None => return, // partially behind the camera: drop the cell rather than wrap it
        }
    }
    // Screen-space culling: drop a quad that lies entirely past one edge of the viewport. The
    // four "all on one side" tests keep a huge quad that surrounds the viewport from being
    // dropped (the camera-inside-a-block case).
    if max_x < rect.left() || min_x > rect.right() || max_y < rect.top() || min_y > rect.bottom() {
        return;
    }
    quads.push(Quad {
        depth: depth * 0.25,
        pts,
        color,
        uv,
    });
}

/// Flat-shade factor for one face orientation (|dot| because winding is not tracked).
pub(crate) fn shade_scale(normal: V3) -> f32 {
    let light = V3::new(0.42, 0.80, 0.32).normalized();
    (0.46 + 0.58 * normal.dot(light).abs()).clamp(0.34, 1.12)
}

/// Flat-shade a base colour for one face orientation.
fn shade(base: [f32; 3], normal: V3) -> Color32 {
    let s = shade_scale(normal);
    let c = |v: f32| (v * s * 255.0).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(c(base[0]), c(base[1]), c(base[2]))
}

/// Viewport render switches shared by the editors.
#[derive(Clone, Copy, Debug)]
pub struct RenderOpts {
    /// Sample the resource pack atlas on terrain and water faces.
    pub textured: bool,
    /// Apply the directional face shading; off gives flat, evenly lit colours.
    pub lighting: bool,
    /// Vertical exaggeration for the height axis. [`HEIGHT_SCALE_AUTO`] picks it from the
    /// world's relief with [`auto_height_scale`]; `1.0` is true 1:1:1 proportions.
    pub height_scale: f32,
}

impl Default for RenderOpts {
    fn default() -> Self {
        RenderOpts {
            textured: false,
            lighting: true,
            height_scale: HEIGHT_SCALE_AUTO,
        }
    }
}

/// Vertical exaggeration picked for `w` when the height scale is on auto.
///
/// Wide, low maps look like flat slabs at true scale, so the relief is drawn at about
/// [`AUTO_RELIEF_FRACTION`] of the map's longer side, clamped to `1.0..=MAX_HEIGHT_SCALE`. A flat
/// map, or one whose relief already fills that budget, stays at true 1:1:1 proportions.
pub fn auto_height_scale(w: &WorldMap) -> f32 {
    let extent = w.width.max(w.height) as f32;
    let n = w.heights.len();
    if extent <= 0.0 || n == 0 || w.water.len() != n {
        return 1.0;
    }
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    for i in 0..n {
        let h = w.heights[i];
        lo = lo.min(h);
        hi = hi.max(h.max(w.water[i]));
    }
    let relief = hi - lo;
    if !relief.is_finite() || relief < 1.0 {
        return 1.0;
    }
    (extent * AUTO_RELIEF_FRACTION / relief).clamp(1.0, MAX_HEIGHT_SCALE)
}

/// The height scale a viewport actually uses: `requested` when it is a positive scale, else the
/// automatic one for `w`.
pub fn resolve_height_scale(w: &WorldMap, requested: f32) -> f32 {
    if requested > 0.0 && requested.is_finite() {
        requested.clamp(0.05, MAX_HEIGHT_SCALE)
    } else {
        auto_height_scale(w)
    }
}

impl RenderOpts {
    /// Shade a flat base colour, honouring the lighting switch.
    fn color(self, base: [f32; 3], normal: V3) -> Color32 {
        if self.lighting {
            return shade(base, normal);
        }
        let c = |v: f32| (v * 255.0).clamp(0.0, 255.0) as u8;
        Color32::from_rgb(c(base[0]), c(base[1]), c(base[2]))
    }

    /// Vertex colour that multiplies a texture tile, with optional alpha and face shading.
    fn tint(self, rgb: [f32; 3], alpha: u8, normal: V3) -> Color32 {
        let s = if self.lighting {
            shade_scale(normal)
        } else {
            1.0
        };
        let c = |v: f32| (v * s).clamp(0.0, 1.0) * 255.0;
        Color32::from_rgba_unmultiplied(
            c(rgb[0]).round() as u8,
            c(rgb[1]).round() as u8,
            c(rgb[2]).round() as u8,
            alpha,
        )
    }
}

/// Project one face, keeping it only when its outward normal faces the camera (backface culling).
fn push_face_uv(
    quads: &mut Vec<Quad>,
    basis: &Basis,
    rect: Rect,
    corners: [V3; 4],
    normal: V3,
    color: Color32,
    uv: Option<Rect>,
) {
    let mut c = V3::new(0.0, 0.0, 0.0);
    for p in &corners {
        c.x += p.x * 0.25;
        c.y += p.y * 0.25;
        c.z += p.z * 0.25;
    }
    if normal.dot(basis.eye.sub(c)) <= 0.0 {
        return;
    }
    push_quad_uv(quads, basis, rect, corners, color, uv);
}

#[allow(clippy::too_many_arguments)]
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
    opts: RenderOpts,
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
        push_face(quads, basis, rect, corners, n, opts.color(sides, n));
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
            opts.color(t, up),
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

/// Blocks of a stamped model, coloured by their block state.
type Voxels = HashMap<(i32, i32, i32), [f32; 3]>;

/// Stamp a blueprint's blocks into the decoration map, bottom-centre at `(x, base, z)`.
fn stamp(
    vox: &mut Voxels,
    bp: &Blueprint,
    x: i32,
    base: i32,
    z: i32,
    pack: Option<&crate::textures::TexturePack>,
) {
    if vox.len() >= MAX_DECO_BLOCKS {
        return;
    }
    schem::place(bp, x, base, z, |bx, by, bz, local| {
        if vox.len() >= MAX_DECO_BLOCKS {
            return;
        }
        let col = bp
            .palette
            .get(local as usize)
            .map(|d| match pack {
                Some(p) => {
                    let c = p.face(&d.name).avg;
                    [
                        c[0] as f32 / 255.0,
                        c[1] as f32 / 255.0,
                        c[2] as f32 / 255.0,
                    ]
                }
                None => world::block_color(&d.name),
            })
            .unwrap_or([0.55, 0.55, 0.57]);
        vox.entry((bx, by, bz)).or_insert(col);
    });
}

/// Emit only the faces of each voxel that are not covered by another voxel.
fn push_voxels(
    quads: &mut Vec<Quad>,
    basis: &Basis,
    rect: Rect,
    opts: RenderOpts,
    nrm: &dyn Fn(f32, f32, f32) -> V3,
    vox: &Voxels,
) {
    for (&(x, y, z), &base) in vox {
        if quads.len() >= MAX_QUADS {
            return;
        }
        let (x0, x1) = (x as f32, x as f32 + 1.0);
        let (y0, y1) = (y as f32, y as f32 + 1.0);
        let (z0, z1) = (z as f32, z as f32 + 1.0);
        let solid = |dx: i32, dy: i32, dz: i32| vox.contains_key(&(x + dx, y + dy, z + dz));
        if !solid(0, 1, 0) {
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
                opts.color(base, up),
            );
        }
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
            if solid(n.x as i32, n.y as i32, n.z as i32) {
                continue;
            }
            push_face(quads, basis, rect, corners, n, opts.color(base, n));
        }
    }
}

/// Decimate the rasters into block columns and project the visible faces into screen-space quads.
#[cfg(test)]
fn build_quads(w: &WorldMap, cam: &Camera3d, rect: Rect) -> Vec<Quad> {
    build_quads_pack_ext(w, cam, rect, None, None, RenderOpts::default())
}

/// Build the preview quads, optionally colouring imported blocks from a resource pack's average
/// texture colours, with extra feature voxels and per-column ground tint (biome preview plots).
fn build_quads_pack_ext(
    w: &WorldMap,
    cam: &Camera3d,
    rect: Rect,
    pack: Option<&crate::textures::TexturePack>,
    extras: Option<&QuadExtras>,
    opts: RenderOpts,
) -> Vec<Quad> {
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
    let y_scale = resolve_height_scale(w, opts.height_scale);

    // One sample per cell: the top solid block (`h`), water level, material and painted tree.
    let mut top = vec![0f32; n];
    let mut wet = vec![f32::NEG_INFINITY; n];
    let mut mat = vec![0u8; n];
    let mut tint: Vec<Option<[f32; 3]>> = vec![None; n];
    let mut tree_code = vec![0u8; n];
    let mut lowest = f32::MAX;
    let mut highest = f32::MIN;
    for j in 0..rows {
        let z = (j * step + step / 2).min(height - 1);
        for i in 0..cols {
            let x = (i * step + step / 2).min(width - 1);
            let s = z * width + x;
            let k = j * cols + i;
            let h = w.heights[s].round();
            top[k] = h;
            lowest = lowest.min(h);
            highest = highest.max(h);
            if w.water[s] > w.heights[s] {
                wet[k] = w.water[s].round().max(h + 1.0);
                highest = highest.max(wet[k]);
            }
            mat[k] = w.mat[s];
            tint[k] = extras
                .and_then(|e| e.tint)
                .and_then(|t| t.get(s).copied().flatten());
            tree_code[k] = w.tree.get(s).copied().unwrap_or(0);
        }
    }
    if lowest == f32::MAX {
        return Vec::new();
    }
    // Centre the camera on the painted relief (or the caller's centre, for biome plots). The
    // vertical axis takes the height scale: 1.0 draws true 1:1:1 blocks, anything else is a
    // vertical exaggeration so wide, low maps read as terrain instead of flat slabs.
    let cy = extras
        .and_then(|e| e.center_y)
        .unwrap_or((lowest + highest) * 0.5);
    let nrm =
        |x: f32, y: f32, z: f32| V3::new((x - cx) * inv, (y - cy) * inv * y_scale, (z - cz) * inv);

    let mut quads: Vec<Quad> = Vec::with_capacity(n * 3);
    for j in 0..rows {
        let (z0, z1) = (j * step, ((j + 1) * step).min(height));
        for i in 0..cols {
            let (x0, x1) = (i * step, ((i + 1) * step).min(width));
            let k = j * cols + i;
            // Raster column for the biome lookup at this cell's top-left block.
            let col = (z0.min(height - 1)) * width + x0.min(width - 1);
            // `h` is the top solid block's Y; its top surface is the block boundary at h + 1.
            let top_y = top[k] + 1.0;
            let base = tint[k].unwrap_or_else(|| world::material_color(mat[k], top[k] as i32));
            // A faint checker makes individual blocks readable on flat terrain.
            let checker = if (x0 + z0) % 2 == 0 { 1.0 } else { 0.96 };
            let tinted = [base[0] * checker, base[1] * checker, base[2] * checker];
            let (x0f, x1f, z0f, z1f) = (x0 as f32, x1 as f32, z0 as f32, z1 as f32);

            let up = V3::new(0.0, 1.0, 0.0);
            let texture = pack.filter(|_| opts.textured);
            let (top_block, _) = merna_core::terrain::profile(mat[k]);
            let grass = w
                .biomes
                .get(w.biome[col] as usize)
                .map(|b| b.style.grass)
                .unwrap_or([255, 255, 255]);
            let top_slot = texture.and_then(|p| {
                p.face(merna_core::terrain::block_name(top_block))
                    .slot(true)
            });
            let corners = [
                nrm(x0f, top_y, z0f),
                nrm(x1f, top_y, z0f),
                nrm(x1f, top_y, z1f),
                nrm(x0f, top_y, z1f),
            ];
            match (texture, top_slot) {
                (Some(p), Some(slot)) => {
                    // Greyscale tiles (grass) take the biome's grass colour at runtime; coloured
                    // tiles (sand, stone, snow) are left alone.
                    let rgb = p
                        .tint_by_slot
                        .get(slot as usize)
                        .copied()
                        .flatten()
                        .map(|_| grass)
                        .unwrap_or([255, 255, 255]);
                    let rgb = [
                        rgb[0] as f32 / 255.0,
                        rgb[1] as f32 / 255.0,
                        rgb[2] as f32 / 255.0,
                    ];
                    push_face_uv(
                        &mut quads,
                        &basis,
                        rect,
                        corners,
                        up,
                        opts.tint(rgb, 255, up),
                        Some(p.tile_rect(slot)),
                    );
                }
                _ => push_face(
                    &mut quads,
                    &basis,
                    rect,
                    corners,
                    up,
                    opts.color(tinted, up),
                ),
            }

            // Exposed sides only: the wall between this top and a lower neighbour, or the map
            // border (drawn down to the lowest surface so the world reads solid).
            for (nh, dx, dz) in [
                (if i + 1 < cols { top[k + 1] } else { lowest }, 1i32, 0i32),
                (if i > 0 { top[k - 1] } else { lowest }, -1, 0),
                (if j + 1 < rows { top[k + cols] } else { lowest }, 0, 1i32),
                (if j > 0 { top[k - cols] } else { lowest }, 0, -1),
            ] {
                let nh_top = nh + 1.0;
                if nh_top >= top_y {
                    continue;
                }
                // Ordered top-left, top-right, bottom-right, bottom-left so the atlas tile's
                // top edge lands on the wall's top edge (mesh_from maps corners 0/1 to it).
                let corners = if dx != 0 {
                    let xf = if dx > 0 { x1f } else { x0f };
                    [
                        nrm(xf, top_y, z0f),
                        nrm(xf, top_y, z1f),
                        nrm(xf, nh_top, z1f),
                        nrm(xf, nh_top, z0f),
                    ]
                } else {
                    let zf = if dz > 0 { z1f } else { z0f };
                    [
                        nrm(x0f, top_y, zf),
                        nrm(x1f, top_y, zf),
                        nrm(x1f, nh_top, zf),
                        nrm(x0f, nh_top, zf),
                    ]
                };
                let n = V3::new(dx as f32, 0.0, dz as f32);
                let side_slot = texture.and_then(|p| {
                    p.face(merna_core::terrain::block_name(top_block))
                        .slot(false)
                });
                match (texture, side_slot) {
                    (Some(p), Some(slot)) => push_face_uv(
                        &mut quads,
                        &basis,
                        rect,
                        corners,
                        n,
                        opts.tint([1.0, 1.0, 1.0], 255, n),
                        Some(p.tile_rect(slot)),
                    ),
                    _ => push_face(&mut quads, &basis, rect, corners, n, opts.color(base, n)),
                }
            }

            // Water: a translucent sheet at the water surface (the top of block `wet`).
            let level = wet[k];
            if level.is_finite() {
                let level = level + 1.0;
                let corners = [
                    nrm(x0f, level, z0f),
                    nrm(x1f, level, z0f),
                    nrm(x1f, level, z1f),
                    nrm(x0f, level, z1f),
                ];
                let water = w
                    .biomes
                    .get(w.biome[col] as usize)
                    .map(|b| b.style.water)
                    .unwrap_or([58, 112, 196]);
                let water = [
                    water[0] as f32 / 255.0,
                    water[1] as f32 / 255.0,
                    water[2] as f32 / 255.0,
                ];
                let water_slot = texture.and_then(|p| p.face("minecraft:water").slot(true));
                match (texture, water_slot) {
                    (Some(p), Some(slot)) => push_face_uv(
                        &mut quads,
                        &basis,
                        rect,
                        corners,
                        up,
                        opts.tint(water, 200, up),
                        Some(p.tile_rect(slot)),
                    ),
                    _ => push_quad(
                        &mut quads,
                        &basis,
                        rect,
                        corners,
                        Color32::from_rgba_unmultiplied(58, 112, 196, 200),
                    ),
                }
            }
        }
    }

    // -- decorations -------------------------------------------------------
    let mut vox: Voxels = HashMap::new();

    // Built-in painted trees: one-block trunk plus a layered canopy, sized in block units.
    'trees: for j in 0..rows {
        for i in 0..cols {
            let k = j * cols + i;
            let code = tree_code[k];
            if code == 0 {
                continue;
            }
            if quads.len() >= MAX_QUADS {
                break 'trees;
            }
            let (x, z) = (i * step, j * step);
            let surface = top[k].max(if wet[k].is_finite() { wet[k] } else { top[k] });
            if code <= 4 {
                let kind = TreeKind::from_code(code).unwrap_or(TreeKind::Oak);
                let shape = tree::painted(kind, 0, x as i32, z as i32, w.tree_style);
                let (log, leaf) = tree_colors(code);
                let trunk = shape.trunk() as f32;
                let r = shape.canopy() as f32 + 0.5;
                let tcx = x as f32 + step as f32 * 0.5;
                let tcz = z as f32 + step as f32 * 0.5;
                let y = surface + 1.0;
                push_box(
                    &mut quads,
                    &basis,
                    rect,
                    opts,
                    &nrm,
                    tcx,
                    tcz,
                    0.5,
                    y,
                    y + trunk,
                    log,
                    None,
                );
                let (lower0, lower1) = (y + trunk - 2.0, y + trunk);
                push_box(
                    &mut quads,
                    &basis,
                    rect,
                    opts,
                    &nrm,
                    tcx,
                    tcz,
                    r,
                    lower0,
                    lower1,
                    leaf,
                    Some(leaf),
                );
                push_box(
                    &mut quads,
                    &basis,
                    rect,
                    opts,
                    &nrm,
                    tcx,
                    tcz,
                    1.5,
                    lower1,
                    lower1 + 1.0,
                    leaf,
                    Some(leaf),
                );
            } else if let Some(model) = w
                .schematics
                .get((code - 5) as usize)
                .filter(|e| e.is_tree())
            {
                stamp(
                    &mut vox,
                    &model.bp,
                    x as i32,
                    (surface + 1.0) as i32,
                    z as i32,
                    pack,
                );
            }
        }
    }

    // Stamped structures.
    for p in &w.structures {
        if quads.len() >= MAX_QUADS || vox.len() >= MAX_DECO_BLOCKS {
            break;
        }
        let Some(model) = w
            .schematics
            .iter()
            .find(|e| e.def.key == p.key || e.def.label() == p.key)
            .filter(|e| !e.is_tree())
        else {
            continue;
        };
        let x = p.x.clamp(0, width as i32 - 1);
        let z = p.z.clamp(0, height as i32 - 1);
        let s = z as usize * width + x as usize;
        let surface = w.heights[s].round().max(w.water[s].round());
        stamp(
            &mut vox,
            &model.bp,
            x,
            surface as i32 + 1 + p.offset,
            z,
            pack,
        );
    }

    // Extra feature voxels (biome preview plots) sit in the same culled voxel pass as trees and
    // models; existing voxels win where they overlap.
    if let Some(extras) = extras {
        for (&key, &col) in extras.vox {
            vox.entry(key).or_insert(col);
        }
    }
    if !vox.is_empty() {
        push_voxels(&mut quads, &basis, rect, opts, &nrm, &vox);
    }
    quads
}

/// Sort far to near (painter's algorithm) and pack the quads into one mesh.
fn quads_to_mesh(quads: &mut [Quad]) -> Mesh {
    mesh_from(quads, egui::TextureId::default())
}

/// Sort far to near and pack the quads into one mesh drawn with `texture_id`.
pub(crate) fn mesh_from(quads: &mut [Quad], texture_id: egui::TextureId) -> Mesh {
    quads.sort_by(|a, b| {
        b.depth
            .partial_cmp(&a.depth)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut mesh = Mesh::default();
    mesh.texture_id = texture_id;
    for q in quads {
        let base = mesh.vertices.len() as u32;
        for (i, p) in q.pts.iter().enumerate() {
            let uv = match q.uv {
                Some(r) => match i {
                    0 => r.left_top(),
                    1 => r.right_top(),
                    2 => r.right_bottom(),
                    _ => r.left_bottom(),
                },
                None => WHITE_UV,
            };
            mesh.vertices.push(Vertex {
                pos: *p,
                uv,
                color: q.color,
            });
        }
        mesh.indices
            .extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    mesh
}

/// Handle orbit / pan / zoom input for an allocated 3D viewport rectangle.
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
            let factor = (-scroll * 0.0018).exp() / zoom.max(0.01);
            cam.dist = (cam.dist * factor).clamp(0.15, 6.0);
        }
    }
    if resp.double_clicked() || (resp.hovered() && ctx.input(|i| i.key_pressed(egui::Key::R))) {
        cam.reset();
    }
}

/// Extra decorations for [`build_quads_pack_ext`]: feature voxels and per-column ground colours.
pub(crate) struct QuadExtras<'a> {
    pub vox: &'a HashMap<(i32, i32, i32), [f32; 3]>,
    /// Per world column (`z * width + x`) override for the ground colour.
    pub tint: Option<&'a [Option<[f32; 3]>]>,
    /// Vertical centre of the model in world Y (defaults to the raster's nominal mid-height).
    pub center_y: Option<f32>,
}

/// Build the single depth-sorted mesh for a viewport. With the atlas available, flat-coloured
/// quads are given the atlas's reserved white tile so every face (terrain, trees, voxels) shares
/// one mesh and one sort order; returns `None` when there is nothing textured to sample.
fn build_draw_mesh(
    quads: &mut Vec<Quad>,
    opts: RenderOpts,
    atlas: Option<egui::TextureId>,
    pack: Option<&crate::textures::TexturePack>,
) -> Option<Mesh> {
    let (id, pack) = atlas.filter(|_| opts.textured).zip(pack)?;
    let white = pack.white_rect();
    for q in quads.iter_mut() {
        if q.uv.is_none() {
            q.uv = Some(white);
        }
    }
    Some(mesh_from(quads, id))
}

/// Draw built quads as one depth-sorted mesh. Textured faces sample the atlas; flat-coloured
/// faces (decorations, fallbacks) sample the atlas's reserved white tile, so trees, voxels and
/// terrain sort against each other in the same pass and a tree behind a hill stays hidden.
fn draw_quads(
    painter: &egui::Painter,
    quads: &mut Vec<Quad>,
    opts: RenderOpts,
    atlas: Option<egui::TextureId>,
    pack: Option<&crate::textures::TexturePack>,
) {
    if quads.is_empty() {
        return;
    }
    match build_draw_mesh(quads, opts, atlas, pack) {
        Some(mesh) => {
            painter.add(Shape::mesh(mesh));
        }
        None => {
            painter.add(Shape::mesh(quads_to_mesh(quads)));
        }
    }
}

/// Draw the 3D preview into the whole available viewport area.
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

    // Baked biome features (patches, trees, models) in the same mesh as the map. Building them
    // walks every column of every feature, so the result is cached until the rasters, biome
    // feature lists or catalog change; while a slider drags, rebuilds are throttled.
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
    let mut quads = build_quads_pack_ext(
        &ed.world,
        &ed.cam3d,
        rect,
        ed.pack.as_ref(),
        Some(&extras),
        opts,
    );
    draw_quads(&painter, &mut quads, opts, atlas, ed.pack.as_ref());

    // -- overlay ------------------------------------------------------------
    painter.text(
        rect.left_top() + Vec2::new(10.0, 8.0),
        Align2::LEFT_TOP,
        "3D preview (read-only)",
        FontId::proportional(13.0),
        Color32::from_rgb(212, 218, 230),
    );
    let scale = resolve_height_scale(&ed.world, ed.height_scale);
    let scale_label = if (scale - 1.0).abs() < 0.05 {
        "1:1:1".to_string()
    } else if ed.height_scale > 0.0 {
        format!("height x{scale:.1} (manual)")
    } else {
        format!("height x{scale:.1} (auto)")
    };
    painter.text(
        rect.left_top() + Vec2::new(10.0, 26.0),
        Align2::LEFT_TOP,
        format!(
            "{} x {} blocks - {} - drag to orbit - right-drag to pan - wheel zooms - double-click or R resets",
            ed.world.width, ed.world.height, scale_label
        ),
        FontId::proportional(11.0),
        Color32::from_rgb(150, 158, 172),
    );
}

/// Draw a biome generation plot at a fixed height. Returns the viewport response (so callers can
/// tell whether the pointer interacted with it).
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

/// Draw a top-down map of a plot: terrain colours with hillshade, water, and the topmost
/// decoration or model voxel per cell. A cheap companion to the 3D view for reading layout.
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

#[cfg(test)]
mod tests {
    use super::*;

    fn view_rect() -> Rect {
        Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(800.0, 600.0))
    }

    /// Zoomed out so every test world fits inside the viewport (screen-space culling would
    /// otherwise trim the near edge, changing the face counts these tests assert).
    fn test_cam() -> Camera3d {
        Camera3d {
            dist: 4.0,
            ..Camera3d::default()
        }
    }

    #[test]
    fn culls_quads_past_a_viewport_edge() {
        let basis = Basis::new(&Camera3d::default());
        let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 400.0));
        let corners = |cx: f32| {
            [
                V3::new(cx - 0.5, -0.5, -0.5),
                V3::new(cx + 0.5, -0.5, -0.5),
                V3::new(cx + 0.5, 0.5, -0.5),
                V3::new(cx - 0.5, 0.5, -0.5),
            ]
        };
        // Far along -x: in front of the default camera but far past the right edge.
        let mut far = Vec::new();
        push_quad(&mut far, &basis, rect, corners(-400.0), Color32::WHITE);
        assert!(far.is_empty(), "off-screen quad should be culled");

        // At the centre it stays.
        let mut near = Vec::new();
        push_quad(&mut near, &basis, rect, corners(0.0), Color32::WHITE);
        assert_eq!(near.len(), 1, "centre quad should be kept");
    }

    /// A 16x16 RGBA PNG of one colour (enough for `load_pack` to decode a tile).
    fn solid_png(rgba: [u8; 4]) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut out, 16, 16);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().unwrap();
            let mut data = Vec::with_capacity(16 * 16 * 4);
            for _ in 0..16 * 16 {
                data.extend_from_slice(&rgba);
            }
            w.write_image_data(&data).unwrap();
        }
        out
    }

    #[test]
    fn textured_faces_sample_the_tile_right_side_up() {
        // A one-block step between the two halves exposes vertical walls.
        let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, merna_core::terrain::MAT_GRASS, 0);
        for z in 0..48 {
            for x in 0..32 {
                w.heights[z * 64 + x] = 68.0;
            }
        }

        let dir = std::env::temp_dir().join(format!("merna_uv_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let block = dir.join("assets/minecraft/textures/block");
        std::fs::create_dir_all(&block).unwrap();
        for name in ["grass_block_side", "grass_block_top", "dirt"] {
            std::fs::write(
                block.join(format!("{name}.png")),
                solid_png([120, 160, 90, 255]),
            )
            .unwrap();
        }
        let pack = crate::textures::load_pack(&dir).unwrap();

        let opts = RenderOpts {
            textured: true,
            lighting: true,
            height_scale: HEIGHT_SCALE_AUTO,
        };
        let mut quads = build_quads_pack_ext(&w, &test_cam(), view_rect(), Some(&pack), None, opts);
        let mesh = mesh_from(&mut quads, egui::TextureId::default());

        let mut vertical = 0;
        // The wall faces use the block's side texture; horizontal tops use the top texture, whose
        // north-south orientation depends on the camera yaw and is not what this test checks.
        let side = pack.tile_rect(pack.face("minecraft:grass_block").slot(false).unwrap());
        for quad in mesh.vertices.chunks(4) {
            if (quad[0].uv.x - side.min.x).abs() > 1e-4 || (quad[0].uv.y - side.min.y).abs() > 1e-4
            {
                continue;
            }
            let top = quad
                .iter()
                .min_by(|a, b| a.pos.y.partial_cmp(&b.pos.y).unwrap())
                .unwrap();
            let bottom = quad
                .iter()
                .max_by(|a, b| a.pos.y.partial_cmp(&b.pos.y).unwrap())
                .unwrap();
            if (top.pos.y - bottom.pos.y).abs() <= 1.0 {
                continue; // edge-on: cannot tell up from down
            }
            vertical += 1;
            assert!(
                (top.uv.y - side.min.y).abs() < 1e-4 && (bottom.uv.y - side.max.y).abs() < 1e-4,
                "the tile's top edge must map to the top of the wall"
            );
        }
        assert!(vertical > 0, "expected at least one textured vertical wall");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn flat_world_projects_to_visible_quads() {
        let w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        let mut quads = build_quads(&w, &test_cam(), view_rect());
        assert!(!quads.is_empty(), "expected a non-empty terrain mesh");
        assert!(quads.iter().all(|q| q.depth > 0.0));
        // A flat 64x48 world keeps one cell per block: one top quad each, no walls or water.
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
        let quads = build_quads(&w, &test_cam(), view_rect());
        // 1024 blocks / 256 samples = 4-block cells -> 256x256 ground quads, plus water.
        assert!(quads.len() > 256 * 256);
        assert!(quads.len() <= 2 * 256 * 256);
    }

    #[test]
    fn flat_cells_emit_only_a_top_face() {
        // Equal neighbours mean the side walls are hidden: a flat world is exactly one quad per
        // cell, so hidden-face culling costs nothing on flat terrain.
        let w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        let quads = build_quads(&w, &test_cam(), view_rect());
        assert_eq!(quads.len(), 64 * 48);
    }

    #[test]
    fn raised_block_shows_only_the_sides_facing_the_camera() {
        let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        let i = w.index(10, 10);
        w.heights[i] = 74.0;
        let quads = build_quads(&w, &test_cam(), view_rect());
        // Four exposed walls, but the default camera sees just the +x and -z pair.
        assert_eq!(quads.len(), 64 * 48 + 2);

        // Turning the camera around reveals the opposite pair and still hides the near ones.
        let mut cam = test_cam();
        cam.yaw += std::f32::consts::PI;
        let quads = build_quads(&w, &cam, view_rect());
        assert_eq!(quads.len(), 64 * 48 + 2);
    }

    #[test]
    fn painted_trees_draw_a_trunk_and_a_canopy() {
        let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        let i = w.index(20, 20);
        w.tree[i] = 1; // oak
        let quads = build_quads(&w, &test_cam(), view_rect());
        // Trunk: two visible sides. Lower canopy: two sides and a top. Upper canopy: two sides
        // and a top. (Faces turned away from the camera are culled.)
        assert_eq!(quads.len(), 64 * 48 + 8);
    }

    /// A one-block model in the given kind (`tree` or `structure`).
    fn block_model(key: &str, kind: &str) -> world::SchematicEntry {
        world::SchematicEntry {
            def: merna_core::meta::SchematicDef {
                key: key.into(),
                file: format!("schematics/{key}.schem"),
                kind: kind.into(),
            },
            bp: Blueprint {
                name: key.into(),
                size: [1, 1, 1],
                palette: vec![merna_core::palette::parse_block("minecraft:oak_planks").unwrap()],
                blocks: vec![schem::SchemBlock {
                    x: 0,
                    y: 0,
                    z: 0,
                    block: 0,
                }],
            },
        }
    }

    #[test]
    fn structures_and_schematic_trees_render_as_voxels() {
        // A stamped structure: one cube resting on the surface at (10, 10).
        let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        w.schematics.push(block_model("hut", "structure"));
        w.structures.push(merna_core::meta::StructureDef {
            key: "hut".into(),
            x: 10,
            z: 10,
            offset: 0,
        });
        let quads = build_quads(&w, &test_cam(), view_rect());
        // Top plus the two sides facing the default camera; the back sides are culled.
        assert_eq!(quads.len(), 64 * 48 + 3);

        // A painted schematic tree (`5 + 0`) stamps the same model on its column.
        let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        w.schematics.push(block_model("pine", "tree"));
        let i = w.index(20, 20);
        w.tree[i] = 5;
        let quads = build_quads(&w, &test_cam(), view_rect());
        assert_eq!(quads.len(), 64 * 48 + 3);

        // The same code pointing at a structure model is ignored: only `kind = "tree"` models
        // are painted from `trees.png`.
        let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        w.schematics.push(block_model("hut", "structure"));
        let i = w.index(20, 20);
        w.tree[i] = 5;
        let quads = build_quads(&w, &test_cam(), view_rect());
        assert_eq!(quads.len(), 64 * 48);
    }

    #[test]
    fn hidden_voxel_faces_are_culled() {
        // A 1x2x1 column has 6 + 4 = 10 faces, minus the shared pair, and only the faces turned
        // towards the camera survive: top, +x, -z on the upper block and +x, -z on the lower.
        let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        w.schematics.push(world::SchematicEntry {
            def: merna_core::meta::SchematicDef {
                key: "post".into(),
                file: "schematics/post.schem".into(),
                kind: "structure".into(),
            },
            bp: Blueprint {
                name: "post".into(),
                size: [1, 2, 1],
                palette: vec![merna_core::palette::parse_block("minecraft:oak_log").unwrap()],
                blocks: vec![
                    schem::SchemBlock {
                        x: 0,
                        y: 0,
                        z: 0,
                        block: 0,
                    },
                    schem::SchemBlock {
                        x: 0,
                        y: 1,
                        z: 0,
                        block: 0,
                    },
                ],
            },
        });
        w.structures.push(merna_core::meta::StructureDef {
            key: "post".into(),
            x: 10,
            z: 10,
            offset: 0,
        });
        let quads = build_quads(&w, &test_cam(), view_rect());
        assert_eq!(quads.len(), 64 * 48 + 5);
    }

    #[test]
    fn camera_reset_restores_defaults() {
        let mut cam = Camera3d::default();
        cam.yaw = 2.0;
        cam.dist = 4.0;
        cam.pan(30.0, 12.0, 600.0);
        cam.reset();
        assert_eq!(cam.yaw, Camera3d::default().yaw);
        assert_eq!(cam.pitch, Camera3d::default().pitch);
        assert_eq!(cam.dist, Camera3d::default().dist);
        assert_eq!(cam.target.x, 0.0);
        assert_eq!(cam.target.y, 0.0);
        assert_eq!(cam.target.z, 0.0);
    }

    #[test]
    fn panning_slides_the_target() {
        let mut cam = Camera3d::default();
        let before = cam.target;
        cam.pan(40.0, 0.0, 600.0);
        assert!(
            (cam.target.x - before.x).abs() + (cam.target.z - before.z).abs() > 1e-4,
            "a horizontal drag must move the target"
        );
        // Panning moves the eye with the target, so the model appears to follow the pointer.
        let eye = Basis::new(&cam).eye;
        assert!((eye.x - cam.target.x).abs() + (eye.z - cam.target.z).abs() > 0.0);
    }

    #[test]
    fn auto_height_scale_exaggerates_flat_maps_only() {
        // A flat 512-block map stays at true 1:1:1 proportions.
        let mut w = WorldMap::new_flat("t", "Test", 512, 512, 64, 0, 0);
        assert_eq!(auto_height_scale(&w), 1.0);

        // 44 blocks of relief across 512 blocks looks like a slab at true scale: auto lifts it.
        for (i, h) in w.heights.iter_mut().enumerate() {
            *h = 64.0 + (i % 45) as f32;
        }
        let auto = auto_height_scale(&w);
        assert!(auto > 2.0 && auto <= MAX_HEIGHT_SCALE, "{auto}");
        assert!((auto - 512.0 * AUTO_RELIEF_FRACTION / 44.0).abs() < 0.05);

        // Tall relief on a small map is already readable and stays 1:1:1.
        let mut tall = WorldMap::new_flat("t", "Test", 128, 128, 64, 0, 0);
        for (i, h) in tall.heights.iter_mut().enumerate() {
            *h = if i % 2 == 0 { 56.0 } else { 240.0 };
        }
        assert_eq!(auto_height_scale(&tall), 1.0);

        // A manual scale wins; auto is used only for the sentinel or an invalid value.
        assert_eq!(resolve_height_scale(&w, 1.0), 1.0);
        assert_eq!(resolve_height_scale(&w, 3.5), 3.5);
        assert_eq!(resolve_height_scale(&w, HEIGHT_SCALE_AUTO), auto);
        assert_eq!(resolve_height_scale(&w, f32::NAN), auto);
        assert_eq!(resolve_height_scale(&w, 99.0), MAX_HEIGHT_SCALE);
    }

    #[test]
    fn trees_behind_a_pillar_sort_behind_it_with_textures_on() {
        // Textured terrain and flat-coloured trees must share one depth-sorted mesh: drawing the
        // flat quads as a second pass paints every tree on top of the terrain, even behind a
        // raised chunk. Camera looks along +z so the pillar hides the tree painted behind it.
        let mut w = WorldMap::new_flat("t", "Test", 64, 64, 64, merna_core::terrain::MAT_GRASS, 0);
        for z in 24..40 {
            for x in 24..40 {
                w.heights[z * 64 + x] = 140.0;
            }
        }
        w.tree[52 * 64 + 32] = 1; // an oak on the ground behind the pillar

        let dir = std::env::temp_dir().join(format!("merna_occl_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let block = dir.join("assets/minecraft/textures/block");
        std::fs::create_dir_all(&block).unwrap();
        for name in ["grass_block_side", "grass_block_top", "dirt"] {
            std::fs::write(
                block.join(format!("{name}.png")),
                solid_png([120, 160, 90, 255]),
            )
            .unwrap();
        }
        let pack = crate::textures::load_pack(&dir).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let cam = Camera3d {
            yaw: -std::f32::consts::FRAC_PI_2,
            dist: 4.0,
            ..Camera3d::default()
        };
        let opts = RenderOpts {
            textured: true,
            lighting: true,
            height_scale: 1.0,
        };
        let mut quads = build_quads_pack_ext(&w, &cam, view_rect(), Some(&pack), None, opts);
        let mesh = build_draw_mesh(
            &mut quads,
            opts,
            Some(egui::TextureId::User(1)),
            Some(&pack),
        )
        .expect("a textured viewport builds an atlas mesh");

        let white = pack.white_rect();
        let quads: Vec<&[Vertex]> = mesh.vertices.chunks(4).collect();
        assert!(quads.iter().all(|q| q.len() == 4));
        let is_flat = |q: &[Vertex]| {
            (q[0].uv - white.left_top()).length() < 1e-6
                && (q[2].uv - white.right_bottom()).length() < 1e-6
        };
        let bbox = |q: &[Vertex]| {
            let (mut lo, mut hi) = (Pos2::new(f32::MAX, f32::MAX), Pos2::new(f32::MIN, f32::MIN));
            for v in q {
                lo.x = lo.x.min(v.pos.x);
                lo.y = lo.y.min(v.pos.y);
                hi.x = hi.x.max(v.pos.x);
                hi.y = hi.y.max(v.pos.y);
            }
            (lo, hi)
        };
        let tree: Vec<usize> = (0..quads.len()).filter(|&i| is_flat(quads[i])).collect();
        assert!(
            !tree.is_empty(),
            "the painted tree emits flat-coloured quads"
        );
        // Every tree face samples the reserved white tile instead of a separate texture.
        assert!(tree.len() >= 6, "trunk and canopy faces: {}", tree.len());

        // The tree's screen centre is covered by the pillar's front wall, which must be drawn
        // later (closer) so it hides the tree.
        let t = tree[0];
        let (lo, hi) = bbox(quads[t]);
        let centre = Pos2::new((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5);
        let covered_later = (t + 1..quads.len()).any(|i| {
            !is_flat(quads[i]) && {
                let (l, h) = bbox(quads[i]);
                centre.x >= l.x && centre.x <= h.x && centre.y >= l.y && centre.y <= h.y
            }
        });
        assert!(
            covered_later,
            "a textured wall closer to the camera must be drawn after the tree behind it"
        );
    }
}
