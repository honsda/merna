use super::*;

impl Editor {
    pub fn fit(&mut self, rect: egui::Rect) {
        let w = self.world.width.max(1) as f32;
        let h = self.world.height.max(1) as f32;
        let avail_w = (rect.width() - 28.0).max(64.0);
        let avail_h = (rect.height() - 28.0).max(64.0);
        self.zoom = (avail_w / w).min(avail_h / h).clamp(0.02, 64.0);
        self.center = egui::vec2(w * 0.5, h * 0.5);
        self.needs_fit = false;
    }
    fn next_unit(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        self.rng = x;
        (x >> 40) as f32 / (1u32 << 24) as f32
    }

    pub fn brush_scatter_reach(&self) -> f32 {
        let pct = (self.brush_scatter_pct / 100.0).clamp(0.0, 1.0);
        if pct > 0.0 || self.brush_spread <= 1 {
            pct
        } else {
            1.0
        }
    }

    pub fn apply_dab(&mut self, cx: f32, cz: f32, flatten_target: f32) {
        let copies = if self.tool == Tool::Structure {
            1
        } else {
            self.brush_spread.clamp(1, 16)
        };
        for _ in 0..copies {
            self.apply_dab_once(cx, cz, flatten_target);
        }
    }

    fn apply_dab_once(&mut self, cx: f32, cz: f32, flatten_target: f32) {
        let r = self.radius.round().max(1.0);
        let scatter = self.brush_scatter_reach();
        let (mut cx, mut cz) = (cx, cz);
        if scatter > 0.0 {
            let angle = self.next_unit() * std::f32::consts::TAU;
            let dist = self.next_unit().sqrt() * r * scatter;
            cx += angle.cos() * dist;
            cz += angle.sin() * dist;
        }
        let (rot_cos, rot_sin, flip_x, flip_z) = if self.brush_randomize {
            let angle = self.next_unit() * std::f32::consts::TAU;
            (
                angle.cos(),
                angle.sin(),
                self.next_unit() < 0.5,
                self.next_unit() < 0.5,
            )
        } else {
            (1.0, 0.0, false, false)
        };
        let strength = (self.strength_pct / 100.0).clamp(0.0, 1.0);
        let tool = self.tool;
        let height_mode = self.height_mode;
        let water_mode = self.water_mode;
        let height_step = self.height_step.max(0.01);
        let water_level = self.water_level;
        let material = self.material;
        let biome = self.biome;
        let tree_kind = self.tree_kind;
        let pattern = self.pattern;
        let custom: Option<(usize, usize, Vec<u8>)> = match pattern {
            Pattern::Custom(i) => self
                .brushes
                .get(i)
                .map(|m| (m.width, m.height, m.alpha.clone())),
            _ => None,
        };
        let layer_no = if self.base.is_some() && !self.layers.is_empty() {
            Some(self.layers.active.min(self.layers.len() - 1))
        } else {
            None
        };
        let (ww, wh) = (self.world.width as i32, self.world.height as i32);
        if ww == 0 || wh == 0 {
            return;
        }
        let extent = if custom.is_some() {
            r * (rot_cos.abs() + rot_sin.abs())
        } else {
            r
        };
        let x0 = ((cx - extent).floor() as i32).max(0);
        let x1 = ((cx + extent).ceil() as i32).min(ww - 1);
        let z0 = ((cz - extent).floor() as i32).max(0);
        let z1 = ((cz + extent).ceil() as i32).min(wh - 1);
        if x0 > x1 || z0 > z1 {
            return;
        }
        let base_ref: &WorldMap = self.base.as_deref().unwrap_or(&self.world);
        let mut scratch = if let Some(upto) = layer_no {
            let mut w = base_ref.clone();
            let mut below_i = upto;
            while below_i > 0 {
                below_i -= 1;
                if self.layers.is_visible(below_i) {
                    break;
                }
            }
            let below = self.layers.composite_up_to(base_ref, below_i);
            if below.any {
                w = below.world;
            }
            Some(w)
        } else {
            None
        };
        let w: &mut WorldMap = match scratch.as_mut() {
            Some(w) => w,
            None => &mut self.world,
        };
        let min_y = w.min_y() as f32;
        let max_y = w.max_y() as f32;
        let r2 = r * r;
        let wu = w.width as usize;
        let idx = |x: i32, z: i32| -> usize { z as usize * wu + x as usize };
        let smooth = |t: f32| t * t * (3.0 - 2.0 * t);
        // Pattern strength at a column: 1 at the centre, 0 at the rim (or the mask's alpha).
        let falloff = |x: i32, z: i32| -> Option<f32> {
            let dx = x as f32 + 0.5 - cx;
            let dz = z as f32 + 0.5 - cz;
            match pattern {
                Pattern::Round => {
                    let d2 = dx * dx + dz * dz;
                    if d2 > r2 {
                        return None;
                    }
                    Some(smooth(1.0 - d2.sqrt() / r))
                }
                Pattern::Square => {
                    let m = dx.abs().max(dz.abs());
                    if m > r {
                        None
                    } else {
                        Some(smooth(1.0 - m / r))
                    }
                }
                Pattern::Diamond => {
                    let m = dx.abs() + dz.abs();
                    if m > r {
                        None
                    } else {
                        Some(smooth(1.0 - m / r))
                    }
                }
                Pattern::Custom(_) => {
                    let (mw, mh, ref alpha) = custom.as_ref()?;
                    let (rx, rz) = (dx * rot_cos + dz * rot_sin, -dx * rot_sin + dz * rot_cos);
                    let mx = if flip_x { -rx } else { rx };
                    let mz = if flip_z { -rz } else { rz };
                    let u = (mx / r + 1.0) * 0.5;
                    let v = (mz / r + 1.0) * 0.5;
                    if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) {
                        return None;
                    }
                    let px = ((u * *mw as f32) as usize).min(mw.saturating_sub(1));
                    let py = ((v * *mh as f32) as usize).min(mh.saturating_sub(1));
                    let a = alpha[py * *mw + px];
                    if a == 0 {
                        None
                    } else {
                        Some(a as f32 / 255.0)
                    }
                }
            }
        };

        match tool {
            Tool::Height => match height_mode {
                HeightMode::Raise | HeightMode::Lower => {
                    let sign = if height_mode == HeightMode::Raise {
                        1.0
                    } else {
                        -1.0
                    };
                    let step = height_step * strength * sign;
                    for z in z0..=z1 {
                        for x in x0..=x1 {
                            let Some(k) = falloff(x, z) else { continue };
                            let i = idx(x, z);
                            w.heights[i] = (w.heights[i] + step * k).clamp(min_y, max_y);
                        }
                    }
                }
                HeightMode::Flatten => {
                    let target = flatten_target.clamp(min_y, max_y);
                    let k = 0.35 * strength;
                    for z in z0..=z1 {
                        for x in x0..=x1 {
                            let Some(kf) = falloff(x, z) else { continue };
                            let i = idx(x, z);
                            w.heights[i] += (target - w.heights[i]) * (k * kf).clamp(0.0, 1.0);
                        }
                    }
                }
                HeightMode::Smooth => {
                    let (mut sum, mut cnt) = (0.0f32, 0.0f32);
                    for z in z0..=z1 {
                        for x in x0..=x1 {
                            if falloff(x, z).is_some() {
                                sum += w.heights[idx(x, z)];
                                cnt += 1.0;
                            }
                        }
                    }
                    if cnt > 0.0 {
                        let avg = sum / cnt;
                        let k = 0.5 * strength;
                        for z in z0..=z1 {
                            for x in x0..=x1 {
                                let Some(kf) = falloff(x, z) else { continue };
                                let i = idx(x, z);
                                w.heights[i] += (avg - w.heights[i]) * (k * kf).clamp(0.0, 1.0);
                            }
                        }
                    }
                }
            },
            Tool::Water => {
                let level = water_level.clamp(min_y, max_y);
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        let i = idx(x, z);
                        w.water[i] = match water_mode {
                            WaterMode::Fill => level,
                            WaterMode::Dry => w.heights[i],
                        };
                    }
                }
            }
            Tool::Material => {
                let max_m = w.terrain.len().saturating_sub(1).min(9);
                let m = material.min(max_m) as u8;
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        w.mat[idx(x, z)] = m;
                    }
                }
            }
            Tool::Biome => {
                if w.biomes.is_empty() {
                    return;
                }
                let b = biome.min(w.biomes.len() - 1) as u8;
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        w.biome[idx(x, z)] = b;
                    }
                }
            }
            Tool::Tree => {
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        w.tree[idx(x, z)] = tree_kind;
                    }
                }
            }
            // Structures are placed once per click (see `stroke_to`), not painted per dab.
            Tool::Structure => {}
        }
        if let (Some(li), Some(base), Some(scratch)) =
            (layer_no, self.base.as_deref(), scratch.as_ref())
        {
            let kind = match tool {
                Tool::Height => Some(LayerPaint::Height),
                Tool::Water => Some(LayerPaint::Water),
                Tool::Material => Some(LayerPaint::Material),
                Tool::Biome => Some(LayerPaint::Biome),
                // Trees and structures are not layered; fall through to the plain edit below.
                Tool::Tree | Tool::Structure => None,
            };
            if let Some(kind) = kind {
                let mut layer = self.layers.layers[li].clone();
                absorb_layer(&mut layer, base, scratch, kind);
                self.layers.layers[li] = layer;
                // Re-composite the full stack for the painted columns only.
                for z in z0..=z1 {
                    for x in x0..=x1 {
                        if falloff(x, z).is_none() {
                            continue;
                        }
                        self.layers
                            .composite_column(base, &mut self.world, x as u32, z as u32);
                    }
                }
                self.layers.bump();
                self.layer_rev = self.layer_rev.wrapping_add(1);
                return;
            }
        }
        if let (Some(base), Some(scratch)) = (self.base.as_deref_mut(), scratch.as_ref()) {
            for z in z0..=z1 {
                for x in x0..=x1 {
                    if falloff(x, z).is_none() {
                        continue;
                    }
                    let k = idx(x, z);
                    base.tree[k] = scratch.tree[k];
                }
            }
            for p in &scratch.structures {
                let exists = base
                    .structures
                    .iter()
                    .any(|q| q.key == p.key && q.x == p.x && q.z == p.z && q.offset == p.offset);
                if !exists {
                    base.structures.push(p.clone());
                }
            }
            let base_full = self.base.as_deref().unwrap();
            for z in z0..=z1 {
                for x in x0..=x1 {
                    if falloff(x, z).is_none() {
                        continue;
                    }
                    self.layers
                        .composite_column(base_full, &mut self.world, x as u32, z as u32);
                }
            }
            self.layer_rev = self.layer_rev.wrapping_add(1);
        }
    }
    pub fn place_structure(&mut self, wx: f32, wz: f32) {
        let Some(idx) = self.structure_sel else {
            return;
        };
        let Some(entry) = self.world.schematics.get(idx) else {
            return;
        };
        if entry.is_tree() {
            return;
        }
        let x = (wx.floor() as i32).clamp(0, self.world.width as i32 - 1);
        let z = (wz.floor() as i32).clamp(0, self.world.height as i32 - 1);
        let def = StructureDef {
            key: entry.def.key.clone(),
            x,
            z,
            offset: self.structure_offset,
        };
        self.world.structures.push(def.clone());
        if let Some(base) = self.base.as_deref_mut() {
            base.structures.push(def);
        }
        self.mark_dirty();
    }
    pub fn import_schematic(&mut self, path: &Path, kind: &str) -> Result<String, String> {
        let bp = merna_core::schem::load(path)?;
        if bp.blocks.is_empty() {
            return Err(format!("{} contains no blocks", path.display()));
        }
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "model".into());
        let mut key = stem.clone();
        let mut n = 2;
        while self
            .world
            .schematics
            .iter()
            .any(|e| e.def.key.eq_ignore_ascii_case(&key))
        {
            key = format!("{stem}-{n}");
            n += 1;
        }
        let mut slug: String = key
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                    c.to_ascii_lowercase()
                } else {
                    '_'
                }
            })
            .collect();
        if slug.is_empty() {
            slug = "model".into();
        }
        let def = merna_core::meta::SchematicDef {
            key: key.clone(),
            file: format!("schematics/{slug}.schem"),
            kind: kind.to_string(),
        };
        if let Some(dir) = self.saved_dir.clone() {
            merna_core::schem::write_sponge(&dir.join(&def.file), &bp)?;
        }
        self.world
            .schematics
            .push(world::SchematicEntry { def, bp });
        self.mark_dirty();
        Ok(key)
    }
    pub fn reload_brushes(&mut self) {
        self.brushes = brush::load_dirs(&brush_dirs(self.saved_dir.as_deref()));
        if let Pattern::Custom(i) = self.pattern {
            if i >= self.brushes.len() {
                self.pattern = Pattern::Round;
            }
        }
    }
    pub fn stroke_to(&mut self, wx: f32, wz: f32, now: Instant) {
        if self.stroke.is_none() && self.base.is_some() && !self.layers.is_empty() {
            let i = self.layers.active.min(self.layers.len() - 1);
            self.stroke_layer = Some((i, self.layers.layers[i].clone()));
        }
        // Structures are placed once per click, not smeared along the stroke.
        if self.tool == Tool::Structure {
            if self.stroke.is_none() {
                self.push_undo_labeled("Stamp structure");
                self.place_structure(wx, wz);
            }
            self.stroke = Some(StrokeState {
                last: egui::vec2(wx, wz),
                last_dab: now,
                flatten_target: 0.0,
            });
            return;
        }
        let Some(s) = &self.stroke else {
            self.push_undo_labeled(format!("{} brush", self.tool.label()));
            let ft = self.flatten_level;
            self.apply_dab(wx, wz, ft);
            self.stroke = Some(StrokeState {
                last: egui::vec2(wx, wz),
                last_dab: now,
                flatten_target: ft,
            });
            self.mark_dirty();
            return;
        };
        let (mut lx, mut lz, ft, last_dab) = (s.last.x, s.last.y, s.flatten_target, s.last_dab);
        let spacing = (self.radius.round() * 0.22).max(0.5);
        let (dx, dz) = (wx - lx, wz - lz);
        let dist = (dx * dx + dz * dz).sqrt();
        let mut did = false;
        if dist >= spacing {
            let steps = ((dist / spacing).floor() as usize).min(128);
            let (ux, uz) = (dx / dist, dz / dist);
            for _ in 0..steps {
                lx += ux * spacing;
                lz += uz * spacing;
                self.apply_dab(lx, lz, ft);
            }
            did = true;
        } else if self.tool == Tool::Height
            && now.duration_since(last_dab) >= Duration::from_millis(60)
        {
            // Holding the button keeps raising / lowering under the cursor.
            self.apply_dab(wx, wz, ft);
            lx = wx;
            lz = wz;
            did = true;
        }
        if let Some(s) = &mut self.stroke {
            s.last = egui::vec2(lx, lz);
            if did {
                s.last_dab = now;
            }
        }
        if did {
            self.mark_dirty();
        }
    }
    pub fn end_stroke(&mut self) {
        self.stroke = None;
        if let Some((i, before)) = self.stroke_layer.take() {
            if i < self.layers.len() && self.layers.layers.get(i) != Some(&before) {
                self.layers.record_change(i, before);
                self.sync_stack_carried();
            }
        }
    }
    pub fn baked_save_map(&self) -> (WorldMap, usize) {
        let n = self.layers.len();
        if n == 0 {
            let mut m = self.world.clone();
            m.layers = None;
            return (m, 0);
        }
        // Same rule as save: bake hidden layers too, so the staged scene shows everything.
        let mut sub = self.layers.clone();
        for v in &mut sub.visible {
            *v = true;
        }
        let base = self.base.as_deref().unwrap_or(&self.world);
        let comp = sub.composite(base);
        let mut m = if comp.any { comp.world } else { base.clone() };
        m.layers = None;
        (m, n)
    }
    pub fn bake_layers_for_save(&mut self) -> usize {
        if self.layers.is_empty() {
            if let Some(base) = self.base.take() {
                self.world = *base;
            }
            self.world.layers = None;
            return 0;
        }
        let merged = self.layers.len();
        if self.base.is_some() {
            let mut sub = self.layers.clone();
            for v in &mut sub.visible {
                *v = true;
            }
            let comp = sub.composite(self.base.as_deref().unwrap());
            if comp.any {
                self.world = comp.world;
            } else {
                self.world = self.base.as_deref().unwrap().clone();
            }
            self.base = None;
        } else {
            let comp = self.layers.composite(&self.world);
            if comp.any {
                self.world = comp.world;
            }
        }
        self.world.layers = None;
        self.layers = LayerStack::new();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.preview_dirty = true;
        self.feature_rev = self.feature_rev.wrapping_add(1);
        merged
    }
    pub fn sync_stack_carried(&mut self) {
        self.world.layers = if self.layers.is_empty() {
            None
        } else {
            Some(Box::new(self.layers.clone()))
        };
    }
}

pub fn absorb_layer(layer: &mut ops::Layer, before: &WorldMap, after: &WorldMap, kind: LayerPaint) {
    let n = (before.width as usize * before.height as usize)
        .min(after.width as usize * after.height as usize)
        .min(layer_scratch_len(before, after));
    let min_y = before.min_y() as f32;
    let max_y = before.max_y() as f32;
    let max_m = before.terrain.len().saturating_sub(1).min(9) as u8;
    let max_b = before.biomes.len().saturating_sub(1) as u8;
    for k in 0..n {
        match kind {
            LayerPaint::Height => {
                let (a, b) = (before.heights[k], after.heights[k]);
                if a != b {
                    let cur = layer.height_at(k as u32);
                    let next = (cur + (b - a)).clamp(min_y - max_y, max_y - min_y);
                    layer.set_height(k as u32, next);
                }
            }
            LayerPaint::Material => {
                let (a, b) = (before.mat[k], after.mat[k]);
                if a != b {
                    layer.materials.insert(k as u32, b.min(max_m));
                }
            }
            LayerPaint::Biome => {
                let (a, b) = (before.biome[k], after.biome[k]);
                if a != b {
                    layer.biomes.insert(k as u32, b.min(max_b));
                }
            }
            LayerPaint::Water => {
                let (a, b) = (before.water[k], after.water[k]);
                if a != b && b.is_finite() {
                    layer.water.insert(k as u32, b);
                }
            }
        }
    }
}

pub fn layer_scratch_len(before: &WorldMap, after: &WorldMap) -> usize {
    before
        .heights
        .len()
        .min(after.heights.len())
        .min(before.water.len())
        .min(after.water.len())
        .min(before.mat.len())
        .min(after.mat.len())
        .min(before.biome.len())
        .min(after.biome.len())
}
