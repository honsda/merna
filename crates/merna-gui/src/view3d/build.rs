use super::math::{lod_step, tile_bounds, world_relief, Frustum, Tile};
use super::mesh::{push_face, push_face_uv, push_voxels, stamp, Voxels};
use super::*;
use crate::world::{self, WorldMap};
use eframe::egui::{self, Color32, Rect};
use egui::epaint::{Mesh, Vertex, WHITE_UV};
use std::collections::HashMap;

#[cfg(test)]
pub(super) fn build_quads(w: &WorldMap, cam: &Camera3d, rect: Rect) -> Vec<Quad> {
    build_quads_pack_ext(w, cam, rect, None, None, RenderOpts::default())
}

pub(super) fn build_quads_pack_ext(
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
    let (g_low, g_high) = world_relief(w);
    if g_low == f32::MAX {
        return Vec::new();
    }
    let cy = extras
        .and_then(|e| e.center_y)
        .unwrap_or((g_low + g_high) * 0.5);
    let nrm = |x: f32, y: f32, z: f32| V3::new((x - cx) * inv, (y - cy) * inv, (z - cz) * inv);
    let ground_low = g_low.round();

    let g_y0 = (g_low - 2.0 - cy) * inv;
    let g_y1 = (g_high + 2.0 + TILE_DECO_MARGIN - cy) * inv;
    let g_cy = (g_y0 + g_y1) * 0.5;
    let g_hy = (g_y1 - g_y0) * 0.5;
    let frustum = Frustum::new(&basis, rect);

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
                let Some((lo, hi)) = tile_bounds(w, bx0, bx1, bz0, bz1, step) else {
                    continue;
                };
                let y0n = (lo - cy) * inv;
                let y1n = (hi - cy) * inv;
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

        'trees: for jj in 0..th {
            let (z0, _) = cell_z(jj);
            for ii in 0..tw {
                let (x0, _) = cell_x(ii);
                let k = jj * tw + ii;
                let code = tree_code[k];
                if code <= 4 {
                    continue;
                }
                if quads.len() >= MAX_QUADS || vox.len() >= MAX_DECO_BLOCKS {
                    break 'trees;
                }
                if let Some(model) = w
                    .schematics
                    .get((code - 5) as usize)
                    .filter(|e| e.is_tree())
                {
                    let surface = top[k].max(if wet[k].is_finite() { wet[k] } else { top[k] });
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
pub(super) fn quads_to_mesh(quads: &mut [Quad]) -> Mesh {
    mesh_from(quads, egui::TextureId::default())
}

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
