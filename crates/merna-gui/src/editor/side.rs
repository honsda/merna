use super::*;

pub fn side_title(ui: &mut egui::Ui, text: &str) {
    ui.add_space(10.0);
    ui.label(
        RichText::new(text)
            .strong()
            .size(12.0)
            .color(Color32::from_rgb(150, 178, 225)),
    );
    ui.add_space(2.0);
}

pub fn editor_world_ui(ui: &mut egui::Ui, ed: &mut Editor, actions: &mut Vec<Act>) {
    side_title(ui, "WORLD");
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("New world…")
            .on_hover_text("Start a new flat world and paint it from scratch")
            .clicked()
        {
            actions.push(Act::NewWorld);
        }
        if ui
            .button("Open…")
            .on_hover_text("Load a scene folder (four PNG maps + meta.js / meta.json)")
            .clicked()
        {
            actions.push(Act::Open);
        }
        if ui
            .button("Save")
            .on_hover_text(
                "Save the scene: height.png, water.png, materials.png, biomes.png and meta.json",
            )
            .clicked()
        {
            actions.push(Act::Save);
        }
        if ui.button("Save as…").clicked() {
            actions.push(Act::SaveAs);
        }
    });
    let w = &ed.world;
    let name = if w.title.is_empty() || w.title.eq_ignore_ascii_case(&w.id) {
        w.id.clone()
    } else {
        format!("{} — {}", w.id, w.title)
    };
    ui.add(egui::Label::new(RichText::new(name).strong()).truncate());
    let chunks = (w.width as u64).div_ceil(16) * (w.height as u64).div_ceil(16);
    ui.label(
        RichText::new(format!(
            "{} × {} blocks · {} chunks",
            w.width, w.height, chunks
        ))
        .small()
        .color(MUTED),
    );
    let mut hmin = f32::MAX;
    let mut hmax = f32::MIN;
    let mut wet = 0usize;
    for i in 0..w.heights.len() {
        let h = w.heights[i];
        hmin = hmin.min(h);
        hmax = hmax.max(h);
        if w.water[i] > h {
            wet += 1;
        }
    }
    let wet_pct = 100.0 * wet as f32 / w.heights.len().max(1) as f32;
    ui.label(
        RichText::new(format!(
            "height {} to {} Y · water on {:.1}% of columns",
            hmin.round() as i32,
            hmax.round() as i32,
            wet_pct
        ))
        .small()
        .color(MUTED),
    );
    ui.add_space(4.0);
    egui::CollapsingHeader::new(RichText::new("Caves").strong())
        .default_open(ed.world.caves.enabled)
        .show(ui, |ui| {
            let mut changed = false;
            {
                let c = &mut ed.world.caves;
                changed |= ui
                    .checkbox(&mut c.enabled, "Carve caves")
                    .on_hover_text("Deterministic 3D noise caves, written below the surface only")
                    .changed();
                egui::ComboBox::from_id_salt("cave_style")
                    .selected_text(c.style.label())
                    .show_ui(ui, |ui| {
                        for style in CaveStyle::ALL {
                            changed |= ui
                                .selectable_value(&mut c.style, style, style.label())
                                .changed();
                        }
                    });
                changed |= ui
                    .add(
                        egui::Slider::new(&mut c.density, 1..=100)
                            .text("density %")
                            .clamping(egui::SliderClamping::Always),
                    )
                    .changed();
                changed |= ui
                    .add(egui::Slider::new(&mut c.min_y, -64..=250).text("bottom Y"))
                    .changed();
                changed |= ui
                    .add(egui::Slider::new(&mut c.max_y, -63..=250).text("top Y"))
                    .changed();
                if c.max_y <= c.min_y {
                    c.max_y = c.min_y + 1;
                }
                let mut lava = c.lava_level != CaveSettings::NO_LAVA;
                if ui
                    .checkbox(&mut lava, "Lava below Y")
                    .on_hover_text("Fill carved caves at or below this Y with lava")
                    .changed()
                {
                    c.lava_level = if lava { -54 } else { CaveSettings::NO_LAVA };
                    changed = true;
                }
                if lava {
                    changed |= ui
                        .add(egui::Slider::new(&mut c.lava_level, -64..=64).text("lava Y"))
                        .changed();
                }
                ui.label(
                    RichText::new(
                        "Caves keep the top two blocks solid, so heightmaps and trees stay valid. \
                         Underground biomes paint their floor/ceiling blocks on the carved surfaces.",
                    )
                    .small()
                    .color(MUTED),
                );
            }
            if changed {
                ed.mark_dirty();
            }
        });
    if let Some(d) = &ed.saved_dir {
        ui.add(
            egui::Label::new(
                RichText::new(format!("scene folder: {}", d.display()))
                    .small()
                    .color(MUTED),
            )
            .truncate(),
        );
    }
    if let Some((msg, is_err)) = &ed.status {
        ui.add_space(2.0);
        ui.label(
            RichText::new(msg)
                .small()
                .color(if *is_err { RED } else { GREEN }),
        );
    }

    side_title(ui, "HISTORY & VIEW");
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                !ed.undo.is_empty(),
                egui::Button::new(format!("Undo ({})", ed.undo.len())),
            )
            .on_hover_text("Ctrl+Z")
            .clicked()
        {
            actions.push(Act::Undo);
        }
        if ui
            .add_enabled(
                !ed.redo.is_empty(),
                egui::Button::new(format!("Redo ({})", ed.redo.len())),
            )
            .on_hover_text("Ctrl+Y")
            .clicked()
        {
            actions.push(Act::Redo);
        }
        if ui.button("Fit view").clicked() {
            actions.push(Act::Fit);
        }
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut ed.show_3d, "Split view (2D + 3D)")
            .on_hover_text(
                "Paint on the left, orbit the read-only 3D preview on the right; drag the divider to resize",
            );
        if ed.show_3d && ui.button("Reset camera").clicked() {
            ed.cam3d.reset();
        }
        view_settings_menu(ui, ed);
    });
    ui.horizontal(|ui| {
        if ui
            .button("Pack zip...")
            .on_hover_text("Tint imported structure/tree blocks from a resource-pack zip")
            .clicked()
        {
            ed.pick_pack(true);
        }
        if ui
            .button("Pack folder...")
            .on_hover_text("Tint imported blocks from an unzipped resource pack")
            .clicked()
        {
            ed.pick_pack(false);
        }
        if ui
            .button("Use vanilla")
            .on_hover_text("Tint imported blocks from your installed Minecraft client textures")
            .clicked()
        {
            ed.begin_vanilla();
        }
        if ed.pack.is_some() && ui.button("Unload pack").clicked() {
            ed.unload_pack();
        }
    });
    if ed.pack_loading() {
        ui.label(
            RichText::new("Loading resource pack...")
                .small()
                .color(MUTED),
        );
    } else if let Some(p) = &ed.pack {
        ui.label(
            RichText::new(format!("Pack: {}", p.name))
                .small()
                .color(GREEN),
        );
    } else if let Some(src) = &ed.pack_source {
        ui.label(
            RichText::new(format!(
                "Pack: {}",
                src.file_name().unwrap_or_default().to_string_lossy()
            ))
            .small()
            .color(MUTED),
        );
    }
    if let Some(e) = &ed.pack_error {
        ui.label(RichText::new(e).small().color(RED));
    }
    ui.label(
        RichText::new(if ed.show_3d {
            "Left half paints · the 3D half is read-only (drag orbits, right-drag pans, wheel zooms)"
        } else {
            "Left button paints · right/middle drag pans · wheel zooms around the cursor"
        })
        .small()
        .color(MUTED),
    );
}

pub fn editor_export_ui(
    ui: &mut egui::Ui,
    ed: &mut Editor,
    out: &mut String,
    out_auto: &mut Option<String>,
    force: &mut bool,
    verify_after: &mut bool,
    mc_version: &mut String,
    trees: &mut String,
) {
    side_title(ui, "EXPORT TO MINECRAFT");
    if ui
        .add(
            egui::TextEdit::singleline(out)
                .desired_width(f32::INFINITY)
                .hint_text("output world folder (gets region/*.mca + level.dat)"),
        )
        .changed()
    {
        // Typing or pasting a path makes it the user's choice.
        *out_auto = None;
    }
    ui.horizontal(|ui| {
        if ui
            .button("Minecraft saves")
            .on_hover_text("Set the output to %APPDATA%\\.minecraft\\saves\\<world> so the world shows up in Minecraft")
            .clicked()
        {
            if let Some(saves) = crate::minecraft_saves_dir() {
                *out = saves
                    .join(crate::sanitize_folder_name(&ed.world.id))
                    .display()
                    .to_string();
                *out_auto = None;
            }
        }
        if ui.button("Browse…").clicked() {
            let mut dlg = rfd::FileDialog::new().set_title("Choose output world directory");
            if let Some(p) = crate::parent_dir(out) {
                dlg = dlg.set_directory(p);
            }
            if let Some(dir) = dlg.pick_folder() {
                *out = dir.display().to_string();
                *out_auto = None;
            }
        }
    });
    ui.checkbox(force, "Overwrite existing regions")
        .on_hover_text(
            "Without this, regions whose .mca already exists are skipped, so a rerun resumes.",
        );
    ui.checkbox(verify_after, "Verify after export")
        .on_hover_text("Check the written world block-for-block against the maps (and the reference world, if set).");
    ui.horizontal(|ui| {
        ui.label(RichText::new("Minecraft").color(MUTED));
        egui::ComboBox::from_id_salt("editor_mcv_combo")
            .selected_text(mc_version.clone())
            .show_ui(ui, |ui| {
                for v in merna_core::MC_VERSIONS {
                    ui.selectable_value(
                        mc_version,
                        v.name.to_string(),
                        format!("{}  (DataVersion {})", v.name, v.data_version),
                    );
                }
            });
    })
    .response
    .on_hover_text(
        "level.dat target version. A world tagged for an older release opens in that release \
         and every newer one (the game upgrades it on load); newer tags are refused by older games.",
    );
    ui.horizontal(|ui| {
        ui.label(RichText::new("Trees").color(MUTED));
        crate::trees_combo(ui, "editor_trees_combo", trees);
    })
    .response
    .on_hover_text(
        "Deterministic tree scatter over dry, flat grass/podzol columns (oak, birch, spruce or \
         mixed; 4 % by default). Trees are derived from the seed, not painted.",
    );
    if out.trim().is_empty() {
        ui.label(
            RichText::new("Tip: pick an empty folder, or use “Minecraft saves” to export straight into the game.")
                .small()
                .color(MUTED),
        );
    }
}
