//! The Rhai frontend: a script builds a [`Pipeline`] with a few builder methods and nothing else.
//!
//! Scripts never touch the filesystem, the clock or the network. Every call appends a step, the
//! whole pipeline runs once at the end, so a script is a declaration and can be printed, diffed or
//! translated before anything is written.

use crate::pipeline::{Pipeline, SceneSource, Step, PIPELINE_VERSION};
use merna_core::feature::{FeatureBlock, FeatureDef, FeatureKind, WaterRule};
use rhai::{Array, Dynamic, Engine, EvalAltResult, Map, Position, Scope};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// A script may loop over data tables, but never indefinitely.
const MAX_OPERATIONS: u64 = 20_000_000;
const MAX_CALL_LEVELS: usize = 32;

/// Handle handed to the script; mutations go through the mutex so Rhai can clone it freely.
pub type SceneHandle = Arc<Mutex<Pipeline>>;

/// The result of evaluating one script.
#[derive(Debug, Clone)]
pub struct Run {
    /// One pipeline per `scene_new` / `scene_open` call, in script order.
    pub pipelines: Vec<Pipeline>,
    /// Everything the script printed.
    pub prints: Vec<String>,
}

pub fn run_file(file: &Path) -> Result<Run, String> {
    let src = fs::read_to_string(file)
        .map_err(|e| format!("script: cannot read {}: {e}", file.display()))?;
    let base = file.parent().unwrap_or_else(|| Path::new("."));
    let base = absolute(base);
    run_source(&src, &base, &file.display().to_string())
}

/// Make a base directory absolute (against the current directory) so paths resolved while
/// building the pipeline stay put when the pipeline is later executed with the same base.
fn absolute(base: &Path) -> PathBuf {
    if base.is_absolute() {
        return base.to_path_buf();
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(base),
        Err(_) => base.to_path_buf(),
    }
}

pub fn run_source(src: &str, base: &Path, name: &str) -> Result<Run, String> {
    let mut engine = Engine::new();
    engine.set_max_operations(MAX_OPERATIONS);
    engine.set_max_call_levels(MAX_CALL_LEVELS);
    engine.set_max_string_size(1 << 20);
    engine.set_max_array_size(1 << 20);
    engine.set_max_map_size(1 << 16);

    let prints = Arc::new(Mutex::new(Vec::<String>::new()));
    let out = prints.clone();
    engine.on_print(move |s| out.lock().unwrap().push(s.to_string()));

    let created: Arc<Mutex<Vec<SceneHandle>>> = Arc::new(Mutex::new(Vec::new()));
    engine.register_type_with_name::<SceneHandle>("Scene");

    // --- pipelines ---------------------------------------------------------
    let made = created.clone();
    engine.register_fn(
        "scene_new",
        move |opts: Map| -> Result<SceneHandle, Box<EvalAltResult>> {
            let id = text(&opts, "id").unwrap_or_else(|| "scene".to_string());
            let title = text(&opts, "title").unwrap_or_default();
            let width = need_int(&opts, "width")?;
            let height = need_int(&opts, "height")?;
            if width <= 0 || height <= 0 {
                return Err(err("scene_new: width and height must be positive"));
            }
            let hoff = int(&opts, "hoff").unwrap_or(64) as i32;
            let base = int(&opts, "base").unwrap_or(64) as i32;
            let p = Pipeline::new(SceneSource::New {
                id,
                title,
                width: width as u32,
                height: height as u32,
                hoff,
                base,
            });
            Ok(share(&made, p))
        },
    );

    let made = created.clone();
    let base_dir = base.to_path_buf();
    engine.register_fn(
        "scene_open",
        move |dir: &str| -> Result<SceneHandle, Box<EvalAltResult>> {
            let p = Pipeline::new(SceneSource::Open {
                dir: resolve(&base_dir, dir),
            });
            Ok(share(&made, p))
        },
    );

    // --- raster steps ------------------------------------------------------
    engine.register_fn(
        "height_set",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let rect = rect_of(&opts)?;
            let height = need_int(&opts, "height")? as i32;
            push(&s, Step::HeightSet { rect, height })
        },
    );
    engine.register_fn(
        "height_add",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let rect = rect_of(&opts)?;
            let delta = need_int(&opts, "delta")? as i32;
            push(&s, Step::HeightAdd { rect, delta })
        },
    );
    engine.register_fn(
        "noise",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let rect = rect_of(&opts)?;
            let amplitude = need_int(&opts, "amplitude")? as i32;
            let scale = float(&opts, "scale").unwrap_or(32.0);
            let seed = int(&opts, "seed").unwrap_or(0) as u64;
            let octaves = int(&opts, "octaves").unwrap_or(1).max(1) as u32;
            push(
                &s,
                Step::Noise {
                    rect,
                    seed,
                    amplitude,
                    scale,
                    octaves,
                },
            )
        },
    );
    engine.register_fn(
        "terrain",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let rect = rect_of(&opts)?;
            let material = need_text(&opts, "material")?;
            push(&s, Step::Terrain { rect, material })
        },
    );
    engine.register_fn(
        "water",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let rect = rect_of(&opts)?;
            let level = int(&opts, "level").map(|v| v as i32);
            push(&s, Step::Water { rect, level })
        },
    );
    engine.register_fn(
        "biome",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let rect = rect_of(&opts)?;
            let biome = need_text(&opts, "biome")?;
            push(&s, Step::Biome { rect, biome })
        },
    );
    engine.register_fn(
        "filter",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            push(
                &s,
                Step::Filter {
                    above: int(&opts, "above").map(|v| v as i32),
                    below: int(&opts, "below").map(|v| v as i32),
                    only_on: text(&opts, "only_on"),
                    set_terrain: text(&opts, "set_terrain"),
                    add_height: int(&opts, "add_height").map(|v| v as i32),
                },
            )
        },
    );
    engine.register_fn(
        "tree",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let rect = rect_of(&opts)?;
            let kind = need_int(&opts, "kind")?.clamp(0, 255) as u8;
            let spacing = int(&opts, "spacing").unwrap_or(1).clamp(1, 64) as u8;
            let density = int(&opts, "density").unwrap_or(100).clamp(1, 100) as u8;
            push(
                &s,
                Step::Tree {
                    rect,
                    kind,
                    spacing,
                    density,
                },
            )
        },
    );
    engine.register_fn(
        "stamp",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let key = need_text(&opts, "key")?;
            let x = need_int(&opts, "x")? as i32;
            let z = need_int(&opts, "z")? as i32;
            let offset = int(&opts, "offset").unwrap_or(0) as i32;
            push(&s, Step::Stamp { key, x, z, offset })
        },
    );
    engine.register_fn(
        "log",
        |s: SceneHandle, message: &str| -> Result<(), Box<EvalAltResult>> {
            push(
                &s,
                Step::Note {
                    message: message.to_string(),
                },
            )
        },
    );

    // --- features ----------------------------------------------------------
    engine.register_fn(
        "feature",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            push(
                &s,
                Step::Feature {
                    def: feature_def_of(&opts)?,
                },
            )
        },
    );
    engine.register_fn(
        "use_feature",
        |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let biome = need_text(&opts, "biome")?;
            let feature = need_text(&opts, "feature")?;
            push(
                &s,
                Step::UseFeature {
                    biome,
                    feature,
                    density: int(&opts, "density").map(|v| v.clamp(0, 100) as u8),
                    spacing: int(&opts, "spacing").map(|v| v.clamp(1, 255) as u8),
                    weight: int(&opts, "weight").map(|v| v.clamp(0, 65535) as u16),
                    offset: int(&opts, "offset").map(|v| v as i32),
                },
            )
        },
    );

    // --- output steps ------------------------------------------------------
    let base_dir = base.to_path_buf();
    let dir_ref = base_dir.clone();
    engine.register_fn(
        "save",
        move |s: SceneHandle, dir: &str| -> Result<(), Box<EvalAltResult>> {
            push(
                &s,
                Step::Save {
                    dir: resolve(&dir_ref, dir),
                },
            )
        },
    );
    let dir_ref = base_dir.clone();
    engine.register_fn(
        "save",
        move |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let dir = need_text(&opts, "dir")?;
            push(
                &s,
                Step::Save {
                    dir: resolve(&dir_ref, &dir),
                },
            )
        },
    );
    let dir_ref = base_dir.clone();
    engine.register_fn(
        "texture",
        move |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let name = need_text(&opts, "name")?;
            let base = text(&opts, "base").unwrap_or_else(|| "minecraft:stone".into());
            let color = color_of(&opts, "color")?.unwrap_or([128, 128, 128]);
            let file = text(&opts, "file")
                .filter(|f| !f.trim().is_empty())
                .map(|f| resolve(&dir_ref, &f));
            push(
                &s,
                Step::Texture {
                    name,
                    base,
                    color,
                    file,
                },
            )
        },
    );
    let dir_ref = base_dir.clone();
    engine.register_fn(
        "datapack",
        move |s: SceneHandle, dir: &str| -> Result<(), Box<EvalAltResult>> {
            push(
                &s,
                Step::Datapack {
                    dir: resolve(&dir_ref, dir),
                },
            )
        },
    );
    let dir_ref = base_dir.clone();
    engine.register_fn(
        "datapack",
        move |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let dir = need_text(&opts, "dir")?;
            push(
                &s,
                Step::Datapack {
                    dir: resolve(&dir_ref, &dir),
                },
            )
        },
    );
    let dir_ref = base_dir.clone();
    engine.register_fn(
        // `export` is a reserved word in Rhai, so the method carries its full name.
        "export_world",
        move |s: SceneHandle, opts: Map| -> Result<(), Box<EvalAltResult>> {
            let out = need_text(&opts, "out")?;
            let mc_version = text(&opts, "mc_version").or_else(|| text(&opts, "mcv"));
            let seed = int(&opts, "seed");
            let verify = flag(&opts, "verify");
            push(
                &s,
                Step::Export {
                    out: resolve(&dir_ref, &out),
                    mc_version,
                    seed,
                    verify,
                },
            )
        },
    );

    let mut scope = Scope::new();
    let _ = engine
        .eval_with_scope::<Dynamic>(&mut scope, src)
        .map_err(|e| format!("{name}: {e}"))?;

    let handles = created.lock().unwrap().clone();
    let mut pipelines = Vec::with_capacity(handles.len());
    for h in handles {
        let p = h.lock().unwrap().clone();
        if p.version != PIPELINE_VERSION {
            return Err(format!(
                "script: unsupported pipeline version {}",
                p.version
            ));
        }
        pipelines.push(p);
    }
    if pipelines.is_empty() {
        return Err(format!(
            "{name}: the script never called scene_new or scene_open"
        ));
    }
    let prints = prints.lock().unwrap().clone();
    Ok(Run { pipelines, prints })
}

fn share(slot: &Arc<Mutex<Vec<SceneHandle>>>, p: Pipeline) -> SceneHandle {
    let h: SceneHandle = Arc::new(Mutex::new(p));
    slot.lock().unwrap().push(h.clone());
    h
}

fn push(s: &SceneHandle, step: Step) -> Result<(), Box<EvalAltResult>> {
    s.lock().unwrap().steps.push(step);
    Ok(())
}

fn resolve(base: &Path, p: &str) -> PathBuf {
    let p = Path::new(p);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        base.join(p)
    }
}

// ---------------------------------------------------------------------------
// Option helpers
// ---------------------------------------------------------------------------

fn err(msg: impl Into<String>) -> Box<EvalAltResult> {
    Box::new(EvalAltResult::ErrorRuntime(
        msg.into().into(),
        Position::NONE,
    ))
}

fn int(opts: &Map, key: &str) -> Option<i64> {
    opts.get(key).and_then(|d| d.clone().try_cast::<i64>())
}

fn float(opts: &Map, key: &str) -> Option<f64> {
    let d = opts.get(key)?;
    d.clone()
        .try_cast::<f64>()
        .or_else(|| d.clone().try_cast::<i64>().map(|v| v as f64))
}

fn text(opts: &Map, key: &str) -> Option<String> {
    opts.get(key)
        .and_then(|d| d.clone().try_cast::<rhai::ImmutableString>())
        .map(|s| s.to_string())
}

fn flag(opts: &Map, key: &str) -> bool {
    opts.get(key)
        .and_then(|d| d.clone().try_cast::<bool>())
        .unwrap_or(false)
}

fn need_int(opts: &Map, key: &str) -> Result<i64, Box<EvalAltResult>> {
    int(opts, key).ok_or_else(|| err(format!("missing integer option {key:?}")))
}

fn need_text(opts: &Map, key: &str) -> Result<String, Box<EvalAltResult>> {
    text(opts, key).ok_or_else(|| err(format!("missing string option {key:?}")))
}

/// An array of strings (`surfaces`).
fn string_array(opts: &Map, key: &str) -> Result<Vec<String>, Box<EvalAltResult>> {
    let Some(d) = opts.get(key) else {
        return Ok(Vec::new());
    };
    let arr = d
        .clone()
        .try_cast::<Array>()
        .ok_or_else(|| err(format!("{key:?} must be an array of strings")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item
            .try_cast::<rhai::ImmutableString>()
            .ok_or_else(|| err(format!("{key:?} entries must be strings")))?;
        out.push(s.to_string());
    }
    Ok(out)
}

/// A weighted block/model list: `["minecraft:poppy", #{ name: "minecraft:grass", weight: 3 }]`.
fn feature_blocks(opts: &Map, key: &str) -> Result<Vec<FeatureBlock>, Box<EvalAltResult>> {
    let Some(d) = opts.get(key) else {
        return Ok(Vec::new());
    };
    let arr = d
        .clone()
        .try_cast::<Array>()
        .ok_or_else(|| err(format!("{key:?} must be an array")))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        if let Some(s) = item.clone().try_cast::<rhai::ImmutableString>() {
            out.push(FeatureBlock {
                name: s.to_string(),
                weight: 1,
            });
        } else if let Some(m) = item.try_cast::<Map>() {
            let name = need_text(&m, "name")?;
            let weight = int(&m, "weight").unwrap_or(1).clamp(0, 65535) as u16;
            out.push(FeatureBlock { name, weight });
        } else {
            return Err(err(format!(
                "{key:?} entries must be names or #{{ name, weight }} maps"
            )));
        }
    }
    Ok(out)
}

/// An RGB triple (`[r, g, b]`, 0..=255).
fn color_of(opts: &Map, key: &str) -> Result<Option<[u8; 3]>, Box<EvalAltResult>> {
    let Some(d) = opts.get(key) else {
        return Ok(None);
    };
    let arr = d
        .clone()
        .try_cast::<Array>()
        .ok_or_else(|| err(format!("{key:?} must be [r, g, b]")))?;
    if arr.len() != 3 {
        return Err(err(format!("{key:?} must have three numbers 0-255")));
    }
    let mut out = [0u8; 3];
    for (i, item) in arr.iter().enumerate() {
        out[i] = item
            .clone()
            .try_cast::<i64>()
            .ok_or_else(|| err(format!("{key:?} entries must be integers")))?
            .clamp(0, 255) as u8;
    }
    Ok(Some(out))
}

/// Build a [`FeatureDef`] from a Rhai option map (`feature(#{ id, kind, ... })`).
fn feature_def_of(opts: &Map) -> Result<FeatureDef, Box<EvalAltResult>> {
    let id = need_text(opts, "id")?;
    let kind_text = text(opts, "kind").unwrap_or_else(|| "patch".into());
    let kind = match kind_text.trim().to_ascii_lowercase().as_str() {
        "patch" => FeatureKind::Patch,
        "tree" => FeatureKind::Tree,
        "model" => FeatureKind::Model,
        other => {
            return Err(err(format!(
                "feature {id:?}: kind {other:?} must be patch, tree or model"
            )))
        }
    };
    let water_text = text(opts, "water").unwrap_or_else(|| "dry".into());
    let water = match water_text.trim().to_ascii_lowercase().as_str() {
        "dry" => WaterRule::Dry,
        "any" => WaterRule::Any,
        "submerged" => WaterRule::Submerged,
        other => {
            return Err(err(format!(
                "feature {id:?}: water {other:?} must be dry, any or submerged"
            )))
        }
    };
    Ok(FeatureDef {
        id,
        label: text(opts, "label").unwrap_or_default(),
        kind,
        models: feature_blocks(opts, "models")?,
        blocks: feature_blocks(opts, "blocks")?,
        tree: text(opts, "tree").unwrap_or_else(|| "oak".into()),
        trunk: int(opts, "trunk").unwrap_or(0).clamp(0, 16) as u8,
        canopy: int(opts, "canopy").unwrap_or(0).clamp(0, 3) as u8,
        density: int(opts, "density").unwrap_or(10).clamp(0, 100) as u8,
        spacing: int(opts, "spacing").unwrap_or(1).clamp(1, 255) as u8,
        offset: int(opts, "offset").unwrap_or(0) as i32,
        weight: int(opts, "weight").unwrap_or(100).clamp(0, 65535) as u16,
        rotate: flag(opts, "rotate"),
        mirror: flag(opts, "mirror"),
        surfaces: string_array(opts, "surfaces")?,
        max_slope: int(opts, "max_slope").unwrap_or(0).clamp(0, 255) as u8,
        y_min: int(opts, "y_min").map(|v| v as i32),
        y_max: int(opts, "y_max").map(|v| v as i32),
        water,
        cluster_scale: int(opts, "cluster_scale").unwrap_or(0).clamp(0, 255) as u8,
        cluster_threshold: int(opts, "cluster_threshold").unwrap_or(0).clamp(0, 100) as u8,
        salt: int(opts, "salt").unwrap_or(0) as u32,
    })
}

/// A rectangle given either as `[x0, z0, x1, z1]` or as a map of the same four keys.
fn rect_of(opts: &Map) -> Result<crate::pipeline::Rect, Box<EvalAltResult>> {
    let d = opts
        .get("rect")
        .ok_or_else(|| err("missing \"rect\" option: [x0, z0, x1, z1]"))?;
    let v: [i32; 4] = if let Some(arr) = d.clone().try_cast::<Array>() {
        if arr.len() != 4 {
            return Err(err("rect must have four numbers [x0, z0, x1, z1]"));
        }
        let mut out = [0i32; 4];
        for (i, item) in arr.iter().enumerate() {
            out[i] = item
                .clone()
                .try_cast::<i64>()
                .ok_or_else(|| err("rect entries must be integers"))? as i32;
        }
        out
    } else if let Some(m) = d.clone().try_cast::<Map>() {
        [
            int(&m, "x0").ok_or_else(|| err("rect needs x0"))? as i32,
            int(&m, "z0").ok_or_else(|| err("rect needs z0"))? as i32,
            int(&m, "x1").ok_or_else(|| err("rect needs x1"))? as i32,
            int(&m, "z1").ok_or_else(|| err("rect needs z1"))? as i32,
        ]
    } else {
        return Err(err("rect must be an array or a map"));
    };
    crate::pipeline::Rect::try_from(v).map_err(err)
}
