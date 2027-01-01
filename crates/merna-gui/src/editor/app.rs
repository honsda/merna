use super::*;

pub fn same_dir(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => {
            let norm = |p: &std::path::Path| {
                let s = p
                    .to_string_lossy()
                    .replace('/', "\\")
                    .trim_end_matches('\\')
                    .to_string();
                if cfg!(windows) {
                    s.to_lowercase()
                } else {
                    s
                }
            };
            norm(a) == norm(b)
        }
    }
}

pub struct NewWorldForm {
    pub name: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub base: i32,
    pub material: usize,
    pub biome: usize,
    pub error: Option<String>,
}

impl Default for NewWorldForm {
    fn default() -> Self {
        NewWorldForm {
            name: "my_world".into(),
            title: String::new(),
            width: 512,
            height: 512,
            base: 64,
            material: 0,
            biome: 0,
            error: None,
        }
    }
}

pub enum Act {
    NewWorld,
    Open,
    OpenBiomeEditor,
    Save,
    SaveAs,
    Undo,
    Redo,
    Fit,
}

impl MernaApp {
    pub fn editor_start_load(&mut self, ctx: &egui::Context, dir: PathBuf) {
        self.world_error = None;
        self.world_loading = true;
        let (tx, rx): (_, Receiver<WorldLoad>) = channel();
        self.world_rx = Some(rx);
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let res = WorldMap::load(&dir).map(|w| (w, dir));
            let _ = tx.send(res);
            ctx2.request_repaint();
        });
    }
    pub fn editor_open_picker(&mut self, ctx: &egui::Context) {
        let start = self
            .editor
            .as_ref()
            .and_then(|e| e.saved_dir.clone())
            .or_else(|| crate::parent_dir(&self.maps));
        let mut dlg = rfd::FileDialog::new().set_title(
            "Open scene folder (height.png, water.png, materials.png, biomes.png, meta)",
        );
        if let Some(d) = start {
            dlg = dlg.set_directory(d);
        }
        if let Some(dir) = dlg.pick_folder() {
            if self.out_auto.as_deref() == Some(self.out.trim()) {
                self.out.clear();
            }
            self.editor_start_load(ctx, dir);
        }
    }
    pub fn editor_set_world(&mut self, w: WorldMap, dir: Option<PathBuf>, ctx: &egui::Context) {
        let id = w.id.clone();
        self.world_rx = None;
        self.world_loading = false;
        self.world_error = None;
        self.last_export_maps = None;
        if self.job.is_none() {
            if let Some(old) = self.editor_work.take() {
                let _ = std::fs::remove_dir_all(old);
            }
        }
        self.editor = Some(Editor::from_world(w, dir.clone()));
        self.mode = Mode::Editor;
        // Maximise the viewport once an editor is open; the menu is one click away.
        self.nav_collapsed = true;
        if let Some(d) = dir {
            if self.maps.trim().is_empty() {
                self.maps = d.display().to_string();
            }
        }
        let is_auto = self.out_auto.as_deref() == Some(self.out.trim());
        if self.out.trim().is_empty() || is_auto {
            self.out.clear();
            self.out_auto = None;
            if let Some(saves) = crate::minecraft_saves_dir() {
                if saves.is_dir() {
                    let suggested = saves
                        .join(crate::sanitize_folder_name(&id))
                        .display()
                        .to_string();
                    self.out = suggested.clone();
                    self.out_auto = Some(suggested);
                }
            }
        }
        ctx.request_repaint();
    }
    pub fn open_biome_workshop(&mut self, ctx: &egui::Context) {
        if self.editor.is_none() {
            let w = WorldMap::new_flat("biome_workshop", "Biome workshop", 128, 128, 64, 0, 0);
            self.editor = Some(Editor::from_world(w, None));
        }
        self.mode = Mode::Biome;
        // Maximise the biome editor once it is open; the menu is one click away.
        self.nav_collapsed = true;
        ctx.request_repaint();
    }
    pub fn ui_biome_editor(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let Some(ed) = self.editor.as_mut() else {
            ui.label("Open the Biome editor from the side menu to create and edit biomes.");
            return;
        };
        ed.poll_pack();
        if ed.world.biomes.is_empty() {
            ui.label("This scene has no biomes to edit.");
            return;
        }
        ui.horizontal(|ui| {
            ui.heading("Biome editor");
            ui.label(
                RichText::new(
                    "Changes apply to the current scene; choose World editor in the side menu to paint with them.",
                )
                .small()
                .color(MUTED),
            );
            ui.separator();
            view_settings_menu(ui, ed);
        });
        ui.separator();
        biome_editor_panel(ui, ctx, ed);
    }
    pub fn editor_poll(&mut self, ctx: &egui::Context) {
        if let Some(e) = self.world_error.take() {
            self.outcome = Some(Outcome {
                kind: JobKind::Export,
                cancelled: false,
                error: Some(e),
                report: None,
                verify: None,
                elapsed_ms: 0.0,
            });
        }
        let mut loaded: Option<WorldLoad> = None;
        if let Some(rx) = &self.world_rx {
            match rx.try_recv() {
                Ok(r) => loaded = Some(r),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => {
                    loaded = Some(Err("the scene loader stopped unexpectedly".into()))
                }
            }
        }
        if let Some(r) = loaded {
            self.world_rx = None;
            self.world_loading = false;
            match r {
                Ok((w, dir)) => self.editor_set_world(w, Some(dir), ctx),
                Err(e) => self.world_error = Some(e),
            }
        }
        if self.mode == Mode::Editor {
            if let Some(ed) = self.editor.as_mut() {
                if ed.preview_dirty || ed.stroke.is_some() {
                    ctx.request_repaint();
                }
            }
        }
    }
    pub fn editor_save(&mut self, save_as: bool) -> bool {
        let Some(ed) = self.editor.as_ref() else {
            return false;
        };
        let dir = if save_as { None } else { ed.saved_dir.clone() };
        let dir = match dir {
            Some(d) => d,
            None => {
                let mut dlg = rfd::FileDialog::new().set_title(
                    "Choose a folder to save the scene into (writes height.png, water.png, materials.png, biomes.png, meta.json)",
                );
                if let Some(p) = ed
                    .saved_dir
                    .clone()
                    .or_else(|| crate::parent_dir(&self.maps))
                {
                    dlg = dlg.set_directory(p);
                }
                match dlg.pick_folder() {
                    Some(d) => d,
                    None => return false,
                }
            }
        };
        let ed = self.editor.as_mut().unwrap();
        let baked = ed.bake_layers_for_save();
        match ed.world.save(&dir) {
            Ok(()) => {
                ed.saved_dir = Some(dir.clone());
                ed.world.source_dir = Some(dir.clone());
                ed.dirty = false;
                ed.status = Some((
                    format!(
                        "Saved scene to {}{}",
                        dir.display(),
                        if baked > 0 {
                            format!(" ({baked} layer(s) baked into the map)")
                        } else {
                            String::new()
                        }
                    ),
                    false,
                ));
                true
            }
            Err(e) => {
                ed.status = Some((format!("Save failed: {e}"), true));
                false
            }
        }
    }
    pub fn start_export_editor(&mut self, ctx: &egui::Context) {
        let err = |msg: String| Outcome {
            kind: JobKind::Export,
            cancelled: false,
            error: Some(msg),
            report: None,
            verify: None,
            elapsed_ms: 0.0,
        };
        let Some(ed) = self.editor.as_ref() else {
            return;
        };
        if self.out.trim().is_empty() {
            self.outcome = Some(err("Choose an output world directory first.".into()));
            return;
        }
        if let Some(sd) = &ed.saved_dir {
            if same_dir(sd, Path::new(self.out.trim())) {
                self.outcome = Some(err(
                    "The output folder is the scene folder itself - pick a different output world folder (e.g. “Minecraft saves”)."
                        .into(),
                ));
                return;
            }
        }
        let ed = self.editor.as_ref().unwrap();
        let (stage, _baked) = ed.baked_save_map();
        let dir = world::work_dir(&ed.world.id);
        if let Err(e) = stage.save(&dir) {
            self.outcome = Some(err(format!("could not stage the edited world: {e}")));
            return;
        }
        let (opts, reference, do_verify) = match self.build_options_for(&dir) {
            Ok(v) => v,
            Err(e) => {
                self.outcome = Some(err(e));
                return;
            }
        };
        // Keep this staging folder around so "Verify only" can use it; drop the previous one.
        if let Some(old) = self.editor_work.replace(dir.clone()) {
            if old != dir {
                let _ = std::fs::remove_dir_all(old);
            }
        }
        self.last_export_maps = Some(dir);
        self.spawn_export(ctx, opts, reference, do_verify);
    }
    pub fn ui_editor_side(&mut self, ctx: &egui::Context) {
        if let Some(ed) = self.editor.as_mut() {
            ed.poll_pack();
        }
        let mut actions: Vec<Act> = Vec::new();
        egui::SidePanel::left("editor_side")
            .resizable(true)
            .default_width(290.0)
            .width_range(262.0..=420.0)
            .show(ctx, |ui| {
                if self.editor.is_some() {
                    egui::TopBottomPanel::bottom("editor_export_panel")
                        .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(0, 6)))
                        .show_inside(ui, |ui| {
                            let ed = self.editor.as_mut().unwrap();
                            editor_export_ui(
                                ui,
                                ed,
                                &mut self.out,
                                &mut self.out_auto,
                                &mut self.force,
                                &mut self.verify_after,
                                &mut self.mc_version,
                                &mut self.trees,
                            );
                        });
                }
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if self.editor.is_some() {
                            {
                                let ed = self.editor.as_mut().unwrap();
                                editor_world_ui(ui, ed, &mut actions);
                            }
                            {
                                let ed = self.editor.as_mut().unwrap();
                                editor_tools_ui(ui, ed, &mut actions);
                            }
                            self.ui_options(ui);
                            if let Some(ed) = self.editor.as_ref() {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.label(RichText::new(ed.gpu_label()).small().color(MUTED))
                                    .on_hover_text(
                                        "The 2D map preview is shaded by a compute shader on a \
                                         discrete GPU (OpenGL 4.3+) when one is present; on \
                                         integrated GPUs or older drivers it is rendered on the \
                                         CPU. Set MERNA_PREVIEW=cpu to force the CPU path or \
                                         MERNA_PREVIEW=gpu to try the GPU on any device.",
                                    );
                            }
                        }
                        ui.add_space(10.0);
                    });
            });
        if let Some(ed) = self.editor.as_mut() {
            if ed.pixel.open {
                crate::pixel::window(ctx, ed);
            }
        }
        for a in actions {
            match a {
                Act::NewWorld => self.new_dialog = Some(NewWorldForm::default()),
                Act::Open => self.editor_open_picker(ctx),
                Act::OpenBiomeEditor => self.open_biome_workshop(ctx),
                Act::Save => {
                    self.editor_save(false);
                }
                Act::SaveAs => {
                    self.editor_save(true);
                }
                Act::Undo => {
                    if let Some(ed) = self.editor.as_mut() {
                        ed.undo();
                    }
                }
                Act::Redo => {
                    if let Some(ed) = self.editor.as_mut() {
                        ed.redo();
                    }
                }
                Act::Fit => {
                    if let Some(ed) = self.editor.as_mut() {
                        ed.needs_fit = true;
                    }
                }
            }
        }
    }
    pub fn ui_welcome(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.vertical_centered(|ui| {
            ui.add_space(56.0);
            ui.label(RichText::new("World editor").heading().strong());
            ui.add_space(6.0);
            ui.label(
                RichText::new(
                    "Paint terrain, water, materials and biomes on a heightmap, then export straight to Minecraft.",
                )
                .color(MUTED),
            );
            ui.add_space(24.0);
            if ui
                .add(
                    egui::Button::new(RichText::new("New world…").strong())
                        .min_size(egui::vec2(230.0, 34.0)),
                )
                .clicked()
            {
                self.new_dialog = Some(NewWorldForm::default());
            }
            ui.add_space(8.0);
            if ui
                .add(egui::Button::new("Open scene folder…").min_size(egui::vec2(230.0, 30.0)))
                .clicked()
            {
                self.editor_open_picker(ctx);
            }
            ui.add_space(8.0);
            if ui
                .add(
                    egui::Button::new("Open biome editor")
                        .min_size(egui::vec2(230.0, 30.0)),
                )
                .on_hover_text(
                    "Create, edit and preview biomes and 16 x 16 custom block textures without loading a world",
                )
                .clicked()
            {
                self.open_biome_workshop(ctx);
            }
            if self.world_loading {
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    ui.add_space((ui.available_width() - 130.0).max(0.0) * 0.5);
                    ui.spinner();
                    ui.label("Loading scene…");
                });
            }
            if let Some(e) = &self.world_error {
                ui.add_space(12.0);
                ui.label(RichText::new(format!("Could not open scene: {e}")).color(RED));
            }
            ui.add_space(20.0);
            ui.label(
                RichText::new(
                    "Tip: drop a maps folder on this window to edit it. The “Export a maps folder” tab still exports an existing scene as-is. The Biome editor in the side menu works without a world: it opens a scratch map so you can design biomes, preview generation and save a scene or datapack.",
                )
                .small()
                .color(MUTED),
            );
        });
    }
}

pub fn spawn_export_job(
    ctx: &egui::Context,
    opts: merna_core::ExportOptions,
    reference: Option<PathBuf>,
    do_verify: bool,
    cancel: CancelToken,
    tx: std::sync::mpsc::Sender<crate::JobMsg>,
) {
    let ctx_p = ctx.clone();
    let ctx_d = ctx.clone();
    std::thread::spawn(move || {
        let tx_p = tx.clone();
        let cb = move |p: &Progress| {
            let _ = tx_p.send(crate::JobMsg::Progress(p.clone()));
            ctx_p.request_repaint();
        };
        let t0 = Instant::now();
        let res = merna_core::export(&opts, Some(&cb), Some(&cancel));
        let mut outcome = Outcome {
            kind: JobKind::Export,
            cancelled: false,
            error: None,
            report: None,
            verify: None,
            elapsed_ms: 0.0,
        };
        match res {
            Ok(report) => {
                outcome.report = Some(report);
                if do_verify {
                    let vo = merna_core::VerifyOptions {
                        maps: opts.maps.clone(),
                        world: opts.out.clone(),
                        reference,
                        seed: opts.seed,
                    };
                    match merna_core::verify(&vo) {
                        Ok(v) => outcome.verify = Some(v),
                        Err(e) => {
                            outcome.error = Some(format!(
                                "export finished, but verification failed to run: {e}"
                            ))
                        }
                    }
                }
            }
            Err(e) => {
                let msg = e.to_string();
                if msg == "cancelled" {
                    outcome.cancelled = true;
                } else {
                    outcome.error = Some(msg);
                }
            }
        }
        outcome.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        let _ = tx.send(crate::JobMsg::Done(outcome));
        ctx_d.request_repaint();
    });
}
