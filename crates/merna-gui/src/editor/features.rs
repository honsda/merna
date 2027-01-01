use super::*;

#[derive(Default)]
pub struct FeatureUiResult {
    pub changed: bool,
    pub expand: bool,
}

pub fn feature_summary(def: &FeatureDef) -> String {
    let short = |s: &str| s.strip_prefix("minecraft:").unwrap_or(s).to_string();
    match def.kind {
        FeatureKind::Patch => {
            let names: Vec<String> = def
                .blocks
                .iter()
                .filter(|b| b.weight > 0 && !b.name.trim().is_empty())
                .map(|b| short(&b.name))
                .collect();
            if names.is_empty() {
                "Patch: no blocks".to_string()
            } else {
                format!("Patch: {}", names.join(", "))
            }
        }
        FeatureKind::Model => {
            let names: Vec<String> = def
                .models
                .iter()
                .filter(|b| b.weight > 0 && !b.name.trim().is_empty())
                .map(|b| b.name.clone())
                .collect();
            if names.is_empty() {
                "Model: no models".to_string()
            } else {
                format!("Model: {}", names.join(", "))
            }
        }
        FeatureKind::Tree => format!("Tree: {}", def.tree),
    }
}

pub fn feature_catalog_ui(
    ui: &mut egui::Ui,
    catalog: &mut Vec<FeatureDef>,
    schematics: &[world::SchematicEntry],
    custom_names: &[String],
) -> (bool, Option<String>) {
    let mut changed = false;
    let mut removed: Option<String> = None;
    let mut remove_at: Option<usize> = None;
    ui.label(
        RichText::new(
            "The catalog is shared by every biome. Add \"to biome\" under Baked features once a feature exists here. Patches place weighted blocks on the surface, models stamp a schematic, trees grow a built-in shape.",
        )
        .small()
        .color(MUTED),
    );
    if catalog.is_empty() {
        ui.label(RichText::new("The catalog is empty.").small().color(MUTED));
    }
    for (i, def) in catalog.iter_mut().enumerate() {
        egui::CollapsingHeader::new(def.label())
            .id_salt(("feature_def", i))
            .show(ui, |ui| {
                ui.label(
                    RichText::new(format!("id: {}", def.id))
                        .small()
                        .color(MUTED),
                );
                ui.horizontal(|ui| {
                    ui.label("Label");
                    if ui
                        .add(egui::TextEdit::singleline(&mut def.label).desired_width(180.0))
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Kind");
                    egui::ComboBox::from_id_salt(("feat_kind", i))
                        .selected_text(match def.kind {
                            FeatureKind::Patch => "Patch",
                            FeatureKind::Model => "Model",
                            FeatureKind::Tree => "Tree",
                        })
                        .show_ui(ui, |ui| {
                            for (kind, text) in [
                                (FeatureKind::Patch, "Patch"),
                                (FeatureKind::Model, "Model"),
                                (FeatureKind::Tree, "Tree"),
                            ] {
                                if ui.selectable_value(&mut def.kind, kind, text).changed() {
                                    changed = true;
                                }
                            }
                        });
                });

                // Kind-specific payloads.
                match def.kind {
                    FeatureKind::Patch => {
                        ui.label("Blocks (block state + weight)");
                        let mut remove_block: Option<usize> = None;
                        for (bi, b) in def.blocks.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                if ui
                                    .add(
                                        egui::TextEdit::singleline(&mut b.name)
                                            .desired_width(170.0)
                                            .hint_text("minecraft:grass"),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut b.weight)
                                            .range(1..=1000)
                                            .speed(1.0),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                                if ui.small_button("Remove").clicked() {
                                    remove_block = Some(bi);
                                }
                            });
                        }
                        if let Some(bi) = remove_block {
                            def.blocks.remove(bi);
                            changed = true;
                        }
                        if ui.button("Add block").clicked() {
                            def.blocks.push(FeatureBlock {
                                name: "minecraft:grass".into(),
                                weight: 10,
                            });
                            changed = true;
                        }
                        if !custom_names.is_empty() {
                            ui.label(
                                RichText::new(format!(
                                    "Custom blocks from the pixel editor (use as custom:<name>): {}",
                                    custom_names.join(", ")
                                ))
                                .small()
                                .color(MUTED),
                            );
                        }
                    }
                    FeatureKind::Model => {
                        ui.label("Models (schematic + weight)");
                        let mut remove_model: Option<usize> = None;
                        for (mi, m) in def.models.iter_mut().enumerate() {
                            ui.horizontal(|ui| {
                                let current = if m.name.trim().is_empty() {
                                    "(pick a schematic)".to_string()
                                } else {
                                    m.name.clone()
                                };
                                egui::ComboBox::from_id_salt(("feat_model", i, mi))
                                    .selected_text(current)
                                    .width(160.0)
                                    .show_ui(ui, |ui| {
                                        for s in schematics {
                                            let label = s.def.label();
                                            if ui
                                                .selectable_value(&mut m.name, label.clone(), label)
                                                .changed()
                                            {
                                                changed = true;
                                            }
                                        }
                                    });
                                if ui
                                    .add(
                                        egui::DragValue::new(&mut m.weight)
                                            .range(1..=1000)
                                            .speed(1.0),
                                    )
                                    .changed()
                                {
                                    changed = true;
                                }
                                if ui.small_button("Remove").clicked() {
                                    remove_model = Some(mi);
                                }
                            });
                        }
                        if let Some(mi) = remove_model {
                            def.models.remove(mi);
                            changed = true;
                        }
                        ui.horizontal(|ui| {
                            if ui.button("Add model").clicked() {
                                def.models.push(FeatureBlock {
                                    name: schematics
                                        .first()
                                        .map(|s| s.def.label())
                                        .unwrap_or_default(),
                                    weight: 10,
                                });
                                changed = true;
                            }
                            if schematics.is_empty() {
                                ui.label(
                                    RichText::new("No schematics imported yet.")
                                        .small()
                                        .color(MUTED),
                                );
                            }
                        });
                        ui.horizontal(|ui| {
                            if ui.checkbox(&mut def.rotate, "Random rotation").changed() {
                                changed = true;
                            }
                            if ui.checkbox(&mut def.mirror, "Random mirror").changed() {
                                changed = true;
                            }
                        });
                    }
                    FeatureKind::Tree => {
                        ui.horizontal(|ui| {
                            ui.label("Tree");
                            egui::ComboBox::from_id_salt(("feat_tree", i))
                                .selected_text(def.tree.clone())
                                .show_ui(ui, |ui| {
                                    for t in ["oak", "birch", "spruce", "mixed"] {
                                        if ui
                                            .selectable_value(&mut def.tree, t.to_string(), t)
                                            .changed()
                                        {
                                            changed = true;
                                        }
                                    }
                                });
                            ui.label("Trunk");
                            if ui
                                .add(egui::DragValue::new(&mut def.trunk).range(0..=16))
                                .changed()
                            {
                                changed = true;
                            }
                            ui.label("Canopy");
                            if ui
                                .add(egui::DragValue::new(&mut def.canopy).range(0..=3))
                                .changed()
                            {
                                changed = true;
                            }
                        });
                    }
                }

                // Scatter knobs shared by every kind.
                ui.horizontal(|ui| {
                    ui.label("Density");
                    if ui
                        .add(
                            egui::DragValue::new(&mut def.density)
                                .range(0..=100)
                                .speed(1.0)
                                .suffix(" %"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label("Spacing");
                    if ui
                        .add(
                            egui::DragValue::new(&mut def.spacing)
                                .range(1..=32)
                                .speed(0.2)
                                .suffix(" blocks"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Priority");
                    if ui
                        .add(egui::DragValue::new(&mut def.weight).range(0..=9999))
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label("Offset");
                    if ui
                        .add(
                            egui::DragValue::new(&mut def.offset)
                                .range(-32..=64)
                                .speed(0.2)
                                .suffix(" blocks"),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label("Max slope");
                    if ui
                        .add(egui::DragValue::new(&mut def.max_slope).range(0..=32))
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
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
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Water");
                    egui::ComboBox::from_id_salt(("feat_water", i))
                        .selected_text(match def.water {
                            WaterRule::Dry => "Dry ground",
                            WaterRule::Any => "Any column",
                            WaterRule::Submerged => "Submerged only",
                        })
                        .show_ui(ui, |ui| {
                            for (rule, text) in [
                                (WaterRule::Dry, "Dry ground"),
                                (WaterRule::Any, "Any column"),
                                (WaterRule::Submerged, "Submerged only"),
                            ] {
                                if ui.selectable_value(&mut def.water, rule, text).changed() {
                                    changed = true;
                                }
                            }
                        });
                });

                // Advanced: height band, clustering and scatter salt.
                egui::CollapsingHeader::new("Advanced")
                    .id_salt(("feature_adv", i))
                    .default_open(false)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let mut ranged = def.y_min.is_some() || def.y_max.is_some();
                            if ui.checkbox(&mut ranged, "Height range").changed() {
                                def.y_min = if ranged { Some(-64) } else { None };
                                def.y_max = if ranged { Some(320) } else { None };
                                changed = true;
                            }
                            if let (Some(min), Some(max)) = (def.y_min.as_mut(), def.y_max.as_mut())
                            {
                                if ui
                                    .add(egui::DragValue::new(min).range(-64..=320).suffix(" min"))
                                    .changed()
                                {
                                    changed = true;
                                }
                                if ui
                                    .add(egui::DragValue::new(max).range(-64..=320).suffix(" max"))
                                    .changed()
                                {
                                    changed = true;
                                }
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Cluster size");
                            if ui
                                .add(
                                    egui::DragValue::new(&mut def.cluster_scale)
                                        .range(0..=64)
                                        .suffix(" blocks"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            ui.label("Threshold");
                            if ui
                                .add(
                                    egui::DragValue::new(&mut def.cluster_threshold)
                                        .range(0..=100)
                                        .suffix(" %"),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.label("Salt");
                            if ui
                                .add(
                                    egui::DragValue::new(&mut def.salt)
                                        .range(0..=1_000_000u32)
                                        .speed(1.0),
                                )
                                .changed()
                            {
                                changed = true;
                            }
                            ui.label(
                                RichText::new("distinct values decorrelate identical features")
                                    .small()
                                    .color(MUTED),
                            );
                        });
                    });

                if ui.button("Delete feature").clicked() {
                    remove_at = Some(i);
                }
            });
    }
    if let Some(i) = remove_at {
        let id = catalog[i].id.clone();
        catalog.remove(i);
        removed = Some(id);
        changed = true;
    }
    if ui.button("New feature").clicked() {
        let mut n = catalog.len() + 1;
        let id = loop {
            let candidate = format!("feature_{n}");
            if catalog.iter().all(|f| f.id != candidate) {
                break candidate;
            }
            n += 1;
        };
        catalog.push(FeatureDef {
            id,
            label: "New feature".into(),
            ..Default::default()
        });
        changed = true;
    }
    (changed, removed)
}

pub fn baked_features_ui(
    ui: &mut egui::Ui,
    uses: &mut Vec<FeatureUse>,
    catalog: &[FeatureDef],
) -> FeatureUiResult {
    let mut out = FeatureUiResult::default();
    ui.label(
        RichText::new(
            "Stamped into the world on export. Density is the percent of candidate columns, spacing is the grid size in blocks, priority decides who wins overlaps, and a negative offset sinks models into the ground.",
        )
        .small()
        .color(MUTED),
    );
    if uses.is_empty() {
        ui.label(
            RichText::new("No baked features in this biome.")
                .small()
                .color(MUTED),
        );
    }
    let mut remove: Option<usize> = None;
    for (i, use_) in uses.iter_mut().enumerate() {
        let def = catalog.iter().find(|d| d.id == use_.feature);
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let current = match def {
                    Some(d) => d.label(),
                    None if use_.feature.is_empty() => "(pick a feature)".to_string(),
                    None => format!("{} (missing)", use_.feature),
                };
                egui::ComboBox::from_id_salt(("baked_feature", i))
                    .selected_text(current)
                    .width(180.0)
                    .show_ui(ui, |ui| {
                        for d in catalog {
                            if ui
                                .selectable_value(&mut use_.feature, d.id.clone(), d.label())
                                .changed()
                            {
                                out.changed = true;
                            }
                        }
                    });
                if ui.small_button("Remove").clicked() {
                    remove = Some(i);
                }
            });
            let Some(def) = def else {
                return;
            };
            ui.label(RichText::new(feature_summary(def)).small().color(MUTED));

            // Density override (percent of candidates).
            ui.horizontal(|ui| {
                let mut on = use_.density.is_some();
                if ui.checkbox(&mut on, "Density").changed() {
                    use_.density = if on { Some(def.density) } else { None };
                    out.changed = true;
                }
                if let Some(v) = use_.density.as_mut() {
                    if ui
                        .add(
                            egui::DragValue::new(v)
                                .range(0..=100)
                                .speed(1.0)
                                .suffix(" %"),
                        )
                        .changed()
                    {
                        out.changed = true;
                    }
                } else {
                    ui.label(
                        RichText::new(format!("{} % (from catalog)", def.density))
                            .small()
                            .color(MUTED),
                    );
                }
            });

            // Spacing override (grid size in blocks).
            ui.horizontal(|ui| {
                let mut on = use_.spacing.is_some();
                if ui.checkbox(&mut on, "Spacing").changed() {
                    use_.spacing = if on { Some(def.spacing.max(1)) } else { None };
                    out.changed = true;
                }
                if let Some(v) = use_.spacing.as_mut() {
                    if ui
                        .add(
                            egui::DragValue::new(v)
                                .range(1..=32)
                                .speed(0.2)
                                .suffix(" blocks"),
                        )
                        .changed()
                    {
                        out.changed = true;
                    }
                } else {
                    ui.label(
                        RichText::new(format!("{} blocks (from catalog)", def.spacing.max(1)))
                            .small()
                            .color(MUTED),
                    );
                }
            });

            // Priority override (higher wins overlaps).
            ui.horizontal(|ui| {
                let mut on = use_.weight.is_some();
                if ui.checkbox(&mut on, "Priority").changed() {
                    use_.weight = if on { Some(def.weight) } else { None };
                    out.changed = true;
                }
                if let Some(v) = use_.weight.as_mut() {
                    if ui
                        .add(egui::DragValue::new(v).range(0..=9999).speed(1.0))
                        .changed()
                    {
                        out.changed = true;
                    }
                } else {
                    ui.label(
                        RichText::new(format!("{} (from catalog)", def.weight))
                            .small()
                            .color(MUTED),
                    );
                }
            });

            // Offset override (negative sinks).
            ui.horizontal(|ui| {
                let mut on = use_.offset.is_some();
                if ui.checkbox(&mut on, "Offset").changed() {
                    use_.offset = if on { Some(def.offset) } else { None };
                    out.changed = true;
                }
                if let Some(v) = use_.offset.as_mut() {
                    if ui
                        .add(
                            egui::DragValue::new(v)
                                .range(-32..=64)
                                .speed(0.2)
                                .suffix(" blocks"),
                        )
                        .changed()
                    {
                        out.changed = true;
                    }
                } else {
                    ui.label(
                        RichText::new(format!("{} blocks (from catalog)", def.offset))
                            .small()
                            .color(MUTED),
                    );
                }
            });
        });
    }
    if let Some(i) = remove {
        uses.remove(i);
        out.changed = true;
    }
    ui.horizontal(|ui| {
        if ui
            .button("Add to biome")
            .on_hover_text("Add a catalog feature to this biome.")
            .clicked()
        {
            uses.push(FeatureUse {
                feature: catalog.first().map(|d| d.id.clone()).unwrap_or_default(),
                ..Default::default()
            });
            out.changed = true;
        }
        if ui
            .button("Add from densities")
            .on_hover_text(
                "Turn the Plants / Flowers / Small trees / Trees percentages above into baked features with matching density overrides.",
            )
            .clicked()
        {
            out.expand = true;
        }
    });
    out
}
