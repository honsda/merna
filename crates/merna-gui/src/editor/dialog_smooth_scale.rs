use super::*;

impl Editor {
    pub fn ui_smooth_dialog(&mut self, ctx: &egui::Context) {
        if self.dlg_smooth.is_none() {
            return;
        }
        let closed = dialog_viewport(
            ctx,
            "merna_smooth_dialog",
            "Smooth / global operations",
            [520.0, 320.0],
            [420.0, 240.0],
            |ui, _ctx| self.smooth_dialog_body(ui),
        );
        if closed {
            self.dlg_smooth = None;
        }
    }
    pub fn smooth_dialog_body(&mut self, ui: &mut egui::Ui) {
        let Some(d) = self.dlg_smooth.as_ref() else {
            return;
        };
        let mut dlg = SmoothDialog {
            op: d.op,
            amount: d.amount,
            seed: d.seed,
            error: d.error.clone(),
        };
        let mut apply = false;
        let mut cancel = false;
        ui.set_min_width(440.0);
        ui.label(
                    RichText::new("Whole-map height operations, applied in one undo step. With layers, the operation edits the base map under the layers.")
                        .color(MUTED)
                        .small(),
                );
        ui.add_space(6.0);
        egui::Grid::new("smooth_grid")
            .num_columns(2)
            .spacing([12.0, 8.0])
            .show(ui, |ui| {
                ui.label(RichText::new("Operation").color(MUTED));
                egui::ComboBox::from_id_salt("smooth_op")
                    .width(250.0)
                    .selected_text(dlg.op.label())
                    .show_ui(ui, |ui| {
                        for op in [
                            GlobalOp::Smooth,
                            GlobalOp::Sharpen,
                            GlobalOp::Terrace,
                            GlobalOp::Noise,
                            GlobalOp::Erode,
                        ] {
                            if ui
                                .selectable_value(&mut dlg.op, op, op.label())
                                .on_hover_text(op.hint())
                                .changed()
                            {
                                dlg.amount = SmoothDialog::default_amount(op);
                            }
                        }
                    });
                ui.end_row();
                ui.label(RichText::new("Amount").color(MUTED));
                match dlg.op {
                    GlobalOp::Smooth => {
                        ui.add(
                            egui::Slider::new(&mut dlg.amount, 1.0..=16.0)
                                .integer()
                                .suffix(" passes"),
                        );
                    }
                    GlobalOp::Sharpen => {
                        ui.add(
                            egui::Slider::new(&mut dlg.amount, 0.0..=2.0).suffix(" × high-pass"),
                        );
                    }
                    GlobalOp::Terrace => {
                        ui.add(
                            egui::Slider::new(&mut dlg.amount, 1.0..=32.0).suffix(" blocks/step"),
                        );
                    }
                    GlobalOp::Noise => {
                        ui.add(
                            egui::Slider::new(&mut dlg.amount, 0.1..=32.0)
                                .logarithmic(true)
                                .suffix(" blocks"),
                        );
                    }
                    GlobalOp::Erode => {
                        ui.add(egui::Slider::new(&mut dlg.amount, -16.0..=16.0).suffix(" blocks"));
                    }
                }
                ui.end_row();
                if dlg.op == GlobalOp::Noise {
                    ui.label(RichText::new("Seed").color(MUTED));
                    ui.add(egui::DragValue::new(&mut dlg.seed).speed(1));
                    ui.end_row();
                }
            });
        ui.add_space(4.0);
        ui.label(RichText::new(dlg.op.hint()).color(MUTED).small());
        if let Some(err) = &dlg.error {
            ui.label(RichText::new(err).color(RED).small());
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let ok = dlg.amount.is_finite()
                && dlg.amount != 0.0
                && !(dlg.op == GlobalOp::Smooth && dlg.amount < 1.0);
            if ui
                .add_enabled(ok, egui::Button::new(RichText::new("Apply").strong()))
                .clicked()
            {
                apply = true;
            }
            if ui.button("Cancel").clicked() {
                cancel = true;
            }
        });
        if cancel {
            self.dlg_smooth = None;
            return;
        }
        if apply {
            let (op, amount, seed) = (dlg.op, dlg.amount, dlg.seed);
            match self.op_global(op, amount, seed) {
                Ok(()) => self.dlg_smooth = None,
                Err(e) => {
                    dlg.error = Some(e);
                    self.dlg_smooth = Some(dlg);
                }
            }
        } else {
            self.dlg_smooth = Some(dlg);
        }
    }
    pub fn ui_scale_dialog(&mut self, ctx: &egui::Context) {
        if self.dlg_scale.is_none() {
            return;
        }
        let closed = dialog_viewport(
            ctx,
            "merna_scale_dialog",
            "Resample map",
            [500.0, 360.0],
            [420.0, 260.0],
            |ui, _ctx| self.scale_dialog_body(ui),
        );
        if closed {
            self.dlg_scale = None;
        }
    }
    pub fn scale_dialog_body(&mut self, ui: &mut egui::Ui) {
        let Some(d) = self.dlg_scale.as_ref() else {
            return;
        };
        let (ow, oh) = (self.world.width, self.world.height);
        let mut dlg = ScaleDialog {
            width: d.width,
            height: d.height,
            error: d.error.clone(),
        };
        let mut apply = false;
        let mut cancel = false;
        ui.set_min_width(420.0);
        ui.label(
                    RichText::new(format!(
                        "Current size: {ow} × {oh} blocks. Resampling keeps the whole map but changes its resolution: heights are blended (bilinear), materials, biomes and water use the nearest block. Layers are baked into the result because layer paint cannot be resampled.",
                    ))
                    .color(MUTED)
                    .small(),
                );
        ui.add_space(6.0);
        egui::Grid::new("scale_grid")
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
                ui.label(RichText::new("Quick scale").color(MUTED));
                ui.horizontal(|ui| {
                    for factor in [2.0f64, 4.0] {
                        let label = format!("×{}", factor as u32);
                        if ui.button(label).clicked() {
                            dlg.width =
                                ((ow as f64 * factor).round() as u32).clamp(1, ops::MAX_SIDE);
                            dlg.height =
                                ((oh as f64 * factor).round() as u32).clamp(1, ops::MAX_SIDE);
                        }
                    }
                    if ui
                        .button("÷2")
                        .on_hover_text("Halve the map (downscale by 2)")
                        .clicked()
                    {
                        dlg.width = (ow / 2).max(1);
                        dlg.height = (oh / 2).max(1);
                    }
                });
                ui.end_row();
            });
        ui.add_space(6.0);
        ui.label(
            RichText::new(format!(
                "New size: {} × {} blocks. Memory: about {:.0} MB.{}",
                dlg.width,
                dlg.height,
                dlg.width as f64 * dlg.height as f64 * 10.0 / 1_048_576.0,
                if !self.layers.is_empty() {
                    " Layers will be baked."
                } else {
                    ""
                }
            ))
            .small()
            .color(MUTED),
        );
        if let Some(err) = ops::validate_size(dlg.width, dlg.height).err() {
            ui.label(RichText::new(err).color(RED).small());
        }
        if let Some(err) = &dlg.error {
            ui.label(RichText::new(err).color(RED).small());
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let same = dlg.width == ow && dlg.height == oh;
            let valid = ops::validate_size(dlg.width, dlg.height).is_ok();
            if ui
                .add_enabled(
                    valid && !same,
                    egui::Button::new(RichText::new("Apply resample").strong()),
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
            self.dlg_scale = None;
            return;
        }
        if apply {
            match self.op_scale(dlg.width, dlg.height) {
                Ok(()) => self.dlg_scale = None,
                Err(e) => {
                    dlg.error = Some(e);
                    self.dlg_scale = Some(dlg);
                }
            }
        } else {
            self.dlg_scale = Some(dlg);
        }
    }
}
