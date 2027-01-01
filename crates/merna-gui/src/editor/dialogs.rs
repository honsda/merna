use super::*;

impl Editor {
    pub fn ui_global_ops(&mut self, ctx: &egui::Context) {
        self.ui_resize_dialog(ctx);
        self.ui_cut_dialog(ctx);
        self.ui_smooth_dialog(ctx);
        self.ui_scale_dialog(ctx);
        self.ui_river_dialog(ctx);
        self.ui_layers_panel(ctx);
        self.ui_history_panel(ctx);
    }
    pub fn ui_history_panel(&mut self, ctx: &egui::Context) {
        if !self.show_history {
            return;
        }
        let mut jump_to: Option<usize> = None;
        let mut do_undo = false;
        let mut do_redo = false;
        let mut do_clear = false;
        let closed = dialog_viewport(
            ctx,
            "merna_history_panel",
            "Action history",
            [280.0, 340.0],
            [220.0, 200.0],
            |ui, _ctx| {
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(self.can_undo(), egui::Button::new("Undo"))
                        .clicked()
                    {
                        do_undo = true;
                    }
                    if ui
                        .add_enabled(self.can_redo(), egui::Button::new("Redo"))
                        .clicked()
                    {
                        do_redo = true;
                    }
                    if ui
                        .add_enabled(
                            !self.undo.is_empty() || !self.redo.is_empty(),
                            egui::Button::new("Clear"),
                        )
                        .clicked()
                    {
                        do_clear = true;
                    }
                });
                ui.separator();
                let current = self.undo.len();
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if ui.selectable_label(current == 0, "Initial state").clicked() {
                            jump_to = Some(0);
                        }
                        for (idx, snap) in self.undo.iter().enumerate() {
                            let step = idx + 1;
                            let label = format!("{step}. {}", snap.label);
                            if ui.selectable_label(current == step, label).clicked() {
                                jump_to = Some(step);
                            }
                        }
                        for (r_idx, snap) in self.redo.iter().rev().enumerate() {
                            let step = current + r_idx + 1;
                            let text = RichText::new(format!("{step}. {} (undone)", snap.label))
                                .color(MUTED);
                            if ui.selectable_label(false, text).clicked() {
                                jump_to = Some(step);
                            }
                        }
                    });
            },
        );
        if closed {
            self.show_history = false;
        }
        if do_clear {
            self.undo.clear();
            self.redo.clear();
        } else if do_undo {
            self.undo();
        } else if do_redo {
            self.redo();
        } else if let Some(target) = jump_to {
            self.jump_to_history(target);
        }
    }
    pub fn ui_river_dialog(&mut self, ctx: &egui::Context) {
        let Some(d) = self.dlg_river.as_mut() else {
            return;
        };
        let view = crate::river::RiverView::of(&self.world, &self.saved_dir);
        let mut pending = None;
        crate::river::draw(ctx, d, &view, &mut pending);
        let close = d.close_requested;
        let need_job = d.need_job;
        let apply_requested = d.apply_requested;
        {
            let target: &WorldMap = match &self.base {
                Some(b) => b.as_ref(),
                None => &self.world,
            };
            if apply_requested {
                d.apply_requested = false;
                if !matches!(d.busy, Some((crate::river::BusyKind::Apply, _))) {
                    d.send_apply(target, &view);
                }
            } else if need_job {
                d.need_job = false;
                d.send_preview(target, &view);
            }
        }
        if let Some(deltas) = pending {
            self.op_river_apply(&deltas);
        }
        if close {
            let d = self.dlg_river.take();
            if let Some(d) = d {
                d.save_config(&self.saved_dir);
            }
        }
    }
    pub fn op_river_apply(&mut self, deltas: &merna_build::rivers::RiverDeltas) {
        let taken = self.dlg_river.as_mut().and_then(|d| d.applied.take());
        let first = taken.is_none();
        if first {
            self.push_undo();
            self.end_stroke();
        }
        let mut session = taken.unwrap_or_else(crate::river::AppliedSession::new);
        {
            let target: &mut WorldMap = match self.base.as_deref_mut() {
                Some(b) => b,
                None => &mut self.world,
            };
            session.apply(target, deltas);
        }
        if let Some(d) = self.dlg_river.as_mut() {
            d.applied = Some(session);
        }
        if self.base.is_some() {
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.mark_dirty();
        let s = &deltas.stats;
        self.status = Some((
            format!(
                "Rivers applied: {} water, {} dry stream bed, {} bank, {} ramp cells \
                 ({}{} — one undo step).",
                s.water_cells,
                s.stream_bed_cells,
                s.bank_cells,
                s.ramp_cells,
                if self.base.is_some() {
                    "base map under the layers"
                } else {
                    "map"
                },
                if first {
                    ", first Apply this session"
                } else {
                    ""
                },
            ),
            false,
        ));
    }
    pub fn add_layer_at_base(&mut self) {
        if self.layers.is_empty() && self.base.is_none() {
            let mut base = self.world.clone();
            base.layers = None;
            self.base = Some(Box::new(base));
        }
        let at = if self.layers.is_empty() {
            0
        } else {
            (self.layers.active + 1).min(self.layers.len())
        };
        self.layers.add_layer(None);
        // add_layer appends; move it right above the active layer so it paints in view.
        let last = self.layers.len() - 1;
        if at < last {
            self.layers.move_layer(last, at);
            self.layers.active = at;
        }
        self.refresh_layers();
        self.sync_stack_carried();
        self.show_layers = true;
        self.mark_dirty();
        self.dirty = true;
    }
    pub fn layer_act(&mut self, act: LayerPanelAct) {
        match act {
            LayerPanelAct::Add => {
                self.push_undo_labeled("Add layer");
                self.add_layer_at_base();
            }
            LayerPanelAct::Activate(i) => {
                if i < self.layers.len() {
                    self.layers.active = i;
                }
            }
            LayerPanelAct::Duplicate(i) => {
                self.push_undo_labeled("Duplicate layer");
                if self.layers.duplicate(i).is_some() {
                    self.refresh_layers();
                    self.sync_stack_carried();
                    self.mark_dirty();
                } else {
                    self.undo.pop();
                }
            }
            LayerPanelAct::Remove(i) => {
                if i < self.layers.len() {
                    self.push_undo_labeled("Remove layer");
                    self.layers.remove(i);
                    self.after_stack_edit();
                }
            }
            LayerPanelAct::MoveUp(i) => {
                if i + 1 < self.layers.len() {
                    self.layers.move_layer(i, i + 1);
                    self.layers.active = i + 1;
                    self.refresh_layers();
                    self.sync_stack_carried();
                    self.mark_dirty();
                }
            }
            LayerPanelAct::MoveDown(i) => {
                if i > 0 {
                    self.layers.move_layer(i, i - 1);
                    self.layers.active = i - 1;
                    self.refresh_layers();
                    self.sync_stack_carried();
                    self.mark_dirty();
                }
            }
            LayerPanelAct::SetVisible(i, on) => {
                self.layers.set_visible(i, on);
                self.layers.bump();
                self.refresh_layers();
                self.mark_dirty();
            }
            LayerPanelAct::SetOpacity(i, v, done) => {
                self.layers.set_opacity(i, v);
                self.layers.bump();
                if done {
                    self.opacity_drag = None;
                }
                self.refresh_layers();
                self.mark_dirty();
            }
            LayerPanelAct::Clear(i) => {
                if i < self.layers.len() {
                    self.push_undo_labeled("Clear layer");
                    self.layers.clear_layer(i);
                    self.refresh_layers();
                    self.sync_stack_carried();
                    self.mark_dirty();
                }
            }
            LayerPanelAct::MergeDown(i) => {
                if i >= self.layers.len() || self.layers.is_empty() {
                    return;
                }
                if i == 0 {
                    self.op_merge_layer(0);
                } else {
                    self.push_undo_labeled("Merge layer down");
                    let mut base = self.base.as_deref().unwrap_or(&self.world).clone();
                    self.layers.merge_down(i, &mut base);
                    self.refresh_layers();
                    self.sync_stack_carried();
                    self.mark_dirty();
                }
            }
            LayerPanelAct::MergeAll => {
                self.op_merge_visible_layers();
            }
            LayerPanelAct::RemoveAll => {
                self.push_undo_labeled("Remove all layers");
                self.layers.clear();
                if let Some(base) = self.base.take() {
                    self.world = *base;
                }
                self.world.layers = None;
                self.layer_rev = self.layer_rev.wrapping_add(1);
                self.mark_dirty();
            }
            LayerPanelAct::Undo => {
                if self.layers.can_undo() {
                    self.op_layer_undo(false);
                } else if self.undo() {
                    self.sync_stack_carried();
                }
            }
            LayerPanelAct::Redo => {
                if self.layers.can_redo() {
                    self.op_layer_undo(true);
                } else if self.redo() {
                    self.sync_stack_carried();
                }
            }
        }
    }
    pub fn ui_layers_panel(&mut self, ctx: &egui::Context) {
        if !self.show_layers {
            return;
        }
        let mut pending: Option<LayerPanelAct> = None;
        let mut opacity_now: Option<(usize, f32, bool)> = None;
        let mut rename: Option<(usize, String)> = None;
        let closed = dialog_viewport(
            ctx,
            "merna_layers_panel",
            "Layers",
            [400.0, 560.0],
            [320.0, 260.0],
            |ui, _ctx| {
                ui.set_min_width(360.0);
                ui.horizontal_wrapped(|ui| {
                    if icon_button(
                        ui,
                        &icons::LAYER_ADD,
                        "New layer: paint on a separate, non-destructive layer above the active one",
                        true,
                    ) {
                        pending = Some(LayerPanelAct::Add);
                    }
                    let has = !self.layers.is_empty();
                    if icon_button(ui, &icons::DUPLICATE, "Duplicate the active layer", has) {
                        pending = Some(LayerPanelAct::Duplicate(self.layers.active));
                    }
                    if icon_button(
                        ui,
                        &icons::MERGE_DOWN,
                        "Merge down: bake the active layer into the layer below (or the bottom layer into the base map)",
                        has,
                    ) {
                        pending = Some(LayerPanelAct::MergeDown(self.layers.active));
                    }
                    if icon_button(
                        ui,
                        &icons::MERGE_ALL,
                        "Merge all: bake every visible layer into the base map; hidden layers stay live",
                        has,
                    ) {
                        pending = Some(LayerPanelAct::MergeAll);
                    }
                });
                ui.separator();
                if self.layers.is_empty() {
                    ui.label(
                        RichText::new(
                            "No layers yet. Add one to paint non-destructively: height, material, biome and water strokes go into the active layer. Layers can be hidden, faded with opacity, reordered, duplicated, merged or deleted, while the base map stays untouched.",
                        )
                        .color(MUTED)
                        .small(),
                    );
                    return;
                }
                let len = self.layers.len();
                let mut row_act: Option<LayerPanelAct> = None;
                let mut vis_toggle: Option<(usize, bool)> = None;
                let mut op_change: Option<(usize, f32, bool)> = None;
                let mut rename_edit: Option<(usize, String)> = None;
                // Top layer first, like an image editor.
                for i in (0..len).rev() {
                    let active = self.layers.active == i;
                    let touching = self.layers.layers[i].touched();
                    let vis = self.layers.is_visible(i);
                    let mut op = self.layers.opacity(i);
                    let mut name = self.layers.layers[i].name.clone();
                    egui::Frame::group(ui.style())
                        .fill(if active {
                            Color32::from_rgb(44, 56, 78)
                        } else {
                            Color32::from_rgb(30, 34, 42)
                        })
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                let (eye, eye_alt) = if vis {
                                    (&icons::EYE, "Hide this layer in the viewports")
                                } else {
                                    (&icons::EYE_OFF, "Show this layer in the viewports")
                                };
                                if icon_button(ui, eye, eye_alt, true) {
                                    vis_toggle = Some((i, !vis));
                                }
                                let resp = ui.add(
                                    egui::TextEdit::singleline(&mut name)
                                        .desired_width(150.0)
                                        .font(egui::TextStyle::Body),
                                );
                                if resp.changed() {
                                    rename_edit = Some((i, name.clone()));
                                }
                                if active {
                                    ui.label(
                                        RichText::new("editing")
                                            .small()
                                            .color(Color32::from_rgb(150, 220, 170)),
                                    );
                                } else if icon_button(
                                    ui,
                                    &icons::CHECK,
                                    "Make this the layer that brush strokes paint into",
                                    true,
                                ) {
                                    row_act = Some(LayerPanelAct::Activate(i));
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("Opacity").color(MUTED).small());
                                let started = self.opacity_drag == Some(i);
                                let r = ui.add(
                                    egui::Slider::new(&mut op, 0.0..=1.0)
                                        .show_value(true)
                                        .fixed_decimals(2),
                                );
                                if r.drag_started() {
                                    self.opacity_drag = Some(i);
                                }
                                let done = r.drag_stopped() || r.lost_focus();
                                if r.changed() || (done && self.opacity_drag == Some(i)) {
                                    op_change = Some((i, op, done));
                                }
                                if started && done {
                                    self.opacity_drag = None;
                                }
                            });
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("{touching} blocks painted"))
                                        .small()
                                        .color(MUTED),
                                );
                                if icon_button(
                                    ui,
                                    &icons::ARROW_UP,
                                    "Move layer up (later / on top)",
                                    i + 1 < len,
                                ) {
                                    row_act = Some(LayerPanelAct::MoveUp(i));
                                }
                                if icon_button(
                                    ui,
                                    &icons::ARROW_DOWN,
                                    "Move layer down (earlier / below)",
                                    i > 0,
                                ) {
                                    row_act = Some(LayerPanelAct::MoveDown(i));
                                }
                                if icon_button(
                                    ui,
                                    &icons::BROOM,
                                    "Clear: erase all paint in this layer",
                                    true,
                                ) {
                                    row_act = Some(LayerPanelAct::Clear(i));
                                }
                                if icon_button(ui, &icons::TRASH, "Delete: remove this layer", true)
                                {
                                    row_act = Some(LayerPanelAct::Remove(i));
                                }
                            });
                        });
                    ui.add_space(2.0);
                }
                ui.separator();
                ui.horizontal(|ui| {
                    if icon_button(ui, &icons::LEFT_ARROW, "Undo the last layer edit", true) {
                        pending = Some(LayerPanelAct::Undo);
                    }
                    if icon_button(
                        ui,
                        &icons::RIGHT_ARROW,
                        "Redo the last undone layer edit",
                        true,
                    ) {
                        pending = Some(LayerPanelAct::Redo);
                    }
                });
                ui.label(
                    RichText::new("The base map stays untouched until you merge or save. Saving or exporting bakes every layer into the scene.")
                        .color(MUTED)
                        .small(),
                );
                if pending.is_none() {
                    pending = row_act;
                }
                if let Some((i, on)) = vis_toggle {
                    pending = Some(LayerPanelAct::SetVisible(i, on));
                }
                if let Some(v) = op_change {
                    opacity_now = Some(v);
                }
                if let Some(v) = rename_edit {
                    rename = Some(v);
                }
            },
        );
        if closed {
            self.show_layers = false;
        }
        if let Some((i, v, done)) = opacity_now {
            self.layer_act(LayerPanelAct::SetOpacity(i, v, done));
        } else if let Some((i, name)) = rename {
            self.layers.rename(i, &name);
        } else if let Some(act) = pending {
            self.layer_act(act);
        }
    }
    pub fn after_stack_edit(&mut self) {
        if self.layers.is_empty() {
            if let Some(base) = self.base.take() {
                self.world = *base;
            }
            self.layers = LayerStack::new();
            self.world.layers = None;
        } else {
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.mark_dirty();
    }
}

pub enum LayerPanelAct {
    Add,
    Activate(usize),
    Duplicate(usize),
    Remove(usize),
    MoveUp(usize),
    MoveDown(usize),
    SetVisible(usize, bool),
    SetOpacity(usize, f32, bool),
    Clear(usize),
    MergeDown(usize),
    MergeAll,
    RemoveAll,
    Undo,
    Redo,
}
