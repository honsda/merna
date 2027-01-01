use super::*;

pub fn cmd_script(a: ScriptArgs) -> Result<(), String> {
    match a.cmd {
        ScriptCmd::Run {
            file,
            dry_run,
            json,
        } => {
            let run = merna_script::run_file(&file)?;
            let base = file.parent().unwrap_or_else(|| Path::new("."));
            if dry_run {
                for p in &run.pipelines {
                    println!("{}", p.to_toml());
                }
                return Ok(());
            }
            let mut lines = run.prints;
            let mut failed: Option<String> = None;
            for p in &run.pipelines {
                let (_, report) = p.run(base)?;
                lines.extend(report.lines);
                if let Some(vr) = &report.verify {
                    if !vr.ok {
                        failed = Some(format!(
                            "verify failed: {} block mismatches, {} heightmap mismatches",
                            vr.block_mismatches, vr.heightmap_mismatches
                        ));
                    }
                }
            }
            if json {
                println!("{}", json!({ "ok": failed.is_none(), "lines": lines }));
            } else {
                for line in &lines {
                    println!("{line}");
                }
            }
            if let Some(msg) = failed {
                return Err(msg);
            }
            Ok(())
        }
        ScriptCmd::Check { file } => {
            let run = merna_script::run_file(&file)?;
            for p in &run.pipelines {
                let scene = match &p.scene {
                    merna_script::SceneSource::New {
                        id, width, height, ..
                    } => format!("new scene {id:?} {width}x{height}"),
                    merna_script::SceneSource::Open { dir } => format!("open {}", dir.display()),
                };
                println!("{} steps on {scene}", p.steps.len());
                for (i, step) in p.steps.iter().enumerate() {
                    println!("  {:>2}. {}", i + 1, step_line(step));
                }
            }
            println!(
                "{} pipeline(s) parsed, nothing written",
                run.pipelines.len()
            );
            Ok(())
        }
        ScriptCmd::Show { file } => {
            let run = merna_script::run_file(&file)?;
            for (i, p) in run.pipelines.iter().enumerate() {
                if i > 0 {
                    println!();
                }
                print!("{}", p.to_toml());
            }
            Ok(())
        }
        ScriptCmd::Emit { file, target, out } => {
            if target != "wpscript" {
                return Err(format!(
                    "emit: unknown target {target:?} (supported: wpscript)"
                ));
            }
            let run = merna_script::run_file(&file)?;
            let base = file.parent().unwrap_or_else(|| Path::new("."));
            let out = out.unwrap_or_else(|| {
                let stem = file
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "script".into());
                base.join(format!("{stem}-wpscript"))
            });
            let name = file
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| file.display().to_string());
            for (i, p) in run.pipelines.iter().enumerate() {
                let dir = if i == 0 {
                    out.clone()
                } else {
                    out.join(format!("scene{}", i + 1))
                };
                let rep = merna_script::emit(p, base, &dir, &name)?;
                println!("wrote {}", rep.script.display());
                println!("  heights: {}", rep.heights.display());
                for line in &rep.carried {
                    println!("  carried: {line}");
                }
                for line in &rep.skipped {
                    println!("  skipped: {line}");
                }
            }
            Ok(())
        }
    }
}

pub fn step_line(step: &merna_script::Step) -> String {
    use merna_script::Step;
    match step {
        Step::HeightSet { rect, height } => {
            format!("height_set {:?} -> {height}", rect_array(*rect))
        }
        Step::HeightAdd { rect, delta } => format!("height_add {:?} {delta:+}", rect_array(*rect)),
        Step::Noise {
            rect,
            amplitude,
            scale,
            seed,
            octaves,
        } => format!(
            "noise {:?} amplitude {amplitude} scale {scale} seed {seed} octaves {octaves}",
            rect_array(*rect)
        ),
        Step::Terrain { rect, material } => {
            format!("terrain {:?} {material}", rect_array(*rect))
        }
        Step::Water { rect, level } => match level {
            Some(l) => format!("water {:?} level {l}", rect_array(*rect)),
            None => format!("water {:?} drained", rect_array(*rect)),
        },
        Step::Biome { rect, biome } => format!("biome {:?} {biome}", rect_array(*rect)),
        Step::Filter {
            above,
            below,
            only_on,
            set_terrain,
            add_height,
        } => {
            let mut parts = Vec::new();
            if let Some(a) = above {
                parts.push(format!("above {a}"));
            }
            if let Some(b) = below {
                parts.push(format!("below {b}"));
            }
            if let Some(m) = only_on {
                parts.push(format!("only_on {m}"));
            }
            if let Some(m) = set_terrain {
                parts.push(format!("set {m}"));
            }
            if let Some(d) = add_height {
                parts.push(format!("height {d:+}"));
            }
            format!("filter {}", parts.join(", "))
        }
        Step::Tree {
            rect,
            kind,
            spacing,
            density,
        } => {
            let mut line = format!("tree {:?} kind {kind}", rect_array(*rect));
            if *spacing > 1 {
                line += &format!(" spacing {spacing}");
            }
            if *density < 100 {
                line += &format!(" density {density}%");
            }
            line
        }
        Step::Stamp {
            key, x, z, offset, ..
        } => format!("stamp {key} at ({x}, {z}) {offset:+}"),
        Step::Note { message } => format!("note {message}"),
        Step::Feature { def } => format!(
            "feature {} ({:?}, density {}%, spacing {})",
            def.id, def.kind, def.density, def.spacing
        ),
        Step::UseFeature {
            biome,
            feature,
            density,
            spacing,
            weight,
            offset,
        } => {
            let mut parts = vec![format!("use_feature {feature} in {biome}")];
            if let Some(d) = density {
                parts.push(format!("density {d}%"));
            }
            if let Some(s) = spacing {
                parts.push(format!("spacing {s}"));
            }
            if let Some(w) = weight {
                parts.push(format!("weight {w}"));
            }
            if let Some(o) = offset {
                parts.push(format!("offset {o:+}"));
            }
            parts.join(", ")
        }
        Step::Texture {
            name,
            base,
            color,
            file,
        } => {
            let mut line = format!("texture custom:{name} base {base} colour {color:?}");
            if let Some(f) = file {
                line += &format!(" file {}", f.display());
            }
            line
        }
        Step::Save { dir } => format!("save {}", dir.display()),
        Step::Datapack { dir } => format!("datapack {}", dir.display()),
        Step::Export {
            out,
            mc_version,
            seed,
            verify,
        } => {
            let mut parts = vec![format!("export {}", out.display())];
            if let Some(v) = mc_version {
                parts.push(format!("mc {v}"));
            }
            if let Some(s) = seed {
                parts.push(format!("seed {s}"));
            }
            if *verify {
                parts.push("verify".into());
            }
            parts.join(", ")
        }
    }
}

pub fn rect_array(r: merna_script::Rect) -> [i32; 4] {
    [r.x0, r.z0, r.x1, r.z1]
}
