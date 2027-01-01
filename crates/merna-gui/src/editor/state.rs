use super::*;

impl Editor {
    pub fn from_world(w: WorldMap, saved_dir: Option<PathBuf>) -> Editor {
        let n = w.heights.len();
        let mut hsum = 0.0f64;
        for &h in &w.heights {
            hsum += h as f64;
        }
        let mean = if n > 0 { (hsum / n as f64) as f32 } else { 0.0 };
        let base = mean.round().clamp(w.min_y() as f32, w.max_y() as f32);
        // Water level: a wet column if there is one, otherwise one block below the average ground.
        let mut wet_sum = 0.0f32;
        let mut wet_cnt = 0usize;
        for i in 0..n {
            if w.water[i] > w.heights[i] {
                wet_sum += w.water[i];
                wet_cnt += 1;
            }
        }
        let water_level = if wet_cnt > 0 {
            (wet_sum / wet_cnt as f32).round()
        } else {
            (base - 1.0).round()
        }
        .clamp(w.min_y() as f32, w.max_y() as f32);
        let radius = ((w.width.min(w.height) as f32) / 24.0)
            .clamp(4.0, 48.0)
            .round();
        let center = egui::vec2(w_half(w.width), w_half(w.height));
        let brushes = brush::load_dirs(&brush_dirs(saved_dir.as_deref()));
        let structure_sel = w.schematics.iter().position(|e| !e.is_tree());
        let mut layers = w.layers.as_deref().cloned().unwrap_or_default();
        layers.repair();
        let mut world = w;
        world.layers = None;
        let mut ed = Editor {
            world,
            saved_dir,
            dirty: false,
            edit_rev: 0,
            undo: Vec::new(),
            redo: Vec::new(),
            tool: Tool::Height,
            height_mode: HeightMode::Raise,
            water_mode: WaterMode::Fill,
            radius,
            strength_pct: 80.0,
            height_step: 1.0,
            flatten_level: base.round(),
            water_level,
            material: 0,
            biome: 0,
            tree_kind: 1,
            pattern: Pattern::Round,
            brushes,
            brush_randomize: false,
            brush_scatter_pct: 0.0,
            brush_spread: 1,
            rng: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos() as u64)
                .unwrap_or(0x9E37_79B9_7F4A_7C15)
                | 1,
            structure_sel,
            structure_offset: 0,
            structure_dir: None,
            preview_tex: None,
            preview_gpu: None,
            gpu: crate::gpu::Gpu::Pending,
            preview_dims: (0, 0),
            preview_dirty: true,
            last_render: None,
            preview_key: None,
            preview_rect: (0, 0, 0, 0),
            zoom: 1.0,
            center,
            needs_fit: true,
            stroke: None,
            status: None,
            show_3d: true,
            cam3d: Camera3d::default(),
            biome_preview: BiomePreview::default(),
            structure_preview: StructurePreview::default(),
            biome_tab: BiomeTab::default(),
            pixel: PixelEditor::default(),
            pack: None,
            pack_rx: None,
            pack_source: None,
            pack_error: None,
            feature_rev: 0,
            content_rev: 0,
            view3d_cache: None,
            feature_cache: None,
            last_feature_build: None,
            view_textures: true,
            view_lighting: true,
            atlas: None,
            atlas_gen: 0,
            pack_gen: 0,
            auto_vanilla: false,
            layers,
            base: None,
            layer_rev: 0,
            stroke_layer: None,
            show_layers: true,
            show_history: false,
            dlg_resize: None,
            dlg_cut: None,
            dlg_smooth: None,
            dlg_scale: None,
            dlg_river: None,
            dlg_offset: (0, 0),
            dlg_fill_material: 0,
            dlg_fill_biome: 0,
            opacity_drag: None,
        };
        ed.begin_vanilla();
        ed.auto_vanilla = true;
        ed
    }
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
        self.preview_dirty = true;
        self.feature_rev = self.feature_rev.wrapping_add(1);
        self.edit_rev = self.edit_rev.wrapping_add(1);
    }
    pub fn layers_shown(&self) -> bool {
        self.base.is_some()
    }
    pub fn ops_dialog_open(&self) -> bool {
        self.dlg_resize.is_some()
            || self.dlg_cut.is_some()
            || self.dlg_smooth.is_some()
            || self.dlg_scale.is_some()
            || self.dlg_river.is_some()
    }
    #[cfg(test)]
    pub fn base_world(&self) -> &WorldMap {
        self.base.as_deref().unwrap_or(&self.world)
    }
    pub fn refresh_layers(&mut self) {
        self.layer_rev = self.layer_rev.wrapping_add(1);
        if self.layers.is_empty() {
            self.world.layers = None;
            if let Some(base) = self.base.take() {
                self.world = *base;
            }
            self.preview_dirty = true;
            self.feature_rev = self.feature_rev.wrapping_add(1);
            return;
        }
        if self.base.is_none() {
            let mut base = self.world.clone();
            base.layers = None;
            self.base = Some(Box::new(base));
        }
        let comp = self.layers.composite(self.base.as_deref().unwrap());
        if comp.any {
            self.world = comp.world;
        } else {
            self.world = self.base.as_deref().unwrap().clone();
        }
        // Carry the stack into the world so resize/crop transforms move it along.
        self.world.layers = Some(Box::new(self.layers.clone()));
        self.preview_dirty = true;
        self.feature_rev = self.feature_rev.wrapping_add(1);
    }
    pub(crate) fn feature_seed(&self) -> u64 {
        merna_core::job::fnv1a64(self.world.id.as_bytes()) & 0x0000_FFFF_FFFF_FFFF
    }
    pub(crate) fn feature_cache_key(&self) -> u64 {
        fn add(h: &mut u64, bytes: &[u8]) {
            for &b in bytes {
                *h ^= b as u64;
                *h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        }
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        add(&mut h, self.world.id.as_bytes());
        add(&mut h, &self.world.width.to_le_bytes());
        add(&mut h, &self.world.height.to_le_bytes());
        add(&mut h, &self.feature_rev.to_le_bytes());
        add(
            &mut h,
            &[self.world.tree_style.trunk, self.world.tree_style.canopy],
        );
        for b in &self.world.biomes {
            add(&mut h, b.key.as_bytes());
            add(&mut h, b.name.as_bytes());
            if let Ok(json) = serde_json::to_vec(&b.style.features) {
                add(&mut h, &json);
            }
        }
        if let Ok(json) = serde_json::to_vec(&self.world.features) {
            add(&mut h, &json);
        }
        for s in &self.world.schematics {
            add(&mut h, s.def.key.as_bytes());
            add(&mut h, s.def.label().as_bytes());
        }
        for t in &self.world.textures {
            add(&mut h, t.def.name.as_bytes());
            add(&mut h, &t.def.color);
            add(&mut h, t.def.base.as_bytes());
        }
        h
    }
    pub fn release_preview(&mut self) {
        self.preview_tex = None;
        self.preview_gpu = None;
        self.preview_dims = (0, 0);
        self.preview_dirty = true;
        self.preview_key = None;
        self.preview_rect = (0, 0, 0, 0);
        self.view3d_cache = None;
    }
    pub fn gpu_label(&self) -> String {
        self.gpu.label()
    }
    pub fn begin_pack(&mut self, path: PathBuf) {
        let (tx, rx) = channel();
        let p = path.clone();
        std::thread::spawn(move || {
            let _ = tx.send(crate::textures::load_pack(&p));
        });
        self.pack_source = Some(path);
        self.pack_rx = Some(rx);
        self.pack_error = None;
    }
    pub fn begin_vanilla(&mut self) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(crate::textures::load_vanilla());
        });
        self.pack_source = None;
        self.pack_rx = Some(rx);
        self.pack_error = None;
    }
    pub fn pick_pack(&mut self, zip: bool) {
        let dialog = rfd::FileDialog::new().set_title(if zip {
            "Open a resource-pack zip"
        } else {
            "Open a resource-pack folder"
        });
        let picked = if zip {
            dialog.add_filter("Resource pack", &["zip"]).pick_file()
        } else {
            dialog.pick_folder()
        };
        if let Some(path) = picked {
            self.begin_pack(path);
        }
    }
    pub fn pack_loading(&self) -> bool {
        self.pack_rx.is_some()
    }
    pub fn poll_pack(&mut self) {
        if let Some(rx) = self.pack_rx.take() {
            match rx.try_recv() {
                Ok(Ok(pack)) => {
                    self.pack = Some(pack);
                    self.pack_error = None;
                    self.pack_gen = self.pack_gen.wrapping_add(1);
                    self.auto_vanilla = false;
                }
                Ok(Err(e)) => {
                    self.pack_error = (!self.auto_vanilla).then_some(e);
                    self.auto_vanilla = false;
                }
                Err(TryRecvError::Empty) => self.pack_rx = Some(rx),
                Err(TryRecvError::Disconnected) => {
                    if !self.auto_vanilla {
                        self.pack_error = Some("the pack loader stopped unexpectedly".into());
                    }
                    self.auto_vanilla = false;
                }
            }
        }
    }
    pub fn unload_pack(&mut self) {
        self.pack = None;
        self.pack_source = None;
        self.pack_error = None;
        self.pack_rx = None;
        self.pack_gen = self.pack_gen.wrapping_add(1);
        self.auto_vanilla = false;
    }
    pub(crate) fn render_opts(&self) -> crate::view3d::RenderOpts {
        crate::view3d::RenderOpts {
            textured: self.view_textures && self.pack.is_some(),
            lighting: self.view_lighting,
        }
    }
    pub(crate) fn ensure_atlas(&mut self, ctx: &egui::Context) -> Option<egui::TextureId> {
        if !self.view_textures {
            return None;
        }
        let pack = self.pack.as_ref()?;
        if self.atlas.is_none() || self.atlas_gen != self.pack_gen {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [pack.atlas_raw.width(), pack.atlas_raw.height()],
                pack.atlas_raw.as_raw(),
            );
            self.atlas =
                Some(ctx.load_texture("merna_editor_atlas", image, egui::TextureOptions::NEAREST));
            self.atlas_gen = self.pack_gen;
        }
        self.atlas.as_ref().map(|t| t.id())
    }
    pub fn max_undo(&self) -> usize {
        let bytes = (self.world.heights.len() * 10).max(1);
        ((192 * 1024 * 1024) / bytes).clamp(1, 32)
    }
    pub fn snapshot_with_label(&self, label: String) -> Snapshot {
        Snapshot {
            label,
            width: self.world.width,
            height: self.world.height,
            heights: self.world.heights.clone(),
            water: self.world.water.clone(),
            mat: self.world.mat.clone(),
            biome: self.world.biome.clone(),
            tree: self.world.tree.clone(),
            structures: self.world.structures.clone(),
            layers: Some(Box::new(self.layers.clone())),
            base: self.base.clone(),
        }
    }
    pub fn restore(&mut self, s: Snapshot) {
        let resized = s.width != self.world.width || s.height != self.world.height;
        self.world.width = s.width;
        self.world.height = s.height;
        self.world.heights = s.heights;
        self.world.water = s.water;
        self.world.mat = s.mat;
        self.world.biome = s.biome;
        self.world.tree = s.tree;
        self.world.structures = s.structures;
        if resized {
            self.needs_fit = true;
        }
        self.base = s.base;
        if let Some(l) = s.layers {
            self.layers = *l;
        } else {
            self.layers = LayerStack::new();
        }
        // Keep the world's carried stack in step with the restored one.
        self.world.layers = if self.layers.is_empty() {
            None
        } else {
            Some(Box::new(self.layers.clone()))
        };
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.mark_dirty();
    }
    pub(crate) fn push_undo(&mut self) {
        self.push_undo_labeled("Edit");
    }
    pub(crate) fn push_undo_labeled(&mut self, label: impl Into<String>) {
        let snap = self.snapshot_with_label(label.into());
        self.undo.push(snap);
        let max = self.max_undo();
        if self.undo.len() > max {
            self.undo.remove(0);
        }
        self.redo.clear();
    }
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
    pub fn undo_label(&self) -> Option<&str> {
        self.undo.last().map(|s| s.label.as_str())
    }
    pub fn redo_label(&self) -> Option<&str> {
        self.redo.last().map(|s| s.label.as_str())
    }
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }
    pub fn jump_to_history(&mut self, target_undo_len: usize) {
        let target = target_undo_len.min(self.undo.len() + self.redo.len());
        while self.undo.len() > target {
            if !self.undo() {
                break;
            }
        }
        while self.undo.len() < target {
            if !self.redo() {
                break;
            }
        }
    }
    pub fn undo(&mut self) -> bool {
        let Some(s) = self.undo.pop() else {
            return false;
        };
        let label = s.label.clone();
        let cur = self.snapshot_with_label(label.clone());
        self.redo.push(cur);
        self.restore(s);
        self.layers.clear_history();
        self.status = Some((format!("Undid {label}."), false));
        true
    }
    pub fn redo(&mut self) -> bool {
        let Some(s) = self.redo.pop() else {
            return false;
        };
        let label = s.label.clone();
        let cur = self.snapshot_with_label(label.clone());
        self.undo.push(cur);
        self.restore(s);
        self.layers.clear_history();
        self.status = Some((format!("Redid {label}."), false));
        true
    }
}

pub fn w_half(v: u32) -> f32 {
    v as f32 * 0.5
}

pub fn brush_dirs(scene: Option<&Path>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(s) = scene {
        dirs.push(s.join("brushes"));
    }
    if let Ok(cwd) = std::env::current_dir() {
        dirs.push(cwd.join("brushes"));
    }
    if let Ok(exe) = std::env::current_exe() {
        let mut dir = exe.parent().map(Path::to_path_buf);
        for _ in 0..4 {
            let Some(d) = dir else { break };
            dirs.push(d.join("brushes"));
            dir = d.parent().map(Path::to_path_buf);
        }
    }
    dirs
}
