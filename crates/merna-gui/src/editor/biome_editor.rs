use super::*;

pub fn biome_editor(ui: &mut egui::Ui, ed: &mut Editor) {
    if ed.world.biomes.is_empty() {
        return;
    }
    let tab = ed.biome_tab;
    let sel = ed.biome.min(ed.world.biomes.len() - 1);
    let mats: Vec<(String, String)> = ed
        .world
        .terrain
        .iter()
        .enumerate()
        .map(|(i, k)| (k.clone(), world::terrain_label(i, k)))
        .collect();

    if tab == BiomeTab::Structures {
        biome_structures_tab(ui, ed);
        return;
    }

    if tab == BiomeTab::Blocks {
        let list: Vec<(String, [u8; 3])> = ed
            .world
            .textures
            .iter()
            .map(|t| (t.def.name.clone(), t.def.color))
            .collect();
        let mut edit_idx: Option<usize> = None;
        let mut delete_idx: Option<usize> = None;
        egui::CollapsingHeader::new("Custom blocks (pixel editor)")
            .default_open(true)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(
                        "16 x 16 textures painted here become custom:<name> blocks you can use in patch features.",
                    )
                    .small()
                    .color(MUTED),
                );
                if list.is_empty() {
                    ui.label(RichText::new("No custom blocks yet.").small().color(MUTED));
                }
                for (i, (name, rgb)) in list.iter().enumerate() {
                    ui.horizontal(|ui| {
                        let (r, _) =
                            ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                        ui.painter().rect_filled(
                            r,
                            0.0,
                            Color32::from_rgb(rgb[0], rgb[1], rgb[2]),
                        );
                        ui.label(RichText::new(format!("custom:{name}")).monospace());
                        if ui.small_button("Edit").clicked() {
                            edit_idx = Some(i);
                        }
                        if ui.small_button("Delete").clicked() {
                            delete_idx = Some(i);
                        }
                    });
                }
                ui.horizontal(|ui| {
                    if ui
                        .button("New 16 x 16 texture")
                        .on_hover_text("Open the pixel editor with a blank canvas")
                        .clicked()
                    {
                        crate::pixel::open_new(ed);
                    }
                    if let Some(i) = ed.pixel.editing {
                        if i < list.len() && ui.button("Edit open texture").clicked() {
                            ed.pixel.open = true;
                        }
                    }
                });
            });
        if let Some(i) = edit_idx {
            crate::pixel::open_existing(ed, i);
        }
        if let Some(i) = delete_idx {
            if i < ed.world.textures.len() {
                let name = ed.world.textures[i].def.name.clone();
                ed.world.textures.remove(i);
                ed.dirty = true;
                if ed.pixel.editing == Some(i) {
                    ed.pixel.editing = None;
                } else if let Some(e) = ed.pixel.editing.as_mut() {
                    if *e > i {
                        *e -= 1;
                    }
                }
                ed.status = Some((format!("Deleted custom block {name}."), false));
                ed.biome_preview.new_seed();
            }
        }
    }

    let mut do_ground = false;
    let mut do_trees = false;
    let mut do_features = false;
    let mut do_expand = false;
    let mut do_identity = false;
    let mut do_preset: Option<String> = None;
    let mut do_cave_preset: Option<CavePreset> = None;
    let catalog: Vec<FeatureDef> = ed.world.features.clone();
    // Surface biome choices for the "above" picker of underground biomes.
    let above_choices: Vec<(String, String)> = ed
        .world
        .biomes
        .iter()
        .enumerate()
        .filter(|(i, b)| *i != sel && !b.style.under.enabled)
        .map(|(_, b)| (b.key.clone(), b.name.clone()))
        .collect();
    {
        let row = &mut ed.world.biomes[sel];
        ensure_ground_blocks(&mut row.style.ground.blocks, &mats);

        if tab == BiomeTab::Identity {
            ui.add_space(4.0);
            egui::CollapsingHeader::new("Identity")
            .default_open(true)
            .show(ui, |ui| {
                let vanilla = is_vanilla_biome(&row.key);
                let (mut ns, mut key) = split_biome_key(&row.key);
                let mut changed = false;

                egui::Grid::new("biome_identity")
                    .num_columns(2)
                    .spacing([8.0, 4.0])
                    .show(ui, |ui| {
                        ui.label("Name");
                        changed |= ui
                            .add(egui::TextEdit::singleline(&mut row.name).desired_width(190.0))
                            .changed();
                        ui.end_row();

                        ui.label("Namespace");
                        changed |= ui
                            .add_enabled(
                                !vanilla,
                                egui::TextEdit::singleline(&mut ns)
                                    .desired_width(190.0)
                                    .hint_text("minecraft"),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("Key");
                        changed |= ui
                            .add_enabled(
                                !vanilla,
                                egui::TextEdit::singleline(&mut key)
                                    .desired_width(190.0)
                                    .hint_text("custom_biome"),
                            )
                            .changed();
                        ui.end_row();

                        ui.label("Resource name");
                        let joined = join_biome_key(&ns, &key);
                        let (pns, ppath) = split_biome_key(&joined);
                        ui.label(RichText::new(format!("{pns}:{ppath}")).monospace().color(MUTED));
                        ui.end_row();

                        ui.label("Numeric id");
                        changed |= ui
                            .add(egui::DragValue::new(&mut row.id).range(0..=65535))
                            .changed();
                        ui.end_row();
                    });

                if changed {
                    row.key = join_biome_key(&ns, &key);
                    do_identity = true;
                }
                if vanilla {
                    ui.label(
                        RichText::new(
                            "Vanilla biomes keep their fixed namespace and resource key. Rename the display name or hit Duplicate to edit a copy.",
                        )
                        .small()
                        .color(MUTED),
                    );
                }

                egui::ComboBox::from_id_salt("biome_vanilla_preset")
                    .selected_text("Use vanilla biome...")
                    .show_ui(ui, |ui| {
                        for v in vanilla_biomes() {
                            if ui
                                .selectable_label(
                                    false,
                                    format!("{} {} ({})", v.id, v.name, v.category),
                                )
                                .clicked()
                            {
                                do_preset = Some(v.resource());
                            }
                        }
                    });
            });
        }

        if tab == BiomeTab::Underground {
            ui.add_space(4.0);
            let mut changed = false;
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label("Preset");
                for preset in [
                    CavePreset::LushCaves,
                    CavePreset::DripstoneCaves,
                    CavePreset::DeepDark,
                    CavePreset::Custom,
                ] {
                    if ui
                        .button(preset.short_label())
                        .on_hover_text(preset.hint())
                        .clicked()
                    {
                        do_cave_preset = Some(preset);
                    }
                }
            });
            egui::CollapsingHeader::new("Underground placement")
                .default_open(true)
                .show(ui, |ui| {
                    changed |= ui
                        .checkbox(
                            &mut row.style.under.enabled,
                            "Write this biome underground only",
                        )
                        .on_hover_text(
                            "Paint it on the map like any biome: its id goes into the chunk \
                             sections between the two Y levels, and the chosen surface biome \
                             above them.",
                        )
                        .changed();
                    ui.add_enabled_ui(row.style.under.enabled, |ui| {
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut row.style.under.min_y, -64..=250)
                                    .text("bottom Y"),
                            )
                            .changed();
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut row.style.under.max_y, -63..=250)
                                    .text("top Y"),
                            )
                            .changed();
                        if row.style.under.max_y <= row.style.under.min_y {
                            row.style.under.max_y = row.style.under.min_y + 1;
                        }
                        ui.horizontal(|ui| {
                            ui.label("Cave surface");
                            let shown = if row.style.under.floor.trim().is_empty() {
                                "(stone / deepslate)".to_string()
                            } else {
                                row.style.under.floor.clone()
                            };
                            egui::ComboBox::from_id_salt("under_floor")
                                .selected_text(shown)
                                .show_ui(ui, |ui| {
                                    for (value, label) in [
                                        ("", "(stone / deepslate)"),
                                        ("MOSS_BLOCK", "Moss block"),
                                        ("DRIPSTONE_BLOCK", "Dripstone block"),
                                        ("SCULK", "Sculk (1.19+)"),
                                        ("DEEPSLATE", "Deepslate"),
                                        ("STONE", "Stone"),
                                        ("GRAVEL", "Gravel"),
                                        ("SAND", "Sand"),
                                    ] {
                                        changed |= ui
                                            .selectable_value(
                                                &mut row.style.under.floor,
                                                value.to_string(),
                                                label,
                                            )
                                            .changed();
                                    }
                                });
                        });
                        changed |= ui
                            .add(
                                egui::Slider::new(&mut row.style.under.coverage, 0..=100)
                                    .text("surface coverage %"),
                            )
                            .changed();
                        ui.horizontal(|ui| {
                            ui.label("Above this biome");
                            let shown = if row.style.under.above.trim().is_empty() {
                                "first surface biome".to_string()
                            } else {
                                row.style.under.above.clone()
                            };
                            egui::ComboBox::from_id_salt("under_above")
                                .selected_text(shown)
                                .show_ui(ui, |ui| {
                                    changed |= ui
                                        .selectable_value(
                                            &mut row.style.under.above,
                                            String::new(),
                                            "First surface biome",
                                        )
                                        .changed();
                                    for (key, name) in &above_choices {
                                        changed |= ui
                                            .selectable_value(
                                                &mut row.style.under.above,
                                                key.clone(),
                                                name.clone(),
                                            )
                                            .changed();
                                    }
                                });
                        });
                    });
                });
            if changed {
                do_identity = true;
            }
        }

        if tab == BiomeTab::Colours {
            ui.add_space(4.0);
            ui.label(RichText::new("Surface").strong());
            egui::Grid::new("biome_colors_surface")
                .num_columns(2)
                .spacing([8.0, 3.0])
                .show(ui, |ui| {
                    let fields: [(&str, &mut [u8; 3]); 3] = [
                        ("Grass", &mut row.style.grass),
                        ("Foliage", &mut row.style.foliage),
                        ("Water", &mut row.style.water),
                    ];
                    for (label, c) in fields {
                        ui.label(label);
                        ui.color_edit_button_srgb(c);
                        ui.end_row();
                    }
                });
            ui.add_space(10.0);
            ui.label(RichText::new("Ambience").strong());
            egui::Grid::new("biome_colors_ambience")
                .num_columns(2)
                .spacing([8.0, 3.0])
                .show(ui, |ui| {
                    let fields: [(&str, &mut [u8; 3]); 3] = [
                        ("Water fog", &mut row.style.water_fog),
                        ("Fog", &mut row.style.fog),
                        ("Sky", &mut row.style.sky),
                    ];
                    for (label, c) in fields {
                        ui.label(label);
                        ui.color_edit_button_srgb(c);
                        ui.end_row();
                    }
                });
        }

        if tab == BiomeTab::Features {
            egui::CollapsingHeader::new("Features in game")
            .default_open(true)
            .show(ui, |ui| {
                ui.label(
                    RichText::new("Percent of columns; trees can be scattered now, plants and flowers are saved as biome metadata.")
                        .small()
                        .color(MUTED),
                );
                for (label, v) in [
                    ("Plants / foliage", &mut row.style.plants),
                    ("Flowers", &mut row.style.flowers),
                    ("Small trees", &mut row.style.small_trees),
                    ("Trees", &mut row.style.trees),
                ] {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(v)
                                .range(0..=100)
                                .speed(1.0)
                                .suffix(" %"),
                        );
                        ui.label(label);
                    });
                }
            });

            egui::CollapsingHeader::new("Baked features")
                .default_open(true)
                .show(ui, |ui| {
                    let res = baked_features_ui(ui, &mut row.style.features, &catalog);
                    if res.changed {
                        do_features = true;
                    }
                    if res.expand {
                        do_expand = true;
                    }
                });
        }

        if tab == BiomeTab::Ground {
            egui::CollapsingHeader::new("Ground mix")
                .default_open(true)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label("Pattern");
                        egui::ComboBox::from_id_salt("ground_mode")
                            .selected_text(match row.style.ground.mode {
                                GroundMode::Smooth => "Smooth clumps",
                                GroundMode::Rough => "Rough mix",
                            })
                            .show_ui(ui, |ui| {
                                ui.selectable_value(
                                    &mut row.style.ground.mode,
                                    GroundMode::Smooth,
                                    "Smooth clumps",
                                );
                                ui.selectable_value(
                                    &mut row.style.ground.mode,
                                    GroundMode::Rough,
                                    "Rough mix",
                                );
                            });
                    });
                    ui.add(
                        egui::Slider::new(&mut row.style.ground.scale, 1..=48)
                            .text("clump size (blocks)"),
                    );
                    ui.label(RichText::new("Block weights").small().color(MUTED));
                    for b in &mut row.style.ground.blocks {
                        let label = mats
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case(&b.name))
                            .map(|(_, l)| l.clone())
                            .unwrap_or_else(|| b.name.clone());
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut b.weight)
                                    .range(0..=100)
                                    .speed(1.0),
                            );
                            ui.label(label);
                        });
                    }
                    ui.horizontal(|ui| {
                        if ui.button("Apply ground mix").clicked() {
                            do_ground = true;
                        }
                        if ui.button("Scatter trees").clicked() {
                            do_trees = true;
                        }
                    });
                });
        }
    }

    if tab == BiomeTab::Catalog {
        ui.add_space(8.0);
        ui.separator();
        egui::CollapsingHeader::new("Scene feature catalog")
            .default_open(true)
            .show(ui, |ui| {
                let custom_names: Vec<String> = ed
                    .world
                    .textures
                    .iter()
                    .map(|t| format!("custom:{}", t.def.name))
                    .collect();
                let (changed, removed) = feature_catalog_ui(
                    ui,
                    &mut ed.world.features,
                    &ed.world.schematics,
                    &custom_names,
                );
                if changed {
                    do_features = true;
                }
                if let Some(id) = removed {
                    for b in &mut ed.world.biomes {
                        b.style.features.retain(|u| u.feature != id);
                    }
                    do_features = true;
                }
            });
    }

    if let Some(resource) = do_preset {
        if apply_vanilla_biome(&mut ed.world, sel, &resource) {
            do_identity = true;
        }
    }
    if let Some(preset) = do_cave_preset {
        match apply_cave_preset(&mut ed.world, sel, preset) {
            Ok(name) => {
                do_identity = true;
                ed.status = Some((format!("Applied the {name} preset to this biome."), false));
            }
            Err(e) => ed.status = Some((e, true)),
        }
    }
    if do_identity {
        ed.mark_dirty();
    }
    if do_ground {
        let mix = ed.world.biomes[sel].style.ground.clone();
        let n = ed.world.apply_ground_mix(sel, &mix);
        ed.mark_dirty();
        let name = ed.world.biomes[sel].name.clone();
        ed.status = Some((
            format!("Ground mix applied to {n} columns of {name}."),
            false,
        ));
    }
    if do_trees {
        let st = ed.world.biomes[sel].style.clone();
        let name = ed.world.biomes[sel].name.clone();
        let density = st.trees.max(st.small_trees).clamp(1, 100);
        let n = ed
            .world
            .scatter_biome_trees(sel, st.trees, st.small_trees, 4, density);
        ed.mark_dirty();
        let msg = if st.trees == 0 && st.small_trees == 0 {
            format!("No tree density set for {name}.")
        } else {
            format!("Planted {n} trees in {name} (spacing 4, density {density}%).")
        };
        ed.status = Some((msg, false));
    }
    if do_expand {
        let (plants, flowers, small, trees) = {
            let st = &ed.world.biomes[sel].style;
            (st.plants, st.flowers, st.small_trees, st.trees)
        };
        let mut added = 0usize;
        let mut updated = 0usize;
        for (id, pct) in [
            ("grass", plants),
            ("flowers", flowers),
            ("small_trees", small),
            ("trees", trees),
        ] {
            if pct == 0 {
                continue;
            }
            let _ = ensure_builtin(&mut ed.world.features, id);
            let pct = pct.min(100);
            let uses = &mut ed.world.biomes[sel].style.features;
            if let Some(u) = uses.iter_mut().find(|u| u.feature == id) {
                if u.density != Some(pct) {
                    u.density = Some(pct);
                    updated += 1;
                }
            } else {
                uses.push(FeatureUse {
                    feature: id.to_string(),
                    density: Some(pct),
                    spacing: None,
                    weight: None,
                    offset: None,
                });
                added += 1;
            }
        }
        let name = ed.world.biomes[sel].name.clone();
        let msg = if added == 0 && updated == 0 {
            format!("No densities set for {name} (or they are already expanded).")
        } else {
            format!(
                "Expanded densities into baked features for {name}: {added} added, {updated} updated."
            )
        };
        ed.status = Some((msg, false));
        do_features = true;
    }
    if do_features {
        ed.mark_dirty();
    }
}
