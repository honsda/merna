//! Scene inspection and map preview for the GUI.
//!
//! Everything here reads the maps through `merna_core::png::RowReader`, so the preview is
//! streaming and bounded in memory no matter how large the map is: rows are sampled with a
//! stride so the preview is at most `PREVIEW_MAX` pixels on its longest side.

use merna_core::png::RowReader;
use merna_core::SceneMeta;
use std::path::Path;

pub const PREVIEW_MAX: u32 = 420;

#[derive(Debug, Clone)]
pub struct FileInfo {
    pub name: String,
    pub bytes: u64,
}

#[derive(Debug, Clone)]
pub struct BiomeRow {
    pub key: String,
    pub id: u16,
    pub name: String,
}

#[derive(Debug, Clone)]
pub struct SceneInfo {
    pub id: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub hoff: i32,
    pub hmin: i32,
    pub hmax: i32,
    pub terrain: Vec<String>,
    pub biomes: Vec<BiomeRow>,
    pub files: Vec<FileInfo>,
    pub chunks: u64,
    pub regions: u64,
}

/// Load the scene descriptor and check that the four PNGs exist and agree on their size.
pub fn load_scene(dir: &Path) -> Result<SceneInfo, String> {
    let meta = SceneMeta::load(dir).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    let mut dims: Option<(u32, u32)> = None;
    for name in ["height.png", "water.png", "materials.png", "biomes.png"] {
        let p = dir.join(name);
        let r = RowReader::open(&p).map_err(|e| e.to_string())?;
        let d = (r.width(), r.height());
        if d.0 == 0 || d.1 == 0 {
            return Err(format!("{name} is empty ({}x{})", d.0, d.1));
        }
        if let Some(prev) = dims {
            if prev != d {
                return Err(format!(
                    "{name} is {}x{} but height.png is {}x{} — all four maps must be the same size",
                    d.0, d.1, prev.0, prev.1
                ));
            }
        } else {
            dims = Some(d);
        }
        let bytes = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        files.push(FileInfo {
            name: name.to_string(),
            bytes,
        });
    }
    let (width, height) = dims.unwrap_or((meta.width, meta.height));
    Ok(SceneInfo {
        id: meta.id,
        title: meta.title,
        width,
        height,
        hoff: meta.hoff,
        hmin: meta.hmin,
        hmax: meta.hmax,
        terrain: meta.terrain,
        biomes: meta
            .biomes
            .into_iter()
            .map(|b| BiomeRow {
                key: b.key,
                id: b.id,
                name: b.name,
            })
            .collect(),
        files,
        chunks: width.div_ceil(16) as u64 * height.div_ceil(16) as u64,
        regions: width.div_ceil(512) as u64 * height.div_ceil(512) as u64,
    })
}

/// RGBA8 image, row-major.
pub struct Preview {
    pub width: usize,
    pub height: usize,
    pub pixels: Vec<u8>,
}

fn material_color(mat: u8, height: i32) -> [f32; 3] {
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
            MESA[height.div_euclid(4).rem_euclid(6) as usize]
        }
        9 => [0.74, 0.40, 0.13], // red sand
        _ => [0.50, 0.50, 0.50],
    }
}

/// Build a small shaded preview: material colours, water depth, hillshading from the heights.
pub fn build_preview(dir: &Path, hoff: i32) -> Result<Preview, String> {
    let mut rh = RowReader::open(&dir.join("height.png"))?;
    let mut rw = RowReader::open(&dir.join("water.png"))?;
    let mut rm = RowReader::open(&dir.join("materials.png"))?;
    let mut rb = RowReader::open(&dir.join("biomes.png"))?;
    let (w, h) = (rh.width(), rh.height());
    if w == 0 || h == 0 {
        return Err("empty map".into());
    }
    if rw.width() != w || rw.height() != h || rm.width() != w || rm.height() != h || rb.width() != w || rb.height() != h {
        return Err("maps are not all the same size".into());
    }

    let stride = ((w.max(h) + PREVIEW_MAX - 1) / PREVIEW_MAX).max(1);
    let pw = w.div_ceil(stride) as usize;
    let ph = h.div_ceil(stride) as usize;
    let mut pixels = vec![0u8; pw * ph * 4];

    let mut row_h = vec![0u8; w as usize];
    let mut row_w = vec![0u8; w as usize];
    let mut row_m = vec![0u8; w as usize];
    let mut row_b = vec![0u8; w as usize];

    let mut prev_h = vec![0i32; pw];
    let mut cur_h = vec![0i32; pw];
    let mut have_prev = false;
    let mut out_row = 0usize;

    for z in 0..h {
        if !rh.read_row_into(&mut row_h)? || !rw.read_row_into(&mut row_w)? {
            break;
        }
        if !rm.read_row_into(&mut row_m)? || !rb.read_row_into(&mut row_b)? {
            break;
        }
        if z % stride != 0 || out_row >= ph {
            continue;
        }
        for sx in 0..pw {
            let x = (sx as u32 * stride + stride / 2).min(w - 1) as usize;
            cur_h[sx] = row_h[x] as i32 - hoff;
        }
        if !have_prev {
            prev_h.copy_from_slice(&cur_h);
            have_prev = true;
        }
        let denom = (2 * stride) as f32;
        for sx in 0..pw {
            let x = (sx as u32 * stride + stride / 2).min(w - 1) as usize;
            let height = cur_h[sx];
            let mat = row_m[x];
            let water_level = row_w[x] as i32 - hoff;

            let hl = cur_h[sx.saturating_sub(1)];
            let hr = cur_h[(sx + 1).min(pw - 1)];
            let hx = (hr - hl) as f32 / denom;
            let hz = (height - prev_h[sx]) as f32 / stride as f32;
            let shade = (0.92 - hx * 0.42 - hz * 0.42).clamp(0.45, 1.25);

            let rgb = if water_level > height {
                let depth = ((water_level - height) as f32 / 16.0).clamp(0.0, 1.0);
                let shallow = [0.34, 0.58, 0.92];
                let deep = [0.06, 0.15, 0.38];
                [
                    shallow[0] + (deep[0] - shallow[0]) * depth,
                    shallow[1] + (deep[1] - shallow[1]) * depth,
                    shallow[2] + (deep[2] - shallow[2]) * depth,
                ]
            } else {
                material_color(mat, height)
            };

            let i = (out_row * pw + sx) * 4;
            pixels[i] = (rgb[0] * shade * 255.0).clamp(0.0, 255.0) as u8;
            pixels[i + 1] = (rgb[1] * shade * 255.0).clamp(0.0, 255.0) as u8;
            pixels[i + 2] = (rgb[2] * shade * 255.0).clamp(0.0, 255.0) as u8;
            pixels[i + 3] = 255;
        }
        prev_h.copy_from_slice(&cur_h);
        out_row += 1;
    }

    Ok(Preview {
        width: pw,
        height: ph.max(1),
        pixels,
    })
}
