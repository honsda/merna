use super::*;

pub fn cmd_export(a: ExportArgs) -> Result<(), String> {
    let opts = a.options();
    let do_verify = a.verify || a.reference.is_some();

    if a.dry_run {
        return export_dry_run(&opts, a.json);
    }

    let pb = progress_bar(a.quiet || a.json);
    let cb = |p: &Progress| {
        if let Some(pb) = &pb {
            pb.set_position((progress_pct(p) * 10.0).min(1000.0) as u64);
            pb.set_message(progress_line(p));
        }
    };
    let progress: Option<&(dyn Fn(&Progress) + Send + Sync)> =
        if pb.is_some() { Some(&cb) } else { None };
    let result = export(&opts, progress, None);
    if let Some(pb) = &pb {
        pb.finish_and_clear();
    }
    let report = result.map_err(|e| e.to_string())?;

    let vrep = if do_verify {
        let sp = spinner(a.quiet || a.json, "verifying exported world…");
        let r = verify(&VerifyOptions {
            maps: opts.maps.clone(),
            world: opts.out.clone(),
            reference: a.reference.clone(),
            seed: opts.seed,
        })
        .map_err(|e| e.to_string());
        if let Some(sp) = &sp {
            sp.finish_and_clear();
        }
        Some(r?)
    } else {
        None
    };

    if a.json {
        let mut v = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        if let Some(vr) = &vrep {
            v["verify"] = serde_json::to_value(vr).map_err(|e| e.to_string())?;
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?
        );
    } else {
        print_export_report(&report);
        if let Some(vr) = &vrep {
            print_verify_report(vr);
        }
    }
    if let Some(vr) = &vrep {
        if !vr.ok {
            return Err("verification failed".into());
        }
    }
    Ok(())
}

pub fn cmd_build(a: BuildArgs) -> Result<(), String> {
    if a.verify && a.world.is_none() {
        return Err("build: --verify needs --world DIR".into());
    }
    let scene = merna_build::SceneFile::load(&a.scene)?;
    let out = a.out.clone().unwrap_or_else(|| {
        a.scene
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .join(&scene.scene.id)
    });
    let opts = merna_build::BuildOptions {
        out: out.clone(),
        force: a.force,
        quiet: a.quiet || a.json,
        base: PathBuf::new(),
    };
    let report = merna_build::build_scene(&scene, &opts)?;

    let vrep = if let Some(world) = &a.world {
        let mut eopts = ExportOptions::new(&out, world);
        eopts.mc_version = a.mc_version.clone();
        eopts.trees = a.trees.clone();
        let pb = progress_bar(a.quiet || a.json);
        let cb = |p: &Progress| {
            if let Some(pb) = &pb {
                pb.set_position((progress_pct(p) * 10.0).min(1000.0) as u64);
                pb.set_message(progress_line(p));
            }
        };
        let progress: Option<&(dyn Fn(&Progress) + Send + Sync)> =
            if pb.is_some() { Some(&cb) } else { None };
        let result = export(&eopts, progress, None);
        if let Some(pb) = &pb {
            pb.finish_and_clear();
        }
        let exp = result.map_err(|e| e.to_string())?;
        if a.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "build": report,
                    "export": exp,
                }))
                .map_err(|e| e.to_string())?
            );
        } else {
            println!("maps:  {}", out.display());
            print_build_report(&report);
            print_export_report(&exp);
        }
        if a.verify {
            let sp = spinner(a.quiet || a.json, "verifying exported world…");
            let r = verify(&VerifyOptions {
                maps: out.clone(),
                world: world.clone(),
                reference: None,
                seed: None,
            })
            .map_err(|e| e.to_string());
            if let Some(sp) = &sp {
                sp.finish_and_clear();
            }
            let vr = r?;
            if !a.json {
                print_verify_report(&vr);
            }
            Some(vr)
        } else {
            None
        }
    } else {
        if a.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
        } else {
            println!("maps:  {}", out.display());
            print_build_report(&report);
        }
        None
    };
    if let Some(vr) = &vrep {
        if !vr.ok {
            return Err("verification failed".into());
        }
    }
    Ok(())
}

pub fn export_dry_run(o: &ExportOptions, json_out: bool) -> Result<(), String> {
    let meta = SceneMeta::load(&o.maps).map_err(|e| e.to_string())?;
    if let Some(s) = &o.trees {
        merna_core::tree::parse(s).map_err(|e| format!("--trees: {e}"))?;
    }
    let mut dims: Option<(u32, u32)> = None;
    for name in ["height.png", "water.png", "materials.png", "biomes.png"] {
        let p = o.maps.join(name);
        let r = merna_core::png::RowReader::open(&p).map_err(|e| e.to_string())?;
        let d = (r.width(), r.height());
        if let Some(prev) = dims {
            if prev != d {
                return Err(format!(
                    "{name} is {}x{} but height.png is {}x{}",
                    d.0, d.1, prev.0, prev.1
                ));
            }
        } else {
            dims = Some(d);
        }
    }
    let (w, h) = dims.ok_or("no maps found")?;
    let nrgx = w.div_ceil(512) as usize;
    let nrgz = h.div_ceil(512) as usize;
    let ncx = w.div_ceil(16) as usize;
    let ncz = h.div_ceil(16) as usize;
    let (regions, chunks, skipped) = if !o.regions.is_empty() || o.region_range.is_some() {
        let mut planned = Vec::new();
        for rz in 0..nrgz as i32 {
            for rx in 0..nrgx as i32 {
                let hit = o.regions.contains(&(rx, rz))
                    || o.region_range.map_or(false, |((x1, z1), (x2, z2))| {
                        rx >= x1.min(x2) && rx <= x1.max(x2) && rz >= z1.min(z2) && rz <= z1.max(z2)
                    });
                if hit {
                    planned.push((rx, rz));
                }
            }
        }
        let skipped = planned
            .iter()
            .filter(|(rx, rz)| !o.force && merna_core::region_path(&o.out, *rx, *rz).is_file())
            .count();
        let chunks: usize = planned
            .iter()
            .map(|&(rx, rz)| {
                let cx0 = (rx as usize * 32).min(ncx);
                let cx1 = ((rx as usize + 1) * 32).min(ncx);
                let cz0 = (rz as usize * 32).min(ncz);
                let cz1 = ((rz as usize + 1) * 32).min(ncz);
                (cx1 - cx0) * (cz1 - cz0)
            })
            .sum();
        (planned.len(), chunks, skipped)
    } else {
        let skipped = (0..nrgz as i32)
            .flat_map(|rz| (0..nrgx as i32).map(move |rx| (rx, rz)))
            .filter(|(rx, rz)| !o.force && merna_core::region_path(&o.out, *rx, *rz).is_file())
            .count();
        (nrgx * nrgz, ncx * ncz, skipped)
    };
    let plan = json!({
        "dry_run": true,
        "scene": meta.id,
        "width": w,
        "height": h,
        "chunks": chunks,
        "regions": regions,
        "regions_skipped": skipped,
        "out": o.out.display().to_string(),
        "threads": o.threads.unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0)),
        "compression": o.compression,
        "trees": o.trees,
        "force": o.force,
    });
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&plan).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "dry run: {}  {}x{} blocks  {} chunks in {} region(s) ({} already exist{})",
            meta.id,
            w,
            h,
            chunks,
            regions,
            skipped,
            if skipped > 0 && !o.force {
                ", would be skipped"
            } else {
                ""
            }
        );
        println!(
            "  out: {}  threads: {}  compression: {}",
            o.out.display(),
            plan["threads"],
            o.compression
        );
        println!("  nothing was written (--dry-run)");
    }
    Ok(())
}
