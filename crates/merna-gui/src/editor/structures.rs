use super::*;

pub fn is_schematic_file(path: &std::path::Path) -> bool {
    matches!(
        path.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("schem" | "schematic" | "litematic" | "nbt")
    )
}

pub fn import_structure_files(ed: &mut Editor, paths: &[PathBuf]) -> (usize, Vec<String>) {
    let mut imported = 0usize;
    let mut errors = Vec::new();
    for path in paths {
        match ed.import_schematic(path, "structure") {
            Ok(key) => {
                imported += 1;
                if ed.structure_sel.is_none() {
                    ed.structure_sel = ed.world.schematics.iter().position(|e| e.def.key == key);
                }
            }
            Err(e) => errors.push(format!(
                "{}: {e}",
                path.file_name().unwrap_or_default().to_string_lossy()
            )),
        }
    }
    (imported, errors)
}

pub fn report_structure_import(ed: &mut Editor, imported: usize, errors: &[String]) {
    let (msg, is_err) = if errors.is_empty() {
        (format!("Imported {imported} structures."), false)
    } else if imported == 0 && errors.len() == 1 {
        (format!("Import failed: {}", errors[0]), true)
    } else {
        (
            format!(
                "Imported {imported} structures; {} failed ({}).",
                errors.len(),
                errors[0]
            ),
            imported == 0,
        )
    };
    ed.status = Some((msg, is_err));
}

pub fn biome_structures_tab(ui: &mut egui::Ui, ed: &mut Editor) {
    ui.add_space(4.0);
    ui.label(RichText::new("Imported structures").strong());
    ui.label(
        RichText::new(
            "Structures are stored in the scene under schematics/ and can be placed by Model features in any biome.",
        )
        .small()
        .color(MUTED),
    );
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Import files...")
            .on_hover_text(
                "Import one or more .schem, .schematic, .litematic or .nbt models as structures",
            )
            .clicked()
        {
            if let Some(paths) = rfd::FileDialog::new()
                .set_title("Import structures")
                .add_filter("Schematic", &["schem", "nbt", "schematic", "litematic"])
                .pick_files()
            {
                let (imported, errors) = import_structure_files(ed, &paths);
                report_structure_import(ed, imported, &errors);
            }
        }
        if ui
            .button("Import folder...")
            .on_hover_text("Import every schematic file directly inside a folder (copy-on-import)")
            .clicked()
        {
            let start = ed.structure_dir.clone().or_else(|| ed.saved_dir.clone());
            let mut dlg = rfd::FileDialog::new().set_title("Import structures folder");
            if let Some(d) = start {
                dlg = dlg.set_directory(d);
            }
            if let Some(dir) = dlg.pick_folder() {
                ed.structure_dir = Some(dir.clone());
                let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
                    .map(|rd| {
                        rd.filter_map(|e| e.ok())
                            .map(|e| e.path())
                            .filter(|p| p.is_file() && is_schematic_file(p))
                            .collect()
                    })
                    .unwrap_or_default();
                paths.sort();
                if paths.is_empty() {
                    ed.status = Some((
                        format!("No schematic files directly inside {}.", dir.display()),
                        true,
                    ));
                } else {
                    let (imported, errors) = import_structure_files(ed, &paths);
                    report_structure_import(ed, imported, &errors);
                }
            }
        }
    });
    if let Some(dir) = &ed.structure_dir {
        ui.label(
            RichText::new(format!("Last import folder: {}", dir.display()))
                .small()
                .color(MUTED),
        );
    }

    ui.add_space(6.0);
    ui.separator();
    let rows: Vec<(usize, String, [i32; 3], bool)> = ed
        .world
        .schematics
        .iter()
        .enumerate()
        .map(|(i, e)| (i, e.def.label(), e.bp.size, e.is_tree()))
        .collect();
    let structures: Vec<_> = rows.iter().filter(|r| !r.3).collect();
    let trees: Vec<_> = rows.iter().filter(|r| r.3).collect();
    if structures.is_empty() {
        ui.label(
            RichText::new("No structures imported yet.")
                .small()
                .color(MUTED),
        );
    }
    let mut sel = ed.structure_sel;
    for (i, label, size, _) in &structures {
        let text = format!(
            "{label}  ({} x {} x {})",
            size[0].max(0),
            size[1].max(0),
            size[2].max(0)
        );
        if ui.selectable_label(sel == Some(*i), text).clicked() {
            sel = Some(*i);
        }
    }
    if sel != ed.structure_sel {
        ed.structure_sel = sel;
    }
    if let Some(sel) = ed
        .structure_sel
        .filter(|i| structures.iter().any(|r| r.0 == *i))
    {
        let (_, label, size, _) = rows.iter().find(|r| r.0 == sel).unwrap();
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "Selected: {label} - {} x {} x {} blocks, {} blocks placed, file {}",
                size[0].max(0),
                size[1].max(0),
                size[2].max(0),
                ed.world.schematics[sel].bp.blocks.len(),
                ed.world.schematics[sel].def.file
            ))
            .small()
            .color(MUTED),
        );
        ui.label(
            RichText::new(
                "The viewport above previews the selected structure. Enable it in this biome below; the feature catalog entry is created automatically.",
            )
            .small()
            .color(MUTED),
        );
        let biome_idx = ed.biome.min(ed.world.biomes.len() - 1);
        structure_placement_ui(ui, ed, biome_idx, sel);
    }
    if !trees.is_empty() {
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!(
                "{} tree models are painted with the Tree tool in the World editor.",
                trees.len()
            ))
            .small()
            .color(MUTED),
        );
    }
}

pub fn structure_feature_id(key: &str, label: &str) -> String {
    let base = if key.trim().is_empty() { label } else { key };
    let mut slug = String::new();
    for ch in base.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if !slug.ends_with('_') {
            slug.push('_');
        }
    }
    let slug = slug.trim_matches('_');
    if slug.is_empty() {
        "structure_model".to_string()
    } else {
        format!("structure_{slug}")
    }
}

pub fn structure_placement_ui(
    ui: &mut egui::Ui,
    ed: &mut Editor,
    biome_idx: usize,
    entry_idx: usize,
) {
    let (key, label) = {
        let e = &ed.world.schematics[entry_idx];
        (e.def.key.clone(), e.def.label())
    };
    let fid = structure_feature_id(&key, &label);
    let biome_name = ed.world.biomes[biome_idx].name.clone();
    let use_idx = ed.world.biomes[biome_idx]
        .style
        .features
        .iter()
        .position(|u| u.feature == fid);

    ui.add_space(6.0);
    ui.separator();
    ui.label(RichText::new(format!("Placement in {biome_name}")).strong());

    if use_idx.is_none() {
        ui.label(
            RichText::new(
                "Not placed in this biome yet. Adding it creates a Model feature for this structure and enables it here with editable density, spacing and offset.",
            )
            .small()
            .color(MUTED),
        );
        if ui.button(format!("Add to {biome_name}")).clicked() {
            if !ed.world.features.iter().any(|d| d.id == fid) {
                ed.world.features.push(FeatureDef {
                    id: fid.clone(),
                    label: format!("Structure: {label}"),
                    kind: FeatureKind::Model,
                    models: vec![FeatureBlock {
                        name: key.clone(),
                        weight: 100,
                    }],
                    density: 8,
                    spacing: 24,
                    weight: 100,
                    rotate: true,
                    ..FeatureDef::default()
                });
            }
            ed.world.biomes[biome_idx].style.features.push(FeatureUse {
                feature: fid.clone(),
                ..FeatureUse::default()
            });
            ed.mark_dirty();
            ed.status = Some((format!("Placed {label} in {biome_name}."), false));
        }
        return;
    }
    let use_idx = use_idx.unwrap();

    let Some(def_idx) = ed.world.features.iter().position(|d| d.id == fid) else {
        ui.label(
            RichText::new(
                "This structure's feature is missing from the catalog; remove it and add it again.",
            )
            .small()
            .color(RED),
        );
        if ui.button(format!("Remove from {biome_name}")).clicked() {
            ed.world.biomes[biome_idx].style.features.remove(use_idx);
            ed.mark_dirty();
        }
        return;
    };

    let mut def = ed.world.features[def_idx].clone();
    let mut use_ = ed.world.biomes[biome_idx].style.features[use_idx].clone();

    // Per-biome overrides; the sliders show the resolved value and write it as an override.
    let mut use_changed = false;
    let mut density = def.density_for(&use_);
    let mut spacing = def.spacing_for(&use_);
    let mut weight = def.weight_for(&use_);
    let mut offset = def.offset_for(&use_);
    ui.label(RichText::new("Per-biome overrides").small().color(MUTED));
    egui::Grid::new(("structure_use_grid", entry_idx, biome_idx))
        .num_columns(2)
        .spacing([8.0, 3.0])
        .show(ui, |ui| {
            ui.label("Density");
            if ui
                .add(egui::Slider::new(&mut density, 0..=100).suffix(" %"))
                .changed()
            {
                use_.density = Some(density);
                use_changed = true;
            }
            ui.end_row();

            ui.label("Spacing");
            if ui
                .add(egui::Slider::new(&mut spacing, 1..=64).suffix(" blocks"))
                .changed()
            {
                use_.spacing = Some(spacing);
                use_changed = true;
            }
            ui.end_row();

            ui.label("Priority");
            if ui
                .add(egui::DragValue::new(&mut weight).range(0..=1000))
                .changed()
            {
                use_.weight = Some(weight);
                use_changed = true;
            }
            ui.end_row();

            ui.label("Offset");
            if ui
                .add(
                    egui::DragValue::new(&mut offset)
                        .range(-32..=32)
                        .suffix(" blocks"),
                )
                .changed()
            {
                use_.offset = Some(offset);
                use_changed = true;
            }
            ui.end_row();
        });
    ui.horizontal(|ui| {
        if ui
            .button("Reset overrides")
            .on_hover_text(
                "Fall back to the catalog feature's own density, spacing, priority and offset",
            )
            .clicked()
        {
            use_ = FeatureUse {
                feature: fid.clone(),
                ..FeatureUse::default()
            };
            use_changed = true;
        }
    });
    if use_changed {
        ed.world.biomes[biome_idx].style.features[use_idx] = use_;
        ed.mark_dirty();
    }

    let mut def_changed = false;
    ui.add_space(6.0);
    ui.label(
        RichText::new("Feature placement (shared wherever this structure feature is used)")
            .small()
            .color(MUTED),
    );
    egui::Grid::new(("structure_def_grid", entry_idx))
        .num_columns(2)
        .spacing([8.0, 3.0])
        .show(ui, |ui| {
            ui.label("Rotation");
            def_changed |= ui
                .checkbox(&mut def.rotate, "Random 90-degree steps")
                .changed();
            ui.end_row();

            ui.label("Mirror");
            def_changed |= ui.checkbox(&mut def.mirror, "Randomly mirrored").changed();
            ui.end_row();

            ui.label("Surfaces");
            let mut surfaces = def.surfaces.join(", ");
            if ui
                .add(
                    egui::TextEdit::singleline(&mut surfaces)
                        .desired_width(200.0)
                        .hint_text("grass, stone (empty = any)"),
                )
                .changed()
            {
                def.surfaces = surfaces
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                def_changed = true;
            }
            ui.end_row();

            ui.label("Max slope");
            def_changed |= ui
                .add(egui::DragValue::new(&mut def.max_slope).range(0..=8))
                .changed();
            ui.end_row();

            ui.label("Water");
            egui::ComboBox::from_id_salt(("structure_water", entry_idx))
                .selected_text(match def.water {
                    WaterRule::Dry => "Dry ground",
                    WaterRule::Any => "Any column",
                    WaterRule::Submerged => "Submerged only",
                })
                .show_ui(ui, |ui| {
                    def_changed |= ui
                        .selectable_value(&mut def.water, WaterRule::Dry, "Dry ground")
                        .changed();
                    def_changed |= ui
                        .selectable_value(&mut def.water, WaterRule::Any, "Any column")
                        .changed();
                    def_changed |= ui
                        .selectable_value(&mut def.water, WaterRule::Submerged, "Submerged only")
                        .changed();
                });
            ui.end_row();
        });
    if def_changed {
        ed.world.features[def_idx] = def;
        ed.mark_dirty();
    }

    ui.add_space(4.0);
    if ui.button(format!("Remove from {biome_name}")).clicked() {
        ed.world.biomes[biome_idx].style.features.remove(use_idx);
        ed.mark_dirty();
        ed.status = Some((format!("Removed {label} from {biome_name}."), false));
    }
}
