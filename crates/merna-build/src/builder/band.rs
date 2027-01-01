use super::*;

pub(super) fn build_band(
    scene: &SceneFile,
    inputs: &mut Inputs,
    prepared: &PreparedVectors,
    rules: &RuleSet,
    ids: &Ids,
    hoff: i32,
    r0: usize,
    r1: usize,
    halo: usize,
    writers: &mut Writers,
    stats: &mut Stats,
) -> Result<(), String> {
    let (gw, gh) = scene.grid_size();
    let w = gw as usize;
    let h = gh as usize;
    let block = scene.scene.block_m;
    let b = scene.scene.bounds;
    let wr0 = r0.saturating_sub(halo);
    let wr1 = (r1 + halo).min(h);
    let wh = wr1 - wr0;
    let n = w * wh;
    // `materials.png` stores the index into `meta.terrain`: 0..=9 for the
    // built-ins plus any palette extensions the descriptor appends.
    let mat_max = scene
        .material_names()
        .len()
        .saturating_sub(1)
        .min(u8::MAX as usize) as u8;
    let win = band_window(scene, w, wr0, wr1);
    let sea_y = scene.sea_y() as f32;

    // --- masks -------------------------------------------------------------
    let mut masks: HashMap<String, Vec<u8>> = HashMap::new();
    for layer in inputs.masks.iter_mut() {
        let rw = layer.read(win, w, wh)?;
        let target = masks
            .entry(layer.desc_name.clone())
            .or_insert_with(|| vec![0u8; n]);
        for i in 0..n {
            if rw.valid[i] == 0 {
                continue;
            }
            let v = layer.metres(rw.data[i]);
            let on = if layer.map.is_empty() {
                v != 0.0
            } else {
                layer.index_for(v) != 0
            };
            if on {
                target[i] = 1;
            }
        }
    }

    // --- heights -----------------------------------------------------------
    let (y, nodata) = assemble_height(scene, &mut inputs.height, win, w, wh, sea_y, &masks)?;

    // --- raster water surfaces --------------------------------------------
    let mut water = vec![0u8; n];
    let mut wse = vec![f32::NAN; n];
    let mut bed = vec![f32::NAN; n];
    let mut kind = vec![0u8; n];
    for layer in inputs.water.iter_mut() {
        let rw = layer.read(win, w, wh)?;
        for i in 0..n {
            if rw.valid[i] == 0 || !wse[i].is_nan() {
                continue;
            }
            let v = layer.metres(rw.data[i]);
            if v.is_finite() {
                wse[i] = scene.encode_y(v) as f32;
                water[i] = 1;
                kind[i] = 1;
            }
        }
    }

    // --- categorical layers ------------------------------------------------
    let mut mat = vec![MAT_GRASS; n];
    let mut mat_set = vec![0u8; n];
    for layer in inputs.materials.iter_mut() {
        let rw = layer.read(win, w, wh)?;
        for i in 0..n {
            if rw.valid[i] != 0 && mat_set[i] == 0 {
                mat[i] = layer.index_for(layer.metres(rw.data[i]));
                mat_set[i] = 1;
            }
        }
    }
    let mut biome = vec![rules.blanket_biome; n];
    let mut biome_set = vec![0u8; n];
    for layer in inputs.biomes.iter_mut() {
        let rw = layer.read(win, w, wh)?;
        for i in 0..n {
            if rw.valid[i] != 0 && biome_set[i] == 0 {
                biome[i] = layer.index_for(layer.metres(rw.data[i]));
                biome_set[i] = 1;
            }
        }
    }

    // --- vectors -----------------------------------------------------------
    // `terrain` is the DEM-encoded surface before any carving; the sea stage
    // and derived fields use it as the reference (i.e. the un-carved surface).
    let y_max = (256 - hoff) as f32;
    let mut terrain = y;
    for v in terrain.iter_mut() {
        if *v > y_max {
            *v = y_max;
            stats.clamped += 1;
        }
        if *v < 1.0 {
            *v = 1.0;
        }
    }
    let mut y = terrain.clone();
    let mut grid = WaterGrid::new(w, wh, wr0 as u32);
    for ch in prepared.query_channels(win) {
        hydro::stamp_channel(ch, &mut grid, scene);
    }
    for p in prepared.query_pools(win) {
        stamp_pool(p, &mut grid, scene, win, w, wh, wr0);
    }
    for m in prepared.query_masks(win) {
        stamp_mask(m, &mut masks, scene, w, wh, wr0);
    }
    // Small streams are carved as a dry bed (no water surface); every other
    // channel/pool cell fills its footprint with water.
    let mut stream_bed = vec![0u8; n];
    for i in 0..n {
        if let Some(ws) = grid.wse[i] {
            water[i] = 1;
            wse[i] = ws;
            kind[i] = grid.kind[i].max(1);
            if let Some(bd) = grid.bed[i] {
                bed[i] = bd;
                // Carve the bed: the channel/pool bowl replaces the terrain, but
                // the bed is never raised above the original ground.
                y[i] = y[i].min(bd);
            }
            if let Some(m) = grid.material[i] {
                mat[i] = m;
                mat_set[i] = 1;
            }
            if let Some(bb) = grid.biome[i] {
                biome[i] = bb;
                biome_set[i] = 1;
            }
        } else if let Some(bd) = grid.bed[i] {
            // Dry carved stream bed; only the source cell at the branch head
            // has a water surface (one block above the bed).
            stream_bed[i] = 1;
            bed[i] = bd;
            y[i] = y[i].min(bd);
            if let Some(m) = grid.material[i] {
                mat[i] = m;
                mat_set[i] = 1;
            }
            if let Some(bb) = grid.biome[i] {
                biome[i] = bb;
                biome_set[i] = 1;
            }
        }
    }

    // --- river bank shelves ------------------------------------------------
    // A dry terrace of half+bw blocks around each channel is cut flush with the
    // water surface so the river is walkable (and defaults to the river biome).
    // A dry stream bed is part of the channel and gets the river biome too, but
    // is never cut up to the water surface: it stays one block below the source.
    let mut bank = vec![0u8; n];
    for i in 0..n {
        if water[i] == 0 && stream_bed[i] != 0 {
            bank[i] = 1;
        } else if water[i] == 0 && grid.bank[i] != 0 {
            bank[i] = 1;
            y[i] = y[i].min(grid.bank_wse[i]);
        }
    }

    // --- graded river bank ramp --------------------------------------------
    // Outside the walkable shelf the valley side is graded from the river WSE
    // up to the natural terrain instead of meeting it in a vertical wall. A
    // linear base rises at `bank_slope` blocks per cell; any taller cliff adds
    // its excess spread over the `bank_ramp` width with a smoothstep, meeting
    // the untouched DEM exactly at the outer edge of the ramp.
    if scene.scene.bank_ramp > 0 {
        let ramp = scene.scene.bank_ramp as f32;
        let slope = scene.scene.bank_slope as f32;
        for i in 0..n {
            if water[i] != 0 || bank[i] != 0 || grid.ramp_pri[i] == i32::MIN {
                continue;
            }
            let d = grid.ramp_d[i].clamp(0.0, ramp);
            y[i] = ramp_grade(y[i], grid.ramp_wse[i], d, ramp, slope);
        }
    }

    // --- sea stage ---------------------------------------------------------
    let zero_y = scene.encode_y(0.0) as f32;
    let mut is_sea = vec![0u8; n];
    let mut shelf = vec![0u8; n];
    for i in 0..n {
        if terrain[i] < sea_y - 0.001 {
            is_sea[i] = 1;
            water[i] = 1;
            wse[i] = sea_y;
            kind[i] = 3;
            y[i] = terrain[i];
            if terrain[i] <= zero_y + 0.001 {
                shelf[i] = 1;
            }
        }
    }
    sea_shelf(&mut y, &shelf, w, wh, sea_y, halo);
    // Dry land and water below the raised sea are lifted to sea level, then a
    // shore ring of dry cells (4 dilation of the sea) is cut flush.
    for i in 0..n {
        if is_sea[i] != 0 {
            bed[i] = y[i];
        } else if water[i] != 0 {
            if wse[i] < sea_y {
                wse[i] = sea_y;
            }
        } else if y[i] < sea_y {
            y[i] = sea_y;
        }
    }
    let ring = shore_ring(&is_sea, w, wh);
    let mut shore = vec![0u8; n];
    for i in 0..n {
        if is_sea[i] != 0 {
            continue;
        }
        if water[i] != 0 {
            continue;
        }
        if ring[i] != 0 {
            shore[i] = 1;
            y[i] = y[i].min(sea_y);
        }
    }
    // Make every dry bank cell flush with the highest water surface it touches.
    {
        let src_water = water.clone();
        let src_wse = wse.clone();
        for r in 0..wh {
            for c in 0..w {
                let i = r * w + c;
                if src_water[i] != 0 || stream_bed[i] != 0 {
                    continue;
                }
                let mut adj = f32::NEG_INFINITY;
                if c > 0 {
                    adj = adj.max(src_wse[i - 1]);
                }
                if c + 1 < w {
                    adj = adj.max(src_wse[i + 1]);
                }
                if r > 0 {
                    adj = adj.max(src_wse[i - w]);
                }
                if r + 1 < wh {
                    adj = adj.max(src_wse[i + w]);
                }
                if adj.is_finite() && y[i] < adj {
                    y[i] = adj;
                }
            }
        }
    }

    // --- derived fields ----------------------------------------------------
    for w in wse.iter_mut() {
        if w.is_finite() && *w > y_max {
            *w = y_max;
            stats.clamped += 1;
        }
    }
    let mut surf = vec![0f32; n];
    let mut depth = vec![0f32; n];
    for i in 0..n {
        // Slope and relief are measured between block heights, like WorldPainter
        // (which classifies integer step differences).
        surf[i] = if water[i] != 0 {
            wse[i].round()
        } else {
            y[i].round()
        };
        if water[i] != 0 {
            depth[i] = if bed[i].is_finite() {
                (wse[i] - bed[i]).max(0.0)
            } else {
                (wse[i] - y[i]).max(0.0)
            };
        }
    }
    let slope = slope4(&surf, w, wh);
    let relief = relief7(&surf, w, wh);
    let (dd, wwi) = water_distance(&water, &wse, w, wh);
    let crs = crs_checked(scene)?;
    let wgs = Crs::Wgs84;
    let mut lon = vec![f64::NAN; w];
    let mut lat = vec![f64::NAN; wh];
    for (c, item) in lon.iter_mut().enumerate() {
        let x = b[0] + (c as f64 + 0.5) * block;
        *item = crs
            .transform(wgs, x, b[1])
            .map(|(lo, _)| lo)
            .unwrap_or(f64::NAN);
    }
    for (r, item) in lat.iter_mut().enumerate() {
        let z = b[3] - (wr0 + r) as f64 * block - block * 0.5;
        *item = crs
            .transform(wgs, b[0], z)
            .map(|(_, la)| la)
            .unwrap_or(f64::NAN);
    }
    let vert = scene.scene.vert_m;
    let mut noise = vec![0f32; n];
    let style = scene.scene.noise.style.trim().to_ascii_lowercase();
    if style == "value" {
        // Value-noise field: two octaves of hashed lattice value noise over
        // block indices.
        let seed = scene.scene.noise.seed.unwrap_or_else(|| {
            let sum: i64 = scene.scene.id.chars().map(|c| c as i64).sum();
            (sum * 7919).rem_euclid(100_000)
        });
        for r in 0..wh {
            let z = (wr0 + r) as f64 + 0.5;
            for c in 0..w {
                noise[r * w + c] = value_noise(c as f64 + 0.5, z, seed);
            }
        }
    } else {
        let seed = scene
            .scene
            .noise
            .seed
            .unwrap_or_else(|| (fnv1a(&scene.scene.id) % 1_000_000) as i64);
        let perlin = FastPerlin::new(seed);
        for r in 0..wh {
            let z = b[3] - (wr0 + r) as f64 * block - block * 0.5;
            for c in 0..w {
                let x = b[0] + c as f64 * block + block * 0.5;
                let n0 = perlin.sample2(x / 380.0, z / 380.0) as f64;
                let n1 = perlin.sample2(x / 95.0 + 17.0, z / 95.0 - 41.0) as f64;
                let v = (n0 * 0.5 + 0.5) * 0.65 + (n1 * 0.5 + 0.5) * 0.35;
                noise[r * w + c] = v.clamp(0.0, 1.0) as f32;
            }
        }
    }

    // --- defaults + rules --------------------------------------------------
    for r in (r0 - wr0)..(r1 - wr0) {
        let z = b[3] - (wr0 + r) as f64 * block - block * 0.5;
        for c in 0..w {
            let i = r * w + c;
            let depth_b = depth[i];
            if mat_set[i] == 0 {
                mat[i] = if water[i] != 0 {
                    if kind[i] == 3 {
                        if depth_b <= 2.0 {
                            MAT_SAND
                        } else if depth_b <= 5.0 {
                            if noise[i] > 0.6 {
                                MAT_MUD
                            } else {
                                MAT_GRAVEL
                            }
                        } else {
                            MAT_MUD
                        }
                    } else if depth_b >= 3.0 {
                        MAT_MUD
                    } else if noise[i] > 0.55 {
                        MAT_GRAVEL
                    } else {
                        MAT_SAND
                    }
                } else {
                    rules.blanket_material
                };
            }
            if biome_set[i] == 0 {
                biome[i] = if is_sea[i] != 0 {
                    if depth_b >= 5.0 {
                        ids.deep_ocean
                    } else {
                        ids.ocean
                    }
                } else if water[i] != 0 {
                    ids.river
                } else if bank[i] != 0 {
                    ids.river
                } else if shore[i] != 0 {
                    ids.beach
                } else {
                    rules.blanket_biome
                };
            }
            let x = b[0] + c as f64 * block + block * 0.5;
            let mut wet = water[i] != 0;
            let mut env = CellEnv {
                x,
                z,
                lon: lon[c],
                lat: lat[r],
                elev_m: scene.decode_y(y[i] as f64),
                terrain_m: scene.decode_y(terrain[i] as f64),
                y: y[i] as f64,
                slope: slope[i] as f64 * vert / block,
                water: wet,
                sea: kind[i] == 3,
                river: wet && kind[i] == 1,
                lake: wet && kind[i] == 2,
                depth: depth_b as f64,
                nodata: nodata[i] != 0,
                shore: shore[i] != 0,
                bank: bank[i] != 0,
                noise: noise[i] as f64,
                relief: relief[i] as f64 * vert,
                dd: dd[i] as f64,
                wwi: wwi[i] as f64,
                material: mat[i],
                biome: biome[i],
                masks: &masks,
                cell: i,
            };
            rules.apply(&mut env, &mut wet);
            mat[i] = env.material;
            biome[i] = env.biome;
            // Bank and beach are assigned last: a channel's dry shelf is `river`
            // even where a forest rule matched, and the one-block shore ring is
            // `beach`. Explicit raster biome layers still win.
            if biome_set[i] == 0 && wet as u8 == 0 {
                if bank[i] != 0 || stream_bed[i] != 0 {
                    biome[i] = ids.river;
                } else if shore[i] != 0 {
                    biome[i] = ids.beach;
                }
            }
            if wet != (water[i] != 0) {
                water[i] = wet as u8;
                if wet && !wse[i].is_finite() {
                    wse[i] = y[i];
                }
            }
        }
    }

    // --- rows --------------------------------------------------------------
    let mut row = vec![0u8; w];
    for r in r0..r1 {
        let base = (r - wr0) * w;
        for c in 0..w {
            let i = base + c;
            let block_y = y[i].round() as i32;
            let png = block_y - 1 + hoff;
            if png < 1 {
                stats.clamped += 1;
            }
            row[c] = png.clamp(1, PNG_MAX) as u8;
            stats.hmin = stats.hmin.min(block_y);
            stats.hmax = stats.hmax.max(block_y);
            if nodata[i] != 0 {
                stats.nodata += 1;
            }
        }
        writers.height.write_row(&row)?;

        for c in 0..w {
            let i = base + c;
            if water[i] != 0 {
                let ws = wse[i].round() as i32;
                row[c] = (ws - 1 + hoff).clamp(1, PNG_MAX) as u8;
                stats.wse_min = stats.wse_min.min(ws);
                stats.wse_max = stats.wse_max.max(ws);
                stats.water += 1;
                match kind[i] {
                    1 => stats.river += 1,
                    2 => stats.lake += 1,
                    3 => stats.sea += 1,
                    _ => {}
                }
            } else {
                row[c] = 0;
                if bank[i] != 0 {
                    stats.bank += 1;
                }
                if shore[i] != 0 {
                    stats.shore += 1;
                }
            }
        }
        writers.water.write_row(&row)?;

        for c in 0..w {
            row[c] = mat[base + c].min(mat_max);
        }
        writers.materials.write_row(&row)?;

        for c in 0..w {
            row[c] = biome[base + c];
        }
        writers.biomes.write_row(&row)?;
    }
    Ok(())
}

pub(super) fn crs_checked(scene: &SceneFile) -> Result<Crs, String> {
    Crs::parse(&scene.scene.crs)
}
