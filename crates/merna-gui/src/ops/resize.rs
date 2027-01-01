use crate::world::WorldMap;

pub const MAX_SIDE: u32 = 16_384;
pub const MAX_CELLS: u64 = 64_000_000;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FillMode {
    Clamp,
    Constant,
    Tile,
}

impl FillMode {
    pub const ALL: [FillMode; 3] = [FillMode::Clamp, FillMode::Constant, FillMode::Tile];

    pub fn label(self) -> &'static str {
        match self {
            FillMode::Clamp => "Stretch edge",
            FillMode::Constant => "Fill height",
            FillMode::Tile => "Tile map",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ResizeSpec {
    pub width: u32,
    pub height: u32,
    pub offset_x: i32,
    pub offset_z: i32,
    pub fill: FillMode,
    pub fill_height: i32,
    pub fill_material: u8,
    pub fill_biome: u8,
}

impl ResizeSpec {
    pub fn crop(w: &WorldMap, width: u32, height: u32) -> ResizeSpec {
        let ox = (w.width as i64 - width as i64).div_euclid(2) as i32;
        let oz = (w.height as i64 - height as i64).div_euclid(2) as i32;
        ResizeSpec {
            width,
            height,
            offset_x: -ox,
            offset_z: -oz,
            fill: FillMode::Clamp,
            fill_height: 64,
            fill_material: 0,
            fill_biome: 0,
        }
    }
}

pub fn validate_size(width: u32, height: u32) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("The map must be at least 1 x 1 blocks.".into());
    }
    if width > MAX_SIDE || height > MAX_SIDE {
        return Err(format!(
            "The map can be at most {MAX_SIDE} blocks on a side."
        ));
    }
    let cells = width as u64 * height as u64;
    if cells > MAX_CELLS {
        return Err(format!(
            "{} x {} is {:.1}M blocks; the editor holds up to {:.0}M.",
            width,
            height,
            cells as f64 / 1e6,
            MAX_CELLS as f64 / 1e6
        ));
    }
    Ok(())
}

pub fn validate_resize(spec: &ResizeSpec) -> Result<(), String> {
    validate_size(spec.width, spec.height)?;
    if spec.offset_x.unsigned_abs() as u64 > spec.width as u64 + MAX_SIDE as u64
        || spec.offset_z.unsigned_abs() as u64 > spec.height as u64 + MAX_SIDE as u64
    {
        return Err("The offset is too large for the requested size.".into());
    }
    Ok(())
}

pub fn resize(w: &WorldMap, spec: &ResizeSpec) -> Result<WorldMap, String> {
    validate_resize(spec)?;
    let ow = w.width as i32;
    let oh = w.height as i32;
    let nw = spec.width as i32;
    let nh = spec.height as i32;
    let (ox, oz) = (spec.offset_x, spec.offset_z);
    let (nwu, nhu) = (spec.width as usize, spec.height as usize);
    let n = nwu * nhu;
    let max_b = w.biomes.len().saturating_sub(1) as u8;
    let fill_b = if w.biomes.is_empty() {
        0
    } else {
        spec.fill_biome.min(max_b)
    };
    let fill_h = spec.fill_height.clamp(w.min_y(), w.max_y()) as f32;
    let fill_m = spec
        .fill_material
        .min(w.terrain.len().saturating_sub(1).min(9) as u8);

    let mut out = WorldMap {
        id: w.id.clone(),
        title: w.title.clone(),
        width: spec.width,
        height: spec.height,
        hoff: w.hoff,
        terrain: w.terrain.clone(),
        biomes: w.biomes.clone(),
        heights: vec![fill_h; n],
        water: vec![fill_h - 1.0; n],
        mat: vec![fill_m; n],
        biome: vec![fill_b; n],
        tree: vec![0; n],
        tree_style: w.tree_style,
        tree_presets: w.tree_presets.clone(),
        schematics: w.schematics.clone(),
        structures: w.structures.clone(),
        features: w.features.clone(),
        textures: w.textures.clone(),
        caves: w.caves.clone(),
        layers: None,
        source_dir: None,
    };

    for nz in 0..nh {
        for nx in 0..nw {
            let dst = nz as usize * nwu + nx as usize;
            let ix = nx - ox;
            let iz = nz - oz;
            let in_old = (0..ow).contains(&ix) && (0..oh).contains(&iz);
            let (sx, sz) = if in_old {
                (ix as usize, iz as usize)
            } else {
                match spec.fill {
                    FillMode::Clamp => (ix.clamp(0, ow - 1) as usize, iz.clamp(0, oh - 1) as usize),
                    FillMode::Tile => (ix.rem_euclid(ow) as usize, iz.rem_euclid(oh) as usize),
                    FillMode::Constant => continue,
                }
            };
            let s = sz * ow as usize + sx;
            out.heights[dst] = w.heights[s];
            out.water[dst] = w.water[s];
            out.mat[dst] = w.mat[s];
            out.biome[dst] = w.biome[s].min(max_b);
            out.tree[dst] = w.tree.get(s).copied().unwrap_or(0);
        }
    }

    for p in &mut out.structures {
        p.x = p.x.saturating_add(ox).clamp(0, nw - 1);
        p.z = p.z.saturating_add(oz).clamp(0, nh - 1);
    }
    // Keep the layer stack aligned with the new canvas.
    if let Some(stack) = w.layers.as_deref().cloned() {
        let mut stack = stack;
        stack.resize_all(w.width, w.height, spec.width, spec.height, ox, oz);
        out.layers = Some(Box::new(stack));
    }
    out.source_dir = w.source_dir.clone();
    Ok(out)
}
