use super::*;

pub fn material_color(mat: u8, y: i32) -> [f32; 3] {
    match mat {
        0 => [0.42, 0.63, 0.27], // grass
        1 => [0.46, 0.33, 0.19], // podzol
        2 => [0.50, 0.50, 0.50], // stone
        3 => [0.82, 0.78, 0.62], // sand
        4 => [0.93, 0.96, 1.00], // deep snow
        5 => [0.53, 0.49, 0.49], // gravel
        6 => [0.24, 0.20, 0.18], // mud
        7 => [0.82, 0.75, 0.52], // desert
        8 => {
            // Mesa strata: band the terracotta colours by height, like the layered terrain.
            const MESA: [[f32; 3]; 6] = [
                [0.74, 0.40, 0.13], // red sand
                [0.60, 0.37, 0.26], // terracotta
                [0.82, 0.70, 0.63], // white terracotta
                [0.73, 0.52, 0.14], // yellow terracotta
                [0.63, 0.33, 0.15], // orange terracotta
                [0.30, 0.20, 0.14], // brown terracotta
            ];
            MESA[y.div_euclid(4).rem_euclid(6) as usize]
        }
        9 => [0.74, 0.40, 0.13], // red sand
        _ => [0.50, 0.50, 0.50],
    }
}

pub fn block_color(name: &str) -> [f32; 3] {
    let base = name
        .split('[')
        .next()
        .unwrap_or(name)
        .trim()
        .trim_start_matches("minecraft:");
    let n = base.to_ascii_lowercase();
    let n = n.as_str();
    if n.ends_with("_log") || n.ends_with("_wood") || n.ends_with("_stem") || n == "log" {
        let t = if n.starts_with("birch") {
            [0.78, 0.74, 0.62]
        } else if n.starts_with("spruce") || n.starts_with("dark_oak") {
            [0.30, 0.22, 0.15]
        } else if n.starts_with("jungle") {
            [0.45, 0.33, 0.20]
        } else if n.starts_with("acacia") {
            [0.55, 0.38, 0.22]
        } else {
            [0.44, 0.33, 0.20]
        };
        t
    } else if n.ends_with("_leaves") || n.ends_with("_wart_block") {
        if n.starts_with("birch") {
            [0.55, 0.68, 0.40]
        } else if n.starts_with("spruce") || n.starts_with("dark_oak") {
            [0.18, 0.36, 0.24]
        } else if n.starts_with("jungle") {
            [0.24, 0.55, 0.22]
        } else if n.starts_with("acacia") {
            [0.42, 0.55, 0.24]
        } else {
            [0.30, 0.55, 0.26]
        }
    } else if n.ends_with("_planks")
        || n.ends_with("_stairs")
        || n.ends_with("_slab")
        || n.ends_with("_fence")
        || n == "planks"
    {
        if n.starts_with("birch") {
            [0.78, 0.72, 0.55]
        } else if n.starts_with("spruce") || n.starts_with("dark_oak") {
            [0.40, 0.28, 0.16]
        } else {
            [0.62, 0.47, 0.28]
        }
    } else if n.contains("cobble") || n == "stone" || n.ends_with("stone") || n == "andesite" {
        [0.52, 0.52, 0.53]
    } else if n.contains("stone_brick") || n.contains("brick") || n == "bricks" {
        [0.58, 0.40, 0.35]
    } else if n.contains("sand") {
        [0.83, 0.78, 0.60]
    } else if n.contains("terracotta") {
        [0.66, 0.42, 0.30]
    } else if n.contains("water") || n.contains("ice") {
        [0.32, 0.52, 0.82]
    } else if n.contains("glass") {
        [0.70, 0.82, 0.88]
    } else if n.contains("snow") {
        [0.94, 0.96, 0.98]
    } else if n.contains("gold") {
        [0.92, 0.76, 0.26]
    } else if n.contains("iron") || n.contains("copper") {
        [0.74, 0.72, 0.68]
    } else if n.contains("grass") || n.contains("moss") {
        [0.42, 0.63, 0.27]
    } else if n.contains("dirt") || n.contains("podzol") || n.contains("mud") {
        [0.44, 0.32, 0.20]
    } else if n.contains("white_") {
        [0.92, 0.92, 0.92]
    } else if n.contains("black_") {
        [0.12, 0.12, 0.13]
    } else if n.contains("red_") {
        [0.64, 0.22, 0.20]
    } else if n.contains("blue_") {
        [0.22, 0.32, 0.66]
    } else if n.contains("green_") {
        [0.34, 0.52, 0.24]
    } else if n.contains("yellow_") {
        [0.86, 0.78, 0.30]
    } else {
        [0.55, 0.55, 0.57]
    }
}

pub struct Preview {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

pub fn render_preview_region(
    w: &WorldMap,
    x0: u32,
    z0: u32,
    x1: u32,
    z1: u32,
    stride: u32,
) -> Preview {
    let width = w.width.max(1) as usize;
    let height = w.height.max(1) as usize;
    let stride = stride.max(1) as usize;
    let x0 = (x0 as usize).min(width);
    let z0 = (z0 as usize).min(height);
    let x1 = (x1 as usize).clamp(x0, width);
    let z1 = (z1 as usize).clamp(z0, height);
    if x1 <= x0 || z1 <= z0 {
        return Preview {
            width: 0,
            height: 0,
            pixels: Vec::new(),
        };
    }
    let pw = (x1 - x0).div_ceil(stride);
    let ph = (z1 - z0).div_ceil(stride);
    let mut pixels = vec![0u8; pw * ph * 4];
    let tints: Vec<[f32; 3]> = w.biomes.iter().map(|b| b.grass_rgb()).collect();
    let fallback = [0.50, 0.60, 0.40];
    let sx = stride as f32;

    for pz in 0..ph {
        let z = (z0 + pz * stride + stride / 2).min(z1 - 1).min(height - 1);
        let zl = z.saturating_sub(stride);
        let zr = (z + stride).min(height - 1);
        for px in 0..pw {
            let x = (x0 + px * stride + stride / 2).min(x1 - 1).min(width - 1);
            let xl = x.saturating_sub(stride);
            let xr = (x + stride).min(width - 1);
            let i = z * width + x;
            let h = w.heights[i];
            let wl = w.water[i];
            let rgb = if wl > h {
                let depth = ((wl - h) / 24.0).clamp(0.0, 1.0);
                let shallow = [0.36, 0.60, 0.92];
                let deep = [0.05, 0.13, 0.34];
                [
                    shallow[0] + (deep[0] - shallow[0]) * depth,
                    shallow[1] + (deep[1] - shallow[1]) * depth,
                    shallow[2] + (deep[2] - shallow[2]) * depth,
                ]
            } else {
                let base = material_color(w.mat[i], h.round() as i32);
                let tint = if tints.is_empty() {
                    fallback
                } else {
                    tints[(w.biome[i] as usize).min(tints.len() - 1)]
                };
                [
                    base[0] * 0.62 + tint[0] * 0.38,
                    base[1] * 0.62 + tint[1] * 0.38,
                    base[2] * 0.62 + tint[2] * 0.38,
                ]
            };
            let rgb = if let Some(code) = w.tree.get(i).copied().filter(|&c| c != 0) {
                let c = w
                    .tree_presets
                    .iter()
                    .find(|p| p.code == code)
                    .map(|p| {
                        [
                            p.color[0] as f32 / 255.0,
                            p.color[1] as f32 / 255.0,
                            p.color[2] as f32 / 255.0,
                        ]
                    })
                    .unwrap_or([0.20, 0.46, 0.18]);
                [
                    rgb[0] * 0.45 + c[0] * 0.55,
                    rgb[1] * 0.45 + c[1] * 0.55,
                    rgb[2] * 0.45 + c[2] * 0.55,
                ]
            } else {
                rgb
            };
            let hx = (w.heights[z * width + xr] - w.heights[z * width + xl]) / (2.0 * sx);
            let hz = (w.heights[zr * width + x] - w.heights[zl * width + x]) / (2.0 * sx);
            let shade = (0.96 - hx * 0.55 - hz * 0.55).clamp(0.45, 1.30);
            let o = (pz * pw + px) * 4;
            let (r, g, b) = (
                rgb[0] * shade * 255.0,
                rgb[1] * shade * 255.0,
                rgb[2] * shade * 255.0,
            );
            pixels[o] = r.clamp(0.0, 255.0) as u8;
            pixels[o + 1] = g.clamp(0.0, 255.0) as u8;
            pixels[o + 2] = b.clamp(0.0, 255.0) as u8;
            pixels[o + 3] = 255;
        }
    }

    Preview {
        width: pw,
        height: ph,
        pixels,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub fn render_preview(w: &WorldMap, max_side: u32) -> Preview {
    let width = w.width.max(1);
    let height = w.height.max(1);
    let max_side = max_side.max(16);
    let stride = width.max(height).div_ceil(max_side).max(1);
    render_preview_region(w, 0, 0, w.width, w.height, stride)
}
