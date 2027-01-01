use super::*;

pub fn cmd_verify(a: VerifyArgs) -> Result<(), String> {
    let opts = VerifyOptions {
        maps: a.maps,
        world: a.world,
        reference: a.reference,
        seed: a.seed,
    };
    let sp = spinner(a.quiet || a.json, "verifying world against maps…");
    let result = verify(&opts);
    if let Some(sp) = &sp {
        sp.finish_and_clear();
    }
    let rep = result.map_err(|e| e.to_string())?;
    if a.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&rep).map_err(|e| e.to_string())?
        );
    } else {
        print_verify_report(&rep);
    }
    if !rep.ok {
        return Err("verification failed".into());
    }
    Ok(())
}

pub fn cmd_bench(a: BenchArgs) -> Result<(), String> {
    let levels: Vec<i32> = match (&a.levels, a.compression) {
        (Some(l), _) => l.clone(),
        (None, Some(c)) => vec![c],
        (None, None) => vec![1, 3, 6, 9],
    };
    if levels.is_empty() {
        return Err("no compression levels given".into());
    }
    for &l in &levels {
        if !(1..=12).contains(&l) {
            return Err(format!("compression level {l} out of range (1..=12)"));
        }
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let base = std::env::temp_dir().join(format!("merna-bench-{stamp}"));
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);
    let threads_used = a.threads.unwrap_or(logical);

    let mut results: Vec<serde_json::Value> = Vec::new();
    let mut failed = false;
    for &level in &levels {
        let out = base.join(format!("l{level}"));
        let mut o = ExportOptions::new(&a.maps, &out);
        o.threads = a.threads;
        o.compression = level;
        o.force = true;
        let report = export(&o, None, None).map_err(|e| e.to_string())?;
        let mut entry = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        if a.verify {
            let vr = verify(&VerifyOptions {
                maps: a.maps.clone(),
                world: out.clone(),
                reference: a.reference.clone(),
                seed: None,
            })
            .map_err(|e| e.to_string())?;
            if !vr.ok {
                failed = true;
            }
            entry["verify_ok"] = json!(vr.ok);
            entry["block_mismatches"] = json!(vr.block_mismatches);
            if let Some(rr) = &vr.reference {
                entry["ref_ok"] = json!(rr.ok);
                entry["ref_top_height_mismatches"] = json!(rr.top_height_mismatches);
                entry["ref_top_block_mismatches"] = json!(rr.top_block_mismatches);
                entry["ref_mesa_strata_skipped"] = json!(rr.mesa_strata_skipped);
                entry["ref_water_top_mismatches"] = json!(rr.water_top_mismatches);
                entry["ref_biome_cell_mismatches"] = json!(rr.biome_cell_mismatches);
            }
        }
        results.push(entry);
        if !a.keep {
            let _ = std::fs::remove_dir_all(&out);
        }
    }
    if !a.keep {
        let _ = std::fs::remove_dir_all(&base);
    }

    if a.json {
        let v = json!({
            "logical_cpus": logical,
            "threads": threads_used,
            "scene": a.maps.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            "results": results,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "scene: {}   logical CPUs: {}   threads: {}",
            a.maps
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
            logical,
            threads_used
        );
        println!(
            "{:>5}  {:>9}  {:>10}  {:>8}  {:>9}  {:>6}  {:>7}  {:>6}",
            "level", "core ms", "chunks/s", "MB", "payload", "pad %", "chunks", "verify"
        );
        for r in &results {
            let bytes = r["bytes_written"].as_u64().unwrap_or(0) as f64;
            let payload = r["payload_bytes"].as_u64().unwrap_or(0) as f64;
            let pad_pct = if bytes > 0.0 {
                (1.0 - payload / bytes) * 100.0
            } else {
                0.0
            };
            println!(
                "{:>5}  {:>9.1}  {:>10.0}  {:>8.2}  {:>6.2} MB  {:>5.1}%  {:>7}  {:>6}",
                r["compression"].as_i64().unwrap_or(0),
                r["elapsed_ms"].as_f64().unwrap_or(0.0),
                r["chunks_per_sec"].as_f64().unwrap_or(0.0),
                bytes / (1024.0 * 1024.0),
                payload / (1024.0 * 1024.0),
                pad_pct,
                r["chunks"].as_u64().unwrap_or(0),
                r.get("verify_ok")
                    .and_then(|v| v.as_bool())
                    .map(|b| if b { "ok" } else { "FAILED" })
                    .unwrap_or("-"),
            );
        }
    }
    if failed {
        return Err("verification failed".into());
    }
    Ok(())
}

pub fn cmd_schem(a: SchemArgs) -> Result<(), String> {
    let bp = merna_core::schem::load_model(&a.file)?;
    let states: std::collections::HashSet<&str> =
        bp.palette.iter().map(|d| d.name.as_str()).collect();
    if a.json {
        let v = json!({
            "name": bp.name,
            "size": bp.size,
            "blocks": bp.blocks.len(),
            "states": bp.palette.len(),
            "distinct_blocks": states.len(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?
        );
    } else {
        println!("{}: {}", bp.name, a.file.display());
        println!(
            "  size: {} x {} x {} blocks",
            bp.size[0], bp.size[1], bp.size[2]
        );
        println!(
            "  {} non-air blocks, {} states, {} distinct block names",
            bp.blocks.len(),
            bp.palette.len(),
            states.len()
        );
        let mut top: Vec<(&str, usize)> = Vec::new();
        for d in &bp.palette {
            if let Some(e) = top.iter_mut().find(|(n, _)| *n == d.name.as_str()) {
                e.1 += 1;
            } else {
                top.push((d.name.as_str(), 1));
            }
        }
        top.sort_by(|a, b| b.1.cmp(&a.1));
        println!("  most common:");
        for (name, _) in top.iter().take(8) {
            println!("    {name}");
        }
    }
    Ok(())
}

pub fn cmd_info(a: InfoArgs) -> Result<(), String> {
    let meta = SceneMeta::load(&a.maps).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for name in ["height.png", "water.png", "materials.png", "biomes.png"] {
        let p = a.maps.join(name);
        let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        let dims = merna_core::png::RowReader::open(&p)
            .map(|r| (r.width(), r.height()))
            .unwrap_or((0, 0));
        files.push(json!({"name": name, "bytes": size, "width": dims.0, "height": dims.1}));
    }
    let (w, h) = (meta.width, meta.height);
    let chunks = w.div_ceil(16) as u64 * h.div_ceil(16) as u64;
    let regions = w.div_ceil(512) as u64 * h.div_ceil(512) as u64;
    let v = json!({
        "id": meta.id,
        "title": meta.title,
        "width": w,
        "height": h,
        "hoff": meta.hoff,
        "hmin": meta.hmin,
        "hmax": meta.hmax,
        "terrain": meta.terrain,
        "biomes": meta.biomes,
        "features": meta.features,
        "textures": meta.textures,
        "feature_count": meta.features.len(),
        "texture_count": meta.textures.len(),
        "chunks": chunks,
        "regions": regions,
        "files": files,
    });
    if a.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?
        );
    } else {
        println!("scene: {} ({})", meta.id, meta.title);
        println!(
            "  size: {}x{}  hoff: {}  hmin: {}  hmax: {}",
            meta.width, meta.height, meta.hoff, meta.hmin, meta.hmax
        );
        println!("  chunks: {chunks}   regions: {regions}");
        println!("  terrain: {}", meta.terrain.join(", "));
        let bs: Vec<String> = meta
            .biomes
            .iter()
            .map(|b| format!("{}={} ({})", b.key, b.id, b.name))
            .collect();
        println!("  biomes: {}", bs.join(", "));
        println!("  features: {} in the catalog", meta.features.len());
        for f in &meta.features {
            println!(
                "    {} ({:?}, density {}%, spacing {})",
                f.id, f.kind, f.density, f.spacing
            );
        }
        for b in &meta.biomes {
            let used: Vec<String> = b
                .style
                .as_ref()
                .map(|s| s.features.iter().map(|u| u.feature.clone()).collect())
                .unwrap_or_default();
            if !used.is_empty() {
                println!("    {} uses: {}", b.key, used.join(", "));
            }
        }
        println!("  textures: {} custom block(s)", meta.textures.len());
        for t in &meta.textures {
            let base = if t.base.trim().is_empty() {
                "minecraft:stone"
            } else {
                t.base.trim()
            };
            let file = if t.file.trim().is_empty() {
                format!("textures/{}.png", t.name.to_ascii_lowercase())
            } else {
                t.file.clone()
            };
            println!("    custom:{} -> {base} ({file})", t.name);
        }
        for fl in &files {
            println!(
                "  {}: {} bytes, {}x{}",
                fl["name"].as_str().unwrap_or(""),
                fl["bytes"],
                fl["width"],
                fl["height"]
            );
        }
    }
    Ok(())
}

pub fn cmd_datapack(a: DatapackArgs) -> Result<(), String> {
    let meta = SceneMeta::load(&a.maps).map_err(|e| e.to_string())?;
    let opts = merna_core::DatapackOptions {
        scene_dir: Some(a.maps.as_path()),
        pixels: None,
        fidelity: None,
    };
    let rep = merna_core::write_datapack_with(&a.out, &meta, &opts)?;
    if a.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "out": a.out,
                "biomes": rep.biomes,
                "features": rep.features,
                "dimensions": rep.dimensions,
                "fidelity_dimensions": rep.fidelity_dimensions,
                "resource_pack": rep.resource_pack,
                "skipped": rep.skipped,
            }))
            .map_err(|e| e.to_string())?
        );
    } else {
        println!("wrote datapack to {}", a.out.display());
        println!("  biomes: {}", rep.biomes);
        println!("  features: {}", rep.features);
        println!(
            "  dimensions: {} ({} with painted fidelity)",
            rep.dimensions, rep.fidelity_dimensions
        );
        if rep.resource_pack > 0 {
            println!(
                "  resource pack: {} custom texture(s) in resourcepack/",
                rep.resource_pack
            );
        }
        for s in &rep.skipped {
            println!("  skipped: {s}");
        }
    }
    Ok(())
}

pub fn cmd_gui(a: GuiArgs) -> Result<(), String> {
    let exe_name = if cfg!(windows) {
        "merna-gui.exe"
    } else {
        "merna-gui"
    };
    let exe = find_gui().ok_or_else(|| {
        format!(
            "{exe_name} was not found next to this executable or on PATH. Build it with `cargo build --release` \
             (or install it with `cargo install --path crates/merna-gui`)."
        )
    })?;
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    if let Some(m) = &a.maps {
        args.push("--maps".into());
        args.push(m.clone().into());
    }
    if let Some(o) = &a.out {
        args.push("--out".into());
        args.push(o.clone().into());
    }
    if let Some(r) = &a.reference {
        args.push("--reference".into());
        args.push(r.clone().into());
    }
    spawn_detached(&exe, &args).map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    println!("opened merna-gui ({})", exe.display());
    Ok(())
}

pub fn cmd_completions(a: CompletionsArgs) -> Result<(), String> {
    let mut cmd = Cli::command();
    let name = cmd.get_name().to_string();
    clap_complete::generate(a.shell, &mut cmd, name, &mut std::io::stdout());
    Ok(())
}
