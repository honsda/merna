use super::*;

pub fn editor_tools_ui(ui: &mut egui::Ui, ed: &mut Editor, actions: &mut Vec<Act>) {
    side_title(ui, "TOOLS");
    ui.spacing_mut().item_spacing = egui::vec2(3.0, 3.0);
    egui::Grid::new("tool_grid")
        .min_col_width(30.0)
        .spacing([3.0, 3.0])
        .show(ui, |ui| {
            for (i, tool) in [
                Tool::Height,
                Tool::Water,
                Tool::Material,
                Tool::Biome,
                Tool::Tree,
                Tool::Structure,
            ]
            .into_iter()
            .enumerate()
            {
                tool_button(ui, ed, tool);
                if i % 6 == 5 {
                    ui.end_row();
                }
            }
        });

    // Radius: whole blocks only, like WorldPainter's brush size.
    ui.horizontal(|ui| {
        ui.label(RichText::new("Radius").small().color(MUTED));
        let mut r = ed.radius.round().clamp(1.0, 128.0) as i32;
        if ui
            .add(
                egui::DragValue::new(&mut r)
                    .range(1..=128)
                    .speed(1.0)
                    .suffix(" b"),
            )
            .changed()
        {
            ed.radius = r as f32;
        }
        ui.add(
            egui::Slider::new(&mut ed.radius, 1.0..=128.0)
                .integer()
                .show_value(false),
        );
    });

    // Brush pattern grid: three built-in shapes plus every mask in `brushes/`.
    ui.label(RichText::new("Brush pattern").small().color(MUTED));
    let thumbs: Vec<egui::TextureId> = ed.brushes.iter_mut().map(|m| m.thumb(ui.ctx())).collect();
    let mut pick: Option<Pattern> = None;
    egui::Grid::new("brush_grid")
        .min_col_width(32.0)
        .spacing([3.0, 3.0])
        .show(ui, |ui| {
            let builtins = [
                (Builtin::Round, Pattern::Round, "Round brush"),
                (Builtin::Square, Pattern::Square, "Square brush"),
                (Builtin::Diamond, Pattern::Diamond, "Diamond brush"),
            ];
            for (i, (kind, pat, tip)) in builtins.into_iter().enumerate() {
                if pattern_cell(ui, ed.pattern == pat, tip, |p, r, c| {
                    let bmp = match kind {
                        Builtin::Round => &icons::ROUND,
                        Builtin::Square => &icons::SQUARE,
                        Builtin::Diamond => &icons::DIAMOND,
                    };
                    icons::draw_mask(p, r, bmp, c);
                })
                .clicked()
                {
                    pick = Some(pat);
                }
                if i == 2 {
                    ui.end_row();
                }
            }
            for (i, tex) in thumbs.iter().enumerate() {
                let name = ed.brushes[i].name.clone();
                if pattern_cell(ui, ed.pattern == Pattern::Custom(i), &name, |p, r, _| {
                    p.image(
                        *tex,
                        r,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                })
                .clicked()
                {
                    pick = Some(Pattern::Custom(i));
                }
                if (i + 1) % 6 == 0 {
                    ui.end_row();
                }
            }
            if ed.brushes.is_empty() {
                ui.label(
                    RichText::new("drop PNG/SVG masks in brushes/")
                        .small()
                        .color(MUTED),
                );
                ui.end_row();
            }
        });
    if let Some(p) = pick {
        ed.pattern = p;
    }
    ui.horizontal(|ui| {
        ui.checkbox(&mut ed.brush_randomize, "Randomize")
            .on_hover_text("Randomly rotate and mirror custom brush masks on each dab");
        ui.label(RichText::new("Scatter").small().color(MUTED));
        ui.add(
            egui::Slider::new(&mut ed.brush_scatter_pct, 0.0..=100.0)
                .suffix(" %")
                .show_value(false),
        )
        .on_hover_text("Randomly offset each dab within this percentage of the brush radius");
        if ed.brush_scatter_pct > 0.0 {
            ui.label(
                RichText::new(format!("{:.0} %", ed.brush_scatter_pct))
                    .small()
                    .color(MUTED),
            );
        }
    });
    ui.horizontal(|ui| {
        ui.label(RichText::new("Spread").small().color(MUTED));
        ui.add(
            egui::Slider::new(&mut ed.brush_spread, 1..=16)
                .integer()
                .suffix(" x"),
        )
        .on_hover_text(
            "How many copies of the brush are stamped per dab, scattered around the cursor",
        );
    });
    if ui
        .small_button("Reload brushes")
        .on_hover_text(
            "Rescan the scene's brushes/ folder, the working directory and the app folder",
        )
        .clicked()
    {
        ed.reload_brushes();
    }

    match ed.tool {
        Tool::Height => {
            ui.horizontal_wrapped(|ui| {
                for (mode, label) in [
                    (HeightMode::Raise, "Raise"),
                    (HeightMode::Lower, "Lower"),
                    (HeightMode::Flatten, "Flatten"),
                    (HeightMode::Smooth, "Smooth"),
                ] {
                    if ui.selectable_label(ed.height_mode == mode, label).clicked() {
                        ed.height_mode = mode;
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.label(RichText::new("Strength").small().color(MUTED));
                ui.add(egui::Slider::new(&mut ed.strength_pct, 5.0..=100.0).suffix(" %"));
            });
            match ed.height_mode {
                HeightMode::Raise | HeightMode::Lower => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Blocks/dab").small().color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut ed.height_step)
                                .range(0.1..=8.0)
                                .speed(0.1)
                                .suffix(" b"),
                        );
                    });
                }
                HeightMode::Flatten => {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Target").small().color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut ed.flatten_level)
                                .speed(0.5)
                                .range(ed.world.min_y() as f32..=ed.world.max_y() as f32)
                                .suffix(" Y"),
                        );
                    });
                }
                HeightMode::Smooth => {
                    ui.label(
                        RichText::new("Averages the terrain under the brush.")
                            .small()
                            .color(MUTED),
                    );
                }
            }
        }
        Tool::Water => {
            ui.horizontal(|ui| {
                for (mode, label) in [(WaterMode::Fill, "Fill"), (WaterMode::Dry, "Dry")] {
                    if ui.selectable_label(ed.water_mode == mode, label).clicked() {
                        ed.water_mode = mode;
                    }
                }
                let max = ed.world.max_y() as f32;
                let min = ed.world.min_y() as f32;
                ui.label(RichText::new("level").small().color(MUTED));
                ui.add(
                    egui::DragValue::new(&mut ed.water_level)
                        .speed(0.5)
                        .range(min..=max)
                        .suffix(" Y"),
                );
            });
        }
        Tool::Material => {
            let items: Vec<(usize, String, [f32; 3])> = ed
                .world
                .terrain
                .iter()
                .enumerate()
                .map(|(i, key)| {
                    (
                        i,
                        world::terrain_label(i, key),
                        world::material_color(i as u8, 64),
                    )
                })
                .collect();
            swatch_grid(ui, &items, &mut ed.material, 10);
        }
        Tool::Biome => {
            let items: Vec<(usize, String, [f32; 3])> = ed
                .world
                .biomes
                .iter()
                .enumerate()
                .map(|(i, b)| (i, format!("{} ({})", b.name, b.id), b.style.grass_rgb()))
                .collect();
            swatch_grid(ui, &items, &mut ed.biome, 10);
            ui.horizontal(|ui| {
                if ui
                    .button("Biome editor...")
                    .on_hover_text(
                        "Show the biome editor in the main window to create, copy, delete or edit biomes",
                    )
                    .clicked()
                {
                    actions.push(Act::OpenBiomeEditor);
                }
            });
        }
        Tool::Tree => {
            ui.label(RichText::new("Tree area preset").small().color(MUTED));
            let mut codes: Vec<(u8, String, [f32; 3])> =
                vec![(0, "Eraser".into(), [0.45, 0.45, 0.45])];
            for p in &ed.world.tree_presets {
                codes.push((
                    p.code,
                    p.name.clone(),
                    [
                        p.color[0] as f32 / 255.0,
                        p.color[1] as f32 / 255.0,
                        p.color[2] as f32 / 255.0,
                    ],
                ));
            }
            let mut sel = ed.tree_kind;
            swatch_grid_codes(ui, &codes, &mut sel, 8);
            ed.tree_kind = sel;

            let next_code = |presets: &[merna_core::meta::TreePreset]| -> Option<u8> {
                (1u8..=255).find(|c| presets.iter().all(|p| p.code != *c))
            };
            ui.horizontal(|ui| {
                if ui.small_button("+ New preset").clicked() {
                    if let Some(code) = next_code(&ed.world.tree_presets) {
                        ed.world.tree_presets.push(merna_core::meta::TreePreset {
                            code,
                            name: format!("Custom {code}"),
                            color: [68, 160, 88],
                            spacing: 4,
                            density: 70,
                            trunk: 0,
                            canopy: 0,
                            entries: vec![merna_core::meta::TreePresetEntry {
                                kind: "oak".into(),
                                weight: 1,
                            }],
                        });
                        ed.tree_kind = code;
                        ed.mark_dirty();
                    }
                }
                let sel_idx = ed
                    .world
                    .tree_presets
                    .iter()
                    .position(|p| p.code == ed.tree_kind);
                if ui
                    .add_enabled(sel_idx.is_some(), egui::Button::new("Duplicate").small())
                    .clicked()
                {
                    if let (Some(idx), Some(code)) = (sel_idx, next_code(&ed.world.tree_presets)) {
                        let mut copy = ed.world.tree_presets[idx].clone();
                        copy.code = code;
                        copy.name = format!("{} copy", copy.name);
                        ed.world.tree_presets.push(copy);
                        ed.tree_kind = code;
                        ed.mark_dirty();
                    }
                }
                let can_del = sel_idx.is_some() && ed.world.tree_presets.len() > 1;
                if ui
                    .add_enabled(can_del, egui::Button::new("Delete").small())
                    .clicked()
                {
                    if let Some(idx) = sel_idx {
                        let removed = ed.world.tree_presets.remove(idx).code;
                        for t in &mut ed.world.tree {
                            if *t == removed {
                                *t = 0;
                            }
                        }
                        ed.tree_kind = ed.world.tree_presets[0].code;
                        ed.mark_dirty();
                    }
                }
            });

            if let Some(p_idx) = ed
                .world
                .tree_presets
                .iter()
                .position(|p| p.code == ed.tree_kind)
            {
                let mut tree_choices: Vec<(String, String)> = vec![
                    ("oak".into(), "Oak".into()),
                    ("birch".into(), "Birch".into()),
                    ("spruce".into(), "Spruce".into()),
                    ("mixed".into(), "Mixed (oak/birch/spruce)".into()),
                ];
                for e in &ed.world.schematics {
                    if e.is_tree() {
                        tree_choices.push((e.def.key.clone(), e.def.label()));
                    }
                }
                let mut changed = false;
                let p = &mut ed.world.tree_presets[p_idx];
                ui.separator();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Name").small().color(MUTED));
                    if ui
                        .add(egui::TextEdit::singleline(&mut p.name).desired_width(120.0))
                        .changed()
                    {
                        changed = true;
                    }
                    if egui::color_picker::color_edit_button_srgb(ui, &mut p.color).changed() {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Spacing").small().color(MUTED));
                    if ui
                        .add(
                            egui::DragValue::new(&mut p.spacing)
                                .range(1..=16)
                                .speed(1.0)
                                .custom_formatter(|n, _| {
                                    if n <= 1.0 {
                                        "off".into()
                                    } else {
                                        format!("{n:.0} blocks")
                                    }
                                }),
                        )
                        .on_hover_text("Export-time grid cell in blocks between trees")
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(RichText::new("Density").small().color(MUTED));
                    if ui
                        .add(
                            egui::DragValue::new(&mut p.density)
                                .range(1..=100)
                                .speed(1.0)
                                .suffix("%"),
                        )
                        .on_hover_text(
                            "Share of cells inside the painted area that generate a tree on export",
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Trunk").small().color(MUTED));
                    if ui
                        .add(
                            egui::DragValue::new(&mut p.trunk)
                                .range(0..=16)
                                .speed(1.0)
                                .custom_formatter(|n, _| {
                                    if n <= 0.0 {
                                        "auto".into()
                                    } else {
                                        format!("{n:.0}")
                                    }
                                }),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                    ui.label(RichText::new("Canopy").small().color(MUTED));
                    if ui
                        .add(
                            egui::DragValue::new(&mut p.canopy)
                                .range(0..=3)
                                .speed(1.0)
                                .custom_formatter(|n, _| {
                                    if n <= 0.0 {
                                        "auto".into()
                                    } else {
                                        format!("{n:.0}")
                                    }
                                }),
                        )
                        .changed()
                    {
                        changed = true;
                    }
                });
                ui.label(
                    RichText::new("Tree mix (generated on export)")
                        .small()
                        .color(MUTED),
                );
                let mut remove_entry: Option<usize> = None;
                let can_remove = p.entries.len() > 1;
                for (ei, entry) in p.entries.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        let shown = tree_choices
                            .iter()
                            .find(|(k, _)| k.eq_ignore_ascii_case(&entry.kind))
                            .map(|(_, l)| l.clone())
                            .unwrap_or_else(|| entry.kind.clone());
                        egui::ComboBox::from_id_salt(("tree_preset_entry", p_idx, ei))
                            .selected_text(shown)
                            .width(120.0)
                            .show_ui(ui, |ui| {
                                for (k, l) in &tree_choices {
                                    if ui.selectable_value(&mut entry.kind, k.clone(), l).changed()
                                    {
                                        changed = true;
                                    }
                                }
                            });
                        ui.label(RichText::new("w").small().color(MUTED));
                        if ui
                            .add(egui::DragValue::new(&mut entry.weight).range(1..=100))
                            .changed()
                        {
                            changed = true;
                        }
                        if can_remove && ui.small_button("×").clicked() {
                            remove_entry = Some(ei);
                        }
                    });
                }
                if let Some(ei) = remove_entry {
                    p.entries.remove(ei);
                    changed = true;
                }
                if ui.small_button("+ Add tree kind").clicked() {
                    p.entries.push(merna_core::meta::TreePresetEntry {
                        kind: "oak".into(),
                        weight: 1,
                    });
                    changed = true;
                }
                if changed {
                    ed.mark_dirty();
                }
            }

            if ui
                .button("Import tree model…")
                .on_hover_text(
                    "Schematic (.schem, .nbt, .schematic, .litematic) added as a tree preset",
                )
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Import a schematic as a tree")
                    .add_filter("Schematic", &["schem", "nbt", "schematic", "litematic"])
                    .pick_file()
                {
                    match ed.import_schematic(&path, "tree") {
                        Ok(key) => {
                            if let Some(code) = next_code(&ed.world.tree_presets) {
                                ed.world.tree_presets.push(merna_core::meta::TreePreset {
                                    code,
                                    name: key.clone(),
                                    color: [86, 128, 76],
                                    spacing: 5,
                                    density: 65,
                                    trunk: 0,
                                    canopy: 0,
                                    entries: vec![merna_core::meta::TreePresetEntry {
                                        kind: key.clone(),
                                        weight: 1,
                                    }],
                                });
                                ed.tree_kind = code;
                            }
                            ed.mark_dirty();
                            ed.status = Some((format!("Imported tree {key}."), false));
                        }
                        Err(e) => ed.status = Some((e, true)),
                    }
                }
            }
        }
        Tool::Structure => {
            ui.label(RichText::new("Structure model").small().color(MUTED));
            let models: Vec<usize> = ed
                .world
                .schematics
                .iter()
                .enumerate()
                .filter(|(_, e)| !e.is_tree())
                .map(|(i, _)| i)
                .collect();
            if models.is_empty() {
                ui.label(
                    RichText::new("No structure models yet: import one below.")
                        .small()
                        .color(MUTED),
                );
            } else {
                if !ed
                    .structure_sel
                    .map(|i| models.contains(&i))
                    .unwrap_or(false)
                {
                    ed.structure_sel = models.first().copied();
                }
                egui::Grid::new("structure_grid")
                    .min_col_width(120.0)
                    .spacing([4.0, 2.0])
                    .show(ui, |ui| {
                        for (n, &i) in models.iter().enumerate() {
                            let label = ed.world.schematics[i].def.label();
                            let size = ed.world.schematics[i].bp.size;
                            if ui
                                .selectable_label(ed.structure_sel == Some(i), label)
                                .on_hover_text(format!("{}x{}x{}", size[0], size[1], size[2]))
                                .clicked()
                            {
                                ed.structure_sel = Some(i);
                            }
                            if n % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Offset").small().color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut ed.structure_offset)
                            .range(-64..=64)
                            .speed(1.0)
                            .suffix(" Y"),
                    );
                    if ui
                        .small_button("Clear placed")
                        .on_hover_text("Remove every stamped structure")
                        .clicked()
                    {
                        ed.world.structures.clear();
                        ed.mark_dirty();
                    }
                });
                ui.label(
                    RichText::new(format!(
                        "{} placed - click on the map to stamp",
                        ed.world.structures.len()
                    ))
                    .small()
                    .color(MUTED),
                );
            }
            if ui
                .button("Import structure model…")
                .on_hover_text(
                    "Schematic (.schem, .nbt, .schematic, .litematic) stamped as a building",
                )
                .clicked()
            {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Import a schematic as a structure")
                    .add_filter("Schematic", &["schem", "nbt", "schematic", "litematic"])
                    .pick_file()
                {
                    match ed.import_schematic(&path, "structure") {
                        Ok(key) => {
                            ed.structure_sel =
                                ed.world.schematics.iter().position(|e| e.def.key == key);
                            ed.status = Some((format!("Imported structure {key}."), false));
                        }
                        Err(e) => ed.status = Some((e, true)),
                    }
                }
            }
        }
    }
}

pub const ACCENT: Color32 = Color32::from_rgb(122, 170, 245);

pub const PIXELATED: egui::TextureOptions = egui::TextureOptions {
    magnification: egui::TextureFilter::Nearest,
    minification: egui::TextureFilter::Linear,
    wrap_mode: egui::TextureWrapMode::ClampToEdge,
    mipmap_mode: None,
};

pub fn icon_button(
    ui: &mut egui::Ui,
    bmp: &'static [&'static str; 16],
    alt: &str,
    enabled: bool,
) -> bool {
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(26.0, 26.0),
        if enabled {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    let (bg, border) = if !enabled {
        (Color32::from_rgb(32, 35, 40), Color32::from_rgb(48, 52, 58))
    } else if resp.hovered() {
        (Color32::from_rgb(52, 64, 86), ACCENT)
    } else {
        (Color32::from_rgb(42, 46, 55), Color32::from_rgb(64, 70, 80))
    };
    let p = ui.painter();
    p.rect_filled(rect, 4.0, bg);
    p.rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(1.0_f32, border),
        egui::StrokeKind::Inside,
    );
    icons::draw(p, rect.shrink(4.0), bmp);
    if !enabled {
        // Fade the bitmap on a disabled button.
        p.rect_filled(
            rect.shrink(1.0),
            3.0,
            Color32::from_rgba_unmultiplied(32, 35, 40, 150),
        );
    }
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, alt));
    let resp = resp.on_hover_text(alt);
    enabled && resp.clicked()
}

pub fn tool_button(ui: &mut egui::Ui, ed: &mut Editor, tool: Tool) {
    let selected = ed.tool == tool;
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::click());
    let bg = if selected {
        Color32::from_rgb(54, 84, 138)
    } else if resp.hovered() {
        Color32::from_rgb(48, 53, 62)
    } else {
        Color32::from_rgb(36, 40, 47)
    };
    ui.painter().rect_filled(rect, 0.0, bg);
    ui.painter().rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(
            1.0_f32,
            if selected {
                ACCENT
            } else {
                Color32::from_rgb(58, 63, 72)
            },
        ),
        egui::StrokeKind::Inside,
    );
    draw_tool_glyph(ui.painter(), rect.shrink(3.0), tool);
    let resp = resp.on_hover_text(tool_label(tool));
    if resp.clicked() {
        ed.tool = tool;
    }
}

pub fn tool_label(tool: Tool) -> &'static str {
    match tool {
        Tool::Height => "Height: raise, lower, flatten or smooth",
        Tool::Water => "Water: fill to a level or dry",
        Tool::Material => "Material: paint the surface material",
        Tool::Biome => "Biome: paint the biome",
        Tool::Tree => "Trees: plant or erase trees",
        Tool::Structure => "Structures: stamp a schematic model",
    }
}

pub fn draw_tool_glyph(p: &egui::Painter, r: egui::Rect, tool: Tool) {
    let bmp = match tool {
        Tool::Height => &icons::HEIGHT,
        Tool::Water => &icons::WATER,
        Tool::Material => &icons::MATERIAL,
        Tool::Biome => &icons::BIOME,
        Tool::Tree => &icons::TREE,
        Tool::Structure => &icons::STRUCTURE,
    };
    icons::draw(p, r, bmp);
}
