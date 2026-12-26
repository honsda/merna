//! The canonical scene pipeline: a versioned list of steps that is the single source of truth for
//! every frontend. The Rhai API builds one of these, `merna script show` prints it as TOML and the
//! WorldPainter emitter walks the same list, so all three always agree.

use crate::scene::{clamp_u8, Scene};
use merna_core::feature::{FeatureDef, FeatureKind, FeatureUse};
use merna_core::job::{export, ExportOptions, ExportReport};
use merna_core::meta::TextureDef;
use merna_core::verify::{verify, VerifyOptions, VerifyReport};
use merna_core::{write_datapack_with, DatapackOptions, DatapackReport, Palette};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Version of the step vocabulary. Bump when a step changes meaning; unknown versions are refused.
pub const PIPELINE_VERSION: u32 = 1;

/// A half-open block rectangle `[x0, z0, x1, z1)`. Written as `"x0,z0,x1,z1"` so the canonical
/// pipeline stays one line per field and stays hand-editable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rect {
    pub x0: i32,
    pub z0: i32,
    pub x1: i32,
    pub z1: i32,
}

impl Serialize for Rect {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&format!("{},{},{},{}", self.x0, self.z0, self.x1, self.z1))
    }
}

impl<'de> Deserialize<'de> for Rect {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Rect, D::Error> {
        let text = String::deserialize(d)?;
        let n: Result<Vec<i32>, _> = text.split(',').map(|p| p.trim().parse::<i32>()).collect();
        let n = n.map_err(serde::de::Error::custom)?;
        if n.len() != 4 {
            return Err(serde::de::Error::custom(format!(
                "rect {text:?}: expected \"x0,z0,x1,z1\""
            )));
        }
        Rect::try_from([n[0], n[1], n[2], n[3]]).map_err(serde::de::Error::custom)
    }
}

impl Rect {
    pub fn new(x0: i32, z0: i32, x1: i32, z1: i32) -> Rect {
        Rect { x0, z0, x1, z1 }
    }

    /// The whole scene.
    pub fn full(width: u32, height: u32) -> Rect {
        Rect::new(0, 0, width as i32, height as i32)
    }

    /// Clip to the scene and return the clamped bounds (empty when the two do not overlap).
    pub fn clip(&self, width: u32, height: u32) -> (i32, i32, i32, i32) {
        (
            self.x0.max(0).min(width as i32),
            self.z0.max(0).min(height as i32),
            self.x1.max(0).min(width as i32),
            self.z1.max(0).min(height as i32),
        )
    }

    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.z1 <= self.z0
    }
}

impl TryFrom<[i32; 4]> for Rect {
    type Error = String;

    fn try_from(v: [i32; 4]) -> Result<Rect, String> {
        if v[2] <= v[0] || v[3] <= v[1] {
            return Err(format!(
                "rect [{}, {}, {}, {}]: x1/z1 must be greater than x0/z0",
                v[0], v[1], v[2], v[3]
            ));
        }
        Ok(Rect::new(v[0], v[1], v[2], v[3]))
    }
}

impl From<Rect> for [i32; 4] {
    fn from(r: Rect) -> [i32; 4] {
        [r.x0, r.z0, r.x1, r.z1]
    }
}

impl std::fmt::Display for Rect {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{},{},{},{}", self.x0, self.z0, self.x1, self.z1)
    }
}

/// One entry of the pipeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Step {
    /// Set an absolute world height across a rectangle.
    HeightSet { rect: Rect, height: i32 },
    /// Raise (positive) or lower (negative) the terrain by `delta` blocks.
    HeightAdd { rect: Rect, delta: i32 },
    /// Add fractal value noise, in blocks, seeded so the result is reproducible.
    Noise {
        rect: Rect,
        #[serde(default)]
        seed: u64,
        /// Peak deviation in blocks.
        amplitude: i32,
        /// Base wavelength in blocks.
        scale: f64,
        #[serde(default = "default_octaves")]
        octaves: u32,
    },
    /// Paint a material over a rectangle.
    Terrain { rect: Rect, material: String },
    /// Set the water level (`null` drains the rectangle).
    Water { rect: Rect, level: Option<i32> },
    /// Paint a biome over a rectangle.
    Biome { rect: Rect, biome: String },
    /// WorldPainter-style filter: pick columns by height and material, then change them.
    Filter {
        #[serde(default)]
        above: Option<i32>,
        #[serde(default)]
        below: Option<i32>,
        #[serde(default)]
        only_on: Option<String>,
        #[serde(default)]
        set_terrain: Option<String>,
        #[serde(default)]
        add_height: Option<i32>,
    },
    /// Paint the tree layer (`kind` is a `trees.png` code). `spacing` is the cell size in blocks
    /// (1 = every column) and `density` the share of cells that get a tree.
    Tree {
        rect: Rect,
        kind: u8,
        #[serde(
            default = "tree_spacing_default",
            skip_serializing_if = "tree_spacing_is_default"
        )]
        spacing: u8,
        #[serde(
            default = "tree_density_default",
            skip_serializing_if = "tree_density_is_default"
        )]
        density: u8,
    },
    /// Place a schematic from `meta.schematics` (bottom-centre at `x, z`).
    Stamp {
        key: String,
        x: i32,
        z: i32,
        #[serde(default)]
        offset: i32,
    },
    /// A line in the run report. Useful when a script loops over a data table.
    Note { message: String },
    /// Add or replace a reusable feature in the scene's feature catalog.
    Feature { def: FeatureDef },
    /// Attach a catalog feature to one biome, with optional overrides.
    UseFeature {
        biome: String,
        feature: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        density: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        spacing: Option<u8>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        weight: Option<u16>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        offset: Option<i32>,
    },
    /// Declare a custom block texture (`custom:<name>` in feature blocks). A solid 16x16 PNG is
    /// generated from `color` when no `file` is given; `file` points at an existing PNG.
    Texture {
        name: String,
        #[serde(default = "texture_base_default")]
        base: String,
        #[serde(default = "texture_color_default")]
        color: [u8; 3],
        #[serde(default, skip_serializing_if = "Option::is_none")]
        file: Option<PathBuf>,
    },
    /// Write the maps and `meta.json` into a folder.
    Save { dir: PathBuf },
    /// Write a Minecraft Java 1.18.2 worldgen datapack (plus `resourcepack/` for custom blocks)
    /// from the saved scene.
    Datapack { dir: PathBuf },
    /// Export the saved scene into a Minecraft world (optionally verifying it).
    Export {
        out: PathBuf,
        #[serde(default)]
        mc_version: Option<String>,
        #[serde(default)]
        seed: Option<i64>,
        #[serde(default)]
        verify: bool,
    },
}

fn default_octaves() -> u32 {
    1
}

fn tree_spacing_default() -> u8 {
    1
}

fn tree_spacing_is_default(v: &u8) -> bool {
    *v <= 1
}

fn tree_density_default() -> u8 {
    100
}

fn tree_density_is_default(v: &u8) -> bool {
    *v >= 100
}

fn texture_base_default() -> String {
    "minecraft:stone".into()
}

fn texture_color_default() -> [u8; 3] {
    [128, 128, 128]
}

/// Where the scene comes from before the first step runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SceneSource {
    /// A fresh flat scene.
    New {
        id: String,
        #[serde(default)]
        title: String,
        width: u32,
        height: u32,
        #[serde(default = "default_hoff")]
        hoff: i32,
        #[serde(default = "default_base")]
        base: i32,
    },
    /// An existing scene folder.
    Open { dir: PathBuf },
}

fn default_hoff() -> i32 {
    64
}

fn default_base() -> i32 {
    64
}

/// A complete script: where the rasters come from plus the steps to apply.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pipeline {
    pub version: u32,
    pub scene: SceneSource,
    #[serde(default, rename = "step")]
    pub steps: Vec<Step>,
}

/// What a run did.
#[derive(Debug, Default)]
pub struct Report {
    /// One human-readable line per step.
    pub lines: Vec<String>,
    pub saved: Vec<PathBuf>,
    pub export: Option<ExportReport>,
    pub verify: Option<VerifyReport>,
    pub datapack: Option<DatapackReport>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Apply everything, including `save` and `export`.
    Run,
    /// Apply the raster steps only; `save` and `export` are recorded but not performed.
    Simulate,
}

impl Pipeline {
    pub fn new(scene: SceneSource) -> Pipeline {
        Pipeline {
            version: PIPELINE_VERSION,
            scene,
            steps: Vec::new(),
        }
    }

    pub fn push(&mut self, step: Step) -> &mut Pipeline {
        self.steps.push(step);
        self
    }

    /// Canonical TOML form (what `merna script show` prints).
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_else(|e| format!("# cannot render pipeline: {e}\n"))
    }

    pub fn from_toml(text: &str) -> Result<Pipeline, String> {
        let p: Pipeline = toml::from_str(text).map_err(|e| format!("pipeline: {e}"))?;
        if p.version != PIPELINE_VERSION {
            return Err(format!(
                "pipeline: version {} is not supported (this build speaks {PIPELINE_VERSION})",
                p.version
            ));
        }
        Ok(p)
    }

    /// Apply the raster steps and keep the result in memory (no `save`, no `export`).
    pub fn simulate(&self, base: &Path) -> Result<Scene, String> {
        self.execute(base, Mode::Simulate).map(|(scene, _)| scene)
    }

    /// Apply every step, including `save` and `export`.
    pub fn run(&self, base: &Path) -> Result<(Scene, Report), String> {
        self.execute(base, Mode::Run)
    }

    fn execute(&self, base: &Path, mode: Mode) -> Result<(Scene, Report), String> {
        let mut scene = match &self.scene {
            SceneSource::New {
                id,
                title,
                width,
                height,
                hoff,
                base,
            } => Scene::new(id, title, *width, *height, *hoff, *base)?,
            SceneSource::Open { dir } => Scene::load(&resolve(base, dir))?,
        };
        let mut report = Report::default();
        for step in &self.steps {
            self.apply(step, &mut scene, base, mode, &mut report)?;
        }
        Ok((scene, report))
    }

    fn apply(
        &self,
        step: &Step,
        scene: &mut Scene,
        base: &Path,
        mode: Mode,
        report: &mut Report,
    ) -> Result<(), String> {
        let (w, h) = (scene.meta.width, scene.meta.height);
        match step {
            Step::HeightSet { rect, height } => {
                let (x0, z0, x1, z1) = rect.clip(w, h);
                let stored = clamp_u8(height.saturating_add(scene.meta.hoff));
                for z in z0..z1 {
                    for x in x0..x1 {
                        let i = scene.index(x, z);
                        scene.height[i] = stored;
                    }
                }
                report.lines.push(format!(
                    "height_set [{},{}..{},{}] -> y {}",
                    x0, z0, x1, z1, height
                ));
            }
            Step::HeightAdd { rect, delta } => {
                let (x0, z0, x1, z1) = rect.clip(w, h);
                for z in z0..z1 {
                    for x in x0..x1 {
                        let i = scene.index(x, z);
                        scene.height[i] = clamp_u8(scene.height[i] as i32 + delta);
                    }
                }
                report.lines.push(format!(
                    "height_add [{},{}..{},{}] {:+}",
                    x0, z0, x1, z1, delta
                ));
            }
            Step::Noise {
                rect,
                seed,
                amplitude,
                scale,
                octaves,
            } => {
                if *scale <= 0.0 {
                    return Err("noise: scale must be positive".into());
                }
                if *amplitude < 0 {
                    return Err("noise: amplitude must not be negative".into());
                }
                let (x0, z0, x1, z1) = rect.clip(w, h);
                let mut peak = 0i32;
                for z in z0..z1 {
                    for x in x0..x1 {
                        let v = fractal(x as f64, z as f64, *seed, *scale, *octaves);
                        let delta = (v * *amplitude as f64).round() as i32;
                        peak = peak.max(delta.abs());
                        let i = scene.index(x, z);
                        scene.height[i] = clamp_u8(scene.height[i] as i32 + delta);
                    }
                }
                report.lines.push(format!(
                    "noise [{},{}..{},{}] seed {} amplitude {} scale {} (peak {:+})",
                    x0, z0, x1, z1, seed, amplitude, scale, peak
                ));
            }
            Step::Terrain { rect, material } => {
                let mat = scene.material_index(material)?;
                let (x0, z0, x1, z1) = rect.clip(w, h);
                for z in z0..z1 {
                    for x in x0..x1 {
                        let i = scene.index(x, z);
                        scene.materials[i] = mat;
                    }
                }
                report.lines.push(format!(
                    "terrain [{},{}..{},{}] {}",
                    x0, z0, x1, z1, material
                ));
            }
            Step::Water { rect, level } => {
                let stored = match level {
                    Some(l) => clamp_u8(l.saturating_add(scene.meta.hoff)).max(1),
                    None => 0,
                };
                let (x0, z0, x1, z1) = rect.clip(w, h);
                for z in z0..z1 {
                    for x in x0..x1 {
                        let i = scene.index(x, z);
                        scene.water[i] = stored;
                    }
                }
                report.lines.push(match level {
                    Some(l) => format!("water [{},{}..{},{}] level {l}", x0, z0, x1, z1),
                    None => format!("water [{},{}..{},{}] drained", x0, z0, x1, z1),
                });
            }
            Step::Biome { rect, biome } => {
                let idx = scene.biome_index(biome)?;
                let (x0, z0, x1, z1) = rect.clip(w, h);
                for z in z0..z1 {
                    for x in x0..x1 {
                        let i = scene.index(x, z);
                        scene.biomes[i] = idx;
                    }
                }
                report
                    .lines
                    .push(format!("biome [{},{}..{},{}] {}", x0, z0, x1, z1, biome));
            }
            Step::Filter {
                above,
                below,
                only_on,
                set_terrain,
                add_height,
            } => {
                if set_terrain.is_none() && add_height.is_none() {
                    return Err("filter: nothing to do (set set_terrain or add_height)".into());
                }
                let only = match only_on {
                    Some(name) => Some(scene.material_index(name)?),
                    None => None,
                };
                let to = match set_terrain {
                    Some(name) => Some(scene.material_index(name)?),
                    None => None,
                };
                let mut changed = 0usize;
                for z in 0..h as i32 {
                    for x in 0..w as i32 {
                        let i = scene.index(x, z);
                        let y = scene.height[i] as i32 - scene.meta.hoff;
                        if let Some(a) = above {
                            if y < *a {
                                continue;
                            }
                        }
                        if let Some(b) = below {
                            if y > *b {
                                continue;
                            }
                        }
                        if let Some(m) = only {
                            if scene.materials[i] != m {
                                continue;
                            }
                        }
                        if let Some(t) = to {
                            scene.materials[i] = t;
                        }
                        if let Some(d) = add_height {
                            scene.height[i] = clamp_u8(scene.height[i] as i32 + d);
                        }
                        changed += 1;
                    }
                }
                report.lines.push(format!(
                    "filter above {:?} below {:?} only_on {:?} -> {:?}{} ({} columns)",
                    above,
                    below,
                    only_on,
                    set_terrain,
                    add_height.map(|d| format!(" {d:+}")).unwrap_or_default(),
                    changed
                ));
            }
            Step::Tree {
                rect,
                kind,
                spacing,
                density,
            } => {
                let (x0, z0, x1, z1) = rect.clip(w, h);
                if x0 < x1 && z0 < z1 {
                    let wu = w as usize;
                    merna_core::tree::scatter(
                        (x0, z0, x1 - 1, z1 - 1),
                        *spacing,
                        *density,
                        |_, _| Some(1.0),
                        |x, z| scene.trees[z as usize * wu + x as usize] = *kind,
                    );
                }
                let mut line = format!("tree [{},{}..{},{}] kind {}", x0, z0, x1, z1, kind);
                if *spacing > 1 {
                    line += &format!(" spacing {spacing}");
                }
                if *density < 100 {
                    line += &format!(" density {density}%");
                }
                report.lines.push(line);
            }
            Step::Stamp { key, x, z, offset } => {
                if !scene.in_bounds(*x, *z) {
                    return Err(format!("stamp {key:?}: ({x}, {z}) is outside the scene"));
                }
                let known = scene
                    .meta
                    .schematics
                    .iter()
                    .any(|s| s.label() == *key || s.key == *key);
                if !known {
                    let names: Vec<String> =
                        scene.meta.schematics.iter().map(|s| s.label()).collect();
                    return Err(format!(
                        "stamp {key:?}: not in meta.schematics ({})",
                        if names.is_empty() {
                            "none defined".to_string()
                        } else {
                            names.join(", ")
                        }
                    ));
                }
                scene.meta.structures.push(merna_core::meta::StructureDef {
                    key: key.clone(),
                    x: *x,
                    z: *z,
                    offset: *offset,
                });
                report
                    .lines
                    .push(format!("stamp {key} at ({x}, {z}) {offset:+}"));
            }
            Step::Note { message } => {
                report.lines.push(format!("note: {message}"));
            }
            Step::Feature { def } => {
                let id = def.id.trim();
                if id.is_empty() {
                    return Err("feature: id must not be empty".into());
                }
                match def.kind {
                    FeatureKind::Patch if def.blocks.is_empty() => {
                        return Err(format!("feature {id:?}: a patch needs at least one block"));
                    }
                    FeatureKind::Model if def.models.is_empty() => {
                        return Err(format!(
                            "feature {id:?}: a model feature needs at least one model"
                        ));
                    }
                    FeatureKind::Tree
                        if !matches!(
                            def.tree.trim().to_ascii_lowercase().as_str(),
                            "oak" | "birch" | "spruce" | "mixed"
                        ) =>
                    {
                        return Err(format!(
                            "feature {id:?}: tree {:?} is not one of oak, birch, spruce, mixed",
                            def.tree
                        ));
                    }
                    _ => {}
                }
                match scene.meta.features.iter_mut().find(|d| d.id == id) {
                    Some(slot) => *slot = def.clone(),
                    None => scene.meta.features.push(def.clone()),
                }
                report
                    .lines
                    .push(format!("feature {id} ({:?}) in the catalog", def.kind));
            }
            Step::UseFeature {
                biome,
                feature,
                density,
                spacing,
                weight,
                offset,
            } => {
                let bi = scene.biome_index(biome)? as usize;
                let known = scene
                    .meta
                    .features
                    .iter()
                    .any(|d| d.id == *feature || d.label() == *feature);
                if !known {
                    let names = scene
                        .meta
                        .features
                        .iter()
                        .map(|d| d.id.clone())
                        .collect::<Vec<_>>()
                        .join(", ");
                    return Err(format!(
                        "use_feature: {feature:?} is not in the catalog (known: {names}); add it with a `feature` step first"
                    ));
                }
                let style = scene.meta.biomes[bi]
                    .style
                    .get_or_insert_with(Default::default);
                style.features.push(FeatureUse {
                    feature: feature.clone(),
                    density: density.map(|d| d.min(100)),
                    spacing: spacing.map(|s| s.max(1)),
                    weight: *weight,
                    offset: *offset,
                });
                let name = scene.meta.biomes[bi].name.clone();
                report
                    .lines
                    .push(format!("use_feature {feature} in {} ({name})", biome));
            }
            Step::Texture {
                name,
                base,
                color,
                file,
            } => {
                let name = name.trim();
                if name.is_empty() {
                    return Err("texture: name must not be empty".into());
                }
                let def = TextureDef {
                    name: name.to_string(),
                    file: file
                        .as_ref()
                        .map(|p| p.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                    color: *color,
                    base: base.trim().to_string(),
                };
                match scene
                    .meta
                    .textures
                    .iter_mut()
                    .find(|t| t.name.eq_ignore_ascii_case(name))
                {
                    Some(slot) => *slot = def,
                    None => scene.meta.textures.push(def),
                }
                // `custom:<name>` must resolve for later terrain/feature checks.
                scene.palette = Palette::from_meta(&scene.meta)?;
                report.lines.push(format!(
                    "texture custom:{name} (base {})",
                    if base.trim().is_empty() {
                        "minecraft:stone"
                    } else {
                        base.trim()
                    }
                ));
            }
            Step::Save { dir } => {
                let dir = resolve(base, dir);
                if mode == Mode::Run {
                    scene.save(&dir)?;
                } else {
                    // Simulating still has to answer "where would this live?", because `export`
                    // needs a folder to read the maps back from.
                    scene.dir = Some(dir.clone());
                }
                report.lines.push(format!("save -> {}", dir.display()));
                report.saved.push(dir);
            }
            Step::Datapack { dir } => {
                let dir = resolve(base, dir);
                let maps = scene.dir.clone().ok_or_else(|| {
                    "datapack: the scene has not been saved yet (add a save step first)".to_string()
                })?;
                if mode == Mode::Simulate {
                    report
                        .lines
                        .push(format!("datapack -> {} (not run)", dir.display()));
                    return Ok(());
                }
                // The datapack sampler reads the maps folder for fidelity and custom textures.
                scene.save(&maps)?;
                let opts = DatapackOptions {
                    scene_dir: Some(maps.as_path()),
                    pixels: None,
                    fidelity: None,
                };
                let rep = write_datapack_with(&dir, &scene.meta, &opts)
                    .map_err(|e| format!("datapack: {e}"))?;
                let mut line = format!(
                    "datapack -> {} ({} biomes, {} features, {} dimensions",
                    dir.display(),
                    rep.biomes,
                    rep.features,
                    rep.dimensions
                );
                if rep.fidelity_dimensions > 0 {
                    line.push_str(&format!(
                        ", {} with painted fidelity",
                        rep.fidelity_dimensions
                    ));
                }
                if rep.resource_pack > 0 {
                    line.push_str(&format!(
                        ", {} textures in resourcepack/",
                        rep.resource_pack
                    ));
                }
                line.push(')');
                if !rep.skipped.is_empty() {
                    line.push_str(&format!(", {} skipped", rep.skipped.len()));
                }
                report.lines.push(line);
                report.datapack = Some(rep);
            }
            Step::Export {
                out,
                mc_version,
                seed,
                verify: do_verify,
            } => {
                let out = resolve(base, out);
                let maps = scene.dir.clone().ok_or_else(|| {
                    "export: the scene has not been saved yet (add a save step first)".to_string()
                })?;
                if mode == Mode::Simulate {
                    report
                        .lines
                        .push(format!("export -> {} (not run)", out.display()));
                    return Ok(());
                }
                // The exporter reads the folder, so the world always matches what is on disk.
                scene.save(&maps)?;
                let mut opts = ExportOptions::new(&maps, &out);
                if let Some(v) = mc_version {
                    opts.mc_version = Some(v.clone());
                }
                if let Some(s) = seed {
                    opts.seed = Some(*s);
                }
                let rep = export(&opts, None, None).map_err(|e| format!("export: {e}"))?;
                report.lines.push(format!(
                    "export -> {} ({} regions, {} chunks, {:.1} MB)",
                    out.display(),
                    rep.regions_written,
                    rep.chunks,
                    rep.bytes_written as f64 / (1024.0 * 1024.0)
                ));
                if *do_verify {
                    let vr = verify(&VerifyOptions {
                        maps: maps.clone(),
                        world: out.clone(),
                        reference: None,
                        seed: None,
                    })
                    .map_err(|e| format!("verify: {e}"))?;
                    report.lines.push(format!(
                        "verify -> {} ({} blocks checked, {} mismatches)",
                        if vr.ok { "ok" } else { "FAILED" },
                        vr.blocks_checked,
                        vr.block_mismatches + vr.heightmap_mismatches
                    ));
                    report.verify = Some(vr);
                }
                report.export = Some(rep);
            }
        }
        Ok(())
    }
}

fn resolve(base: &Path, p: &Path) -> PathBuf {
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

// ---------------------------------------------------------------------------
// Deterministic value noise
// ---------------------------------------------------------------------------

fn hash01(x: i32, z: i32, seed: u64) -> f64 {
    let mut h = seed
        ^ (x as i64 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (z as i64 as u64).wrapping_mul(0xC2B2_AE3D_27D4_EB4F);
    h ^= h >> 33;
    h = h.wrapping_mul(0xFF51_AFD7_ED55_8CCD);
    h ^= h >> 33;
    h = h.wrapping_mul(0xC4CE_B9FE_1A85_EC53);
    h ^= h >> 33;
    // 53 bits of mantissa: an exact float, no transcendental functions, identical everywhere.
    (h >> 11) as f64 / (1u64 << 53) as f64
}

fn smooth(t: f64) -> f64 {
    t * t * (3.0 - 2.0 * t)
}

fn value_noise(x: f64, z: f64, seed: u64) -> f64 {
    let (x0, z0) = (x.floor(), z.floor());
    let (fx, fz) = (smooth(x - x0), smooth(z - z0));
    let (xi, zi) = (x0 as i32, z0 as i32);
    let a = hash01(xi, zi, seed);
    let b = hash01(xi + 1, zi, seed);
    let c = hash01(xi, zi + 1, seed);
    let d = hash01(xi + 1, zi + 1, seed);
    let ab = a + (b - a) * fx;
    let cd = c + (d - c) * fx;
    ab + (cd - ab) * fz
}

/// Signed fractal noise in `[-1, 1]`, one octave per doubling of detail.
pub fn fractal(x: f64, z: f64, seed: u64, scale: f64, octaves: u32) -> f64 {
    let mut sum = 0.0;
    let mut amp = 1.0;
    let mut norm = 0.0;
    let mut wavelength = scale.max(1.0);
    for o in 0..octaves.max(1) {
        let n = value_noise(
            x / wavelength,
            z / wavelength,
            seed.wrapping_add(o as u64 * 0x9E37_79B9),
        );
        sum += (n - 0.5) * 2.0 * amp;
        norm += amp;
        amp *= 0.5;
        wavelength *= 0.5;
    }
    sum / norm.max(f64::EPSILON)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects_write_compactly_and_roundtrip() {
        let s = Step::HeightAdd {
            rect: Rect::new(1, 2, 3, 4),
            delta: -2,
        };
        let text = toml::to_string(&s).unwrap();
        assert!(text.contains("rect = \"1,2,3,4\""), "{text}");
        let back: Step = toml::from_str(&text).unwrap();
        assert_eq!(back, s);
    }

    #[test]
    fn inverted_rects_are_rejected() {
        assert!(Rect::try_from([4, 0, 1, 4]).is_err());
    }

    #[test]
    fn noise_is_deterministic_and_signed() {
        let a = fractal(12.3, 45.6, 7, 32.0, 3);
        let b = fractal(12.3, 45.6, 7, 32.0, 3);
        assert_eq!(a, b);
        assert!((-1.0..=1.0).contains(&a));
        assert_ne!(fractal(0.0, 0.0, 1, 16.0, 1), fractal(0.0, 0.0, 2, 16.0, 1));
    }
}
