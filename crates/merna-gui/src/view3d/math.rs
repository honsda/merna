use super::*;
use crate::world::WorldMap;
use eframe::egui::{Color32, Pos2, Rect};

#[derive(Clone, Copy)]
pub struct Camera3d {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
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
    pub fn reset(&mut self) {
        *self = Camera3d::default();
    }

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

pub(super) struct Tile {
    pub(super) x0: usize,
    pub(super) x1: usize,
    pub(super) z0: usize,
    pub(super) z1: usize,
    pub(super) step: usize,
}

pub(super) struct Frustum {
    eye: V3,
    planes: [(V3, f32); 5],
}

impl Frustum {
    pub(super) fn new(basis: &Basis, rect: Rect) -> Frustum {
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

    pub(super) fn culls(&self, cx: f32, cy: f32, cz: f32, hx: f32, hy: f32, hz: f32) -> bool {
        let d = V3::new(cx - self.eye.x, cy - self.eye.y, cz - self.eye.z);
        self.planes.iter().any(|&(n, offset)| {
            let radius = n.x.abs() * hx + n.y.abs() * hy + n.z.abs() * hz;
            d.dot(n) + radius < offset
        })
    }
}

pub(super) fn lod_step(z_near: f32, px_scale: f32, lod_px: f32) -> usize {
    let raw = (px_scale * z_near.max(NEAR_Z) * lod_px).ceil();
    if !raw.is_finite() || raw <= 1.0 {
        1
    } else {
        raw.min(1_000_000.0) as usize
    }
}

pub(super) fn tile_bounds(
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

pub(crate) struct Basis {
    pub(crate) eye: V3,
    pub(super) f: V3,
    pub(super) r: V3,
    pub(super) u: V3,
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

    pub(crate) fn right(&self) -> V3 {
        self.r
    }

    pub(crate) fn up(&self) -> V3 {
        self.u
    }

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

pub(crate) fn shade_scale(normal: V3) -> f32 {
    let light = V3::new(0.42, 0.80, 0.32).normalized();
    (0.46 + 0.58 * normal.dot(light).abs()).clamp(0.34, 1.12)
}

pub(super) fn shade(base: [f32; 3], normal: V3) -> Color32 {
    let s = shade_scale(normal);
    let c = |v: f32| (v * s * 255.0).clamp(0.0, 255.0) as u8;
    Color32::from_rgb(c(base[0]), c(base[1]), c(base[2]))
}

#[derive(Clone, Copy, Debug)]
pub struct RenderOpts {
    pub textured: bool,
    pub lighting: bool,
}

impl Default for RenderOpts {
    fn default() -> Self {
        RenderOpts {
            textured: false,
            lighting: true,
        }
    }
}

pub(super) fn world_relief(w: &WorldMap) -> (f32, f32) {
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

impl RenderOpts {
    pub(super) fn color(self, base: [f32; 3], normal: V3) -> Color32 {
        if self.lighting {
            return shade(base, normal);
        }
        let c = |v: f32| (v * 255.0).clamp(0.0, 255.0) as u8;
        Color32::from_rgb(c(base[0]), c(base[1]), c(base[2]))
    }

    pub(super) fn tint(self, rgb: [f32; 3], alpha: u8, normal: V3) -> Color32 {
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
