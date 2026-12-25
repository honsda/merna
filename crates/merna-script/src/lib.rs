//! Scripting for merna.
//!
//! A script is a pipeline: a versioned list of typed steps. Three things read the same list, so
//! they can never drift apart:
//!
//! * the Rhai frontend, which builds steps from a `.rhai` file ([`run_file`]);
//! * the executor, which applies them to a scene folder and can save and export ([`Pipeline::run`]);
//! * the WorldPainter emitter, which writes the equivalent `wpscript` ([`emit`]).
//!
//! ```
//! use merna_script::{run_source, Pipeline};
//!
//! let run = run_source(
//!     r#"let s = scene_new(#{ id: "demo", width: 64, height: 64, hoff: 64, base: 64 });
//!        s.height_add(#{ rect: [0, 0, 64, 64], delta: -2 });
//!        s.terrain(#{ rect: [0, 0, 64, 64], material: "sand" });"#,
//!     std::path::Path::new("."),
//!     "inline",
//! )?;
//! assert_eq!(run.pipelines[0].steps.len(), 2);
//! # Ok::<(), String>(())
//! ```

mod pipeline;
mod rhai_engine;
mod scene;
mod wpscript;

pub use pipeline::{Mode, Pipeline, Rect, Report, SceneSource, Step, PIPELINE_VERSION};
pub use rhai_engine::{run_file, run_source, Run, SceneHandle};
pub use scene::{Scene, MAX_SIDE};
pub use wpscript::{emit, EmitReport};

/// Run a script and apply every pipeline it built, returning the report lines.
pub fn run_script_file(path: &std::path::Path) -> Result<Vec<String>, String> {
    let run = run_file(path)?;
    let mut lines = run.prints;
    let base = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    for p in &run.pipelines {
        let (_, report) = p.run(base)?;
        lines.extend(report.lines);
        if let Some(vr) = &report.verify {
            if !vr.ok {
                return Err(format!(
                    "verify failed: {} block mismatches, {} heightmap mismatches",
                    vr.block_mismatches, vr.heightmap_mismatches
                ));
            }
        }
    }
    Ok(lines)
}
