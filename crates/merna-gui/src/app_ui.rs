use crate::*;

impl MernaApp {
    pub(crate) fn ui_processing_bar(&self, ctx: &egui::Context) -> bool {
        let Some((frac, label)) = self.processing_status() else {
            return false;
        };
        egui::TopBottomPanel::top("processing_bar")
            .frame(
                egui::Frame::default()
                    .fill(Color32::from_rgb(24, 34, 48))
                    .inner_margin(egui::Margin::symmetric(10, 4)),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    let bar = match frac {
                        Some(f) => egui::ProgressBar::new(f).show_percentage().text(label),
                        None => egui::ProgressBar::new(1.0).animate(true).text(label),
                    };
                    ui.add(bar);
                });
            });
        true
    }

    // -- UI -----------------------------------------------------------------

    pub(crate) fn release_hidden_previews(&mut self) {
        match self.mode {
            Mode::Editor => {
                self.preview_tex = None;
                self.preview_dims = (0, 0);
            }
            Mode::Biome => {
                self.preview_tex = None;
                self.preview_dims = (0, 0);
                if let Some(ed) = self.editor.as_mut() {
                    ed.release_preview();
                }
            }
            Mode::Export => {
                if let Some(ed) = self.editor.as_mut() {
                    ed.release_preview();
                }
            }
            Mode::Models => {}
        }
    }

    pub(crate) fn ui_form(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        self.ui_maps(ui, ctx);
        self.ui_out(ui);
        self.ui_options(ui);
    }

    pub(crate) fn ui_maps(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        section(ui, "1 · Input maps", |ui| {
            let mut load_now = false;
            ui.horizontal(|ui| {
                let buttons_w = 168.0;
                let resp = ui.add_sized(
                    [ui.available_width() - buttons_w, 24.0],
                    egui::TextEdit::singleline(&mut self.maps).hint_text(
                        "maps folder: height.png, water.png, materials.png, biomes.png, meta.js",
                    ),
                );
                if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    load_now = true;
                }
                if ui.button("Browse…").clicked() {
                    let mut dlg = rfd::FileDialog::new().set_title("Choose maps directory");
                    if let Some(p) = parent_dir(&self.maps) {
                        dlg = dlg.set_directory(p);
                    }
                    if let Some(dir) = dlg.pick_folder() {
                        self.maps = dir.display().to_string();
                        load_now = true;
                    }
                }
                if ui.button("Reload").clicked() {
                    load_now = true;
                }
            });
            if load_now {
                self.start_scene_load(ctx);
            }
            ui.add_space(4.0);
            match &self.scene {
                SceneState::Empty => {
                    ui.label(
                        RichText::new("Pick a maps folder (or drop one on this window).")
                            .color(MUTED),
                    );
                }
                SceneState::Loading => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Reading scene…");
                    });
                }
                SceneState::Failed(e) => {
                    ui.label(RichText::new(format!("FAILED: {e}")).color(RED));
                }
                SceneState::Loaded(info) => {
                    self.ui_scene_info(ui, info);
                }
            }
            if let Some(e) = &self.preview_error {
                ui.label(RichText::new(format!("preview: {e}")).color(MUTED).small());
            }
        });
    }

    pub(crate) fn ui_scene_info(&self, ui: &mut egui::Ui, info: &SceneInfo) {
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.set_max_width(430.0);
                egui::Grid::new("scene_info")
                    .num_columns(2)
                    .spacing([14.0, 4.0])
                    .show(ui, |ui| {
                        let title = if info.title.is_empty() {
                            info.id.clone()
                        } else {
                            format!("{} — {}", info.id, info.title)
                        };
                        ui.label(RichText::new("Scene").color(MUTED));
                        ui.add(egui::Label::new(RichText::new(title).strong()).truncate());
                        ui.end_row();

                        ui.label(RichText::new("Size").color(MUTED));
                        ui.label(format!(
                            "{} × {} blocks · {} chunks · {} region{}",
                            info.width,
                            info.height,
                            info.chunks,
                            info.regions,
                            if info.regions == 1 { "" } else { "s" }
                        ));
                        ui.end_row();

                        ui.label(RichText::new("Height").color(MUTED));
                        ui.label(format!(
                            "world Y {}..{} · hoff {}",
                            info.hmin, info.hmax, info.hoff
                        ));
                        ui.end_row();

                        if !info.terrain.is_empty() {
                            ui.label(RichText::new("Terrain").color(MUTED));
                            let t = info.terrain.join(", ").to_lowercase();
                            ui.add(egui::Label::new(t).truncate());
                            ui.end_row();
                        }
                        if !info.biomes.is_empty() {
                            ui.label(RichText::new("Biomes").color(MUTED));
                            let text = info
                                .biomes
                                .iter()
                                .map(|b| format!("{}={}", b.key, b.id))
                                .collect::<Vec<_>>()
                                .join(", ");
                            let full = info
                                .biomes
                                .iter()
                                .map(|b| format!("{} = {} ({})", b.key, b.id, b.name))
                                .collect::<Vec<_>>()
                                .join("\n");
                            ui.add(egui::Label::new(text).truncate())
                                .on_hover_text(full);
                            ui.end_row();
                        }
                        ui.label(RichText::new("Maps").color(MUTED));
                        let maps = info
                            .files
                            .iter()
                            .map(|f| format!("{} {}", f.name, fmt_bytes(f.bytes)))
                            .collect::<Vec<_>>()
                            .join(" · ");
                        ui.add(egui::Label::new(maps).truncate());
                        ui.end_row();
                    });
            });
            if let Some(tex) = &self.preview_tex {
                let (pw, ph) = self.preview_dims;
                if pw > 0 && ph > 0 {
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        let avail = ui
                            .available_width()
                            .min(scene::PREVIEW_MAX as f32)
                            .max(120.0);
                        let scale = (avail / pw as f32).min(1.0);
                        let size = egui::vec2(pw as f32 * scale, ph as f32 * scale);
                        let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                        let uv =
                            egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
                        ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
                        ui.label(
                            RichText::new("material colours · water depth · hillshade")
                                .small()
                                .color(MUTED),
                        );
                    });
                }
            }
        });
    }

    pub(crate) fn ui_out(&mut self, ui: &mut egui::Ui) {
        section(ui, "2 · Output world", |ui| {
            ui.horizontal(|ui| {
                let buttons_w = 268.0;
                ui.add_sized(
                    [ui.available_width() - buttons_w, 24.0],
                    egui::TextEdit::singleline(&mut self.out)
                        .hint_text("output world folder (gets region/*.mca + level.dat)"),
                );
                if ui
                    .button("Minecraft saves")
                    .on_hover_text("Set the output to %APPDATA%\\.minecraft\\saves\\<scene> so the world shows up in Minecraft")
                    .clicked()
                {
                    if let Some(saves) = minecraft_saves_dir() {
                        let name = self.world_folder_name();
                        self.out = saves.join(name).display().to_string();
                    }
                }
                if ui.button("Browse…").clicked() {
                    let mut dlg = rfd::FileDialog::new().set_title("Choose output world directory");
                    if let Some(p) = parent_dir(&self.out) {
                        dlg = dlg.set_directory(p);
                    }
                    if let Some(dir) = dlg.pick_folder() {
                        self.out = dir.display().to_string();
                    }
                }
            });
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.force, "Overwrite existing regions")
                    .on_hover_text("Without this, regions whose .mca already exists are skipped, so a rerun resumes.");
                ui.checkbox(&mut self.verify_after, "Verify after export")
                    .on_hover_text("Check the written world block-for-block against the maps (and the reference world, if set).");
            });
            if self.out.trim().is_empty() {
                ui.label(RichText::new("Tip: pick an empty folder, or use “Minecraft saves” to export straight into the game.").small().color(MUTED));
            } else if Path::new(self.out.trim()).join("region").is_dir() && !self.force {
                ui.label(RichText::new("This folder already has region files — existing regions will be skipped unless you enable overwrite.").small().color(AMBER));
            }
        });
    }

    pub(crate) fn ui_options(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        egui::CollapsingHeader::new(RichText::new("Export options").strong())
            .default_open(self.mode == Mode::Export)
            .show(ui, |ui| {
                egui::Grid::new("options_grid")
                    .num_columns(2)
                    .spacing([14.0, 8.0])
                    .show(ui, |ui| {
                        let logical = std::thread::available_parallelism()
                            .map(|n| n.get())
                            .unwrap_or(0);
                        ui.label(RichText::new("Threads").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.threads)
                                    .desired_width(70.0)
                                    .hint_text(format!("auto ({logical})")),
                            );
                            ui.label(
                                RichText::new("worker threads; empty = all logical CPUs")
                                    .small()
                                    .color(MUTED),
                            );
                        });
                        ui.end_row();

                        ui.label(RichText::new("Compression").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.add(egui::Slider::new(&mut self.compression, 1..=12));
                            ui.label(
                                RichText::new(
                                    "libdeflate zlib level (1 fastest · 6 default · 12 smallest)",
                                )
                                .small()
                                .color(MUTED),
                            );
                        });
                        ui.end_row();

                        ui.label(RichText::new("Minecraft").color(MUTED));
                        ui.horizontal(|ui| {
                            egui::ComboBox::from_id_salt("mcv_combo")
                                .selected_text(self.mc_version.clone())
                                .show_ui(ui, |ui| {
                                    for v in merna_core::MC_VERSIONS {
                                        ui.selectable_value(
                                            &mut self.mc_version,
                                            v.name.to_string(),
                                            format!("{}  (DataVersion {})", v.name, v.data_version),
                                        );
                                    }
                                });
                            ui.label(
                                RichText::new(
                                    "level.dat target; older versions open in newer games",
                                )
                                .small()
                                .color(MUTED),
                            );
                        });
                        ui.end_row();

                        ui.label(RichText::new("Trees").color(MUTED));
                        ui.horizontal(|ui| {
                            trees_combo(ui, "trees_combo", &mut self.trees);
                            ui.label(
                                RichText::new("deterministic scatter above grass/podzol")
                                    .small()
                                    .color(MUTED),
                            );
                        });
                        ui.end_row();

                        ui.label(RichText::new("Seed").color(MUTED));
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::TextEdit::singleline(&mut self.seed)
                                    .desired_width(180.0)
                                    .hint_text("default: hash of scene id"),
                            );
                            ui.label(RichText::new("written to level.dat").small().color(MUTED));
                        });
                        ui.end_row();

                        ui.label(RichText::new("Level name").color(MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.level_name)
                                .desired_width(220.0)
                                .hint_text("default: scene id"),
                        );
                        ui.end_row();

                        ui.label(RichText::new("Reference world").color(MUTED));
                        ui.horizontal(|ui| {
                            let w = (ui.available_width() - 84.0).max(120.0);
                            ui.add_sized(
                                [w, 22.0],
                                egui::TextEdit::singleline(&mut self.reference)
                                    .hint_text("optional WorldPainter world to compare against"),
                            );
                            if ui.button("Browse…").clicked() {
                                if let Some(dir) = rfd::FileDialog::new()
                                    .set_title("Choose WorldPainter reference world")
                                    .pick_folder()
                                {
                                    self.reference = dir.display().to_string();
                                }
                            }
                        });
                        ui.end_row();
                    });
                ui.checkbox(&mut self.no_level, "Do not write level.dat")
                    .on_hover_text(
                    "Only useful when the output folder already has a level.dat you want to keep.",
                );
            });
    }

    pub(crate) fn ui_actions(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let busy = self.job.is_some();
        ui.add_space(6.0);
        if self.mode == Mode::Editor {
            let has_ed = self.editor.is_some();
            let ready = has_ed && !self.out.trim().is_empty();
            ui.horizontal(|ui| {
                if ready
                    && ui
                        .add_enabled(
                            !busy,
                            egui::Button::new(RichText::new("Export world").strong()),
                        )
                        .on_hover_text("Stage the edited world and write region/*.mca + level.dat")
                        .clicked()
                {
                    self.start_export_editor(ctx);
                }
                if ui
                    .add_enabled(!busy && has_ed, egui::Button::new("Save scene"))
                    .on_hover_text("Write height.png, water.png, materials.png, biomes.png and meta.json to the scene folder")
                    .clicked()
                {
                    self.editor_save(false);
                }
                if ui
                    .add_enabled(!busy && has_ed && self.last_export_maps.is_some(), egui::Button::new("Verify only"))
                    .on_hover_text("Read the exported world back and compare every column with the maps it was exported from (heights, water, materials, biomes). Writes nothing.")
                    .clicked()
                {
                    self.start_verify(ctx);
                }
                if busy {
                    let can_cancel = self.job.as_ref().map(|j| j.can_cancel).unwrap_or(false);
                    if ui
                        .add_enabled(can_cancel, egui::Button::new("Cancel"))
                        .on_hover_text("Stop after the current region")
                        .clicked()
                    {
                        if let Some(j) = &self.job {
                            j.cancel.cancel();
                        }
                    }
                }
                let out_dir = PathBuf::from(self.out.trim());
                if !out_dir.as_os_str().is_empty() && out_dir.is_dir() && ui.button("Open folder").clicked() {
                    open_folder(&out_dir);
                }
                if let Some(ed) = &self.editor {
                    if ed.dirty {
                        ui.label(RichText::new("unsaved changes").small().color(AMBER));
                    }
                }
            });
            return;
        }
        let ready = !self.maps.trim().is_empty() && !self.out.trim().is_empty();
        ui.horizontal(|ui| {
            if ready
                && ui
                    .add_enabled(
                        !busy,
                        egui::Button::new(RichText::new("Export world").strong()),
                    )
                    .on_hover_text("Write region/*.mca and level.dat")
                    .clicked()
            {
                self.start_export(ctx);
            }
            if ui
                .add_enabled(!busy && ready, egui::Button::new("Verify only"))
                .on_hover_text("Read an already exported world back and compare every column with the maps (heights, water, materials, biomes). Writes nothing.")
                .clicked()
            {
                self.start_verify(ctx);
            }
            if busy {
                let can_cancel = self.job.as_ref().map(|j| j.can_cancel).unwrap_or(false);
                if ui
                    .add_enabled(can_cancel, egui::Button::new("Cancel"))
                    .on_hover_text("Stop after the current region")
                    .clicked()
                {
                    if let Some(j) = &self.job {
                        j.cancel.cancel();
                    }
                }
            }
            let out_dir = PathBuf::from(self.out.trim());
            if !out_dir.as_os_str().is_empty() && out_dir.is_dir() {
                if ui.button("Open folder").clicked() {
                    open_folder(&out_dir);
                }
            }
        });
    }

    pub(crate) fn ui_progress(&mut self, ui: &mut egui::Ui) {
        let Some(job) = &self.job else { return };
        ui.add_space(8.0);
        match job.kind {
            JobKind::Export => {
                let frac = self
                    .progress
                    .as_ref()
                    .map(|p| {
                        if p.regions_total == 0 {
                            1.0
                        } else {
                            (p.regions_done as f32 / p.regions_total as f32).clamp(0.0, 1.0)
                        }
                    })
                    .unwrap_or(0.0);
                let text = match &self.progress {
                    Some(p) => format!(
                        "regions {}/{} · {} chunks · {:.1} MB · {:.2} s",
                        p.regions_done,
                        p.regions_total,
                        p.chunks_done,
                        p.bytes_written as f64 / (1024.0 * 1024.0),
                        p.elapsed_ms / 1000.0
                    ),
                    None => "starting…".into(),
                };
                ui.add(egui::ProgressBar::new(frac).show_percentage().text(text));
            }
            JobKind::Verify => {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Verifying world against the maps…");
                });
            }
        }
        if let Some(t0) = self.started {
            ui.label(
                RichText::new(format!("elapsed {:.1} s", t0.elapsed().as_secs_f64()))
                    .small()
                    .color(MUTED),
            );
        }
    }

    pub(crate) fn ui_outcome(&mut self, ui: &mut egui::Ui) {
        let Some(o) = &self.outcome else { return };
        ui.add_space(8.0);
        ui.separator();
        ui.add_space(4.0);
        egui::ScrollArea::vertical()
            .id_salt("outcome_scroll")
            .max_height(180.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                outcome_body(ui, o);
            });
    }

    pub(crate) fn world_folder_name(&self) -> String {
        let raw = match (&self.mode, &self.editor) {
            (Mode::Editor | Mode::Biome, Some(ed)) => ed.world.id.clone(),
            _ => match &self.scene {
                SceneState::Loaded(info) => info.id.clone(),
                _ => Path::new(self.maps.trim())
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "merna_world".into()),
            },
        };
        sanitize_folder_name(&raw)
    }
}
