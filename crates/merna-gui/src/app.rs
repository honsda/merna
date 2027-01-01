use crate::*;

pub(crate) enum SceneState {
    Empty,
    Loading,
    Loaded(SceneInfo),
    Failed(String),
}

pub(crate) enum SceneMsg {
    Info(Result<SceneInfo, String>),
    Preview(Result<Preview, String>),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum JobKind {
    Export,
    Verify,
}

pub(crate) enum JobMsg {
    Progress(Progress),
    Done(Outcome),
}

pub(crate) struct Outcome {
    pub(crate) kind: JobKind,
    pub(crate) cancelled: bool,
    pub(crate) error: Option<String>,
    pub(crate) report: Option<ExportReport>,
    pub(crate) verify: Option<VerifyReport>,
    pub(crate) elapsed_ms: f64,
}

pub(crate) struct JobHandle {
    pub(crate) kind: JobKind,
    pub(crate) can_cancel: bool,
    pub(crate) cancel: CancelToken,
    pub(crate) rx: Receiver<JobMsg>,
}

pub(crate) const GREEN: Color32 = Color32::from_rgb(110, 200, 120);
pub(crate) const RED: Color32 = Color32::from_rgb(235, 110, 110);
pub(crate) const AMBER: Color32 = Color32::from_rgb(220, 180, 90);
pub(crate) const MUTED: Color32 = Color32::from_rgb(150, 155, 165);

pub(crate) struct MernaApp {
    pub(crate) maps: String,
    pub(crate) out: String,
    pub(crate) reference: String,
    pub(crate) threads: String,
    pub(crate) compression: i32,
    pub(crate) force: bool,
    pub(crate) verify_after: bool,
    pub(crate) seed: String,
    pub(crate) level_name: String,
    pub(crate) mc_version: String,
    pub(crate) trees: String,
    pub(crate) no_level: bool,

    pub(crate) scene: SceneState,
    pub(crate) scene_rx: Option<Receiver<SceneMsg>>,
    pub(crate) preview_tex: Option<egui::TextureHandle>,
    pub(crate) preview_dims: (usize, usize),
    pub(crate) preview_error: Option<String>,
    pub(crate) last_maps_checked: String,

    pub(crate) job: Option<JobHandle>,
    pub(crate) progress: Option<Progress>,
    pub(crate) outcome: Option<Outcome>,
    pub(crate) started: Option<Instant>,

    // -- world editor --
    pub(crate) mode: Mode,
    pub(crate) editor: Option<Editor>,
    pub(crate) models: ModelViewer,
    pub(crate) world_rx: Option<Receiver<WorldLoad>>,
    pub(crate) world_loading: bool,
    pub(crate) world_error: Option<String>,
    pub(crate) new_dialog: Option<NewWorldForm>,
    pub(crate) editor_work: Option<PathBuf>,
    pub(crate) last_export_maps: Option<PathBuf>,
    pub(crate) out_auto: Option<String>,
    pub(crate) logo: Option<egui::TextureHandle>,
    pub(crate) nav_collapsed: bool,
    pub(crate) confirm_close: bool,
    pub(crate) allow_close: bool,
    pub(crate) recovery_root: PathBuf,
    pub(crate) recovery_prompt: Option<recovery::RecoveryInfo>,
    pub(crate) recovery_error: Option<String>,
    pub(crate) backup_rx: Option<Receiver<Result<(), String>>>,
    pub(crate) last_backup_at: Option<Instant>,
    pub(crate) last_backup_rev: u64,
}

impl MernaApp {
    pub(crate) fn new(cc: &eframe::CreationContext<'_>, args: Args) -> MernaApp {
        cc.egui_ctx.set_visuals(egui::Visuals::dark());
        cc.egui_ctx.style_mut(|s| {
            // Compact, square-cornered tool UI in the spirit of WorldPainter.
            s.spacing.item_spacing = egui::vec2(5.0, 4.0);
            s.spacing.button_padding = egui::vec2(7.0, 3.0);
            let z = egui::CornerRadius::ZERO;
            s.visuals.widgets.noninteractive.corner_radius = z;
            s.visuals.widgets.inactive.corner_radius = z;
            s.visuals.widgets.hovered.corner_radius = z;
            s.visuals.widgets.active.corner_radius = z;
            s.visuals.widgets.open.corner_radius = z;
            s.visuals.window_corner_radius = z;
            s.visuals.menu_corner_radius = z;
        });
        request_square_windows();
        let recovery_root = recovery::default_root();
        let recovery_prompt = recovery::check_recovery(&recovery_root);
        let mut app = MernaApp {
            maps: args
                .maps
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            out: args
                .out
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            reference: args
                .reference
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            threads: String::new(),
            compression: 6,
            force: true,
            verify_after: false,
            seed: String::new(),
            level_name: String::new(),
            mc_version: merna_core::DEFAULT_MCV.to_string(),
            trees: String::new(),
            no_level: false,
            scene: SceneState::Empty,
            scene_rx: None,
            preview_tex: None,
            preview_dims: (0, 0),
            preview_error: None,
            last_maps_checked: String::new(),
            job: None,
            progress: None,
            outcome: None,
            started: None,
            mode: Mode::Editor,
            editor: None,
            models: ModelViewer::default(),
            world_rx: None,
            world_loading: false,
            world_error: None,
            new_dialog: None,
            editor_work: None,
            last_export_maps: None,
            out_auto: None,
            logo: None,
            nav_collapsed: false,
            confirm_close: false,
            allow_close: false,
            recovery_root,
            recovery_prompt,
            recovery_error: None,
            backup_rx: None,
            last_backup_at: None,
            last_backup_rev: 0,
        };
        app.logo = logo_image(256).map(|img| {
            cc.egui_ctx
                .load_texture("merna_logo", img, egui::TextureOptions::LINEAR)
        });
        // `merna gui --maps DIR` (or `merna` with a maps folder) opens that scene in the editor.
        let start = app.maps.trim().to_string();
        if !start.is_empty() && Path::new(&start).join("height.png").is_file() {
            app.editor_start_load(&cc.egui_ctx, PathBuf::from(start));
        }
        app
    }
}

impl eframe::App for MernaApp {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        flush_square_windows();
        let mode_before = self.mode;
        self.poll_scene(ctx);
        self.poll_job();
        self.editor_poll(ctx);

        // First frame with a maps path prefilled (e.g. `merna gui --maps DIR`).
        if self.mode == Mode::Export
            && matches!(self.scene, SceneState::Empty)
            && !self.maps.trim().is_empty()
            && self.last_maps_checked.is_empty()
        {
            self.start_scene_load(ctx);
        }

        self.poll_backup();
        self.maybe_start_backup(ctx);

        if ctx.input(|i| i.viewport().close_requested()) {
            if self.editor.as_ref().is_some_and(|ed| ed.dirty) && !self.allow_close {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.confirm_close = true;
            }
        }

        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        for p in dropped {
            if !p.is_dir() {
                continue;
            }
            if self.mode == Mode::Editor {
                if p.join("height.png").is_file() {
                    self.editor_start_load(ctx, p);
                } else {
                    self.maps = p.display().to_string();
                    self.start_scene_load(ctx);
                    self.mode = Mode::Export;
                }
            } else if p.join("height.png").is_file() {
                // A scene folder dropped on the export tab opens in the editor instead.
                self.editor_start_load(ctx, p);
                self.mode = Mode::Editor;
            } else {
                self.maps = p.display().to_string();
                self.start_scene_load(ctx);
            }
        }

        // Editor shortcuts (only when no text field has focus and no dialog is open).
        let modal_open = self
            .editor
            .as_ref()
            .map(|e| e.ops_dialog_open())
            .unwrap_or(false);
        if self.mode == Mode::Editor
            && self.new_dialog.is_none()
            && !modal_open
            && self.editor.is_some()
            && ctx.memory(|m| m.focused().is_none())
        {
            let (undo_key, redo_key) = ctx.input_mut(|i| {
                (
                    i.consume_key(egui::Modifiers::COMMAND, egui::Key::Z),
                    i.consume_key(
                        egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
                        egui::Key::Z,
                    ) || i.consume_key(egui::Modifiers::COMMAND, egui::Key::Y),
                )
            });
            if let Some(ed) = self.editor.as_mut() {
                if undo_key {
                    ed.undo();
                }
                if redo_key {
                    ed.redo();
                }
            }
        }

        // Global operations top bar (editor only): undo/redo, history, resize, cut/crop, smooth/global ops, layers.
        if self.mode == Mode::Editor && self.editor.is_some() {
            egui::TopBottomPanel::top("global_ops")
                .frame(
                    egui::Frame::default()
                        .fill(Color32::from_rgb(26, 30, 38))
                        .inner_margin(egui::Margin::symmetric(10, 6)),
                )
                .show(ctx, |ui| {
                    if let Some(ed) = self.editor.as_mut() {
                        crate::editor::top_bar_ui(ui, ed);
                    }
                });
        }

        let processing = self.ui_processing_bar(ctx);

        let collapsed_panel = egui::SidePanel::left("nav_collapsed")
            .resizable(false)
            .exact_width(56.0)
            .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(6, 12)));
        let expanded_panel = egui::SidePanel::left("nav")
            .resizable(false)
            .exact_width(188.0)
            .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(12, 12)));
        let nav_collapsed = self.nav_collapsed;
        egui::SidePanel::show_animated_between(
            ctx,
            !nav_collapsed,
            collapsed_panel,
            expanded_panel,
            |ui, how| {
                if how < 0.5 {
                    ui.vertical_centered(|ui| {
                        if let Some(logo) = &self.logo {
                            if ui
                                .add(
                                    egui::ImageButton::new((logo.id(), egui::Vec2::splat(26.0)))
                                        .frame(false),
                                )
                                .on_hover_text("Show the side menu")
                                .clicked()
                            {
                                self.nav_collapsed = false;
                            }
                        }
                        ui.add_space(6.0);
                        if ui
                            .add_sized([ui.available_width(), 26.0], egui::Button::new(">>"))
                            .on_hover_text("Show the side menu")
                            .clicked()
                        {
                            self.nav_collapsed = false;
                        }
                    });
                    return;
                }

                ui.horizontal(|ui| {
                    if let Some(logo) = &self.logo {
                        ui.image((logo.id(), egui::Vec2::splat(30.0)));
                        ui.add_space(6.0);
                    }
                    ui.vertical(|ui| {
                        ui.label(RichText::new("merna").heading().strong());
                        ui.label(RichText::new(VERSION).small().color(MUTED));
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        if ui
                            .small_button("<<")
                            .on_hover_text("Collapse the side menu")
                            .clicked()
                        {
                            self.nav_collapsed = true;
                        }
                    });
                });
                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                for (mode, label) in [
                    (Mode::Editor, "World editor"),
                    (Mode::Models, "Model review"),
                    (Mode::Export, "Export a maps folder"),
                ] {
                    let resp = ui.add_sized(
                        [ui.available_width(), 28.0],
                        egui::SelectableLabel::new(self.mode == mode, RichText::new(label)),
                    );
                    if resp.clicked() {
                        self.mode = mode;
                        if mode == Mode::Editor {
                            self.nav_collapsed = true;
                        }
                    }
                    ui.add_space(2.0);
                }
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);
                let biome_open = self.mode == Mode::Biome;
                let resp = ui
                    .add_sized(
                        [ui.available_width(), 28.0],
                        egui::SelectableLabel::new(biome_open, RichText::new("Biome editor")),
                    )
                    .on_hover_text(
                        "Show the biome editor in the main window to create, copy, delete and edit biomes - works without loading a world",
                    );
                if resp.clicked() {
                    self.open_biome_workshop(ctx);
                }
            },
        );

        egui::TopBottomPanel::bottom("status")
            .resizable(false)
            .frame(egui::Frame::default().inner_margin(egui::Margin::symmetric(16, 10)))
            .show(ctx, |ui| {
                self.ui_actions(ui, ctx);
                self.ui_progress(ui);
                self.ui_outcome(ui);
            });

        match self.mode {
            Mode::Editor => {
                self.ui_new_dialog(ctx);
                if let Some(ed) = self.editor.as_mut() {
                    ed.ui_global_ops(ctx);
                }
                if self.editor.is_some() {
                    self.ui_editor_side(ctx);
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::default().inner_margin(egui::Margin::same(8)))
                    .show(ctx, |ui| {
                        if self.editor.is_some() {
                            self.ui_viewport(ui, ctx, frame);
                        } else {
                            self.ui_welcome(ui, ctx);
                        }
                    });
            }
            Mode::Biome => {
                if let Some(ed) = self.editor.as_mut() {
                    if ed.pixel.open {
                        crate::pixel::window(ctx, ed);
                    }
                }
                egui::CentralPanel::default()
                    .frame(egui::Frame::default().inner_margin(egui::Margin::same(8)))
                    .show(ctx, |ui| {
                        self.ui_biome_editor(ui, ctx);
                    });
            }
            Mode::Models => {
                egui::CentralPanel::default()
                    .frame(egui::Frame::default().inner_margin(egui::Margin::same(8)))
                    .show(ctx, |ui| {
                        self.models.ui(ui, ctx);
                    });
            }
            Mode::Export => {
                egui::CentralPanel::default().show(ctx, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            self.ui_form(ui, ctx);
                            ui.add_space(12.0);
                        });
                });
            }
        }

        self.ui_confirm_close(ctx);
        self.ui_recovery_prompt(ctx);

        if self.mode != mode_before {
            self.release_hidden_previews();
        }

        if processing {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }
}

impl Drop for MernaApp {
    fn drop(&mut self) {
        if let Some(dir) = self.editor_work.take() {
            let _ = std::fs::remove_dir_all(dir);
        }
        recovery::clear_recovery(&self.recovery_root);
    }
}
