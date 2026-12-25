//! The Rhai frontend: a script builds a [`Pipeline`] with a few builder methods and nothing else.
//!
//! Scripts never touch the filesystem, the clock or the network. Every call appends a step, the
//! whole pipeline runs once at the end, so a script is a declaration and can be printed, diffed or
//! translated before anything is written.

use crate::pipeline::{Pipeline, SceneSource, Step, PIPELINE_VERSION};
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
    run_source(&src, base, &file.display().to_string())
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
