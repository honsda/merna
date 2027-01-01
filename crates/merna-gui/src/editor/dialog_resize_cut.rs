use super::*;

pub const TERRAIN_NAMES: [&str; 10] = [
    "Grass", "Podzol", "Sand", "Stone", "Gravel", "Dirt", "Moss", "Mud", "Snow", "Mycelium",
];

impl Editor {
    pub fn ui_resize_dialog(&mut self, ctx: &egui::Context) {
        if self.dlg_resize.is_none() {
            return;
        }
        let closed = dialog_viewport(
            ctx,
            "merna_resize_dialog",
            "Resize map",
            [660.0, 800.0],
            [520.0, 460.0],
            |ui, ctx| self.resize_dialog_body(ui, ctx),
        );
        if closed {
            self.dlg_resize = None;
        }
    }
    pub fn resize_dialog_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(d) = self.dlg_resize.as_ref() else {
            return;
        };
        let (ow, oh) = (self.world.width, self.world.height);
        let (min_y, max_y) = (self.world.min_y(), self.world.max_y());
        let mut dlg = ResizeDialog {
            width: d.width,
            height: d.height,
            fill: d.fill,
            fill_height: d.fill_height,
            sel: d.sel.clone(),
            cut_mode: d.cut_mode,
            cut_fill_height: d.cut_fill_height,
            grid: d.grid.clone(),
            terrain: d.terrain.clone(),
            error: d.error.clone(),
        };
        if dlg.terrain.is_none() {
            dlg.terrain = Some(chunkgrid::terrain_texture(
                ctx,
                &self.world,
                "resize_dialog_terrain",
            ));
        }
        let mut apply = false;
        let mut cancel = false;
        let mut make_scale = false;

        ui.label(
            RichText::new(format!(
                "Current size: {ow} × {oh} blocks ({} × {} chunks). The old map keeps its top-left corner where the offset puts it. Resizing is one undo step and carries layers along.",
                ow.div_ceil(16),
                oh.div_ceil(16)
            ))
            .color(MUTED)
            .small(),
        );
        ui.add_space(4.0);
        ui.label(RichText::new("Cut chunks before resizing (optional)").strong());
        ui.label(
            RichText::new(
                "Pick whole 16 × 16 chunks of the current map to cut out first; the resize below then applies to what remains. Click toggles a chunk, drag selects a bounding box (Shift adds, Ctrl removes); wheel zooms, right-drag pans.",
            )
            .color(MUTED)
            .small(),
        );
        ui.add_space(2.0);
        if chunkgrid::grid_ui(
            ui,
            "resize_cut_grid",
            &mut dlg.grid,
            &mut dlg.sel,
            ow,
            oh,
            dlg.terrain.as_ref(),
        ) {
            dlg.error = None;
        }
        ui.add_space(4.0);

        let btn_h = 40.0;
        let rest_h = (ui.available_height() - btn_h).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("resize_dialog_scroll")
            .max_height(rest_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if !dlg.sel.is_empty() {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Cut action").color(MUTED));
                        let rect_ok = dlg.sel.as_rect().is_some();
                        for (mode, tip) in [
                            (
                                ops::CutMode::FillHole,
                                "Remove the selected chunks and leave flat ground (cut fill height); the map keeps its size before the resize",
                            ),
                            (
                                ops::CutMode::CloseGap,
                                "Remove the selected chunks and slide the rest together; only for a single rectangle of chunks",
                            ),
                            (
                                ops::CutMode::Crop,
                                "Keep only the chunk bounding box of the selection; unselected chunks inside it are flattened to flat ground",
                            ),
                        ] {
                            let enabled = mode != ops::CutMode::CloseGap || rect_ok;
                            ui.add_enabled_ui(enabled, |ui| {
                                ui.selectable_value(&mut dlg.cut_mode, mode, mode.label())
                            })
                            .inner
                            .on_hover_text(tip)
                            .on_disabled_hover_text(
                                "Close gap needs a single rectangular block of chunks — select a rectangle, or pick Fill hole / Crop",
                            );
                        }
                    });
                    ui.label(RichText::new(dlg.cut_mode.hint()).color(MUTED).small());
                    if dlg.cut_mode != ops::CutMode::CloseGap {
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("Cut fill height").color(MUTED));
                            ui.add(
                                egui::DragValue::new(&mut dlg.cut_fill_height)
                                    .range(min_y..=max_y)
                                    .speed(1)
                                    .suffix(" Y"),
                            )
                            .on_hover_text("Height of the flat ground left where chunks are removed");
                        });
                    }
                    match ops::cut_chunks_size(ow, oh, &dlg.sel, dlg.cut_mode) {
                        Ok((cw, ch)) => {
                            ui.label(
                                RichText::new(format!(
                                    "Cutting {} chunk(s) leaves {cw} × {ch} blocks; the resize then makes it {} × {} blocks.",
                                    dlg.sel.count(),
                                    dlg.width,
                                    dlg.height
                                ))
                                .small()
                                .color(MUTED),
                            );
                        }
                        Err(e) => {
                            ui.label(RichText::new(e).color(RED).small());
                        }
                    }
                }
                ui.add_space(6.0);
                ui.separator();
                ui.label(RichText::new("Resize").strong());
                egui::Grid::new("resize_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("Width").color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut dlg.width)
                                .range(1..=ops::MAX_SIDE)
                                .speed(8)
                                .suffix(" blocks"),
                        );
                        ui.end_row();
                        ui.label(RichText::new("Height").color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut dlg.height)
                                .range(1..=ops::MAX_SIDE)
                                .speed(8)
                                .suffix(" blocks"),
                        );
                        ui.end_row();
                        ui.label(RichText::new("New area").color(MUTED));
                        ui.horizontal(|ui| {
                            for (mode, tip) in [
                                (FillMode::Clamp, "Stretch the edge column/row into the new area (pads the map)"),
                                (FillMode::Tile, "Repeat the old map into the new area"),
                                (FillMode::Constant, "Fill the new area with the chosen height, material and biome"),
                            ] {
                                ui.selectable_value(&mut dlg.fill, mode, mode.label())
                                    .on_hover_text(tip);
                            }
                        });
                        ui.end_row();
                        ui.label(RichText::new("Old map at").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.label("X");
                            ui.add(egui::DragValue::new(&mut self.dlg_offset.0).speed(1));
                            ui.label("Z");
                            ui.add(egui::DragValue::new(&mut self.dlg_offset.1).speed(1));
                            if ui
                                .small_button("Centre")
                                .on_hover_text("Centre the old map in the new canvas")
                                .clicked()
                            {
                                self.dlg_offset = (
                                    ((dlg.width as f64 - ow as f64) / 2.0).round() as i32,
                                    ((dlg.height as f64 - oh as f64) / 2.0).round() as i32,
                                );
                            }
                            if ui
                                .small_button("Corner")
                                .on_hover_text("Put the old map back in the top-left corner")
                                .clicked()
                            {
                                self.dlg_offset = (0, 0);
                            }
                        });
                        ui.end_row();
                        if dlg.fill == FillMode::Constant {
                            ui.label(RichText::new("Fill height").color(MUTED));
                            ui.add(
                                egui::DragValue::new(&mut dlg.fill_height)
                                    .range(min_y..=max_y)
                                    .speed(1)
                                    .suffix(" Y"),
                            );
                            ui.end_row();
                            ui.label(RichText::new("Fill material").color(MUTED));
                            egui::ComboBox::from_id_salt("resize_fill_mat")
                                .width(200.0)
                                .selected_text(
                                    TERRAIN_NAMES[usize::from(self.dlg_fill_material.min(9))],
                                )
                                .show_ui(ui, |ui| {
                                    for (i, name) in TERRAIN_NAMES.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut self.dlg_fill_material,
                                            i as u8,
                                            *name,
                                        );
                                    }
                                });
                            ui.end_row();
                            ui.label(RichText::new("Fill biome").color(MUTED));
                            egui::ComboBox::from_id_salt("resize_fill_biome")
                                .width(200.0)
                                .selected_text(
                                    self.world
                                        .biomes
                                        .get(usize::from(self.dlg_fill_biome))
                                        .map(|b| b.name.clone())
                                        .unwrap_or_else(|| "-".into()),
                                )
                                .show_ui(ui, |ui| {
                                    for (i, b) in self.world.biomes.iter().enumerate() {
                                        ui.selectable_value(
                                            &mut self.dlg_fill_biome,
                                            i as u8,
                                            &b.name,
                                        );
                                    }
                                });
                            ui.end_row();
                        }
                    });
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!(
                        "New size: {} × {} blocks = {} chunks. Memory: about {:.0} MB.",
                        dlg.width,
                        dlg.height,
                        (dlg.width as u64).div_ceil(16) * (dlg.height as u64).div_ceil(16),
                        dlg.width as f64 * dlg.height as f64 * 10.0 / 1_048_576.0
                    ))
                    .small()
                    .color(MUTED),
                );
                if let Some(err) = &dlg.error {
                    ui.label(RichText::new(err).color(RED).small());
                }
            });
        ui.add_space(4.0);
        ui.separator();
        let spec = ResizeSpec {
            width: dlg.width,
            height: dlg.height,
            offset_x: self.dlg_offset.0,
            offset_z: self.dlg_offset.1,
            fill: dlg.fill,
            fill_height: dlg.fill_height,
            fill_material: self.dlg_fill_material.min(9),
            fill_biome: self.dlg_fill_biome,
        };
        let valid = ops::validate_resize(&spec);
        if let Some(err) = valid.as_ref().err() {
            ui.label(RichText::new(err.as_str()).color(RED).small());
        }
        let cut_ok =
            dlg.sel.is_empty() || ops::cut_chunks_size(ow, oh, &dlg.sel, dlg.cut_mode).is_ok();
        let same = dlg.width == ow && dlg.height == oh && self.dlg_offset == (0, 0);
        let can_apply = valid.is_ok() && cut_ok && (!same || !dlg.sel.is_empty());
        ui.horizontal(|ui| {
            let label = if dlg.sel.is_empty() {
                "Apply resize".to_string()
            } else {
                format!("Cut {} chunk(s) + resize", dlg.sel.count())
            };
            if ui
                .add_enabled(can_apply, egui::Button::new(RichText::new(label).strong()))
                .clicked()
            {
                apply = true;
            }
            if ui
                .button("Resample instead…")
                .on_hover_text("Scale the contents with the canvas instead of copying/filling (bilinear heights, nearest materials); any selected chunks are ignored")
                .clicked()
            {
                make_scale = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
        if make_scale {
            let mut sd = ScaleDialog::new(self);
            sd.width = dlg.width;
            sd.height = dlg.height;
            self.dlg_scale = Some(sd);
            self.dlg_resize = None;
            return;
        }
        if cancel {
            self.dlg_resize = None;
            return;
        }
        if apply {
            let spec = ResizeSpec {
                width: dlg.width,
                height: dlg.height,
                offset_x: self.dlg_offset.0,
                offset_z: self.dlg_offset.1,
                fill: dlg.fill,
                fill_height: dlg.fill_height,
                fill_material: self.dlg_fill_material.min(9),
                fill_biome: self.dlg_fill_biome,
            };
            let res = if dlg.sel.is_empty() {
                self.op_resize(&spec)
            } else {
                self.op_cut_and_resize(&dlg.sel, dlg.cut_mode, dlg.cut_fill_height, &spec)
            };
            match res {
                Ok(()) => self.dlg_resize = None,
                Err(e) => {
                    dlg.error = Some(e);
                    self.dlg_resize = Some(dlg);
                }
            }
        } else {
            self.dlg_resize = Some(dlg);
        }
    }
    pub fn ui_cut_dialog(&mut self, ctx: &egui::Context) {
        if self.dlg_cut.is_none() {
            return;
        }
        let closed = dialog_viewport(
            ctx,
            "merna_cut_dialog",
            "Cut / Crop map",
            [680.0, 780.0],
            [520.0, 460.0],
            |ui, ctx| self.cut_dialog_body(ui, ctx),
        );
        if closed {
            self.dlg_cut = None;
        }
    }
    pub fn cut_dialog_body(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(d) = self.dlg_cut.as_ref() else {
            return;
        };
        let (ow, oh) = (self.world.width, self.world.height);
        let (min_y, max_y) = (self.world.min_y(), self.world.max_y());
        let mut dlg = CutDialog {
            sel: d.sel.clone(),
            x0: d.x0,
            z0: d.z0,
            x1: d.x1,
            z1: d.z1,
            mode: d.mode,
            fill_height: d.fill_height,
            grid: d.grid.clone(),
            terrain: d.terrain.clone(),
            error: d.error.clone(),
        };
        if dlg.terrain.is_none() {
            dlg.terrain = Some(chunkgrid::terrain_texture(
                ctx,
                &self.world,
                "cut_dialog_terrain",
            ));
        }
        let mut apply = false;
        let mut cancel = false;

        ui.label(
            RichText::new(format!(
                "Map: {ow} × {oh} blocks ({} × {} chunks). Every selection is whole 16 × 16 chunks; coordinates are blocks from the top-left, x to the right and z down.",
                ow.div_ceil(16),
                oh.div_ceil(16)
            ))
            .color(MUTED)
            .small(),
        );
        ui.add_space(4.0);
        if chunkgrid::grid_ui(
            ui,
            "cut_chunk_grid",
            &mut dlg.grid,
            &mut dlg.sel,
            ow,
            oh,
            dlg.terrain.as_ref(),
        ) {
            dlg.error = None;
            let b = dlg
                .sel
                .block_bbox(ow, oh)
                .unwrap_or(ops::Rect::new(0, 0, 0, 0));
            dlg.x0 = b.x0;
            dlg.z0 = b.z0;
            dlg.x1 = b.x1;
            dlg.z1 = b.z1;
        }
        ui.add_space(4.0);

        let btn_h = 40.0;
        let rest_h = (ui.available_height() - btn_h).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("cut_dialog_scroll")
            .max_height(rest_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut bounds_edited = false;
                egui::Grid::new("cut_bounds_grid")
                    .num_columns(2)
                    .spacing([12.0, 8.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("From X / Z").color(MUTED));
                        ui.horizontal(|ui| {
                            let a = ui
                                .add(egui::DragValue::new(&mut dlg.x0).range(0..=ow).speed(8));
                            ui.label("×");
                            let b = ui
                                .add(egui::DragValue::new(&mut dlg.z0).range(0..=oh).speed(8));
                            bounds_edited |= a.changed() || b.changed();
                        });
                        ui.end_row();
                        ui.label(RichText::new("To X / Z").color(MUTED));
                        ui.horizontal(|ui| {
                            let a = ui
                                .add(egui::DragValue::new(&mut dlg.x1).range(0..=ow).speed(8));
                            ui.label("×");
                            let b = ui
                                .add(egui::DragValue::new(&mut dlg.z1).range(0..=oh).speed(8));
                            bounds_edited |= a.changed() || b.changed();
                        });
                        ui.end_row();
                    });
                if bounds_edited {
                    let r = ops::Rect::new(
                        dlg.x0.min(dlg.x1),
                        dlg.z0.min(dlg.z1),
                        dlg.x0.max(dlg.x1),
                        dlg.z0.max(dlg.z1),
                    );
                    dlg.sel.set_block_rect(ow, oh, r);
                    let b = dlg
                        .sel
                        .block_bbox(ow, oh)
                        .unwrap_or(ops::Rect::new(0, 0, 0, 0));
                    dlg.x0 = b.x0;
                    dlg.z0 = b.z0;
                    dlg.x1 = b.x1;
                    dlg.z1 = b.z1;
                    dlg.error = None;
                }
                ui.add_space(4.0);
                ui.label(RichText::new("Action").color(MUTED));
                ui.horizontal(|ui| {
                    let rect_ok = dlg.sel.as_rect().is_some();
                    for (mode, tip) in [
                        (
                            ops::CutMode::Crop,
                            "Keep only the chunk box around the selection; unselected chunks inside it are flattened to flat ground",
                        ),
                        (
                            ops::CutMode::CloseGap,
                            "Remove the selection and slide the rest together so no gap remains; only for a single rectangle of chunks",
                        ),
                        (
                            ops::CutMode::FillHole,
                            "Keep the map size and flatten the selection to the fill height",
                        ),
                    ] {
                        let enabled = mode != ops::CutMode::CloseGap || rect_ok;
                        ui.add_enabled_ui(enabled, |ui| {
                            ui.selectable_value(&mut dlg.mode, mode, mode.label())
                        })
                        .inner
                        .on_hover_text(tip)
                        .on_disabled_hover_text(
                            "Close gap needs a single rectangular block of chunks — select a rectangle, or pick Crop / Fill hole",
                        );
                    }
                });
                ui.label(RichText::new(dlg.mode.hint()).color(MUTED).small());
                if dlg.mode != ops::CutMode::CloseGap {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Fill height").color(MUTED));
                        ui.add(
                            egui::DragValue::new(&mut dlg.fill_height)
                                .range(min_y..=max_y)
                                .speed(1)
                                .suffix(" Y"),
                        )
                        .on_hover_text("Height of the flat ground left where chunks are removed");
                    });
                }
                ui.add_space(4.0);
                let summary = match (dlg.sel.chunk_bbox(), dlg.sel.block_bbox(ow, oh)) {
                    (Some(_), Some(bb)) => format!(
                        "Selection: {} of {} chunks ({}, {} × {} blocks at x {}..{}, z {}..{}).",
                        dlg.sel.count(),
                        dlg.sel.total(),
                        if dlg.sel.as_rect().is_some() {
                            "one rectangle"
                        } else {
                            "free shape"
                        },
                        bb.width(),
                        bb.height(),
                        bb.x0,
                        bb.x1,
                        bb.z0,
                        bb.z1
                    ),
                    _ => "Selection: empty — click or drag on the grid to pick chunks."
                        .to_string(),
                };
                ui.label(RichText::new(summary).small().color(MUTED));
                match ops::cut_chunks_size(ow, oh, &dlg.sel, dlg.mode) {
                    Ok((rw, rh)) => {
                        ui.label(
                            RichText::new(format!("Resulting map: {rw} × {rh} blocks."))
                                .small()
                                .color(GREEN),
                        );
                    }
                    Err(e) => {
                        ui.label(RichText::new(e).color(RED).small());
                    }
                }
                if let Some(err) = &dlg.error {
                    ui.label(RichText::new(err).color(RED).small());
                }
            });
        ui.add_space(4.0);
        ui.separator();
        let can_apply = ops::cut_chunks_size(ow, oh, &dlg.sel, dlg.mode).is_ok();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(
                    can_apply,
                    egui::Button::new(RichText::new("Apply").strong()),
                )
                .clicked()
            {
                apply = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
        if cancel {
            self.dlg_cut = None;
            return;
        }
        if apply {
            match self.op_cut_chunks(&dlg.sel, dlg.mode, dlg.fill_height) {
                Ok(()) => self.dlg_cut = None,
                Err(e) => {
                    dlg.error = Some(e);
                    self.dlg_cut = Some(dlg);
                }
            }
        } else {
            self.dlg_cut = Some(dlg);
        }
    }
}
