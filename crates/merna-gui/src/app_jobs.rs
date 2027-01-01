use crate::*;

impl MernaApp {
    pub(crate) fn poll_backup(&mut self) {
        let Some(rx) = self.backup_rx.take() else {
            return;
        };
        match rx.try_recv() {
            Ok(_) | Err(TryRecvError::Disconnected) => {}
            Err(TryRecvError::Empty) => self.backup_rx = Some(rx),
        }
    }

    pub(crate) fn maybe_start_backup(&mut self, ctx: &egui::Context) {
        if self.backup_rx.is_some() || self.recovery_prompt.is_some() {
            return;
        }
        let Some(ed) = self.editor.as_ref() else {
            return;
        };
        if !ed.dirty {
            return;
        }
        if self.last_backup_rev == ed.edit_rev {
            return;
        }
        if self
            .last_backup_at
            .is_some_and(|t| t.elapsed() < Duration::from_secs(20))
        {
            return;
        }
        let (baked, _) = ed.baked_save_map();
        let saved_dir = ed.saved_dir.clone();
        let root = self.recovery_root.clone();
        self.last_backup_rev = ed.edit_rev;
        self.last_backup_at = Some(Instant::now());
        let (tx, rx) = channel();
        self.backup_rx = Some(rx);
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let res = recovery::write_backup(&root, &baked, saved_dir.as_deref());
            let _ = tx.send(res);
            ctx2.request_repaint();
        });
    }

    pub(crate) fn processing_status(&self) -> Option<(Option<f32>, String)> {
        if let Some(job) = &self.job {
            return match job.kind {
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
                            "Exporting: regions {}/{} · {} chunks · {:.1} MB · {:.1} s",
                            p.regions_done,
                            p.regions_total,
                            p.chunks_done,
                            p.bytes_written as f64 / (1024.0 * 1024.0),
                            p.elapsed_ms / 1000.0
                        ),
                        None => "Exporting: starting…".into(),
                    };
                    Some((Some(frac), text))
                }
                JobKind::Verify => Some((None, "Verifying world against the maps…".into())),
            };
        }
        if self.world_loading {
            return Some((None, "Loading world…".into()));
        }
        if self.scene_rx.is_some() {
            return Some((None, "Scanning maps folder…".into()));
        }
        if self.editor.as_ref().is_some_and(|e| e.pack_loading()) {
            return Some((None, "Loading resource pack…".into()));
        }
        if self.backup_rx.is_some() {
            return Some((None, "Saving recovery backup…".into()));
        }
        None
    }

    // -- background scene loading -------------------------------------------

    pub(crate) fn start_scene_load(&mut self, ctx: &egui::Context) {
        let dir = PathBuf::from(self.maps.trim());
        if dir.as_os_str().is_empty() {
            self.scene = SceneState::Empty;
            self.scene_rx = None;
            self.preview_tex = None;
            self.last_maps_checked.clear();
            return;
        }
        self.last_maps_checked = dir.display().to_string();
        self.scene = SceneState::Loading;
        self.preview_tex = None;
        self.preview_error = None;
        self.preview_dims = (0, 0);
        let (tx, rx): (Sender<SceneMsg>, Receiver<SceneMsg>) = channel();
        self.scene_rx = Some(rx);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let info = load_scene(&dir);
            let hoff = info.as_ref().map(|i| i.hoff).unwrap_or(0);
            let _ = tx.send(SceneMsg::Info(info));
            ctx.request_repaint();
            if hoff != 0 || dir.join("height.png").is_file() {
                let prev = build_preview(&dir, hoff);
                let _ = tx.send(SceneMsg::Preview(prev));
                ctx.request_repaint();
            }
        });
    }

    pub(crate) fn poll_scene(&mut self, ctx: &egui::Context) {
        let mut msgs = Vec::new();
        let mut disconnected = false;
        if let Some(rx) = &self.scene_rx {
            loop {
                match rx.try_recv() {
                    Ok(m) => msgs.push(m),
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
        }
        if disconnected {
            self.scene_rx = None;
        }
        for m in msgs {
            match m {
                SceneMsg::Info(Ok(info)) => {
                    let is_auto = self.out_auto.as_deref() == Some(self.out.trim());
                    if self.out.trim().is_empty() || is_auto {
                        self.out_auto = None;
                        match minecraft_saves_dir().filter(|d| d.is_dir()) {
                            Some(saves) => {
                                let suggested = saves
                                    .join(sanitize_folder_name(&info.id))
                                    .display()
                                    .to_string();
                                self.out = suggested.clone();
                                self.out_auto = Some(suggested);
                            }
                            None => self.out = info.id.clone(),
                        }
                    }
                    self.scene = SceneState::Loaded(info);
                }
                SceneMsg::Info(Err(e)) => {
                    self.scene = SceneState::Failed(e);
                    self.preview_tex = None;
                }
                SceneMsg::Preview(Ok(p)) => {
                    let img =
                        egui::ColorImage::from_rgba_unmultiplied([p.width, p.height], &p.pixels);
                    let tex = ctx.load_texture("preview", img, egui::TextureOptions::LINEAR);
                    self.preview_dims = (p.width, p.height);
                    self.preview_tex = Some(tex);
                    self.preview_error = None;
                }
                SceneMsg::Preview(Err(e)) => {
                    self.preview_error = Some(e);
                }
            }
        }
    }

    // -- background jobs ----------------------------------------------------

    pub(crate) fn build_options(&self) -> Result<(ExportOptions, Option<PathBuf>, bool), String> {
        self.build_options_for(Path::new(self.maps.trim()))
    }

    pub(crate) fn build_options_for(
        &self,
        maps: &Path,
    ) -> Result<(ExportOptions, Option<PathBuf>, bool), String> {
        let maps = maps.to_path_buf();
        let out = PathBuf::from(self.out.trim());
        if maps.as_os_str().is_empty() {
            return Err("Choose a maps directory first.".into());
        }
        if out.as_os_str().is_empty() {
            return Err("Choose an output world directory first.".into());
        }
        if !maps.is_dir() {
            return Err(format!("maps directory not found: {}", maps.display()));
        }
        let mut opts = ExportOptions::new(&maps, &out);
        opts.compression = self.compression;
        opts.force = self.force;
        opts.no_level = self.no_level;
        if !self.threads.trim().is_empty() {
            let n: usize = self
                .threads
                .trim()
                .parse()
                .map_err(|_| format!("threads: {:?} is not a number", self.threads.trim()))?;
            if n == 0 || n > 512 {
                return Err("threads must be between 1 and 512".into());
            }
            opts.threads = Some(n);
        }
        if !self.seed.trim().is_empty() {
            opts.seed = Some(
                self.seed
                    .trim()
                    .parse::<i64>()
                    .map_err(|_| format!("seed: {:?} is not an integer", self.seed.trim()))?,
            );
        }
        if !self.level_name.trim().is_empty() {
            opts.level_name = Some(self.level_name.trim().to_string());
        }
        opts.mc_version = Some(self.mc_version.clone());
        let trees = self.trees.trim();
        // Empty = the scene's own `meta.trees` default; `none` turns trees off.
        opts.trees = if trees.is_empty() {
            None
        } else {
            Some(trees.to_string())
        };
        let reference = if self.reference.trim().is_empty() {
            None
        } else {
            Some(PathBuf::from(self.reference.trim()))
        };
        let has_ref = reference.is_some();
        Ok((opts, reference, self.verify_after || has_ref))
    }

    pub(crate) fn start_export(&mut self, ctx: &egui::Context) {
        let (opts, reference, do_verify) = match self.build_options() {
            Ok(v) => v,
            Err(e) => {
                self.outcome = Some(Outcome {
                    kind: JobKind::Export,
                    cancelled: false,
                    error: Some(e),
                    report: None,
                    verify: None,
                    elapsed_ms: 0.0,
                });
                return;
            }
        };
        self.last_export_maps = Some(opts.maps.clone());
        self.spawn_export(ctx, opts, reference, do_verify);
    }

    pub(crate) fn spawn_export(
        &mut self,
        ctx: &egui::Context,
        opts: ExportOptions,
        reference: Option<PathBuf>,
        do_verify: bool,
    ) {
        self.outcome = None;
        self.progress = None;
        self.started = Some(Instant::now());
        let cancel = CancelToken::default();
        let (tx, rx) = channel();
        self.job = Some(JobHandle {
            kind: JobKind::Export,
            can_cancel: true,
            cancel: cancel.clone(),
            rx,
        });
        editor::spawn_export_job(ctx, opts, reference, do_verify, cancel, tx);
    }

    pub(crate) fn start_verify(&mut self, ctx: &egui::Context) {
        let built = if matches!(self.mode, Mode::Editor | Mode::Biome) {
            match self.last_export_maps.clone() {
                Some(m) => self.build_options_for(&m),
                None => Err("Nothing has been exported from the editor yet - use “Export world” first, or verify from the “Export a maps folder” tab.".to_string()),
            }
        } else {
            self.build_options()
        };
        let (opts, reference, _) = match built {
            Ok(v) => v,
            Err(e) => {
                self.outcome = Some(Outcome {
                    kind: JobKind::Verify,
                    cancelled: false,
                    error: Some(e),
                    report: None,
                    verify: None,
                    elapsed_ms: 0.0,
                });
                return;
            }
        };
        if !opts.out.is_dir() {
            self.outcome = Some(Outcome {
                kind: JobKind::Verify,
                cancelled: false,
                error: Some(format!("world directory not found: {}", opts.out.display())),
                report: None,
                verify: None,
                elapsed_ms: 0.0,
            });
            return;
        }
        self.outcome = None;
        self.progress = None;
        self.started = Some(Instant::now());
        let (tx, rx) = channel();
        self.job = Some(JobHandle {
            kind: JobKind::Verify,
            can_cancel: false,
            cancel: CancelToken::default(),
            rx,
        });
        let ctx_d = ctx.clone();
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let vo = VerifyOptions {
                maps: opts.maps.clone(),
                world: opts.out.clone(),
                reference,
                seed: opts.seed,
            };
            let mut outcome = Outcome {
                kind: JobKind::Verify,
                cancelled: false,
                error: None,
                report: None,
                verify: None,
                elapsed_ms: 0.0,
            };
            match verify(&vo) {
                Ok(v) => outcome.verify = Some(v),
                Err(e) => outcome.error = Some(e.to_string()),
            }
            outcome.elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let _ = tx.send(JobMsg::Done(outcome));
            ctx_d.request_repaint();
        });
    }

    pub(crate) fn poll_job(&mut self) {
        let mut done = false;
        let mut finished: Option<Outcome> = None;
        if let Some(job) = &self.job {
            loop {
                match job.rx.try_recv() {
                    Ok(JobMsg::Progress(p)) => self.progress = Some(p),
                    Ok(JobMsg::Done(o)) => {
                        finished = Some(o);
                        done = true;
                        break;
                    }
                    Err(TryRecvError::Empty) => break,
                    Err(TryRecvError::Disconnected) => {
                        done = true;
                        break;
                    }
                }
            }
        }
        if let Some(o) = finished {
            self.outcome = Some(o);
        }
        if done {
            self.job = None;
            self.progress = None;
        }
    }
}
