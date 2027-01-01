use crate::view3d::{Camera3d, RenderOpts};
use crate::world::{self, BiomeRow, SchematicEntry, WorldMap};
use eframe::egui;
use merna_core::feature::{self, FeatureDef, FeatureKind};
use merna_core::meta::{BiomeStyle, GroundMode};
use std::collections::HashMap;

pub const PLOT_SIZE: u32 = 64;
const WATER_LEVEL: f32 = 60.0;
const MAX_VOXELS: usize = 40_000;
const MAX_STRUCTURE_VOXELS: usize = 150_000;
const MAX_STRUCTURE_PAD: i32 = 512;
const LOOP_SECS: f32 = 1.5;

pub struct Plot {
    pub world: WorldMap,
    pub vox: HashMap<(i32, i32, i32), [f32; 3]>,
    pub top_tint: Vec<Option<[f32; 3]>>,
    pub center_y: f32,
}

pub struct BiomePreview {
    pub cam: Camera3d,
    pub seed: u64,
    pub looping: bool,
    timer: f32,
    signature: u64,
    plot: Option<Plot>,
}

impl Default for BiomePreview {
    fn default() -> Self {
        BiomePreview {
            cam: Camera3d {
                dist: 2.0,
                ..Camera3d::default()
            },
            seed: 0x6D65_726E_6121,
            looping: false,
            timer: 0.0,
            signature: 0,
            plot: None,
        }
    }
}

impl BiomePreview {
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        source: &WorldMap,
        style: &BiomeStyle,
        pack: Option<&crate::textures::TexturePack>,
        opts: RenderOpts,
        atlas: Option<egui::TextureId>,
    ) {
        ui.horizontal(|ui| {
            if ui
                .button("New seed")
                .on_hover_text("Generate another random arrangement")
                .clicked()
            {
                self.new_seed();
            }
            ui.checkbox(&mut self.looping, "Loop seeds")
                .on_hover_text("Change the seed every 1.5 seconds");
            ui.label(
                egui::RichText::new(format!("seed {:#x}", self.seed))
                    .small()
                    .color(crate::MUTED),
            );
            if ui.button("Reset view").clicked() {
                self.cam.reset();
                self.cam.dist = 2.0;
            }
        });

        if self.looping {
            let dt = ctx.input(|i| i.stable_dt).min(0.25);
            self.timer += dt;
            if self.timer >= LOOP_SECS {
                self.timer = 0.0;
                self.new_seed();
            }
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        } else {
            self.timer = 0.0;
        }

        let signature = signature(style, source, self.seed);
        if self.signature != signature || self.plot.is_none() {
            self.plot = Some(build_plot(style, source, self.seed));
            self.signature = signature;
        }
        let Some(plot) = self.plot.as_ref() else {
            return;
        };
        let hint = format!(
            "{} x {} blocks - drag to orbit, right-drag to pan, wheel zooms | seed {:#x}",
            PLOT_SIZE, PLOT_SIZE, self.seed
        );
        let map_hint = format!("{0} x {0} blocks - seed {1:#x}", PLOT_SIZE, self.seed);
        split_plot(
            ui,
            ctx,
            plot,
            &mut self.cam,
            pack,
            opts,
            atlas,
            "Generated biome preview",
            &hint,
            &map_hint,
            "biome_preview_2d",
        );
    }

    pub fn new_seed(&mut self) {
        self.seed = feature::mix64(self.seed) | 1;
        self.signature = 0;
    }
}

pub struct StructurePreview {
    pub cam: Camera3d,
    signature: u64,
    plot: Option<Plot>,
}

impl Default for StructurePreview {
    fn default() -> Self {
        StructurePreview {
            cam: Camera3d {
                dist: 2.0,
                ..Camera3d::default()
            },
            signature: 0,
            plot: None,
        }
    }
}

impl StructurePreview {
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        source: &WorldMap,
        entry: &SchematicEntry,
        pack: Option<&crate::textures::TexturePack>,
        opts: RenderOpts,
        atlas: Option<egui::TextureId>,
    ) {
        let signature = structure_signature(source, entry);
        if self.signature != signature || self.plot.is_none() {
            self.plot = Some(build_structure_plot(source, entry));
            self.signature = signature;
            self.cam.reset();
            self.cam.dist = 2.0;
        }
        let Some(plot) = self.plot.as_ref() else {
            return;
        };
        let label = entry.def.label();
        let hint = format!(
            "{} - {} x {} x {} blocks - drag to orbit, right-drag to pan, wheel zooms",
            label,
            entry.bp.size[0].max(0),
            entry.bp.size[1].max(0),
            entry.bp.size[2].max(0)
        );
        let map_hint = format!(
            "{0} x {0} x {1} blocks - top view",
            entry.bp.size[0].max(0),
            entry.bp.size[1].max(0)
        );
        split_plot(
            ui,
            ctx,
            plot,
            &mut self.cam,
            pack,
            opts,
            atlas,
            &format!("Structure preview: {label}"),
            &hint,
            &map_hint,
            "structure_preview_2d",
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn split_plot(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    plot: &Plot,
    cam: &mut Camera3d,
    pack: Option<&crate::textures::TexturePack>,
    opts: RenderOpts,
    atlas: Option<egui::TextureId>,
    title: &str,
    hint: &str,
    map_hint: &str,
    id: &'static str,
) {
    let total = ui.available_width();
    let default_w = (total * 0.5).clamp(150.0, (total - 160.0).max(150.0));
    let max_w = (total - 140.0).max(140.0);
    egui::SidePanel::left(id)
        .resizable(true)
        .default_width(default_w)
        .width_range(140.0..=max_w)
        .frame(egui::Frame::default().inner_margin(egui::Margin::ZERO))
        .show_inside(ui, |ui| {
            crate::view3d::ui_plot_2d(ui, plot, "Top-down map", map_hint);
        });
    let plot_h = ui.available_height();
    let plot_h = if plot_h.is_finite() && plot_h > 0.0 {
        plot_h.max(120.0)
    } else {
        230.0
    };
    crate::view3d::ui_plot(ui, ctx, plot, cam, pack, title, hint, plot_h, opts, atlas);
}

fn structure_signature(source: &WorldMap, entry: &SchematicEntry) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut add = |bytes: &[u8]| {
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    add(entry.def.key.as_bytes());
    for v in entry.bp.size {
        add(&v.to_le_bytes());
    }
    add(&(entry.bp.blocks.len() as u64).to_le_bytes());
    for t in &source.textures {
        add(t.def.name.as_bytes());
        add(&t.pixels);
    }
    for t in &source.terrain {
        add(t.as_bytes());
    }
    h
}

fn signature(style: &BiomeStyle, source: &WorldMap, seed: u64) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut add = |bytes: &[u8]| {
        for &b in bytes {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    if let Ok(json) = serde_json::to_string(style) {
        add(json.as_bytes());
    }
    add(&seed.to_le_bytes());
    for t in &source.textures {
        add(t.def.name.as_bytes());
        add(&t.pixels);
    }
    for s in &source.schematics {
        add(s.def.key.as_bytes());
    }
    for f in &source.features {
        add(f.id.as_bytes());
    }
    h
}

pub fn build_plot(style: &BiomeStyle, source: &WorldMap, seed: u64) -> Plot {
    let size = PLOT_SIZE;
    let n = (size * size) as usize;
    let mut w = WorldMap::new_flat("biome_preview", "Preview", size, size, 64, 0, 0);
    w.biomes = vec![BiomeRow {
        key: "preview".into(),
        id: 1,
        name: "Preview".into(),
        style: style.clone(),
    }];
    w.features = Vec::new();
    w.schematics = Vec::new();
    w.structures = Vec::new();
    w.textures = source.textures.clone();

    let mut heights = vec![0f32; n];
    let mut water = vec![WATER_LEVEL; n];
    let mut top_tint: Vec<Option<[f32; 3]>> = vec![None; n];
    let mut ground_idx: Vec<Option<usize>> = vec![None; n];
    let mut mat = vec![0u8; n];

    // Gently rolling terrain: two octaves of value noise, centered on Y 64.
    for z in 0..size as i32 {
        for x in 0..size as i32 {
            let i = (z as u32 * size + x as u32) as usize;
            let a = feature::value_noise(x, z, 14, seed);
            let b = feature::value_noise(x, z, 5, seed ^ 0x9E37_79B9);
            let h = (64.0 + (a - 0.5) * 10.0 + (b - 0.5) * 4.0).round();
            heights[i] = h;
            water[i] = WATER_LEVEL;
            if let Some(gi) = pick_ground(style, x, z, seed) {
                ground_idx[i] = Some(gi);
                let name = &style.ground.blocks[gi].name;
                let (color, m) = ground_color(source, name, h as i32);
                top_tint[i] = Some(color);
                mat[i] = m;
            }
        }
    }

    let mut vox: HashMap<(i32, i32, i32), [f32; 3]> = HashMap::new();
    let size_i = size as i32;
    let mut uses: Vec<(&merna_core::feature::FeatureUse, &FeatureDef)> = style
        .features
        .iter()
        .filter_map(|u| {
            source
                .features
                .iter()
                .find(|d| d.id == u.feature || d.label() == u.feature)
                .map(|d| (u, d))
        })
        .collect();
    // Lower priority stamps first; later ones win overlaps, matching the exporter.
    uses.sort_by_key(|(u, d)| u.weight.unwrap_or(d.weight));

    for (use_, def) in uses {
        let density = use_.density.unwrap_or(def.density).min(100);
        let spacing = use_.spacing.unwrap_or(def.spacing).max(1);
        let offset = use_.offset.unwrap_or(def.offset);
        let salt = feature_salt(def);
        let surface_ok = |i: usize| -> bool {
            ground_idx[i]
                .map(|gi| surface_ok(def, &style.ground.blocks[gi].name))
                .unwrap_or(true)
        };

        match def.kind {
            FeatureKind::Patch => {
                feature::each_candidate(
                    seed,
                    salt,
                    spacing,
                    0,
                    0,
                    size_i - 1,
                    size_i - 1,
                    |x, z, h| {
                        if !feature::accepted(h, density) {
                            return;
                        }
                        let i = (z as u32 * size + x as u32) as usize;
                        if !surface_ok(i) {
                            return;
                        }
                        let Some(b) = feature::pick_weighted(
                            &def.blocks,
                            |b| b.weight as u32,
                            feature::hash_bits(h, 2),
                        ) else {
                            return;
                        };
                        if b.weight == 0 || b.name.trim().is_empty() {
                            return;
                        }
                        let (color, _) = ground_color(source, &b.name, heights[i] as i32);
                        put(&mut vox, x, heights[i] as i32 + 1, z, color, size_i);
                    },
                );
            }
            FeatureKind::Tree => {
                feature::each_candidate(
                    seed,
                    salt,
                    spacing,
                    0,
                    0,
                    size_i - 1,
                    size_i - 1,
                    |x, z, h| {
                        if !feature::accepted(h, density) {
                            return;
                        }
                        let i = (z as u32 * size + x as u32) as usize;
                        if !surface_ok(i) {
                            return;
                        }
                        let (trunk, leaf) = tree_palette(def, feature::hash_bits(h, 7));
                        let th = if def.trunk > 0 {
                            def.trunk as i32
                        } else {
                            match def.tree.to_ascii_lowercase().as_str() {
                                "birch" => 5,
                                "spruce" => 6,
                                "jungle" => 5,
                                _ => 4,
                            }
                        };
                        let radius = if def.canopy > 0 { def.canopy as i32 } else { 2 };
                        let base = heights[i] as i32 + 1;
                        for dy in 0..th {
                            put(&mut vox, x, base + dy, z, trunk, size_i);
                        }
                        let top = base + th;
                        for dy in 0..3 {
                            let rad = if dy == 2 { (radius - 1).max(1) } else { radius };
                            for dx in -rad..=rad {
                                for dz in -rad..=rad {
                                    if dx.abs() + dz.abs() > rad + 1 {
                                        continue;
                                    }
                                    put(&mut vox, x + dx, top + dy - 1, z + dz, leaf, size_i);
                                }
                            }
                        }
                    },
                );
            }
            FeatureKind::Model => {
                feature::each_candidate(
                    seed,
                    salt,
                    spacing,
                    0,
                    0,
                    size_i - 1,
                    size_i - 1,
                    |x, z, h| {
                        if !feature::accepted(h, density) || vox.len() >= MAX_VOXELS {
                            return;
                        }
                        let i = (z as u32 * size + x as u32) as usize;
                        if !surface_ok(i) {
                            return;
                        }
                        let Some(choice) = feature::pick_weighted(
                            &def.models,
                            |m| m.weight as u32,
                            feature::hash_bits(h, 2),
                        ) else {
                            return;
                        };
                        let Some(entry) = source.schematics.iter().find(|s| {
                            s.def.key.eq_ignore_ascii_case(&choice.name)
                                || s.def.label().eq_ignore_ascii_case(&choice.name)
                        }) else {
                            return;
                        };
                        let base = heights[i] as i32 + 1 + offset;
                        merna_core::schem::place(&entry.bp, x, base, z, |bx, by, bz, local| {
                            if vox.len() >= MAX_VOXELS
                                || bx < 0
                                || bz < 0
                                || bx >= size_i
                                || bz >= size_i
                            {
                                return;
                            }
                            let name = entry
                                .bp
                                .palette
                                .get(local as usize)
                                .map(|d| d.name.as_str())
                                .unwrap_or("");
                            let color = ground_color(source, name, by).0;
                            vox.entry((bx, by, bz)).or_insert(color);
                        });
                    },
                );
            }
        }
    }

    let center_y = heights.iter().copied().sum::<f32>() / n.max(1) as f32;
    w.heights = heights;
    w.water = water;
    w.mat = mat;
    w.biome = vec![0u8; n];
    w.tree = vec![0u8; n];

    Plot {
        world: w,
        vox,
        top_tint,
        center_y,
    }
}

pub fn build_structure_plot(source: &WorldMap, entry: &SchematicEntry) -> Plot {
    let sx = entry.bp.size[0].max(1);
    let sy = entry.bp.size[1].max(1);
    let sz = entry.bp.size[2].max(1);
    let pad = (sx.max(sz).saturating_add(24)).clamp(48, MAX_STRUCTURE_PAD) as u32;
    let n = (pad * pad) as usize;
    let ground_y = 64;

    let mut w = WorldMap::new_flat("structure_preview", "Preview", pad, pad, ground_y, 0, 0);
    w.biomes = vec![BiomeRow {
        key: "preview".into(),
        id: 1,
        name: "Preview".into(),
        style: BiomeStyle::for_key("plains"),
    }];
    w.features = Vec::new();
    w.schematics = Vec::new();
    w.structures = Vec::new();
    w.textures = source.textures.clone();

    // A neutral grass pad: `new_flat` already set heights = 64 and water = 63 (dry).
    let pad_color = ground_color(source, "grass_block", ground_y).0;
    let top_tint = vec![Some(pad_color); n];

    let mut vox: HashMap<(i32, i32, i32), [f32; 3]> = HashMap::new();
    // `schem::place` takes the bottom-centre, so pass the pad centre directly.
    let cx = pad as i32 / 2;
    let cz = pad as i32 / 2;
    let base = ground_y + 1;
    merna_core::schem::place(&entry.bp, cx, base, cz, |bx, by, bz, local| {
        if vox.len() >= MAX_STRUCTURE_VOXELS {
            return;
        }
        let name = entry
            .bp
            .palette
            .get(local as usize)
            .map(|d| d.name.as_str())
            .unwrap_or("");
        let color = ground_color(source, name, by).0;
        vox.entry((bx, by, bz)).or_insert(color);
    });

    Plot {
        world: w,
        vox,
        top_tint,
        center_y: base as f32 + sy as f32 * 0.5,
    }
}

fn put(
    vox: &mut HashMap<(i32, i32, i32), [f32; 3]>,
    x: i32,
    y: i32,
    z: i32,
    color: [f32; 3],
    size: i32,
) {
    if vox.len() >= MAX_VOXELS || x < 0 || z < 0 || x >= size || z >= size || y < 0 || y > 255 {
        return;
    }
    vox.entry((x, y, z)).or_insert(color);
}

fn pick_ground(style: &BiomeStyle, x: i32, z: i32, seed: u64) -> Option<usize> {
    let blocks = &style.ground.blocks;
    let total: u32 = blocks.iter().map(|b| b.weight as u32).sum();
    if total == 0 {
        return None;
    }
    let roll = match style.ground.mode {
        GroundMode::Smooth => {
            let noise =
                feature::value_noise(x, z, style.ground.scale.max(1) as i32, seed ^ 0x51ED_2701);
            ((noise * total as f32) as u32).min(total - 1)
        }
        GroundMode::Rough => {
            (feature::cell_hash(seed ^ 0x7F4A_7C15, 3, x, z) % total as u64) as u32
        }
    };
    let mut roll = roll;
    for (i, b) in blocks.iter().enumerate() {
        let w = b.weight as u32;
        if roll < w {
            return Some(i);
        }
        roll = roll.saturating_sub(w);
    }
    None
}

fn ground_color(source: &WorldMap, name: &str, y: i32) -> ([f32; 3], u8) {
    if let Some(c) = source.custom_color(name) {
        return (c, 0);
    }
    let bare = name
        .trim()
        .trim_start_matches("minecraft:")
        .to_ascii_uppercase();
    if let Some(i) = source
        .terrain
        .iter()
        .position(|t| t.eq_ignore_ascii_case(&bare))
    {
        let m = i.min(255) as u8;
        return (world::material_color(m, y), m);
    }
    (world::block_color(name), 0)
}

fn surface_ok(def: &FeatureDef, ground: &str) -> bool {
    let n = ground.trim().to_ascii_lowercase();
    let profile = if n.contains("grass") || n.contains("podzol") {
        "grass"
    } else if n.contains("sand") || n.contains("desert") {
        "sand"
    } else if n.contains("snow") {
        "snow"
    } else if n.contains("gravel") {
        "gravel"
    } else if n.contains("mud") {
        "mud"
    } else if n.contains("mesa") {
        "mesa"
    } else if n.contains("stone") {
        "bare"
    } else {
        ""
    };
    let bare = n.contains("stone") || n.contains("gravel") || n.contains("desert");
    let mesa = n.contains("mesa");
    feature::surface_matches(&def.surfaces, ground, profile, bare, mesa)
}

fn tree_palette(def: &FeatureDef, roll: u64) -> ([f32; 3], [f32; 3]) {
    let kind = match def.tree.to_ascii_lowercase().as_str() {
        "birch" => "birch",
        "spruce" => "spruce",
        "jungle" => "jungle",
        "mixed" => match roll % 3 {
            0 => "birch",
            1 => "spruce",
            _ => "oak",
        },
        _ => "oak",
    };
    match kind {
        "birch" => ([0.45, 0.35, 0.24], [0.66, 0.76, 0.44]),
        "spruce" => ([0.30, 0.22, 0.16], [0.17, 0.38, 0.26]),
        "jungle" => ([0.39, 0.29, 0.18], [0.22, 0.62, 0.18]),
        _ => ([0.45, 0.34, 0.22], [0.30, 0.55, 0.24]),
    }
}

fn feature_salt(def: &FeatureDef) -> u32 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in def.id.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let base = (feature::mix64(h) >> 32) as u32 | 1;
    if def.salt == 0 {
        base
    } else {
        base ^ def.salt
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::world::TextureEntry;

    fn world() -> WorldMap {
        WorldMap::new_flat("test", "", PLOT_SIZE, PLOT_SIZE, 64, 0, 0)
    }

    #[test]
    fn plot_is_deterministic_and_seed_sensitive() {
        let w = world();
        let style = BiomeStyle::for_key("plains");
        let a = build_plot(&style, &w, 123);
        let b = build_plot(&style, &w, 123);
        let c = build_plot(&style, &w, 124);
        assert_eq!(a.world.heights, b.world.heights);
        assert_eq!(a.vox.len(), b.vox.len());
        assert_ne!(
            a.world.heights, c.world.heights,
            "a different seed must move the terrain"
        );
    }

    #[test]
    fn patch_and_tree_features_show_up_as_voxels() {
        let mut w = world();
        let mut style = BiomeStyle::for_key("plains");
        style.features = vec![
            merna_core::feature::FeatureUse {
                feature: "grass".into(),
                density: Some(100),
                spacing: Some(1),
                weight: None,
                offset: None,
            },
            merna_core::feature::FeatureUse {
                feature: "trees".into(),
                density: Some(100),
                spacing: Some(6),
                weight: None,
                offset: None,
            },
        ];
        // Use the builtin catalog so ids resolve.
        w.features = merna_core::feature::builtin_features();
        let plot = build_plot(&style, &w, 9);
        assert!(!plot.vox.is_empty(), "patches/trees should produce voxels");
        assert!(plot.vox.len() < MAX_VOXELS);
    }

    #[test]
    fn custom_block_tint_uses_the_painted_colour() {
        let mut w = world();
        w.textures.push(TextureEntry::blank("glow", [255, 0, 0]));
        let mut style = BiomeStyle::for_key("plains");
        style.features = vec![merna_core::feature::FeatureUse {
            feature: "glow_patch".into(),
            density: Some(100),
            spacing: Some(1),
            weight: None,
            offset: None,
        }];
        w.features = vec![FeatureDef {
            id: "glow_patch".into(),
            kind: FeatureKind::Patch,
            density: 100,
            spacing: 1,
            blocks: vec![merna_core::feature::FeatureBlock {
                name: "custom:glow".into(),
                weight: 100,
            }],
            ..Default::default()
        }];
        let plot = build_plot(&style, &w, 4);
        let red = [1.0, 0.0, 0.0];
        assert!(
            plot.vox.values().any(|c| *c == red),
            "custom:glow should paint red voxels"
        );
    }
}
