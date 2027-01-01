use super::*;

pub(super) fn build_region(
    rx: i32,
    rz: i32,
    band: &Band,
    meta: &SceneMeta,
    biomes: &BiomeTable,
    pal: &Palette,
    threads: usize,
    level: i32,
    now_secs: u32,
    seed: u64,
    trees: Option<TreeSpec>,
    style: TreeStyle,
    deco: &Deco,
    out: &Path,
) -> Result<(usize, u64, u64, u64), MernaError> {
    let mut list: Vec<(u16, i32, i32)> = Vec::with_capacity(1024);
    for lcz in 0..32i32 {
        let cz = rz * 32 + lcz;
        if (cz * 16) as u32 >= band.height {
            break;
        }
        for lcx in 0..32i32 {
            let cx = rx * 32 + lcx;
            if (cx * 16) as u32 >= band.width {
                break;
            }
            let li = ((cx & 31) + ((cz & 31) << 5)) as u16;
            list.push((li, cx, cz));
        }
    }
    let n = list.len();
    let tasks = threads.min(n).max(1);
    let per_task = (n + tasks - 1) / tasks;
    let hoff = meta.hoff;

    let parts: Vec<Vec<(u16, Vec<u8>, u64)>> = list
        .par_chunks(per_task)
        .map(|slice| {
            let mut w = Worker::new(level);
            let mut out = Vec::with_capacity(slice.len());
            for &(li, cx, cz) in slice {
                fill_columns(&mut w.cols, cx, cz, band, hoff, biomes, pal);
                fill_trees(&mut w.cols, cx, cz, band, hoff, seed, trees, style, deco);
                fill_features(&mut w.cols, cx, cz, band, hoff, seed, style, deco, pal);
                fill_structures(&mut w.cols, cx, cz, band, hoff, deco);
                build_chunk_nbt(
                    cx,
                    cz,
                    &w.cols,
                    biomes,
                    pal,
                    &mut w.cscratch,
                    &meta.caves,
                    seed as u64,
                    &mut w.nbt,
                );
                let raw_len = w.nbt.len() as u64;
                let clen = w.compress();
                out.push((li, w.comp[..clen].to_vec(), raw_len));
            }
            out
        })
        .collect();

    let mut chunks: Vec<(u16, Vec<u8>)> = Vec::with_capacity(n);
    let mut raw_total = 0u64;
    for p in parts {
        for (li, payload, raw) in p {
            raw_total += raw;
            chunks.push((li, payload));
        }
    }
    let bytes =
        write_region(&region_path(out, rx, rz), &chunks, now_secs).map_err(MernaError::msg)?;
    let payload_total: u64 = chunks.iter().map(|(_, p)| p.len() as u64).sum();
    Ok((chunks.len(), bytes, raw_total, payload_total))
}

pub fn export(
    opts: &ExportOptions,
    progress: Option<&(dyn Fn(&Progress) + Send + Sync)>,
    cancel: Option<&CancelToken>,
) -> Result<ExportReport, MernaError> {
    let t0 = Instant::now();
    if !(1..=12).contains(&opts.compression) {
        return Err(MernaError::msg(format!(
            "compression level {} out of range (1..=12)",
            opts.compression
        )));
    }
    let meta = SceneMeta::load(&opts.maps)?;

    let mut rh = RowReader::open(&opts.maps.join("height.png"))?;
    let mut rw = RowReader::open(&opts.maps.join("water.png"))?;
    let mut rm = RowReader::open(&opts.maps.join("materials.png"))?;
    let mut rb = RowReader::open(&opts.maps.join("biomes.png"))?;
    // Optional painted-tree layer (0 none, 1..=4 tree kind); absent means no painted trees.
    let mut rt = if opts.maps.join("trees.png").is_file() {
        Some(RowReader::open(&opts.maps.join("trees.png"))?)
    } else {
        None
    };
    let width = rh.width();
    let height = rh.height();
    for (name, w, h) in [
        ("water.png", rw.width(), rw.height()),
        ("materials.png", rm.width(), rm.height()),
        ("biomes.png", rb.width(), rb.height()),
    ] {
        if (w, h) != (width, height) {
            return Err(MernaError::msg(format!(
                "{name} is {w}x{h} but height.png is {width}x{height}"
            )));
        }
    }
    if let Some(r) = &rt {
        if (r.width(), r.height()) != (width, height) {
            return Err(MernaError::msg(format!(
                "trees.png is {}x{} but height.png is {width}x{height}",
                r.width(),
                r.height()
            )));
        }
    }

    let biomes = BiomeTable::from_meta(&meta);
    let mut pal = Palette::from_meta(&meta).map_err(MernaError::msg)?;
    let deco = load_deco(&meta, &opts.maps, &mut pal).map_err(MernaError::msg)?;
    let threads = opts.threads.filter(|&t| t > 0).unwrap_or_else(|| {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4)
    });
    let nrx = ((width + 511) / 512) as i32;
    let nrz = ((height + 511) / 512) as i32;

    let mut planned = vec![false; (nrx * nrz) as usize];
    let mut regions_total = 0usize;
    let mut regions_skipped = 0usize;
    for rz in 0..nrz {
        for rx in 0..nrx {
            if let Some(((x1, z1), (x2, z2))) = opts.region_range {
                if rx < x1 || rx > x2 || rz < z1 || rz > z2 {
                    continue;
                }
            }
            if !opts.regions.is_empty() && !opts.regions.contains(&(rx, rz)) {
                continue;
            }
            regions_total += 1;
            let p = region_path(&opts.out, rx, rz);
            if p.is_file() && !opts.force {
                regions_skipped += 1;
                continue;
            }
            planned[(rz * nrx + rx) as usize] = true;
        }
    }

    let seed = opts
        .seed
        .unwrap_or_else(|| (fnv1a64(meta.id.as_bytes()) & 0x0000_FFFF_FFFF_FFFF) as i64);
    // Prefer the scene's human-readable title for the world name; fall back to the id.
    let level_name = opts.level_name.clone().unwrap_or_else(|| {
        if meta.title.trim().is_empty() {
            meta.id.clone()
        } else {
            meta.title.trim().to_string()
        }
    });
    let spawn_override = opts.spawn.or_else(|| meta_spawn(&meta));
    let (mc_data_version, mc_name) = if opts.mc_version.is_none() && opts.level_template.is_some() {
        (
            crate::version::MIN_DATA_VERSION,
            "custom template".to_string(),
        )
    } else {
        crate::version::resolve(
            opts.mc_version
                .as_deref()
                .unwrap_or(crate::version::DEFAULT_MCV),
        )
        .map_err(MernaError::msg)?
    };
    let tree_spec = opts.trees.clone().or_else(|| {
        meta.extra
            .get("trees")
            .and_then(|v| v.as_str())
            .map(str::to_string)
    });
    let trees = match tree_spec.as_deref() {
        Some(s) => tree::parse(s).map_err(MernaError::msg)?,
        None => None,
    };

    let mut report = ExportReport {
        scene: meta.id.clone(),
        map_width: width,
        map_height: height,
        regions_total,
        regions_written: 0,
        regions_skipped,
        chunks: 0,
        bytes_written: 0,
        payload_bytes: 0,
        elapsed_ms: 0.0,
        chunks_per_sec: 0.0,
        spawn: (width as i32 / 2, 64, height as i32 / 2),
        seed,
        threads,
        compression: opts.compression,
        mc_version: mc_name.clone(),
        trees: trees.map(|t| t.label()),
        out: opts.out.display().to_string(),
        level_dat: false,
    };

    fs::create_dir_all(opts.out.join("region"))
        .map_err(|e| MernaError::msg(format!("cannot create {}: {e}", opts.out.display())))?;

    let now_ms = match opts.mtime {
        Some(secs) => secs.saturating_mul(1000),
        None => SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0),
    };
    let now_secs = (now_ms / 1000).clamp(0, u32::MAX as i64) as u32;

    let any_planned = planned.iter().any(|&p| p);
    let mut spawn: Option<(i32, i32, i32)> = spawn_override.map(|(x, y, z)| {
        (
            x.clamp(0, width as i32 - 1),
            y,
            z.clamp(0, height as i32 - 1),
        )
    });

    if any_planned {
        let pool = rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .build()
            .map_err(|e| MernaError::msg(format!("thread pool: {e}")))?;

        let mut band = Band::new(width, height);
        let center_row = height / 2;
        let mut regions_done = 0usize;
        let mut painted_seen = false;

        for bz in 0..nrz {
            let row0 = bz as u32 * 512;
            let rows = (height - row0).min(512);
            let n = rows as usize * width as usize;
            band.row0 = row0;
            band.rows = rows;
            band.h.resize(n, 0);
            band.w.resize(n, 0);
            band.m.resize(n, 0);
            band.b.resize(n, 0);
            band.t.resize(n, 0);
            band.has_trees = false;
            for r in 0..rows as usize {
                let off = r * width as usize;
                let dst = &mut band.h[off..off + width as usize];
                if !rh.read_row_into(dst).map_err(MernaError::msg)? {
                    return Err(MernaError::msg("height.png ended early"));
                }
                let dst = &mut band.w[off..off + width as usize];
                if !rw.read_row_into(dst).map_err(MernaError::msg)? {
                    return Err(MernaError::msg("water.png ended early"));
                }
                let dst = &mut band.m[off..off + width as usize];
                if !rm.read_row_into(dst).map_err(MernaError::msg)? {
                    return Err(MernaError::msg("materials.png ended early"));
                }
                let dst = &mut band.b[off..off + width as usize];
                if !rb.read_row_into(dst).map_err(MernaError::msg)? {
                    return Err(MernaError::msg("biomes.png ended early"));
                }
                if let Some(rt) = rt.as_mut() {
                    let dst = &mut band.t[off..off + width as usize];
                    if !rt.read_row_into(dst).map_err(MernaError::msg)? {
                        return Err(MernaError::msg("trees.png ended early"));
                    }
                    band.has_trees |= dst.iter().any(|&v| v != 0);
                }
            }
            painted_seen |= band.has_trees;

            let want_row = spawn.map(|s| s.2).unwrap_or(center_row as i32);
            let needs_pick = spawn.map(|s| s.1 <= 0).unwrap_or(true);
            if needs_pick && want_row >= row0 as i32 && want_row < (row0 + rows) as i32 {
                spawn = Some(find_spawn(
                    &band,
                    (want_row - row0 as i32) as usize,
                    meta.hoff,
                    spawn.map(|s| s.0),
                ));
            }

            for rx in 0..nrx {
                if !planned[(bz * nrx + rx) as usize] {
                    continue;
                }
                if let Some(c) = cancel {
                    if c.is_cancelled() {
                        return Err(MernaError::msg("cancelled"));
                    }
                }
                let (chunks, bytes, raw, payload) = pool.install(|| {
                    build_region(
                        rx,
                        bz,
                        &band,
                        &meta,
                        &biomes,
                        &pal,
                        threads,
                        opts.compression,
                        now_secs,
                        seed as u64,
                        trees,
                        meta.tree_style,
                        &deco,
                        &opts.out,
                    )
                })?;
                let _ = raw;
                report.regions_written += 1;
                report.chunks += chunks;
                report.bytes_written += bytes;
                report.payload_bytes += payload;
                regions_done += 1;
                if let Some(cb) = progress {
                    cb(&Progress {
                        phase: "export",
                        regions_total,
                        regions_done,
                        regions_skipped,
                        chunks_done: report.chunks,
                        bytes_written: report.bytes_written,
                        payload_bytes: report.payload_bytes,
                        elapsed_ms: t0.elapsed().as_secs_f64() * 1000.0,
                    });
                }
            }
        }
        if let Some(s) = spawn {
            report.spawn = s;
        }
        if painted_seen {
            report.trees = Some(match &report.trees {
                Some(t) => format!("{t} + painted"),
                None => "painted".to_string(),
            });
        }
    }

    // level.dat
    if !opts.no_level {
        let level_path = opts.out.join("level.dat");
        let write_level = any_planned || !level_path.is_file();
        if write_level {
            let custom;
            let template: &[u8] = match &opts.level_template {
                Some(p) => {
                    custom = fs::read(p).map_err(|e| {
                        MernaError::msg(format!("cannot read level template {}: {e}", p.display()))
                    })?;
                    &custom
                }
                None => DEFAULT_LEVEL_TEMPLATE,
            };
            let gz = patch_level_dat(
                template,
                &LevelPatch {
                    level_name,
                    seed,
                    spawn: report.spawn,
                    now_ms,
                    data_version: if mc_name == "custom template" {
                        None
                    } else {
                        Some(mc_data_version)
                    },
                    version_name: Some(mc_name.clone()),
                },
            )
            .map_err(MernaError::msg)?;
            fs::write(&level_path, &gz).map_err(|e| {
                MernaError::msg(format!("cannot write {}: {e}", level_path.display()))
            })?;
            report.level_dat = true;
        }
    }

    report.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
    report.chunks_per_sec = if report.elapsed_ms > 0.0 {
        report.chunks as f64 / (report.elapsed_ms / 1000.0)
    } else {
        0.0
    };
    if let Some(cb) = progress {
        cb(&Progress {
            phase: "done",
            regions_total,
            regions_done: report.regions_written,
            regions_skipped,
            chunks_done: report.chunks,
            bytes_written: report.bytes_written,
            payload_bytes: report.payload_bytes,
            elapsed_ms: report.elapsed_ms,
        });
    }
    Ok(report)
}

pub(super) fn meta_spawn(meta: &SceneMeta) -> Option<(i32, i32, i32)> {
    let v = meta.extra.get("spawn")?;
    let get = |k: &str, i: usize| -> Option<i32> {
        match v {
            serde_json::Value::Object(o) => o.get(k).and_then(|n| n.as_i64()).map(|n| n as i32),
            serde_json::Value::Array(a) => a.get(i).and_then(|n| n.as_i64()).map(|n| n as i32),
            _ => None,
        }
    };
    match (get("x", 0), get("z", 2)) {
        (Some(x), Some(z)) => Some((x, get("y", 1).unwrap_or(0), z)),
        _ => None,
    }
}

pub(super) fn find_spawn(
    band: &Band,
    row_idx: usize,
    hoff: i32,
    at: Option<i32>,
) -> (i32, i32, i32) {
    let width = band.width as i32;
    let row = row_idx * band.width as usize;
    let cx = at.map(|x| x.clamp(0, width - 1)).unwrap_or(width / 2);
    for d in 0..=width / 2 {
        for &x in &[cx + d, cx - d] {
            if x < 0 || x >= width {
                continue;
            }
            let i = row + x as usize;
            let h = band.h[i] as i32 - hoff;
            let w = band.w[i] as i32 - hoff;
            if w <= h {
                return (x, h + 1, band.row0 as i32 + row_idx as i32);
            }
        }
    }
    let i = row + cx as usize;
    (
        cx,
        band.h[i] as i32 - hoff + 1,
        band.row0 as i32 + row_idx as i32,
    )
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}
