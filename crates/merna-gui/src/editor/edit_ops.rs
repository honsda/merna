use super::*;

impl Editor {
    pub fn op_resize(&mut self, spec: &ResizeSpec) -> Result<(), String> {
        ops::validate_resize(spec)?;
        self.push_undo_labeled(format!("Resize to {}×{}", spec.width, spec.height));
        self.end_stroke();
        let ow = self.world.width;
        let oh = self.world.height;
        // Resize the un-layered base, then remap the layer stack into the new canvas.
        let base_src = self.base.as_deref().unwrap_or(&self.world);
        let mut out = ops::resize(base_src, spec)?;
        if !self.layers.is_empty() {
            self.layers.resize_all(
                ow,
                oh,
                spec.width,
                spec.height,
                spec.offset_x,
                spec.offset_z,
            );
        }
        out.layers = None;
        if self.layers.is_empty() {
            self.base = None;
            self.world = out;
        } else {
            self.base = Some(Box::new(out));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.needs_fit = true;
        self.mark_dirty();
        self.status = Some((
            format!(
                "Resized the map to {} x {} blocks.",
                spec.width, spec.height
            ),
            false,
        ));
        Ok(())
    }
    pub fn op_scale(&mut self, width: u32, height: u32) -> Result<(), String> {
        ops::validate_size(width, height)?;
        self.push_undo_labeled(format!("Resample to {width}×{height}"));
        self.end_stroke();
        let src = self.base.as_deref().unwrap_or(&self.world);
        let out = ops::scale(src, width, height)?;
        self.layers = LayerStack::new();
        self.base = None;
        self.world = out;
        self.world.layers = None;
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.needs_fit = true;
        self.mark_dirty();
        self.status = Some((
            format!("Scaled the map to {width} x {height} blocks."),
            false,
        ));
        Ok(())
    }
    #[allow(dead_code)]
    pub fn op_cut(
        &mut self,
        mut rect: ops::Rect,
        mode: ops::CutMode,
        chunk: bool,
        fill_height: i32,
    ) -> Result<(), String> {
        let (ow, oh) = (self.world.width, self.world.height);
        if chunk {
            rect = rect.chunk_aligned();
        }
        rect = rect.clip(ow, oh);
        if rect.is_empty() {
            return Err("The selection is empty.".into());
        }
        if rect.width() == ow && rect.height() == oh {
            return Err("That would remove the whole map. Use Resize instead.".into());
        }
        let cut_label = match mode {
            ops::CutMode::CloseGap => "Cut (close gap)",
            ops::CutMode::FillHole => "Cut (fill hole)",
            ops::CutMode::Crop => "Crop",
        };
        self.push_undo_labeled(cut_label);
        self.end_stroke();
        let fill = fill_height.clamp(self.world.min_y(), self.world.max_y()) as f32;
        let src = self.base.as_deref().unwrap_or(&self.world);
        // Hand the live layer stack to the cut so it can move layer paint with the map.
        let mut src = src.clone();
        src.layers = if self.layers.is_empty() {
            None
        } else {
            Some(Box::new(self.layers.clone()))
        };
        let mut out = match ops::cut_region(&src, rect, mode, fill) {
            Ok(o) => o,
            Err(e) => {
                // Nothing changed except the snapshot we pushed; drop it.
                self.undo.pop();
                return Err(e);
            }
        };
        let stack = out.layers.take().map(|b| *b).unwrap_or_default();
        let mut out = out;
        out.layers = None;
        match mode {
            ops::CutMode::CloseGap | ops::CutMode::Crop => {
                self.layers = stack;
                self.layers.repair();
            }
            ops::CutMode::FillHole => {
                // Paint inside the hole was cleared by cut_region; keep the live stack in sync.
                let in_hole = |k: u32| -> bool {
                    let (x, z) = (k % ow, k / ow);
                    x >= rect.x0 && x < rect.x1 && z >= rect.z0 && z < rect.z1
                };
                for l in &mut self.layers.layers {
                    l.heights.retain(|k, _| !in_hole(*k));
                    l.materials.retain(|k, _| !in_hole(*k));
                    l.biomes.retain(|k, _| !in_hole(*k));
                    l.water.retain(|k, _| !in_hole(*k));
                }
                self.layers.prune_empty();
            }
        }
        let (nw, nh) = (out.width, out.height);
        if self.layers.is_empty() {
            self.layers = LayerStack::new();
            self.base = None;
            self.world = out;
        } else {
            self.base = Some(Box::new(out));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.needs_fit = true;
        self.mark_dirty();
        self.status = Some((
            format!(
                "{} {} x {} blocks ({} chunk(s)).",
                match mode {
                    ops::CutMode::CloseGap => "Cut and closed the gap; the map is now",
                    ops::CutMode::FillHole => "Filled the hole; the map is",
                    ops::CutMode::Crop => "Cropped the map to",
                },
                nw,
                nh,
                ops::chunks_in(rect),
            ),
            false,
        ));
        Ok(())
    }
    pub fn op_cut_chunks(
        &mut self,
        sel: &ops::ChunkSel,
        mode: ops::CutMode,
        fill_height: i32,
    ) -> Result<(), String> {
        let (ow, oh) = (self.world.width, self.world.height);
        // Validate before taking an undo snapshot.
        ops::cut_chunks_size(ow, oh, sel, mode)?;
        self.push_undo();
        self.end_stroke();
        let fill = fill_height.clamp(self.world.min_y(), self.world.max_y()) as f32;
        let src = self.base.as_deref().unwrap_or(&self.world);
        // Hand the live layer stack to the cut so it can move layer paint with the map.
        let mut src = src.clone();
        src.layers = if self.layers.is_empty() {
            None
        } else {
            Some(Box::new(self.layers.clone()))
        };
        let mut out = match ops::cut_chunks(&src, sel, mode, fill) {
            Ok(o) => o,
            Err(e) => {
                // Nothing changed except the snapshot we pushed; drop it.
                self.undo.pop();
                return Err(e);
            }
        };
        let stack = out.layers.take().map(|b| *b).unwrap_or_default();
        self.layers = stack;
        self.layers.repair();
        self.layers.prune_empty();
        out.layers = None;
        let (nw, nh) = (out.width, out.height);
        if self.layers.is_empty() {
            self.layers = LayerStack::new();
            self.base = None;
            self.world = out;
        } else {
            self.base = Some(Box::new(out));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.needs_fit = true;
        self.mark_dirty();
        self.status = Some((
            format!(
                "{} {} x {} blocks ({} chunk(s)).",
                match mode {
                    ops::CutMode::CloseGap => "Cut and closed the gap; the map is now",
                    ops::CutMode::FillHole => "Filled the hole; the map is",
                    ops::CutMode::Crop => "Cropped the map to",
                },
                nw,
                nh,
                sel.count(),
            ),
            false,
        ));
        Ok(())
    }
    pub fn op_cut_and_resize(
        &mut self,
        sel: &ops::ChunkSel,
        mode: ops::CutMode,
        cut_fill_height: i32,
        spec: &ResizeSpec,
    ) -> Result<(), String> {
        ops::validate_resize(spec)?;
        if sel.is_empty() {
            return self.op_resize(spec);
        }
        let (ow, oh) = (self.world.width, self.world.height);
        let (cw, ch) = ops::cut_chunks_size(ow, oh, sel, mode)?;
        self.push_undo();
        self.end_stroke();
        let fill = cut_fill_height.clamp(self.world.min_y(), self.world.max_y()) as f32;
        let base_src = self.base.as_deref().unwrap_or(&self.world);
        let mut src = base_src.clone();
        src.layers = if self.layers.is_empty() {
            None
        } else {
            Some(Box::new(self.layers.clone()))
        };
        let mut cut = match ops::cut_chunks(&src, sel, mode, fill) {
            Ok(c) => c,
            Err(e) => {
                self.undo.pop();
                return Err(e);
            }
        };
        let mut stack = cut.layers.take().map(|b| *b).unwrap_or_default();
        cut.layers = None;
        let mut out = match ops::resize(&cut, spec) {
            Ok(o) => o,
            Err(e) => {
                self.undo.pop();
                return Err(e);
            }
        };
        if !stack.layers.is_empty() {
            stack.resize_all(
                cw,
                ch,
                spec.width,
                spec.height,
                spec.offset_x,
                spec.offset_z,
            );
        }
        self.layers = stack;
        self.layers.repair();
        out.layers = None;
        if self.layers.is_empty() {
            self.layers = LayerStack::new();
            self.base = None;
            self.world = out;
        } else {
            self.base = Some(Box::new(out));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.needs_fit = true;
        self.mark_dirty();
        self.status = Some((
            format!(
                "Cut {} chunk(s) and resized the map to {} x {} blocks.",
                sel.count(),
                spec.width,
                spec.height
            ),
            false,
        ));
        Ok(())
    }
    pub fn op_global(&mut self, op: GlobalOp, amount: f32, seed: u32) -> Result<(), String> {
        if !amount.is_finite() || amount == 0.0 {
            return Err("The amount must not be zero.".into());
        }
        if op == GlobalOp::Smooth && amount < 0.0 {
            return Err("The smooth pass count must be positive.".into());
        }
        self.push_undo_labeled(format!(
            "{} ({})",
            op.label(),
            global_amount_label(op, amount)
        ));
        self.end_stroke();
        if let Some(base) = self.base.as_deref_mut() {
            ops::apply_global_op(base, op, amount, seed);
            self.refresh_layers();
        } else {
            ops::apply_global_op(&mut self.world, op, amount, seed);
        }
        self.sync_stack_carried();
        self.layer_rev = self.layer_rev.wrapping_add(1);
        self.mark_dirty();
        self.status = Some((
            format!(
                "Applied {} ({}).",
                op.label(),
                global_amount_label(op, amount)
            ),
            false,
        ));
        Ok(())
    }
    pub fn op_merge_visible_layers(&mut self) -> usize {
        if self.layers.is_empty() || self.base.is_none() {
            return 0;
        }
        self.push_undo_labeled("Merge visible layers");
        self.end_stroke();
        // Compose only visible layers (bottom-up), keep hidden layers live on top.
        let base_src = self.base.as_deref().unwrap().clone();
        let mut out = base_src.clone();
        let mut keep: Vec<ops::Layer> = Vec::new();
        let mut keep_vis: Vec<bool> = Vec::new();
        let mut keep_op: Vec<f32> = Vec::new();
        let mut count = 0usize;
        for (i, l) in self.layers.layers.iter().enumerate() {
            if !self.layers.is_visible(i) {
                keep.push(l.clone());
                keep_vis.push(false);
                keep_op.push(self.layers.opacity(i));
            } else if !l.is_empty() && self.layers.opacity(i) > 0.0 {
                count += 1;
            }
        }
        let mut sub = self.layers.clone();
        sub.layers = self
            .layers
            .layers
            .iter()
            .enumerate()
            .filter(|(i, _)| self.layers.is_visible(*i))
            .map(|(_, l)| l.clone())
            .collect();
        sub.visible = vec![true; sub.layers.len()];
        sub.opacity = self
            .layers
            .opacity
            .iter()
            .enumerate()
            .filter(|(i, _)| self.layers.is_visible(*i))
            .map(|(_, o)| *o)
            .collect();
        sub.repair_parallel();
        let comp = sub.composite(&base_src);
        if comp.any {
            out = comp.world;
        }
        out.layers = None;
        if keep.is_empty() {
            self.layers = LayerStack::new();
            self.base = None;
            self.world = out;
        } else {
            self.layers.layers = keep;
            self.layers.visible = keep_vis;
            self.layers.opacity = keep_op;
            self.layers.active = 0;
            self.layers.clear_history();
            self.layers.repair();
            self.base = Some(Box::new(out));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.mark_dirty();
        self.status = Some((
            format!("Merged {count} visible layer(s) into the map."),
            false,
        ));
        count
    }
    pub fn op_merge_layer(&mut self, i: usize) -> bool {
        if self.layers.is_empty() || i >= self.layers.len() || self.base.is_none() {
            return false;
        }
        self.push_undo_labeled("Merge layer");
        self.end_stroke();
        let mut base = self.base.as_deref().unwrap().clone();
        self.layers.merge_into(i, &mut base);
        base.layers = None;
        if self.layers.is_empty() {
            self.world = base;
            self.base = None;
            self.layers = LayerStack::new();
        } else {
            self.base = Some(Box::new(base));
            self.refresh_layers();
        }
        self.sync_stack_carried();
        self.mark_dirty();
        true
    }
    pub fn op_layer_undo(&mut self, redo: bool) {
        if self.layers.is_empty() {
            return;
        }
        self.push_undo_labeled(if redo {
            "Redo layer edit"
        } else {
            "Undo layer edit"
        });
        let changed = if redo {
            self.layers.redo()
        } else {
            self.layers.undo()
        };
        if changed {
            if self.layers.is_empty() {
                if let Some(base) = self.base.take() {
                    self.world = *base;
                }
                self.world.layers = None;
            } else {
                self.refresh_layers();
            }
            self.mark_dirty();
        } else {
            self.undo.pop();
        }
    }
}

pub fn global_amount_label(op: GlobalOp, amount: f32) -> String {
    match op {
        GlobalOp::Smooth => format!("{amount:.0} pass(es)"),
        GlobalOp::Terrace => format!("{amount:.0} blocks per step"),
        GlobalOp::Erode => format!("{amount:+.1} blocks"),
        GlobalOp::Sharpen => format!("{amount:+.2} strength"),
        GlobalOp::Noise => format!("{amount:.1} blocks of variation"),
    }
}
