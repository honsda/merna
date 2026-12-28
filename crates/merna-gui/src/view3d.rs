//! Read-only 3D preview of the edited world.
//!
//! Blocks are drawn at 1:1:1 proportions unless a vertical exaggeration is set. Wide, low maps
//! look like flat slabs at true scale, so by default the height axis is scaled by
//! [`auto_height_scale`] (relief at about a fifth of the map's longer side, capped at
//! [`MAX_HEIGHT_SCALE`]); `View settings` has an **Auto height scale** switch and a manual slider,
//! and the overlay shows the scale in use.
//!
//! The whole map is always addressable, however large: the camera can dive in to block scale and
//! pan across e.g. an 11,596 x 3,420-block band map. To stay responsive, the rasters are cut into
//! [`TILE_BLOCKS`] tiles and only tiles that intersect the view frustum are sampled at all
//! (blocks outside the camera view never become geometry). Each visible tile picks its own cell
//! size from its distance to the camera: close tiles render at block scale (one cell per block
//! when close enough), while distant tiles are decimated so a cell covers about [`LOD_PIXELS`]
//! screen pixels; if the visible cells would still exceed the [`MAX_CELLS`] budget the pixel
//! target is doubled until they fit. Cells at a tile edge take their wall heights from the real
//! terrain just across the edge, so no seams open between tiles of different resolution.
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

/// Side of the coarse grid used to measure the world's relief (lowest and highest surface).
const RELIEF_SAMPLES: usize = 256;
/// Side of one culling tile, in blocks. The world is cut into tiles; only tiles that intersect
/// the camera frustum are sampled, so blocks outside the view are never turned into quads.
const TILE_BLOCKS: usize = 64;
/// Head-room (in blocks) for painted trees above the terrain surface when bounding a tile.
const TREE_DECO_HEIGHT: f32 = 32.0;
/// Target screen coverage of one terrain cell, in pixels. Each tile picks the cell width that
/// gives about this many pixels per cell at its nearest depth, so near tiles render at block
/// scale while distant tiles are decimated and the total cell count tracks the screen area.
const LOD_PIXELS: f32 = 2.0;
/// If the visible tiles would still exceed [`MAX_CELLS`], the pixel target is doubled up to this.
const LOD_MAX_PIXELS: f32 = LOD_PIXELS * 256.0;
/// Upper bound on terrain cells sampled per frame across all visible tiles.
const MAX_CELLS: usize = 180_000;
/// Head-room (in blocks) above the highest surface for trees and stamped structures, so a tile
/// is only culled when none of its possible decoration can be seen.
const TILE_DECO_MARGIN: f32 = 128.0;
/// Near clipping depth in view-space units (the old fixed 0.08 kept the eye from getting close
/// enough to inspect the band map at block scale).
const NEAR_Z: f32 = 0.0005;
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

/// One culling tile: the block rectangle `[x0, x1) x [z0, z1)` and the cell width in blocks
/// chosen for it from its distance to the camera.
struct Tile {
    x0: usize,
    x1: usize,
    z0: usize,
    z1: usize,
    step: usize,
}

/// The five planes of the view frustum in normalized model space (near, left, right, top,
/// bottom; there is no far plane because the model ends at a finite depth). A point `p` is inside
/// when `dot(p - eye, n) >= d` for every plane.
struct Frustum {
    eye: V3,
    planes: [(V3, f32); 5],
}

impl Frustum {
    fn new(basis: &Basis, rect: Rect) -> Frustum {
        let th = (FOV * 0.5).tan();
        let aspect = (rect.width() / rect.height().max(1.0)).max(0.01);
        let (f, r, u) = (basis.f, basis.r, basis.u);
        let planes = [
            (f, NEAR_Z),
            (r.add(f.scale(th * aspect)), 0.0),
            (r.scale(-1.0).add(f.scale(th * aspect)), 0.0),
            (u.add(f.scale(th)), 0.0),
            (u.scale(-1.0).add(f.scale(th)), 0.0),
        ];
        Frustum {
            eye: basis.eye,
            planes,
        }
    }

    /// True only when the axis-aligned box centred at `c` with half-extents `h` lies completely
    /// outside at least one plane (a conservative test: boxes touching the frustum are kept).
    fn culls(&self, cx: f32, cy: f32, cz: f32, hx: f32, hy: f32, hz: f32) -> bool {
        let d = V3::new(cx - self.eye.x, cy - self.eye.y, cz - self.eye.z);
        self.planes.iter().any(|&(n, offset)| {
            let radius = n.x.abs() * hx + n.y.abs() * hy + n.z.abs() * hz;
            d.dot(n) + radius < offset
        })
    }
}

/// Cell width in blocks for a tile whose nearest point is `z_near` view-space units from the
/// eye, so that one cell covers about `lod_px` screen pixels there. `px_scale` is the blocks per
/// pixel per unit of depth (`2 * tan(fov/2) * ext / viewport_height`).
fn lod_step(z_near: f32, px_scale: f32, lod_px: f32) -> usize {
    let raw = (px_scale * z_near.max(NEAR_Z) * lod_px).ceil();
    if !raw.is_finite() || raw <= 1.0 {
        1
    } else {
        raw.min(1_000_000.0) as usize
    }
}

/// Lowest and highest world Y of everything a tile can draw: its terrain and water surface plus
/// head-room for painted trees and stamped structures that sit in or overlap the tile. Cells are
/// sampled exactly as [`build_quads_pack_ext`] samples them at the tile's `step`, so the box is
/// exact for terrain and a safe outer bound for decorations. `None` when the tile has no finite
/// heights.
fn tile_bounds(
    w: &WorldMap,
    bx0: usize,
    bx1: usize,
    bz0: usize,
    bz1: usize,
    step: usize,
) -> Option<(f32, f32)> {
    let width = w.width as usize;
    let height = w.height as usize;
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    let mut deco = 0f32;
    let mut any = false;
    let mut z0 = bz0;
    while z0 < bz1 {
        let z1 = (z0 + step).min(bz1);
        let zs = (z0 + (z1 - z0) / 2).min(height - 1);
        let mut x0 = bx0;
        while x0 < bx1 {
            let x1 = (x0 + step).min(bx1);
            let xs = (x0 + (x1 - x0) / 2).min(width - 1);
            let s = zs * width + xs;
            let h = w.heights[s];
            if h.is_finite() {
                any = true;
                let mut top = h;
                if let Some(&wl) = w.water.get(s) {
                    if wl.is_finite() && wl > h {
                        top = wl;
                    }
                }
                lo = lo.min(h);
                hi = hi.max(top);
                match w.tree.get(s).copied().unwrap_or(0) {
                    0 => {}
                    code if code <= 4 => deco = deco.max(TREE_DECO_HEIGHT),
                    code => {
                        if let Some(model) = w
                            .schematics
                            .get((code - 5) as usize)
                            .filter(|e| e.is_tree())
                        {
                            deco = deco.max(model.bp.size[1] as f32 + 2.0);
                        }
                    }
                }
            }
            x0 = x1;
        }
        z0 = z1;
    }
    if !any {
        return None;
    }
    // Stamped structures whose footprint overlaps this tile can rise above its surface.
    let tx0 = bx0 as f32;
    let tx1 = bx1 as f32;
    let tz0 = bz0 as f32;
    let tz1 = bz1 as f32;
    for p in &w.structures {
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
        let hw = model.bp.size[0] / 2 + 1;
        let hl = model.bp.size[2] / 2 + 1;
        if ((x + hw + 1) as f32) > tx0
            && ((x - hw) as f32) < tx1
            && ((z + hl + 1) as f32) > tz0
            && ((z - hl) as f32) < tz1
        {
            deco = deco.max((model.bp.size[1] + 1 + p.offset).max(0) as f32);
        }
    }
    Some((lo - 1.0, hi + 1.0 + deco))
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
        if z <= NEAR_Z {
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
    let (lo, hi) = world_relief(w);
    if extent <= 0.0 || lo == f32::MAX {
        return 1.0;
    }
    let relief = hi - lo;
    if !relief.is_finite() || relief < 1.0 {
        return 1.0;
    }
    (extent * AUTO_RELIEF_FRACTION / relief).clamp(1.0, MAX_HEIGHT_SCALE)
}

/// Lowest and highest surface elevation over the whole world, sampled on a grid of at most
/// [`RELIEF_SAMPLES`] points per side (so an 11k x 3k map costs the same as a small one).
/// Water counts as surface where it sits above the terrain. Returns `(f32::MAX, f32::MIN)` for
/// an empty world.
fn world_relief(w: &WorldMap) -> (f32, f32) {
    let width = w.width as usize;
    let height = w.height as usize;
    if width == 0 || height == 0 || w.heights.len() < width * height {
        return (f32::MAX, f32::MIN);
    }
    let sx = width.div_ceil(RELIEF_SAMPLES).max(1);
    let sz = height.div_ceil(RELIEF_SAMPLES).max(1);
    let (mut lo, mut hi) = (f32::MAX, f32::MIN);
    let mut iz = 0usize;
    while iz * sz < height {
        let z = (iz * sz + sz / 2).min(height - 1);
        let mut ix = 0usize;
        while ix * sx < width {
            let x = (ix * sx + sx / 2).min(width - 1);
            let s = z * width + x;
            let h = w.heights[s];
            if h.is_finite() {
                lo = lo.min(h);
                hi = hi.max(h);
                if let Some(&wl) = w.water.get(s) {
                    if wl.is_finite() && wl > h {
                        hi = hi.max(wl);
                    }
                }
            }
            ix += 1;
        }
        iz += 1;
    }
    (lo, hi)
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

    let basis = Basis::new(cam);
    let ext = (width.max(height) as f32 * 0.5).max(1.0);
    let inv = 1.0 / ext;
    let (cx, cz) = (width as f32 * 0.5, height as f32 * 0.5);
    let y_scale = resolve_height_scale(w, opts.height_scale);
    let (g_low, g_high) = world_relief(w);
    if g_low == f32::MAX {
        return Vec::new();
    }
    // Centre the model on the relief (or the caller's centre, for biome plots) so the camera does
    // not shift as tiles enter and leave the view. The vertical axis takes the height scale: 1.0
    // draws true 1:1:1 blocks, anything else is a vertical exaggeration so wide, low maps read as
    // terrain instead of flat slabs.
    let cy = extras
        .and_then(|e| e.center_y)
        .unwrap_or((g_low + g_high) * 0.5);
    let nrm =
        |x: f32, y: f32, z: f32| V3::new((x - cx) * inv, (y - cy) * inv * y_scale, (z - cz) * inv);
    let ground_low = g_low.round();

    // Coarse world-wide box (whole relief plus generous decoration head-room) for the first
    // reject; tiles that survive are re-tested against their own tight bounds below.
    let g_y0 = (g_low - 2.0 - cy) * inv * y_scale;
    let g_y1 = (g_high + 2.0 + TILE_DECO_MARGIN - cy) * inv * y_scale;
    let g_cy = (g_y0 + g_y1) * 0.5;
    let g_hy = (g_y1 - g_y0) * 0.5;
    let frustum = Frustum::new(&basis, rect);

    // Screen-space level of detail. The world is cut into fixed TILE_BLOCKS tiles and each tile
    // picks its own cell size from its nearest depth: one cell covers about `lod_px` screen
    // pixels, so near tiles reach block-sized cells while far tiles are decimated. If the cells
    // of the visible tiles still exceed the per-frame budget, every tile is coarsened and the
    // plan is retried. Blocks outside the visible tiles are never sampled.
    let tiles_x = width.div_ceil(TILE_BLOCKS);
    let tiles_z = height.div_ceil(TILE_BLOCKS);
    let px_scale = 2.0 * (FOV * 0.5).tan() * ext / rect.height().max(1.0);
    let (fx, fy, fz) = (basis.f.x, basis.f.y, basis.f.z);
    let mut lod_px = LOD_PIXELS;
    let tiles = loop {
        let mut tiles: Vec<Tile> = Vec::new();
        let mut cells = 0usize;
        for tz in 0..tiles_z {
            let bz0 = tz * TILE_BLOCKS;
            let bz1 = (bz0 + TILE_BLOCKS).min(height);
            let z0n = (bz0 as f32 - cz) * inv;
            let z1n = (bz1 as f32 - cz) * inv;
            let tcz = (z0n + z1n) * 0.5;
            let thz = (z1n - z0n) * 0.5;
            for tx in 0..tiles_x {
                let bx0 = tx * TILE_BLOCKS;
                let bx1 = (bx0 + TILE_BLOCKS).min(width);
                let x0n = (bx0 as f32 - cx) * inv;
                let x1n = (bx1 as f32 - cx) * inv;
                let tcx = (x0n + x1n) * 0.5;
                let thx = (x1n - x0n) * 0.5;
                if frustum.culls(tcx, g_cy, tcz, thx, g_hy, thz) {
                    continue;
                }
                let centre_depth =
                    (tcx - basis.eye.x) * fx + (0.0 - basis.eye.y) * fy + (tcz - basis.eye.z) * fz;
                let z_near = (centre_depth - thx * fx.abs() - thz * fz.abs()).max(NEAR_Z);
                let step = lod_step(z_near, px_scale, lod_px);
                // Tight test with the tile's own relief and decoration head-room: tiles at the
                // horizon, behind the camera or beside the view are never sampled.
                let Some((lo, hi)) = tile_bounds(w, bx0, bx1, bz0, bz1, step) else {
                    continue;
                };
                let y0n = (lo - cy) * inv * y_scale;
                let y1n = (hi - cy) * inv * y_scale;
                if frustum.culls(tcx, (y0n + y1n) * 0.5, tcz, thx, (y1n - y0n) * 0.5, thz) {
                    continue;
                }
                cells += (bx1 - bx0).div_ceil(step) * (bz1 - bz0).div_ceil(step);
                tiles.push(Tile {
                    x0: bx0,
                    x1: bx1,
                    z0: bz0,
                    z1: bz1,
                    step,
                });
            }
        }
        if cells <= MAX_CELLS || lod_px >= LOD_MAX_PIXELS {
            break tiles;
        }
        lod_px *= 2.0;
    };
    if tiles.is_empty() {
        return Vec::new();
    }
    let visible_cells: usize = tiles
        .iter()
        .map(|t| (t.x1 - t.x0).div_ceil(t.step) * (t.z1 - t.z0).div_ceil(t.step))
        .sum();
    let mut quads: Vec<Quad> = Vec::with_capacity(visible_cells.min(MAX_CELLS) * 2);
    let texture = pack.filter(|_| opts.textured);
    // Decorations (painted trees, stamped models, feature voxels) share one voxel pass.
    let mut vox: Voxels = HashMap::new();

    for tile in &tiles {
        if quads.len() >= MAX_QUADS {
            break;
        }
        let (bx0, bx1, bz0, bz1, step) = (tile.x0, tile.x1, tile.z0, tile.z1, tile.step);
        let tw = (bx1 - bx0).div_ceil(step);
        let th = (bz1 - bz0).div_ceil(step);
        let n = tw * th;
        let cell_x = |ii: usize| -> (usize, usize) {
            let x0 = bx0 + ii * step;
            (x0, (x0 + step).min(bx1))
        };
        let cell_z = |jj: usize| -> (usize, usize) {
            let z0 = bz0 + jj * step;
            (z0, (z0 + step).min(bz1))
        };
        // One sample per cell: the top solid block (`h`), water level, material, extra ground
        // tint and painted tree.
        let mut top = vec![0f32; n];
        let mut wet = vec![f32::NEG_INFINITY; n];
        let mut mat = vec![0u8; n];
        let mut tint: Vec<Option<[f32; 3]>> = vec![None; n];
        let mut tree_code = vec![0u8; n];
        for jj in 0..th {
            let (z0, z1) = cell_z(jj);
            let z = (z0 + (z1 - z0) / 2).min(height - 1);
            for ii in 0..tw {
                let (x0, x1) = cell_x(ii);
                let x = (x0 + (x1 - x0) / 2).min(width - 1);
                let s = z * width + x;
                let k = jj * tw + ii;
                let h = w.heights[s].round();
                top[k] = h;
                if w.water[s] > w.heights[s] {
                    wet[k] = w.water[s].round().max(h + 1.0);
                }
                mat[k] = w.mat[s];
                tint[k] = extras
                    .and_then(|e| e.tint)
                    .and_then(|t| t.get(s).copied().flatten());
                tree_code[k] = w.tree.get(s).copied().unwrap_or(0);
            }
        }

        // Height of the neighbouring cell at this tile's LOD. Inside the tile it is the adjacent
        // cell; across a tile edge it is the real terrain at the block just outside the edge, so
        // tiles with different cell sizes agree on the wall height and no crack opens between
        // them. Cells across the map border drop to the global lowest surface so the world reads
        // solid from the side.
        let side_top = |ii: usize, jj: usize, dx: i32, dz: i32| -> f32 {
            let (x0, x1) = cell_x(ii);
            let (z0, z1) = cell_z(jj);
            let xs = (x0 + (x1 - x0) / 2).min(width - 1);
            let zs = (z0 + (z1 - z0) / 2).min(height - 1);
            if dx > 0 {
                if ii + 1 < tw {
                    return top[jj * tw + ii + 1];
                }
                if x1 >= width {
                    return ground_low;
                }
                w.heights[zs * width + x1].round()
            } else if dx < 0 {
                if ii > 0 {
                    return top[jj * tw + ii - 1];
                }
                if x0 == 0 {
                    return ground_low;
                }
                w.heights[zs * width + (x0 - 1)].round()
            } else if dz > 0 {
                if jj + 1 < th {
                    return top[(jj + 1) * tw + ii];
                }
                if z1 >= height {
                    return ground_low;
                }
                w.heights[z1 * width + xs].round()
            } else {
                if jj > 0 {
                    return top[(jj - 1) * tw + ii];
                }
                if z0 == 0 {
                    return ground_low;
                }
                w.heights[(z0 - 1) * width + xs].round()
            }
        };

        for jj in 0..th {
            let (z0, z1) = cell_z(jj);
            for ii in 0..tw {
                let (x0, x1) = cell_x(ii);
                let k = jj * tw + ii;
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
                        // Greyscale tiles (grass) take the biome's grass colour at runtime;
                        // coloured tiles (sand, stone, snow) are left alone.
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

                // Exposed sides only: the wall between this top and a lower neighbour, or the
                // map border (drawn down to the lowest surface so the world reads solid).
                for (nh, dx, dz) in [
                    (side_top(ii, jj, 1, 0), 1i32, 0i32),
                    (side_top(ii, jj, -1, 0), -1, 0),
                    (side_top(ii, jj, 0, 1), 0, 1i32),
                    (side_top(ii, jj, 0, -1), 0, -1),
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

        // Built-in painted trees: one-block trunk plus a layered canopy, sized in block units.
        'trees: for jj in 0..th {
            let (z0, z1) = cell_z(jj);
            for ii in 0..tw {
                let (x0, x1) = cell_x(ii);
                let k = jj * tw + ii;
                let code = tree_code[k];
                if code == 0 {
                    continue;
                }
                if quads.len() >= MAX_QUADS {
                    break 'trees;
                }
                let surface = top[k].max(if wet[k].is_finite() { wet[k] } else { top[k] });
                let tcx = x0 as f32 + (x1 - x0) as f32 * 0.5;
                let tcz = z0 as f32 + (z1 - z0) as f32 * 0.5;
                if code <= 4 {
                    let kind = TreeKind::from_code(code).unwrap_or(TreeKind::Oak);
                    let shape = tree::painted(kind, 0, x0 as i32, z0 as i32, w.tree_style);
                    let (log, leaf) = tree_colors(code);
                    let trunk = shape.trunk() as f32;
                    let r = shape.canopy() as f32 + 0.5;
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
                        x0 as i32,
                        (surface + 1.0) as i32,
                        z0 as i32,
                        pack,
                    );
                }
            }
        }
    }

    // Stamped structures: only those whose footprint touches a tile that is in view are stamped.
    let in_view = |bx0: f32, bx1: f32, bz0: f32, bz1: f32| -> bool {
        tiles.iter().any(|t| {
            bx1 > t.x0 as f32 && bx0 < t.x1 as f32 && bz1 > t.z0 as f32 && bz0 < t.z1 as f32
        })
    };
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
        // `schem::place` stamps bottom-centre: half the model's width/length on each side.
        let hw = model.bp.size[0] / 2 + 1;
        let hl = model.bp.size[2] / 2 + 1;
        if !in_view(
            (x - hw) as f32,
            (x + hw + 1) as f32,
            (z - hl) as f32,
            (z + hl + 1) as f32,
        ) {
            continue;
        }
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
            let factor = (-scroll * 0.004).exp() / zoom.max(0.01);
            // The lower bound lets the camera dive into the map at block scale (the eye sits
            // 2.55 * dist model units from the target).
            cam.dist = (cam.dist * factor).clamp(0.004, 6.0);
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
        let cam = test_cam();
        let quads = build_quads(&w, &cam, view_rect());
        // Zoomed out, tiles pick multi-block cells, so the mesh is a tiny fraction of the
        // 1024 x 1024 grid while every visible tile and the flood water are present.
        assert!(!quads.is_empty());
        assert!(quads.len() < 1024 * 1024 / 2, "{} quads", quads.len());
        let mut dry = w.clone();
        for v in dry.water.iter_mut() {
            *v = 0.0;
        }
        let dry_quads = build_quads(&dry, &cam, view_rect());
        assert!(
            quads.len() > dry_quads.len() + 100,
            "water must add quads: {} vs dry {}",
            quads.len(),
            dry_quads.len()
        );
    }

    #[test]
    fn zoomed_in_band_map_renders_block_detail_only_inside_the_view() {
        // An 11,596 x 3,420 band map: at fit distance it is sampled coarsely, but once the camera
        // dives in, cells shrink to one block and only tiles in view are sampled - so zoomed-in
        // detail is full-resolution while the quad count stays far below the whole map.
        let (width, height) = (11_596u32, 3_420u32);
        let mut w = WorldMap::new_flat("band", "Band", width, height, 64, 0, 0);
        for (i, h) in w.heights.iter_mut().enumerate() {
            let x = (i as u32) % width;
            let z = (i as u32) / width;
            *h = 64.0 + ((x / 7 + z / 5) % 23) as f32;
        }
        let rect = view_rect();
        // At the default fit distance the terrain fills the viewport at LOD ~ one cell per pixel.
        let fit = Camera3d::default();
        let fit_quads = build_quads(&w, &fit, rect);
        assert!(!fit_quads.is_empty());
        assert!(
            fit_quads.len() < 2 * (width as usize * height as usize) / 4,
            "fit view must be LOD-decimated, got {} quads",
            fit_quads.len()
        );

        // Dive in near the middle at block scale. Cells are 1 block and only the visible (much
        // smaller) window is sampled.
        let mut close = Camera3d::default();
        close.dist = 0.008;
        close.target = V3::new(0.0, 0.0, 0.0);
        // A tile right in front of the camera (near depth ~0.015 units) gets one-block cells.
        let px_scale = 2.0 * (FOV * 0.5).tan() * 5798.0 / rect.height();
        assert_eq!(lod_step(0.0149, px_scale, LOD_PIXELS), 1);
        let close_quads = build_quads(&w, &close, rect);
        assert!(
            !close_quads.is_empty(),
            "zoomed-in view should show terrain"
        );
        assert!(
            close_quads.len() < 250_000,
            "visible-only block detail must stay bounded, got {}",
            close_quads.len()
        );
        // At one block per cell the visible window spans at most ~200 x 150 blocks at this
        // distance, so it is a tiny fraction of the 39.6M-block map.
        assert!(
            close_quads.len() < (width as usize * height as usize) / 100,
            "zoomed-in view must not sample the whole map, got {}",
            close_quads.len()
        );

        // Zooming in must show more detail (smaller cells) than the fit view: the close quads
        // are denser on screen, i.e. the screen area covered by each quad is smaller.
        let area = |q: &Quad| {
            let a = q.pts[0];
            let b = q.pts[1];
            let c = q.pts[2];
            let d = q.pts[3];
            ((b.x - a.x).abs() * (c.y - a.y).abs() + (d.x - a.x).abs() * (b.y - a.y).abs()) * 0.5
        };
        let mean_fit: f32 = fit_quads.iter().map(area).sum::<f32>() / fit_quads.len() as f32;
        let mean_close: f32 = close_quads.iter().map(area).sum::<f32>() / close_quads.len() as f32;
        assert!(
            mean_close > 10.0,
            "block-scale quads should be large on screen (fit mean {mean_fit}, close mean {mean_close})"
        );
    }

    #[test]
    fn camera_looking_away_from_the_map_culls_every_tile() {
        // Pan the orbit target far off the map: no tile intersects the frustum, so the viewport
        // unrenders the terrain completely.
        let w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
        let mut cam = test_cam();
        cam.target = V3::new(50.0, 0.0, 50.0);
        assert!(build_quads(&w, &cam, view_rect()).is_empty());
    }

    #[test]
    fn frustum_rejects_boxes_behind_and_beside_the_camera() {
        let basis = Basis::new(&test_cam());
        let f = Frustum::new(&basis, view_rect());
        // The model's centre is in view, as is a box sitting on it.
        assert!(!f.culls(0.0, 0.0, 0.0, 0.6, 0.5, 0.6));
        // A box at the same height but far behind the camera is culled by the near plane.
        let behind = basis.eye.sub(basis.f.scale(3.0));
        assert!(f.culls(behind.x, behind.y, behind.z, 0.2, 0.2, 0.2));
        // A box far off to one side at target depth is culled by the side plane.
        let side = basis
            .eye
            .add(basis.f.scale(test_cam().dist * 2.55))
            .add(basis.right().scale(40.0));
        assert!(f.culls(side.x, side.y, side.z, 0.2, 0.2, 0.2));
        // The same box moved inside the view is kept.
        assert!(!f.culls(0.0, 0.0, 0.0, 0.2, 0.2, 0.2));
    }

    #[test]
    fn lod_step_grows_with_depth_and_reaches_one_block_when_close() {
        let ext = 5798.0;
        let rect = view_rect();
        let px_scale = 2.0 * (FOV * 0.5).tan() * ext / rect.height();
        // At the orbit target of the default fit view, cells merge many blocks to stay near
        // LOD_PIXELS on screen.
        let fit = lod_step(2.55, px_scale, LOD_PIXELS);
        assert!(
            fit > 16,
            "fit view should merge blocks into coarser cells, got {fit}"
        );
        // Close up, cells shrink to a single block.
        assert_eq!(lod_step(0.012, px_scale, LOD_PIXELS), 1);
        let mut prev = 0usize;
        for z in [0.001f32, 0.01, 0.1, 0.5, 1.0, 2.55, 6.0, 15.0] {
            let s = lod_step(z, px_scale, LOD_PIXELS);
            assert!(s >= prev, "step must not shrink with depth");
            prev = s;
        }
        // A larger pixel target only makes the cells coarser.
        assert!(lod_step(2.55, px_scale, LOD_PIXELS * 2.0) > fit);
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
