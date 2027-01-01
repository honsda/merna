use crate::*;

pub(crate) fn trees_combo(ui: &mut egui::Ui, id: &str, trees: &mut String) {
    let shown = if trees.is_empty() {
        "scene default"
    } else {
        trees.as_str()
    };
    egui::ComboBox::from_id_salt(id)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (value, label) in TREE_CHOICES {
                ui.selectable_value(trees, value.to_string(), label);
            }
        });
}

pub(crate) fn section<R>(
    ui: &mut egui::Ui,
    title: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    ui.add_space(8.0);
    ui.label(RichText::new(title).strong().size(14.0));
    ui.add_space(2.0);
    let r = egui::Frame::group(ui.style())
        .inner_margin(egui::Margin::same(10))
        .show(ui, add)
        .inner;
    ui.add_space(2.0);
    r
}

pub(crate) fn outcome_body(ui: &mut egui::Ui, o: &Outcome) {
    if o.cancelled {
        ui.label(
            RichText::new("Cancelled — the export stopped before finishing.")
                .color(AMBER)
                .strong(),
        );
        return;
    }
    if let Some(e) = &o.error {
        ui.label(RichText::new(format!("FAILED: {e}")).color(RED).strong());
        if let Some(r) = &o.report {
            // Export succeeded but the follow-up verification could not run.
            ui.label(
                RichText::new(format!(
                    "Exported {} — {} chunks in {} region(s), {:.2} MB, {:.0} ms",
                    r.scene,
                    r.chunks,
                    r.regions_written,
                    r.bytes_written as f64 / (1024.0 * 1024.0),
                    r.elapsed_ms
                ))
                .color(GREEN),
            );
        }
        return;
    }

    let mut details: Vec<String> = Vec::new();
    if let Some(r) = &o.report {
        ui.label(
            RichText::new(format!(
                "Exported {} — {} chunks in {} region(s), {:.2} MB, {:.0} ms ({:.0} chunks/s)  ·  world: {}",
                r.scene,
                r.chunks,
                r.regions_written,
                r.bytes_written as f64 / (1024.0 * 1024.0),
                r.elapsed_ms,
                r.chunks_per_sec,
                r.out
            ))
            .color(GREEN)
            .strong(),
        );
        details.push(format!(
            "spawn: x {}  y {}  z {}",
            r.spawn.0, r.spawn.1, r.spawn.2
        ));
        details.push(format!("seed: {}", r.seed));
        details.push(format!(
            "threads: {}   compression level: {}",
            r.threads, r.compression
        ));
        if r.bytes_written > 0 {
            details.push(format!(
                "payload: {:.2} MB compressed ({:.1}% of the region files; the rest is headers and 4 KiB sector padding)",
                r.payload_bytes as f64 / (1024.0 * 1024.0),
                r.payload_bytes as f64 * 100.0 / r.bytes_written as f64
            ));
        }
        details.push(format!(
            "level.dat: {}",
            if r.level_dat {
                "written"
            } else {
                "not written"
            }
        ));
        if let Some(t) = &r.trees {
            details.push(format!("trees: {t}"));
        }
        if r.regions_skipped > 0 {
            details.push(format!(
                "{} existing region(s) left untouched (overwrite is off)",
                r.regions_skipped
            ));
        }
    }
    if let Some(v) = &o.verify {
        let (color, title) = match (v.ok, o.kind == JobKind::Export) {
            (true, true) => (GREEN, "Verification passed"),
            (true, false) => (GREEN, "World verified"),
            (false, _) => (RED, "Verification FAILED"),
        };
        ui.label(
            RichText::new(format!(
                "{title} — {} world chunks / {} map chunks, {} missing, {} extra · {} blocks checked, {} mismatches · {} heightmap mismatches · {} biome cells, {} mismatches",
                v.world_chunks,
                v.map_chunks,
                v.missing_chunks,
                v.extra_chunks,
                v.blocks_checked,
                v.block_mismatches,
                v.heightmap_mismatches,
                v.biome_cells_checked,
                v.biome_mismatches
            ))
            .color(color)
            .strong(),
        );
        if let Some(rr) = &v.reference {
            let (rc, verdict) = if rr.ok {
                (GREEN, "OK")
            } else {
                (RED, "FAILED")
            };
            ui.label(
                RichText::new(format!(
                    "vs WorldPainter reference: {verdict} — {} chunks compared · top height mismatches {} · top block mismatches {} (mesa strata skipped {}) · water top mismatches {} (decorated skipped {}) · biome cell mismatches {} · missing {} / {}",
                    rr.chunks_compared,
                    rr.top_height_mismatches,
                    rr.top_block_mismatches,
                    rr.mesa_strata_skipped,
                    rr.water_top_mismatches,
                    rr.water_top_decorated_skipped,
                    rr.biome_cell_mismatches,
                    rr.missing_in_world,
                    rr.missing_in_reference
                ))
                .color(rc),
            );
            details.push(format!("reference world chunks: {}", rr.ref_chunks));
        }
        details.push(format!("verify time: {:.0} ms", v.elapsed_ms));
        details.push(format!("total time: {:.0} ms", o.elapsed_ms));
    }

    if details.is_empty() {
        return;
    }
    let notes = o.verify.as_ref().map(|v| v.meta_errors.len()).unwrap_or(0);
    let samples = o
        .verify
        .as_ref()
        .and_then(|v| v.reference.as_ref())
        .map(|r| r.samples.len())
        .unwrap_or(0);
    egui::CollapsingHeader::new(format!(
        "Details ({notes} notes, {samples} reference samples)"
    ))
    .default_open(false)
    .show(ui, |ui| {
        for d in &details {
            ui.label(RichText::new(d).small().color(MUTED));
        }
        if let Some(v) = &o.verify {
            for s in v.meta_errors.iter().take(20) {
                ui.label(RichText::new(s).monospace().small());
            }
            if let Some(rr) = &v.reference {
                for s in rr.samples.iter().take(12) {
                    ui.label(RichText::new(s).monospace().small());
                }
            }
        }
    });
}

pub(crate) fn fmt_bytes(n: u64) -> String {
    if n >= 1024 * 1024 {
        format!("{:.2} MB", n as f64 / (1024.0 * 1024.0))
    } else if n >= 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{n} B")
    }
}

pub(crate) fn parent_dir(path: &str) -> Option<PathBuf> {
    let p = Path::new(path.trim());
    if p.is_dir() {
        Some(p.to_path_buf())
    } else {
        p.parent().filter(|d| d.is_dir()).map(|d| d.to_path_buf())
    }
}

pub(crate) fn sanitize_folder_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let s = s.trim().trim_matches('.').to_string();
    if s.is_empty() {
        "merna_world".into()
    } else {
        s
    }
}

pub(crate) fn minecraft_saves_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(".minecraft").join("saves"))
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join("Library/Application Support/minecraft/saves"))
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".minecraft").join("saves"))
    }
}

pub(crate) fn open_folder(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
}
