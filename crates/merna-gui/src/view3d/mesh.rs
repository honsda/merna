use super::build::{mesh_from, quads_to_mesh};
use super::*;
use crate::editor::Editor;
use crate::world;
use eframe::egui::{self, Color32, Pos2, Rect, Shape};
use egui::epaint::Mesh;
use merna_core::schem::{self, Blueprint};
use std::collections::HashMap;

pub(crate) struct Quad {
    pub(crate) depth: f32,
    pub(crate) pts: [Pos2; 4],
    pub(crate) color: Color32,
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

pub(crate) struct View3dCache {
    pub(super) key: u64,
    pub(super) origin: egui::Pos2,
    pub(super) mesh: std::sync::Arc<Mesh>,
}

pub(super) fn push_face_uv(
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
pub(super) fn push_face(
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

pub(super) type Voxels = HashMap<(i32, i32, i32), [f32; 3]>;

pub(super) fn stamp(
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

pub(super) fn push_voxels(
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

pub(crate) struct QuadExtras<'a> {
    pub vox: &'a HashMap<(i32, i32, i32), [f32; 3]>,
    pub tint: Option<&'a [Option<[f32; 3]>]>,
    pub center_y: Option<f32>,
}

pub(super) fn build_draw_mesh(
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

pub(super) fn quads_mesh(
    quads: &mut Vec<Quad>,
    opts: RenderOpts,
    atlas: Option<egui::TextureId>,
    pack: Option<&crate::textures::TexturePack>,
) -> Mesh {
    match build_draw_mesh(quads, opts, atlas, pack) {
        Some(mesh) => mesh,
        None => quads_to_mesh(quads),
    }
}

pub(super) fn draw_quads(
    painter: &egui::Painter,
    quads: &mut Vec<Quad>,
    opts: RenderOpts,
    atlas: Option<egui::TextureId>,
    pack: Option<&crate::textures::TexturePack>,
) {
    if quads.is_empty() {
        return;
    }
    painter.add(Shape::mesh(quads_mesh(quads, opts, atlas, pack)));
}

pub(super) fn view3d_cache_key(
    ed: &Editor,
    rect: Rect,
    opts: RenderOpts,
    atlas: Option<egui::TextureId>,
    feature_key: u64,
) -> u64 {
    fn mix(h: &mut u64, v: u64) {
        *h ^= v;
        *h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    mix(&mut h, ed.content_rev);
    mix(&mut h, ed.cam3d.yaw.to_bits() as u64);
    mix(&mut h, ed.cam3d.pitch.to_bits() as u64);
    mix(&mut h, ed.cam3d.dist.to_bits() as u64);
    mix(&mut h, ed.cam3d.target.x.to_bits() as u64);
    mix(&mut h, ed.cam3d.target.y.to_bits() as u64);
    mix(&mut h, ed.cam3d.target.z.to_bits() as u64);
    mix(&mut h, rect.width().to_bits() as u64);
    mix(&mut h, rect.height().to_bits() as u64);
    mix(&mut h, opts.textured as u64);
    mix(&mut h, opts.lighting as u64);
    mix(&mut h, ed.pack_gen);
    match atlas {
        Some(egui::TextureId::User(n)) => mix(&mut h, n),
        _ => mix(&mut h, u64::MAX),
    }
    // Rebuild when the feature voxels finish (re)building, even without a content change.
    mix(
        &mut h,
        ed.feature_cache.as_ref().map_or(u64::MAX, |(k, _)| *k),
    );
    mix(&mut h, feature_key);
    h
}
