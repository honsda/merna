mod pipeline;
mod rhai_engine;
mod scene;
mod wpscript;

pub use pipeline::{Mode, Pipeline, Rect, Report, SceneSource, Step, PIPELINE_VERSION};
pub use rhai_engine::{run_file, run_source, Run, SceneHandle};
pub use scene::{Scene, MAX_SIDE};
pub use wpscript::{emit, EmitReport};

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
