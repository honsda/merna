use super::*;

impl MernaApp {
    pub fn ui_new_dialog(&mut self, ctx: &egui::Context) {
        if self.new_dialog.is_none() {
            return;
        }
        let mut create = false;
        let mut cancel = false;
        let closed = dialog_viewport(
            ctx,
            "merna_new_world_dialog",
            "New world",
            [500.0, 440.0],
            [440.0, 380.0],
            |ui, _ctx| {
                let form = self.new_dialog.as_mut().unwrap();
                ui.set_min_width(430.0);
                egui::Grid::new("new_world_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Name").color(MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut form.name)
                                .desired_width(300.0)
                                .hint_text("my_world"),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Title").color(MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut form.title)
                                .desired_width(300.0)
                                .hint_text("optional display title"),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Size").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut form.width)
                                    .range(16..=4096)
                                    .speed(8)
                                    .suffix(" ×"),
                            );
                            ui.add(
                                egui::DragValue::new(&mut form.height)
                                    .range(16..=4096)
                                    .speed(8)
                                    .suffix(" blocks"),
                            );
                        });
                        ui.end_row();

                        ui.label("");
                        ui.horizontal(|ui| {
                            for s in [256u32, 512, 1024, 2048] {
                                if ui
                                    .selectable_label(
                                        form.width == s && form.height == s,
                                        format!("{s}×{s}"),
                                    )
                                    .clicked()
                                {
                                    form.width = s;
                                    form.height = s;
                                }
                            }
                        });
                        ui.end_row();

                        ui.label(RichText::new("Ground level").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut form.base)
                                    .range(1..=250)
                                    .speed(1)
                                    .suffix(" Y"),
                            );
                            ui.label(
                                RichText::new("sea level is one block lower")
                                    .small()
                                    .color(MUTED),
                            );
                        });
                        ui.end_row();

                        ui.label(RichText::new("Surface").color(MUTED));
                        egui::ComboBox::from_id_salt("new_world_mat")
                            .width(230.0)
                            .selected_text(world::TERRAIN_LABELS[form.material.min(9)])
                            .show_ui(ui, |ui| {
                                for (i, label) in world::TERRAIN_LABELS.iter().enumerate() {
                                    ui.selectable_value(&mut form.material, i, *label);
                                }
                            });
                        ui.end_row();

                        ui.label(RichText::new("Biome").color(MUTED));
                        egui::ComboBox::from_id_salt("new_world_biome")
                            .width(230.0)
                            .selected_text(
                                world::DEFAULT_BIOMES
                                    [form.biome.min(world::DEFAULT_BIOMES.len() - 1)]
                                .2,
                            )
                            .show_ui(ui, |ui| {
                                for (i, &(_, id, name)) in world::DEFAULT_BIOMES.iter().enumerate()
                                {
                                    ui.selectable_value(
                                        &mut form.biome,
                                        i,
                                        format!("{name} ({id})"),
                                    );
                                }
                            });
                        ui.end_row();
                    });
                if let Some(e) = &form.error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(e).color(RED));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui
                        .add(egui::Button::new(RichText::new("Create world").strong()))
                        .clicked()
                    {
                        create = true;
                    }
                    if ui.button("Cancel").clicked() {
                        cancel = true;
                    }
                });
            },
        );
        if closed {
            cancel = true;
        }
        if cancel {
            self.new_dialog = None;
        }
        if create {
            let form = self.new_dialog.take().unwrap();
            let w = form.width.clamp(16, 4096);
            let h = form.height.clamp(16, 4096);
            if (w as u64) * (h as u64) > 4096 * 4096 {
                self.new_dialog = Some(NewWorldForm {
                    error: Some("That world would be larger than 4096 × 4096 blocks.".into()),
                    ..form
                });
                return;
            }
            let mut id: String = form
                .name
                .trim()
                .to_lowercase()
                .chars()
                .map(|c| {
                    if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                        c
                    } else {
                        '_'
                    }
                })
                .collect();
            while id.contains("__") {
                id = id.replace("__", "_");
            }
            let id = id.trim_matches('_').to_string();
            let id = if id.is_empty() {
                "my_world".to_string()
            } else {
                id
            };
            let title = form.title.trim().to_string();
            let world = WorldMap::new_flat(
                &id,
                &title,
                w,
                h,
                form.base.clamp(1, 250),
                form.material.min(9) as u8,
                form.biome.min(world::DEFAULT_BIOMES.len() - 1) as u8,
            );
            self.editor_set_world(world, None, ctx);
            if let Some(ed) = self.editor.as_mut() {
                ed.dirty = true;
                ed.radius = ((w.min(h) as f32) / 24.0).clamp(4.0, 48.0);
                ed.status = Some((
                    format!("Created {id} ({w} × {h}). Paint with the tools on the left, then Export world."),
                    false,
                ));
            }
        }
    }
}
