use super::{validate_resize, FillMode, ResizeSpec};
use crate::world::WorldMap;

pub fn scale(w: &WorldMap, width: u32, height: u32) -> Result<WorldMap, String> {
    let spec = ResizeSpec {
        width,
        height,
        offset_x: 0,
        offset_z: 0,
        fill: FillMode::Clamp,
        fill_height: 64,
        fill_material: 0,
        fill_biome: 0,
    };
    validate_resize(&spec)?;
    let (ow, oh) = (w.width.max(1) as usize, w.height.max(1) as usize);
    let (nwu, nhu) = (width as usize, height as usize);
    let n = nwu * nhu;
    let max_b = w.biomes.len().saturating_sub(1) as u8;
    let mut out = w.clone();
    out.width = width;
    out.height = height;
    out.heights = vec![0.0; n];
    out.water = vec![0.0; n];
    out.mat = vec![0; n];
    out.biome = vec![0; n];
    out.tree = vec![0; n];
    out.source_dir = w.source_dir.clone();
    let min_y = w.min_y() as f32;
    let max_y = w.max_y() as f32;
    for nz in 0..nhu {
        for nx in 0..nwu {
            let dst = nz * nwu + nx;
            // Nearest source block, for categorical rasters.
            let sx = ((nx as f32 + 0.5) * ow as f32 / nwu as f32).floor() as usize;
            let sz = ((nz as f32 + 0.5) * oh as f32 / nhu as f32).floor() as usize;
            let (sx, sz) = (sx.min(ow - 1), sz.min(oh - 1));
            let s = sz * ow + sx;
            out.mat[dst] = w.mat[s];
            out.biome[dst] = w.biome[s].min(max_b);
            out.tree[dst] = w.tree.get(s).copied().unwrap_or(0);
            let upscale = nwu >= ow && nhu >= oh;
            let h = if upscale {
                w.heights[s]
            } else {
                let fx =
                    ((nx as f32 + 0.5) * ow as f32 / nwu as f32 - 0.5).clamp(0.0, ow as f32 - 1.0);
                let fz =
                    ((nz as f32 + 0.5) * oh as f32 / nhu as f32 - 0.5).clamp(0.0, oh as f32 - 1.0);
                let x0 = fx.floor() as usize;
                let z0 = fz.floor() as usize;
                let x1 = (x0 + 1).min(ow - 1);
                let z1 = (z0 + 1).min(oh - 1);
                let (tx, tz) = (fx - x0 as f32, fz - z0 as f32);
                let h00 = w.heights[z0 * ow + x0];
                let h10 = w.heights[z0 * ow + x1];
                let h01 = w.heights[z1 * ow + x0];
                let h11 = w.heights[z1 * ow + x1];
                let top = h00 * (1.0 - tx) + h10 * tx;
                let bot = h01 * (1.0 - tx) + h11 * tx;
                top * (1.0 - tz) + bot * tz
            };
            out.heights[dst] = h.clamp(min_y, max_y);
            // Water surface keeps the nearest source value; dry columns stay dry.
            out.water[dst] = if w.water[s] > w.heights[s] {
                w.water[s]
            } else {
                out.heights[dst]
            };
        }
    }
    // Structures move with the map (their centre follows the scaled coordinate).
    for p in &mut out.structures {
        p.x = ((p.x as f32 + 0.5) * nwu as f32 / ow as f32)
            .floor()
            .clamp(0.0, nwu as f32 - 1.0) as i32;
        p.z = ((p.z as f32 + 0.5) * nhu as f32 / oh as f32)
            .floor()
            .clamp(0.0, nhu as f32 - 1.0) as i32;
    }
    // Scaling resamples every column, so layer paint would no longer line up; drop the layers.
    out.layers = None;
    Ok(out)
}
