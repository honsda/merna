use crate::*;

impl MernaApp {
    pub(crate) fn ui_confirm_close(&mut self, ctx: &egui::Context) {
        if !self.confirm_close {
            return;
        }
        let mut save_close = false;
        let mut discard_close = false;
        let mut cancel = false;
        let saved_dir = self
            .editor
            .as_ref()
            .and_then(|e| e.saved_dir.as_ref())
            .map(|p| p.display().to_string());
        let closed = crate::editor::dialog_viewport(
            ctx,
            "merna_confirm_close",
            "Unsaved changes",
            [420.0, 170.0],
            [320.0, 130.0],
            |ui, _ctx| {
                ui.label("You have unsaved changes. Save before closing?");
                if let Some(dir) = &saved_dir {
                    ui.label(RichText::new(dir).small().color(MUTED));
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Save & Close").strong()).clicked() {
                        save_close = true;
                    }
                    if ui.button("Discard & Close").clicked() {
                        discard_close = true;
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
        if save_close {
            if self.editor_save(false) {
                recovery::clear_recovery(&self.recovery_root);
                self.confirm_close = false;
                self.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        } else if discard_close {
            recovery::clear_recovery(&self.recovery_root);
            self.confirm_close = false;
            self.allow_close = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if cancel {
            self.confirm_close = false;
        }
    }

    pub(crate) fn ui_recovery_prompt(&mut self, ctx: &egui::Context) {
        let Some(info) = self.recovery_prompt.clone() else {
            return;
        };
        let mut act: Option<&str> = None;
        crate::editor::dialog_viewport(
            ctx,
            "merna_recovery_prompt",
            "Recover unsaved session",
            [540.0, 230.0],
            [380.0, 160.0],
            |ui, _ctx| {
                ui.label(format!(
                    "merna closed unexpectedly while editing \"{}\" ({} × {} blocks).",
                    info.title, info.width, info.height
                ));
                if let Some(dir) = &info.saved_dir {
                    ui.label(
                        RichText::new(format!("Original folder: {}", dir.display()))
                            .small()
                            .color(MUTED),
                    );
                }
                if let Some(err) = &self.recovery_error {
                    ui.add_space(4.0);
                    ui.label(RichText::new(err).color(RED).small());
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button(RichText::new("Load backup").strong()).clicked() {
                        act = Some("load");
                    }
                    if ui.button("Save backup…").clicked() {
                        act = Some("save");
                    }
                    if ui.button("Open backup folder").clicked() {
                        act = Some("open");
                    }
                    if ui.button("Discard").clicked() {
                        act = Some("discard");
                    }
                });
            },
        );
        match act {
            Some("load") => match crate::world::WorldMap::load(&info.scene_dir) {
                Ok(w) => {
                    self.editor_set_world(w, info.saved_dir.clone(), ctx);
                    if let Some(ed) = self.editor.as_mut() {
                        ed.dirty = true;
                        ed.status = Some(("Recovered unsaved backup.".into(), false));
                    }
                    self.recovery_prompt = None;
                    self.recovery_error = None;
                }
                Err(e) => self.recovery_error = Some(format!("Could not load backup: {e}")),
            },
            Some("save") => {
                if let Some(dst) = rfd::FileDialog::new()
                    .set_title("Choose a folder to save the recovered backup into")
                    .pick_folder()
                {
                    match recovery::copy_dir_all(&info.scene_dir, &dst) {
                        Ok(()) => {
                            recovery::clear_recovery(&self.recovery_root);
                            self.recovery_prompt = None;
                            self.recovery_error = None;
                        }
                        Err(e) => self.recovery_error = Some(format!("Could not save backup: {e}")),
                    }
                }
            }
            Some("open") => open_folder(&info.scene_dir),
            Some("discard") => {
                recovery::clear_recovery(&self.recovery_root);
                self.recovery_prompt = None;
                self.recovery_error = None;
            }
            _ => {}
        }
    }
}
