use super::*;

pub fn split_biome_key(key: &str) -> (String, String) {
    match key.split_once(':') {
        Some((ns, path)) => (ns.to_string(), path.to_string()),
        None => ("minecraft".to_string(), key.to_string()),
    }
}

pub fn join_biome_key(ns: &str, path: &str) -> String {
    let ns = ns.trim().trim_matches(':');
    let path = path.trim().trim_matches(':');
    if ns.is_empty() || ns.eq_ignore_ascii_case("minecraft") {
        path.to_string()
    } else {
        format!("{ns}:{path}")
    }
}

pub fn is_vanilla_biome(key: &str) -> bool {
    let (ns, path) = split_biome_key(key);
    ns.eq_ignore_ascii_case("minecraft") && vanilla_biome(&path).is_some()
}

pub fn unique_biome_key(world: &WorldMap, ns: &str, base: &str) -> String {
    let taken = |path: &str| {
        world.biomes.iter().any(|b| {
            let (bns, bpath) = split_biome_key(&b.key);
            bns.eq_ignore_ascii_case(ns) && bpath.eq_ignore_ascii_case(path)
        })
    };
    if !taken(base) {
        return base.to_string();
    }
    for n in 2u32.. {
        let candidate = format!("{base}_{n}");
        if !taken(&candidate) {
            return candidate;
        }
    }
    base.to_string()
}

pub fn next_biome_id(world: &WorldMap) -> u16 {
    let max = world.biomes.iter().map(|b| b.id).max().unwrap_or(0);
    match max.checked_add(1) {
        Some(id) if !world.biomes.iter().any(|b| b.id == id) => id,
        _ => (0..=u16::MAX)
            .find(|id| !world.biomes.iter().any(|b| b.id == *id))
            .unwrap_or(u16::MAX),
    }
}

pub fn add_biome(ed: &mut Editor) -> Result<usize, String> {
    if ed.world.biomes.len() >= 256 {
        return Err("A scene can hold at most 256 biomes.".into());
    }
    let key = unique_biome_key(&ed.world, "minecraft", "new_biome");
    let id = next_biome_id(&ed.world);
    let style = BiomeStyle::for_key(&key);
    ed.world.biomes.push(world::BiomeRow {
        key,
        id,
        name: "New biome".into(),
        style,
    });
    let idx = ed.world.biomes.len() - 1;
    ed.biome = idx;
    ed.mark_dirty();
    Ok(idx)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum CavePreset {
    LushCaves,
    DripstoneCaves,
    DeepDark,
    Custom,
}

impl CavePreset {
    pub fn key(self) -> &'static str {
        match self {
            CavePreset::LushCaves => "lush_caves",
            CavePreset::DripstoneCaves => "dripstone_caves",
            CavePreset::DeepDark => "deep_dark",
            CavePreset::Custom => "cave_biome",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            CavePreset::LushCaves => "Lush caves (vanilla 1.18.2)",
            CavePreset::DripstoneCaves => "Dripstone caves (vanilla 1.18.2)",
            CavePreset::DeepDark => "Deep dark (1.19+ style)",
            CavePreset::Custom => "Blank cave biome",
        }
    }

    pub fn short_label(self) -> &'static str {
        match self {
            CavePreset::LushCaves => "Lush caves",
            CavePreset::DripstoneCaves => "Dripstone caves",
            CavePreset::DeepDark => "Deep dark",
            CavePreset::Custom => "Blank",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            CavePreset::LushCaves => {
                "Vanilla lush caves: id 50, Y -64..32, moss block floor on 65% of the cave surfaces"
            }
            CavePreset::DripstoneCaves => {
                "Vanilla dripstone caves: id 49, Y -64..40, dripstone floor on 45% of the surfaces"
            }
            CavePreset::DeepDark => {
                "Deep dark: dark colours, Y -64..-8 deepslate range, no sculk floor (1.18.2-safe)"
            }
            CavePreset::Custom => {
                "Keep this biome's look and only turn it into an underground biome"
            }
        }
    }
}

pub fn apply_cave_preset(
    world: &mut WorldMap,
    sel: usize,
    preset: CavePreset,
) -> Result<String, String> {
    if sel >= world.biomes.len() {
        return Err("No biome selected.".into());
    }
    match preset {
        CavePreset::LushCaves | CavePreset::DripstoneCaves => {
            if !apply_vanilla_biome(world, sel, preset.key()) {
                return Err("That vanilla cave biome is not available.".into());
            }
        }
        CavePreset::DeepDark => {
            let key = if world.biomes[sel].key.eq_ignore_ascii_case("deep_dark") {
                world.biomes[sel].key.clone()
            } else {
                unique_biome_key(world, "minecraft", "deep_dark")
            };
            let row = &mut world.biomes[sel];
            row.key = key;
            row.name = "Deep Dark (1.19+ style)".into();
            row.style = BiomeStyle::deep_dark();
        }
        CavePreset::Custom => {
            // Keep the colours, ground mix and features; only make the biome underground.
            world.biomes[sel].style.under = BiomeStyle::for_key("cave_biome").under;
        }
    }
    Ok(world.biomes[sel].name.clone())
}

pub fn add_underground_biome(ed: &mut Editor, preset: CavePreset) -> Result<usize, String> {
    if ed.world.biomes.len() >= 256 {
        return Err("A scene can hold at most 256 biomes.".into());
    }
    let base = preset.key();
    // Vanilla keys must keep their fixed id when it is free; everything else takes the next id.
    let vanilla = vanilla_biome(base).filter(|v| {
        !ed.world
            .biomes
            .iter()
            .any(|b| b.key == base || b.id == v.id)
    });
    let (key, id) = match vanilla {
        Some(v) => (base.to_string(), v.id),
        None => (
            unique_biome_key(&ed.world, "minecraft", base),
            next_biome_id(&ed.world),
        ),
    };
    let style = BiomeStyle::for_key(base);
    let name = match preset {
        CavePreset::LushCaves => "Lush Caves".to_string(),
        CavePreset::DripstoneCaves => "Dripstone Caves".to_string(),
        CavePreset::DeepDark => "Deep Dark (1.19+ style)".to_string(),
        CavePreset::Custom => "Cave biome".to_string(),
    };
    ed.world.biomes.push(world::BiomeRow {
        key,
        id,
        name,
        style,
    });
    let idx = ed.world.biomes.len() - 1;
    ed.biome = idx;
    ed.biome_tab = BiomeTab::Underground;
    ed.mark_dirty();
    Ok(idx)
}

pub fn duplicate_biome(ed: &mut Editor, sel: usize) -> Result<usize, String> {
    if ed.world.biomes.len() >= 256 {
        return Err("A scene can hold at most 256 biomes.".into());
    }
    if ed.world.biomes.is_empty() {
        return Err("No biome to copy.".into());
    }
    let sel = sel.min(ed.world.biomes.len() - 1);
    let src = ed.world.biomes[sel].clone();
    let (ns, path) = split_biome_key(&src.key);
    let base = format!("{path}_copy");
    let new_path = unique_biome_key(&ed.world, &ns, &base);
    let key = join_biome_key(&ns, &new_path);
    let id = next_biome_id(&ed.world);
    ed.world.biomes.push(world::BiomeRow {
        key,
        id,
        name: format!("{} copy", src.name),
        style: src.style,
    });
    let idx = ed.world.biomes.len() - 1;
    ed.biome = idx;
    ed.mark_dirty();
    Ok(idx)
}

pub fn apply_vanilla_biome(world: &mut WorldMap, sel: usize, resource: &str) -> bool {
    if sel >= world.biomes.len() {
        return false;
    }
    let Some(v) = vanilla_biome(resource) else {
        return false;
    };
    let taken = world
        .biomes
        .iter()
        .enumerate()
        .any(|(i, b)| i != sel && b.id == v.id);
    let new_id = if taken { next_biome_id(world) } else { v.id };
    let row = &mut world.biomes[sel];
    row.key = v.key.to_string();
    row.id = new_id;
    row.name = v.name.to_string();
    row.style = v.style();
    true
}

pub fn remove_biome(ed: &mut Editor, sel: usize) -> bool {
    if ed.world.biomes.len() <= 1 {
        return false;
    }
    let sel = sel.min(ed.world.biomes.len() - 1);
    ed.world.biomes.remove(sel);
    for b in ed.world.biome.iter_mut() {
        if *b as usize == sel {
            *b = 0;
        } else if *b as usize > sel {
            *b -= 1;
        }
    }
    ed.biome = ed.biome.min(ed.world.biomes.len() - 1);
    ed.mark_dirty();
    true
}

pub fn view_settings_menu(ui: &mut egui::Ui, ed: &mut Editor) {
    ui.menu_button("View settings", |ui| {
        ui.checkbox(&mut ed.view_textures, "Minecraft textures")
            .on_hover_text(
                "Use the loaded resource pack's real block textures on terrain and water",
            );
        ui.checkbox(&mut ed.view_lighting, "Lighting")
            .on_hover_text("Shade faces by direction; off draws flat, evenly lit colours");
        ui.separator();
        ui.label(
            RichText::new(if ed.pack.is_some() {
                "Textures come from the loaded pack."
            } else {
                "Load a pack or use vanilla textures to enable texturing."
            })
            .small()
            .color(MUTED),
        );
    });
}

pub fn biome_label(b: &world::BiomeRow) -> String {
    if b.style.under.enabled {
        format!("{} ({}, underground)", b.name, b.id)
    } else {
        format!("{} ({})", b.name, b.id)
    }
}

pub fn biome_editor_panel(ui: &mut egui::Ui, ctx: &egui::Context, ed: &mut Editor) {
    if ed.world.biomes.is_empty() {
        ui.label("This scene has no biomes to edit.");
        return;
    }
    let sel = ed.biome.min(ed.world.biomes.len() - 1);
    ui.horizontal_wrapped(|ui| {
        let mut pick = sel;
        egui::ComboBox::from_id_salt("biome_pick")
            .width(170.0)
            .selected_text(biome_label(&ed.world.biomes[sel]))
            .show_ui(ui, |ui| {
                for (i, b) in ed.world.biomes.iter().enumerate() {
                    ui.selectable_value(&mut pick, i, biome_label(b));
                }
            });
        if pick != sel {
            ed.biome = pick;
        }
        if ui
            .button("New biome")
            .on_hover_text("Add a custom biome and edit it here")
            .clicked()
        {
            match add_biome(ed) {
                Ok(idx) => {
                    let name = ed.world.biomes[idx].name.clone();
                    ed.status = Some((format!("Created biome {name}."), false));
                }
                Err(e) => ed.status = Some((e, true)),
            }
        }
        let mut add_cave: Option<CavePreset> = None;
        ui.menu_button("Add underground...", |ui| {
            ui.label(RichText::new("Cave biomes").small().color(MUTED));
            for preset in [
                CavePreset::LushCaves,
                CavePreset::DripstoneCaves,
                CavePreset::DeepDark,
                CavePreset::Custom,
            ] {
                if ui.button(preset.label()).clicked() {
                    add_cave = Some(preset);
                    ui.close_menu();
                }
            }
        })
        .response
        .on_hover_text("Add a cave biome with its Y range, floor block and surface biome ready to edit");
        if let Some(preset) = add_cave {
            match add_underground_biome(ed, preset) {
                Ok(idx) => {
                    let name = ed.world.biomes[idx].name.clone();
                    ed.status = Some((format!("Added underground biome {name}."), false));
                }
                Err(e) => ed.status = Some((e, true)),
            }
        }
        if ui
            .button("Duplicate")
            .on_hover_text("Copy the selected biome's colours, features and ground mix")
            .clicked()
        {
            let sel = ed.biome.min(ed.world.biomes.len() - 1);
            match duplicate_biome(ed, sel) {
                Ok(idx) => {
                    let name = ed.world.biomes[idx].name.clone();
                    ed.status = Some((format!("Duplicated biome as {name}."), false));
                }
                Err(e) => ed.status = Some((e, true)),
            }
        }
        if ed.world.biomes.len() > 1
            && ui
                .button("Delete biome")
                .on_hover_text(
                    "Remove the selected biome; columns painted with it fall back to the first biome.",
                )
                .clicked()
        {
            let sel = ed.biome.min(ed.world.biomes.len() - 1);
            let name = ed.world.biomes[sel].name.clone();
            if remove_biome(ed, sel) {
                ed.status = Some((format!("Deleted biome {name}."), false));
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Save map scene")
            .on_hover_text(
                "Save a paintable map scene (height, water, materials, biomes, meta.json, custom textures and schematics) that exports to Minecraft like any other merna scene",
            )
            .clicked()
        {
            save_map_scene_from_biome(ed);
        }
        if ui
            .button("Save datapack")
            .on_hover_text(
                "Write a Minecraft Java 1.18.2 datapack (pack.mcmeta, data/, README.txt) that generates with these biomes, colours and patch/tree features; custom block textures go into resourcepack/ and the painted water level and surface materials shape each dimension's noise settings",
            )
            .clicked()
        {
            save_datapack_from_biome(ed);
        }
    });
    ui.separator();

    let avail_h = ui.available_height();
    let min_tabs = 190.0_f32.min(avail_h);
    let max_tabs = (avail_h - 140.0).max(min_tabs);
    let default_tabs = (avail_h * 0.5).clamp(min_tabs, max_tabs);
    egui::TopBottomPanel::bottom("biome_editor_tabs")
        .resizable(true)
        .default_height(default_tabs)
        .height_range(min_tabs..=max_tabs)
        .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(6, 4)))
        .show_inside(ui, |ui| {
            if let Some((msg, is_err)) = &ed.status {
                egui::TopBottomPanel::bottom("biome_editor_status")
                    .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(0, 4)))
                    .show_inside(ui, |ui| {
                        ui.add(
                            egui::Label::new(RichText::new(msg).small().color(if *is_err {
                                RED
                            } else {
                                GREEN
                            }))
                            .truncate(),
                        );
                    });
            }
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for tab in BiomeTab::ALL {
                    let selected = ed.biome_tab == tab;
                    if ui
                        .add(egui::SelectableLabel::new(
                            selected,
                            RichText::new(tab.label()),
                        ))
                        .clicked()
                    {
                        ed.biome_tab = tab;
                    }
                }
            });
            let tab = ed.biome_tab;
            ui.separator();
            egui::ScrollArea::vertical()
                .id_salt(("biome_tab_scroll", tab as u8))
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    biome_editor(ui, ed);
                });
        });

    let structure_idx = if ed.biome_tab == BiomeTab::Structures {
        ed.structure_sel
            .filter(|&i| ed.world.schematics.get(i).is_some_and(|e| !e.is_tree()))
    } else {
        None
    };
    let sel = ed.biome.min(ed.world.biomes.len() - 1);
    let style = ed.world.biomes[sel].style.clone();
    let view_h = ui.available_height().max(120.0);
    let opts = ed.render_opts();
    let atlas = ed.ensure_atlas(ctx);
    ui.allocate_ui_with_layout(
        egui::vec2(ui.available_width(), view_h),
        egui::Layout::top_down(egui::Align::Min),
        |ui| {
            if let Some(i) = structure_idx {
                ed.structure_preview.ui(
                    ui,
                    ctx,
                    &ed.world,
                    &ed.world.schematics[i],
                    ed.pack.as_ref(),
                    opts,
                    atlas,
                );
            } else {
                ed.biome_preview
                    .ui(ui, ctx, &ed.world, &style, ed.pack.as_ref(), opts, atlas);
            }
        },
    );
}

pub fn pick_folder(title: &str, start: Option<PathBuf>) -> Option<PathBuf> {
    let mut dlg = rfd::FileDialog::new().set_title(title);
    if let Some(d) = start {
        if d.is_dir() {
            dlg = dlg.set_directory(d);
        }
    }
    dlg.pick_folder()
}

pub fn save_map_scene_from_biome(ed: &mut Editor) {
    let dir = match ed.saved_dir.clone() {
        Some(d) => d,
        None => match pick_folder(
            "Choose a folder to save the map scene into (height.png, water.png, materials.png, biomes.png, meta.json, textures)",
            None,
        ) {
            Some(d) => d,
            None => return,
        },
    };
    match ed.world.save(&dir) {
        Ok(()) => {
            ed.saved_dir = Some(dir.clone());
            ed.world.source_dir = Some(dir.clone());
            ed.dirty = false;
            ed.status = Some((format!("Saved map scene to {}", dir.display()), false));
        }
        Err(e) => ed.status = Some((format!("Save failed: {e}"), true)),
    }
}

pub fn save_datapack_from_biome(ed: &mut Editor) {
    let start = ed.saved_dir.clone().or_else(|| ed.world.source_dir.clone());
    let Some(dir) = pick_folder(
        "Choose an empty folder for the biome datapack (pack.mcmeta, data/, resourcepack/, README.txt)",
        start,
    ) else {
        return;
    };
    let meta = ed.world.to_scene_meta();
    let pixels = ed.world.texture_pixels();
    let fidelity = ed.world.fidelity();
    let opts = merna_core::DatapackOptions {
        scene_dir: ed.world.source_dir.as_deref(),
        pixels: Some(&pixels),
        fidelity: Some(&fidelity),
    };
    match merna_core::write_datapack_with(&dir, &meta, &opts) {
        Ok(report) => {
            let mut msg = format!(
                "Wrote datapack to {}: {} biome(s), {} feature(s), {} dimension(s)",
                dir.display(),
                report.biomes,
                report.features,
                report.dimensions
            );
            if report.fidelity_dimensions > 0 {
                msg.push_str(&format!(
                    ", {} with painted fidelity",
                    report.fidelity_dimensions
                ));
            }
            if report.resource_pack > 0 {
                msg.push_str(&format!(
                    ", {} texture(s) in resourcepack/",
                    report.resource_pack
                ));
            }
            if !report.skipped.is_empty() {
                msg.push_str(&format!(
                    ", {} skipped (see README.txt)",
                    report.skipped.len()
                ));
            }
            msg.push('.');
            ed.status = Some((msg, false));
        }
        Err(e) => ed.status = Some((format!("Datapack failed: {e}"), true)),
    }
}
