use super::*;

pub fn dialog_viewport(
    ctx: &egui::Context,
    id: &str,
    title: &str,
    size: [f32; 2],
    min_size: [f32; 2],
    body: impl FnOnce(&mut egui::Ui, &egui::Context),
) -> bool {
    let mut closed = false;
    let mut body = Some(body);
    let builder = egui::ViewportBuilder::default()
        .with_title(title)
        .with_inner_size(size)
        .with_min_inner_size(min_size)
        .with_visible(false);
    ctx.show_viewport_immediate(
        egui::ViewportId::from_hash_of(id),
        builder,
        |ctx, _class| {
            if ctx.input(|i| i.viewport().close_requested()) {
                closed = true;
                return;
            }
            let first_frame = ctx.cumulative_pass_nr() == 0;
            if let Some(body) = body.take() {
                egui::CentralPanel::default().show(ctx, |ui| {
                    body(ui, ctx);
                });
            }
            if first_frame {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                // The OS window exists by the next root frame; square its corners then.
                crate::request_square_windows();
            }
        },
    );
    closed
}

pub fn top_bar_ui(ui: &mut egui::Ui, ed: &mut Editor) {
    ui.horizontal(|ui| {
        let undo_tip = ed
            .undo_label()
            .map(|l| format!("Undo: {l} (Ctrl+Z)"))
            .unwrap_or_else(|| "Nothing to undo (Ctrl+Z)".into());
        if ui
            .add_enabled(ed.can_undo(), egui::Button::new("Undo"))
            .on_hover_text(undo_tip)
            .clicked()
        {
            ed.undo();
        }
        let redo_tip = ed
            .redo_label()
            .map(|l| format!("Redo: {l} (Ctrl+Y)"))
            .unwrap_or_else(|| "Nothing to redo (Ctrl+Y)".into());
        if ui
            .add_enabled(ed.can_redo(), egui::Button::new("Redo"))
            .on_hover_text(redo_tip)
            .clicked()
        {
            ed.redo();
        }
        let hist_count = ed.undo_len();
        let hist_label = if hist_count > 0 {
            format!("History ({hist_count})")
        } else {
            "History".to_string()
        };
        if ui
            .selectable_label(ed.show_history, hist_label)
            .on_hover_text("Show or hide the action history panel")
            .clicked()
        {
            ed.show_history = !ed.show_history;
        }
        ui.separator();
        ui.label(
            RichText::new("MAP")
                .strong()
                .size(12.0)
                .color(Color32::from_rgb(150, 178, 225)),
        );
        ui.separator();
        if ui
            .button("Resize…")
            .on_hover_text("Change the map size; new rows and columns are stretched, tiled or filled")
            .clicked()
        {
            ed.dlg_resize = Some(ResizeDialog::new(ed));
            ed.dlg_offset = (0, 0);
        }
        if ui
            .button("Cut / Crop…")
            .on_hover_text("Remove a rectangle or whole chunks: close the gap, fill it flat, or crop to it")
            .clicked()
        {
            ed.dlg_cut = Some(CutDialog::new(ed));
        }
        if ui
            .button("Smooth…")
            .on_hover_text("Smooth the terrain or run a global height operation")
            .clicked()
        {
            ed.dlg_smooth = Some(SmoothDialog::new());
        }
        ui.menu_button("Global ops", |ui| {
            if ui
                .button("Resize…")
                .on_hover_text(
                    "Change the map size (new rows and columns are stretched, tiled or \
                     filled), optionally cutting whole chunks first; one undo step",
                )
                .clicked()
            {
                ed.dlg_resize = Some(ResizeDialog::new(ed));
                ed.dlg_offset = (0, 0);
                ui.close_menu();
            }
            if ui
                .button("Cut / Crop…")
                .on_hover_text(
                    "Pick whole 16 × 16 chunks on the grid (click or drag, invert) and close \
                     the gap, fill them flat or crop the map to them",
                )
                .clicked()
            {
                ed.dlg_cut = Some(CutDialog::new(ed));
                ui.close_menu();
            }
            ui.separator();
            for op in [
                GlobalOp::Sharpen,
                GlobalOp::Terrace,
                GlobalOp::Noise,
                GlobalOp::Erode,
                GlobalOp::Smooth,
            ] {
                if ui.button(op.label()).on_hover_text(op.hint()).clicked() {
                    let mut d = SmoothDialog::new();
                    d.op = op;
                    d.amount = SmoothDialog::default_amount(op);
                    ed.dlg_smooth = Some(d);
                    ui.close_menu();
                }
            }
            ui.separator();
            if ui
                .button("River conversion…")
                .on_hover_text(
                    "Carve rivers, streams and lakes from hydrology datasets \
                     (NHDPlus HR, HydroRIVERS, OpenStreetMap, MERIT Hydro…) or derived from \
                     the terrain, with a live preview; applied as one undo step",
                )
                .clicked()
            {
                ed.dlg_river = Some(crate::river::RiverDialog::new(ui.ctx(), &ed.saved_dir));
                ui.close_menu();
            }
            if ui
                .button("Resample map…")
                .on_hover_text("Scale the whole map up or down (heights blend, materials and biomes use nearest)")
                .clicked()
            {
                ed.dlg_scale = Some(ScaleDialog::new(ed));
                ui.close_menu();
            }
        });
        ui.separator();
        let layer_count = ed.layers.len();
        let layer_label = if layer_count > 0 {
            format!("Layers ({layer_count})")
        } else {
            "Layers".to_string()
        };
        let open = ed.show_layers;
        if ui
            .selectable_label(open, layer_label)
            .on_hover_text("Show or hide the non-destructive layers panel")
            .clicked()
        {
            ed.show_layers = !open;
        }
        ui.menu_button("Layer actions", |ui| {
            if ui
                .button("New layer")
                .on_hover_text("Add a layer above the active one; the base map is kept as it is now")
                .clicked()
            {
                ed.push_undo_labeled("New layer");
                ed.add_layer_at_base();
                ui.close_menu();
            }
            if ui
                .add_enabled(layer_count > 0, egui::Button::new("Duplicate active"))
                .clicked()
            {
                ed.layer_act(LayerPanelAct::Duplicate(ed.layers.active));
                ui.close_menu();
            }
            if ui
                .add_enabled(layer_count > 0, egui::Button::new("Merge visible into the map"))
                .on_hover_text("Bake every visible layer into the base map; hidden layers stay live")
                .clicked()
            {
                ed.layer_act(LayerPanelAct::MergeAll);
                ui.close_menu();
            }
            if ui
                .add_enabled(layer_count > 0, egui::Button::new("Remove all layers"))
                .on_hover_text("Throw away every layer; the base map stays unchanged")
                .clicked()
            {
                ed.layer_act(LayerPanelAct::RemoveAll);
                ui.close_menu();
            }
        });
        ui.separator();
        ui.label(
            RichText::new(format!("{} × {} blocks", ed.world.width, ed.world.height))
                .color(MUTED)
                .small(),
        );
        if ed.layers_shown() {
            ui.label(
                RichText::new(format!("· previewing {} layer(s)", ed.layers.len()))
                    .color(Color32::from_rgb(230, 200, 120))
                    .small(),
            )
            .on_hover_text("The viewports show the base map with the visible layers composited on top");
        }
    });
}
