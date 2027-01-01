use super::{Composite, Layer, Rect};
use crate::world::WorldMap;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug)]
pub enum LayerEdit {
    Add {
        layer: Layer,
        index: usize,
        visible: bool,
    },
    Remove {
        layer: Layer,
        index: usize,
        visible: bool,
    },
    Move {
        from: usize,
        to: usize,
    },
    Changed {
        before: Layer,
        after: Layer,
        index: usize,
    },
    Rename {
        before: String,
        after: String,
        index: usize,
    },
    Visibility {
        index: usize,
        before: bool,
        after: bool,
    },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct LayerStack {
    pub layers: Vec<Layer>,
    #[serde(default)]
    pub active: usize,
    #[serde(default)]
    pub visible: Vec<bool>,
    #[serde(default)]
    pub opacity: Vec<f32>,
    #[serde(skip)]
    pub revision: u64,
    #[serde(skip)]
    next_id: u32,
    #[serde(skip)]
    pub(super) undos: Vec<LayerEdit>,
    #[serde(skip)]
    pub(super) redos: Vec<LayerEdit>,
}

impl Default for LayerStack {
    fn default() -> Self {
        LayerStack::new()
    }
}

impl LayerStack {
    pub fn new() -> LayerStack {
        LayerStack {
            layers: Vec::new(),
            active: 0,
            visible: Vec::new(),
            opacity: Vec::new(),
            revision: 1,
            next_id: 1,
            undos: Vec::new(),
            redos: Vec::new(),
        }
    }

    pub fn repair(&mut self) {
        let n = self.layers.len();
        self.visible.resize(n, true);
        self.opacity.resize(n, 1.0);
        self.visible.truncate(n);
        self.opacity.truncate(n);
        for o in &mut self.opacity {
            if !o.is_finite() {
                *o = 1.0;
            }
            *o = o.clamp(0.0, 1.0);
        }
        if n > 0 {
            self.active = self.active.min(n - 1);
        } else {
            self.active = 0;
        }
        self.next_id = self.next_id.max(
            self.layers
                .iter()
                .map(|l| l.id)
                .max()
                .unwrap_or(0)
                .saturating_add(1),
        );
    }

    pub fn len(&self) -> usize {
        self.layers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.layers.is_empty()
    }

    pub fn active_layer(&self) -> Option<&Layer> {
        self.layers.get(self.active)
    }

    pub fn active_layer_mut(&mut self) -> Option<&mut Layer> {
        let i = self.active;
        self.layers.get_mut(i)
    }

    pub fn is_visible(&self, i: usize) -> bool {
        self.visible.get(i).copied().unwrap_or(true)
    }

    pub fn set_visible(&mut self, i: usize, on: bool) {
        if i < self.layers.len() {
            self.visible.resize(self.layers.len(), true);
            let before = self.visible[i];
            if before == on {
                return;
            }
            self.visible[i] = on;
            self.undos.push(LayerEdit::Visibility {
                index: i,
                before,
                after: on,
            });
            self.redos.clear();
            self.bump();
        }
    }

    pub fn opacity(&self, i: usize) -> f32 {
        self.opacity.get(i).copied().unwrap_or(1.0)
    }

    pub fn set_opacity(&mut self, i: usize, v: f32) {
        if i < self.layers.len() {
            self.opacity.resize(self.layers.len(), 1.0);
            self.opacity[i] = v.clamp(0.0, 1.0);
            self.bump();
        }
    }

    pub fn has_visible_content(&self) -> bool {
        self.layers
            .iter()
            .enumerate()
            .any(|(i, l)| self.is_visible(i) && !l.is_empty() && self.opacity(i) > 0.0)
    }

    pub fn bump(&mut self) {
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn add_layer(&mut self, name: Option<&str>) -> usize {
        let id = self.next_id;
        self.next_id += 1;
        let name = name
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("Layer {}", self.layers.len() + 1));
        let layer = Layer::empty(id, &name);
        let index = (self.active + 1).min(self.layers.len());
        self.layers.insert(index, layer.clone());
        self.visible.resize(self.layers.len(), true);
        self.visible.insert(index, true);
        self.visible.truncate(self.layers.len());
        self.opacity.resize(self.layers.len(), 1.0);
        self.opacity.insert(index, 1.0);
        self.opacity.truncate(self.layers.len());
        self.active = index;
        self.undos.push(LayerEdit::Add {
            layer,
            index,
            visible: true,
        });
        self.redos.clear();
        self.bump();
        index
    }

    pub fn duplicate(&mut self, i: usize) -> Option<usize> {
        let src = self.layers.get(i)?.clone();
        let id = self.next_id;
        self.next_id += 1;
        let copy = src.copy_as(id, &format!("{} copy", src.name));
        let index = i + 1;
        self.layers.insert(index, copy.clone());
        self.visible.resize(self.layers.len(), true);
        self.visible.insert(index, true);
        self.visible.truncate(self.layers.len());
        self.opacity.resize(self.layers.len(), 1.0);
        self.opacity.insert(index, 1.0);
        self.opacity.truncate(self.layers.len());
        self.active = index;
        self.undos.push(LayerEdit::Add {
            layer: copy,
            index,
            visible: true,
        });
        self.redos.clear();
        self.bump();
        Some(index)
    }

    pub fn remove(&mut self, i: usize) -> Option<Layer> {
        if i >= self.layers.len() {
            return None;
        }
        let layer = self.layers.remove(i);
        let vis = if i < self.visible.len() {
            self.visible.remove(i)
        } else {
            true
        };
        if i < self.opacity.len() {
            self.opacity.remove(i);
        }
        self.active = self.active.min(self.layers.len().saturating_sub(1));
        self.undos.push(LayerEdit::Remove {
            layer: layer.clone(),
            index: i,
            visible: vis,
        });
        self.redos.clear();
        self.bump();
        Some(layer)
    }

    pub fn move_layer(&mut self, from: usize, to: usize) {
        if from >= self.layers.len() || to >= self.layers.len() || from == to {
            return;
        }
        let l = self.layers.remove(from);
        self.layers.insert(to, l);
        if from < self.visible.len() && to < self.visible.len() {
            let v = self.visible.remove(from);
            self.visible.insert(to, v);
        }
        if from < self.opacity.len() && to < self.opacity.len() {
            let v = self.opacity.remove(from);
            self.opacity.insert(to, v);
        }
        self.active = to;
        self.undos.push(LayerEdit::Move { from, to });
        self.redos.clear();
        self.bump();
    }

    pub fn rename(&mut self, i: usize, name: &str) {
        let Some(l) = self.layers.get_mut(i) else {
            return;
        };
        let before = l.name.clone();
        if before == name {
            return;
        }
        l.name = name.to_string();
        self.undos.push(LayerEdit::Rename {
            before,
            after: name.to_string(),
            index: i,
        });
        self.redos.clear();
        self.bump();
    }

    pub fn record_change(&mut self, i: usize, before: Layer) {
        let Some(after) = self.layers.get(i).cloned() else {
            return;
        };
        self.undos.push(LayerEdit::Changed {
            before,
            after,
            index: i,
        });
        self.redos.clear();
        self.bump();
    }

    pub fn clear_layer(&mut self, i: usize) {
        let Some(l) = self.layers.get_mut(i) else {
            return;
        };
        let before = l.clone();
        l.heights.clear();
        l.materials.clear();
        l.biomes.clear();
        l.water.clear();
        self.record_change(i, before);
    }

    pub fn undo(&mut self) -> bool {
        let Some(e) = self.undos.pop() else {
            return false;
        };
        match e.clone() {
            LayerEdit::Add { index, .. } => {
                if index < self.layers.len() {
                    self.layers.remove(index);
                    if index < self.visible.len() {
                        self.visible.remove(index);
                    }
                    if index < self.opacity.len() {
                        self.opacity.remove(index);
                    }
                    self.active = self.active.min(self.layers.len().saturating_sub(1));
                }
            }
            LayerEdit::Remove {
                layer,
                index,
                visible,
            } => {
                let index = index.min(self.layers.len());
                self.layers.insert(index, layer);
                let vi = index.min(self.visible.len());
                self.visible.insert(vi, visible);
                let oi = index.min(self.opacity.len());
                self.opacity.insert(oi, 1.0);
                self.active = index;
            }
            LayerEdit::Move { from, to } => {
                if from < self.layers.len() && to < self.layers.len() {
                    let l = self.layers.remove(to);
                    self.layers.insert(from, l);
                    if from < self.visible.len() && to < self.visible.len() {
                        let v = self.visible.remove(to);
                        self.visible.insert(from, v);
                    }
                    if from < self.opacity.len() && to < self.opacity.len() {
                        let v = self.opacity.remove(to);
                        self.opacity.insert(from, v);
                    }
                    self.active = from;
                }
            }
            LayerEdit::Changed { before, index, .. } => {
                if let Some(slot) = self.layers.get_mut(index) {
                    *slot = before;
                    self.active = index;
                }
            }
            LayerEdit::Rename { before, index, .. } => {
                if let Some(l) = self.layers.get_mut(index) {
                    l.name = before;
                }
            }
            LayerEdit::Visibility { index, before, .. } => {
                if let Some(v) = self.visible.get_mut(index) {
                    *v = before;
                }
            }
        }
        self.redos.push(e);
        self.bump();
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(e) = self.redos.pop() else {
            return false;
        };
        match e.clone() {
            LayerEdit::Add {
                layer,
                index,
                visible,
            } => {
                let index = index.min(self.layers.len());
                self.layers.insert(index, layer);
                let vi = index.min(self.visible.len());
                self.visible.insert(vi, visible);
                let oi = index.min(self.opacity.len());
                self.opacity.insert(oi, 1.0);
                self.active = index;
            }
            LayerEdit::Remove { index, .. } => {
                if index < self.layers.len() {
                    self.layers.remove(index);
                    if index < self.visible.len() {
                        self.visible.remove(index);
                    }
                    if index < self.opacity.len() {
                        self.opacity.remove(index);
                    }
                    self.active = self.active.min(self.layers.len().saturating_sub(1));
                }
            }
            LayerEdit::Move { from, to } => {
                if from < self.layers.len() && to < self.layers.len() {
                    let l = self.layers.remove(from);
                    self.layers.insert(to, l);
                    if from < self.visible.len() && to < self.visible.len() {
                        let v = self.visible.remove(from);
                        self.visible.insert(to, v);
                    }
                    if from < self.opacity.len() && to < self.opacity.len() {
                        let v = self.opacity.remove(from);
                        self.opacity.insert(to, v);
                    }
                    self.active = to;
                }
            }
            LayerEdit::Changed { after, index, .. } => {
                if let Some(slot) = self.layers.get_mut(index) {
                    *slot = after;
                    self.active = index;
                }
            }
            LayerEdit::Rename { after, index, .. } => {
                if let Some(l) = self.layers.get_mut(index) {
                    l.name = after;
                }
            }
            LayerEdit::Visibility { index, after, .. } => {
                if let Some(v) = self.visible.get_mut(index) {
                    *v = after;
                }
            }
        }
        self.undos.push(e);
        self.bump();
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undos.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redos.is_empty()
    }

    pub fn shift(&mut self, from: usize, up: bool) -> usize {
        if up && from > 0 {
            self.move_layer(from, from - 1);
            from - 1
        } else if !up && from + 1 < self.layers.len() {
            self.move_layer(from, from + 1);
            from + 1
        } else {
            from
        }
    }

    pub fn composite(&self, base: &WorldMap) -> Composite {
        let (wu, hu) = (base.width as usize, base.height as usize);
        let n = wu * hu;
        let mut out = base.clone();
        out.layers = None;
        let min_y = base.min_y() as f32;
        let max_y = base.max_y() as f32;
        let max_m = base.terrain.len().saturating_sub(1).min(9) as u8;
        let max_b = base.biomes.len().saturating_sub(1) as u8;
        let mut any = false;
        for (i, l) in self.layers.iter().enumerate() {
            if !self.is_visible(i) || l.is_empty() {
                continue;
            }
            let op = self.opacity(i);
            if op <= 0.0 {
                continue;
            }
            let mut touched = false;
            for (&k, &d) in &l.heights {
                let k = k as usize;
                if k >= n {
                    continue;
                }
                let dd = d * op;
                if dd == 0.0 {
                    continue;
                }
                touched = true;
                let h = (out.heights[k] + dd).clamp(min_y, max_y);
                out.heights[k] = h;
                if out.water[k] > h {
                    out.water[k] = h;
                }
            }
            for (&k, &m) in &l.materials {
                let k = k as usize;
                if k < n {
                    touched = true;
                    out.mat[k] = m.min(max_m);
                }
            }
            for (&k, &b) in &l.biomes {
                let k = k as usize;
                if k < n {
                    touched = true;
                    out.biome[k] = b.min(max_b);
                }
            }
            for (&k, &wl) in &l.water {
                let k = k as usize;
                if k < n {
                    touched = true;
                    out.water[k] = wl.clamp(min_y - 1.0, max_y);
                }
            }
            any |= touched;
        }
        Composite { world: out, any }
    }

    pub fn merge_into(&mut self, i: usize, base: &mut WorldMap) -> Option<String> {
        let l = self.layers.get(i)?.clone();
        let (wu, hu) = (base.width as usize, base.height as usize);
        let n = wu * hu;
        let min_y = base.min_y() as f32;
        let max_y = base.max_y() as f32;
        let op = self.opacity(i);
        let visible = self.is_visible(i);
        if visible && op > 0.0 {
            for (&k, &d) in &l.heights {
                let k = k as usize;
                if k >= n {
                    continue;
                }
                let dd = d * op;
                if dd == 0.0 {
                    continue;
                }
                let h = (base.heights[k] + dd).clamp(min_y, max_y);
                base.heights[k] = h;
                if base.water[k] > h {
                    base.water[k] = h;
                }
            }
            let max_m = base.terrain.len().saturating_sub(1).min(9) as u8;
            let max_b = base.biomes.len().saturating_sub(1) as u8;
            for (&k, &m) in &l.materials {
                let k = k as usize;
                if k < n {
                    base.mat[k] = m.min(max_m);
                }
            }
            for (&k, &b) in &l.biomes {
                let k = k as usize;
                if k < n {
                    base.biome[k] = b.min(max_b);
                }
            }
            for (&k, &wl) in &l.water {
                let k = k as usize;
                if k < n {
                    base.water[k] = wl.clamp(min_y - 1.0, max_y);
                }
            }
        }
        self.layers.remove(i);
        if i < self.visible.len() {
            self.visible.remove(i);
        }
        if i < self.opacity.len() {
            self.opacity.remove(i);
        }
        self.active = self.active.min(self.layers.len().saturating_sub(1));
        self.bump();
        Some(l.name)
    }

    pub fn merge_down(&mut self, i: usize, base: &mut WorldMap) -> Option<usize> {
        if i >= self.layers.len() || i == 0 {
            return None;
        }
        let src = self.layers[i].clone();
        let op = self.opacity(i);
        let visible = self.is_visible(i);
        let dst_idx = i - 1;
        let dst = &mut self.layers[dst_idx];
        if visible && op > 0.0 {
            for (&k, &d) in &src.heights {
                dst.add_height(k, d * op);
            }
            for (&k, &m) in &src.materials {
                dst.materials.insert(k, m);
            }
            for (&k, &b) in &src.biomes {
                dst.biomes.insert(k, b);
            }
            for (&k, &wl) in &src.water {
                dst.water.insert(k, wl);
            }
        }
        self.layers.remove(i);
        if i < self.visible.len() {
            self.visible.remove(i);
        }
        if i < self.opacity.len() {
            self.opacity.remove(i);
        }
        self.active = dst_idx.min(self.layers.len().saturating_sub(1));
        // Paint above the active layer must still compose on top; nothing else to shift.
        let _ = base;
        self.undos.clear();
        self.redos.clear();
        self.bump();
        Some(dst_idx)
    }

    pub fn merge_all(&mut self, base: &mut WorldMap) -> usize {
        let mut count = 0;
        let mut live: Vec<usize> = self
            .layers
            .iter()
            .enumerate()
            .filter(|(i, l)| self.is_visible(*i) && !l.is_empty() && self.opacity(*i) > 0.0)
            .map(|(i, _)| i)
            .collect();
        // Remove from the top down so indices stay valid.
        live.sort_unstable_by(|a, b| b.cmp(a));
        for i in live {
            self.merge_into(i, base);
            count += 1;
        }
        self.undos.clear();
        self.redos.clear();
        count
    }

    pub fn resize_all(&mut self, old_w: u32, old_h: u32, new_w: u32, new_h: u32, ox: i32, oz: i32) {
        for l in &mut self.layers {
            l.remap(old_w, old_h, new_w, new_h, ox, oz);
        }
        self.undos.clear();
        self.redos.clear();
        self.trim();
        self.bump();
    }

    pub fn crop_all(&mut self, old_w: u32, old_h: u32, rect: Rect) {
        for l in &mut self.layers {
            l.remap(
                old_w,
                old_h,
                rect.width(),
                rect.height(),
                -(rect.x0 as i32),
                -(rect.z0 as i32),
            );
        }
        self.undos.clear();
        self.redos.clear();
        self.bump();
    }

    fn trim(&mut self) {
        let mut i = 0;
        while i < self.layers.len() {
            if self.layers[i].is_empty() {
                self.layers.remove(i);
                if i < self.visible.len() {
                    self.visible.remove(i);
                }
                if i < self.opacity.len() {
                    self.opacity.remove(i);
                }
            } else {
                i += 1;
            }
        }
        self.active = self.active.min(self.layers.len().saturating_sub(1));
    }

    pub fn prune_empty(&mut self) {
        self.trim();
        self.undos.clear();
        self.redos.clear();
        self.bump();
    }

    pub fn clear_history(&mut self) {
        self.undos.clear();
        self.redos.clear();
    }

    pub fn clear(&mut self) -> usize {
        let n = self.layers.len();
        self.layers.clear();
        self.visible.clear();
        self.opacity.clear();
        self.active = 0;
        self.undos.clear();
        self.redos.clear();
        self.bump();
        n
    }

    pub fn composite_up_to(&self, base: &WorldMap, last: usize) -> Composite {
        let mut sub = LayerStack {
            layers: self
                .layers
                .iter()
                .take(last.saturating_add(1))
                .cloned()
                .collect(),
            active: 0,
            visible: self.visible.clone(),
            opacity: self.opacity.clone(),
            revision: self.revision,
            next_id: self.next_id,
            undos: Vec::new(),
            redos: Vec::new(),
        };
        sub.repair_parallel();
        sub.composite(base)
    }

    pub(crate) fn repair_parallel(&mut self) {
        let n = self.layers.len();
        self.visible.resize(n, true);
        self.visible.truncate(n);
        self.opacity.resize(n, 1.0);
        self.opacity.truncate(n);
        for o in &mut self.opacity {
            if !o.is_finite() {
                *o = 1.0;
            }
            *o = o.clamp(0.0, 1.0);
        }
        if n > 0 {
            self.active = self.active.min(n - 1);
        } else {
            self.active = 0;
        }
    }

    pub fn painted_blocks(&self) -> usize {
        self.layers.iter().map(|l| l.touched()).sum()
    }

    pub fn composite_column(&self, base: &WorldMap, out: &mut WorldMap, x: u32, z: u32) {
        let (wu, hu) = (base.width as usize, base.height as usize);
        if x >= base.width
            || z >= base.height
            || out.width != base.width
            || out.height != base.height
        {
            return;
        }
        let k = z as usize * wu + x as usize;
        let n = wu * hu;
        if k >= n || k >= out.heights.len() {
            return;
        }
        let min_y = base.min_y() as f32;
        let max_y = base.max_y() as f32;
        let max_m = base.terrain.len().saturating_sub(1).min(9) as u8;
        let max_b = base.biomes.len().saturating_sub(1) as u8;
        let (mut h, mut water, mut mat, mut biome) =
            (base.heights[k], base.water[k], base.mat[k], base.biome[k]);
        let mut water_painted = false;
        for (i, l) in self.layers.iter().enumerate() {
            if !self.is_visible(i) || l.is_empty() {
                continue;
            }
            let op = self.opacity(i);
            if op <= 0.0 {
                continue;
            }
            let ku = k as u32;
            if let Some(&d) = l.heights.get(&ku) {
                let dd = d * op;
                if dd != 0.0 {
                    h = (h + dd).clamp(min_y, max_y);
                    if water > h {
                        water = h;
                    }
                }
            }
            if let Some(&m) = l.materials.get(&ku) {
                mat = m.min(max_m);
            }
            if let Some(&b) = l.biomes.get(&ku) {
                biome = b.min(max_b);
            }
            if let Some(&wl) = l.water.get(&ku) {
                water = wl.clamp(min_y - 1.0, max_y);
                water_painted = true;
            }
        }
        let _ = water_painted;
        out.heights[k] = h;
        out.water[k] = water;
        out.mat[k] = mat;
        out.biome[k] = biome;
    }
}
