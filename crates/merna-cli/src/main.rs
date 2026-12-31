//! `merna` — streaming map -> Minecraft Java (Anvil) exporter.
//!
//! A proper `clap` CLI: `export`, `verify`, `bench`, `info`, `serve`, `gui`, `completions`.
//! `merna --maps DIR --out DIR` is still accepted as shorthand for `merna export`.

mod install;
mod serve;

use clap::{Args, CommandFactory, Parser, Subcommand};
use clap_complete::Shell;
use indicatif::{ProgressBar, ProgressStyle};
use merna_core::{
    export, verify, ExportOptions, ExportReport, Progress, SceneMeta, VerifyOptions, VerifyReport,
    VERSION,
};
use serde_json::json;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// ---------------------------------------------------------------------------
// Command line definition
// ---------------------------------------------------------------------------

#[derive(Parser, Debug)]
#[command(
    name = "merna",
    version = VERSION,
    about = "Streaming map -> Minecraft Java (Anvil) exporter",
    long_about = "merna turns four per-block raster maps (height, water, materials, biomes) plus a small \
                  scene descriptor into a playable Minecraft Java Edition world (level.dat + region/*.mca).\n\n\
                  Run `merna` with no arguments to print this command list; `merna gui` opens the desktop \
                  world editor. `merna --maps DIR --out DIR` is shorthand for `merna export --maps DIR --out DIR`.",
    propagate_version = true,
    arg_required_else_help = true
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand, Debug)]
enum Command {
    /// Export a scene into a playable Minecraft Java world
    Export(ExportArgs),
    /// Build the four maps from a declarative scene descriptor (scene.toml)
    Build(BuildArgs),
    /// Verify an exported world against the input maps (and optionally a WorldPainter reference)
    Verify(VerifyArgs),
    /// Benchmark export speed / size at several compression levels
    Bench(BenchArgs),
    /// Show scene metadata and map dimensions
    Info(InfoArgs),
    /// Write a Java 1.18.2 worldgen datapack (plus a resource pack for custom block textures)
    Datapack(DatapackArgs),
    /// Inspect a schematic / Litematica model (.schem, .nbt, .schematic, .litematic)
    Schem(SchemArgs),
    /// Run the HTTP API server (GET /health, POST /export, GET /status, POST /cancel)
    Serve(ServeArgs),
    /// Run, inspect or translate a scene script (.rhai)
    Script(ScriptArgs),
    /// Open the graphical interface (merna-gui)
    Gui(GuiArgs),
    /// Install merna (CLI + desktop app) for this user and add it to PATH
    Install(install::InstallArgs),
    /// Remove an installation created by `merna install`
    Uninstall(install::UninstallArgs),
    /// Print shell completions
    Completions(CompletionsArgs),
}

#[derive(Args, Debug)]
struct ExportArgs {
    /// Maps directory (height/water/materials/biomes.png + meta.js or meta.json)
    #[arg(short, long, value_name = "DIR")]
    maps: PathBuf,

    /// Output world directory (gets region/*.mca and level.dat)
    #[arg(short, long, value_name = "DIR")]
    out: PathBuf,

    /// Worker threads (default: all logical CPUs)
    #[arg(short = 'j', long, value_name = "N")]
    threads: Option<usize>,

    /// libdeflate zlib compression level
    #[arg(short, long, value_name = "1..12", default_value_t = 6,
          value_parser = clap::value_parser!(i32).range(1..=12))]
    compression: i32,

    /// Export only this region (repeatable, e.g. --region 0,0 --region 1,0)
    #[arg(long, value_name = "X,Z", value_parser = parse_pair)]
    region: Vec<(i32, i32)>,

    /// Export only regions in this inclusive range
    #[arg(long, value_name = "X1,Z1,X2,Z2", value_parser = parse_quad, conflicts_with = "region")]
    range: Option<((i32, i32), (i32, i32))>,

    /// Re-export regions whose .mca file already exists (otherwise they are skipped, so a rerun resumes)
    #[arg(short, long)]
    force: bool,

    /// World seed written to level.dat (default: FNV-1a of the scene id)
    #[arg(long, value_name = "N", allow_negative_numbers = true)]
    seed: Option<i64>,

    /// LevelName written to level.dat (default: the scene title, else the scene id)
    #[arg(long, value_name = "NAME")]
    name: Option<String>,

    /// Spawn point `X,Z` (default: `meta.spawn`, else a dry column on the middle row).
    /// The surface height is picked automatically.
    #[arg(long, value_name = "X,Z", value_parser = parse_pair)]
    spawn: Option<(i32, i32)>,

    /// Custom level.dat template (gzip-compressed NBT)
    #[arg(long, value_name = "FILE")]
    level_template: Option<PathBuf>,

    /// Minecraft version to tag the world for (1.18.2, 1.20.6, 1.21.5, …, or a DataVersion
    /// number). Default 1.18.2, the oldest supported format, so the world opens in any 1.18.2+
    /// release. With a custom --level-template, omitting this keeps the template's own version.
    #[arg(long = "mc-version", visible_alias = "mcv", value_name = "VERSION")]
    mc_version: Option<String>,

    /// Tree scatter above the terrain: none, oak, birch, spruce or mixed, optionally
    /// rounded with a density, e.g. `oak:8` (percent of suitable columns; default 4).
    /// Overrides the scene's `meta.trees` default (`none` turns trees off)
    #[arg(long, value_name = "KIND[:PERCENT]")]
    trees: Option<String>,

    /// Do not write level.dat
    #[arg(long)]
    no_level: bool,

    /// Fixed timestamp (Unix seconds) for the region chunk headers and level.dat, so exports
    /// are byte-for-byte reproducible across machines (default: the current time)
    #[arg(long, value_name = "UNIX_SECS", allow_negative_numbers = true)]
    mtime: Option<i64>,

    /// Verify the exported world against the maps after exporting
    #[arg(long)]
    verify: bool,

    /// WorldPainter reference world to compare against (implies --verify)
    #[arg(long, value_name = "DIR")]
    reference: Option<PathBuf>,

    /// Validate the inputs and print what would be exported, without writing anything
    #[arg(long)]
    dry_run: bool,

    /// Print the report as JSON (progress is suppressed)
    #[arg(long)]
    json: bool,

    /// Suppress the progress bar
    #[arg(short, long)]
    quiet: bool,
}

#[derive(Args, Debug)]
struct BuildArgs {
    /// Scene descriptor (scene.toml)
    #[arg(value_name = "SCENE")]
    scene: PathBuf,

    /// Maps output directory (default: <descriptor dir>/<scene id>)
    #[arg(short, long, value_name = "DIR")]
    out: Option<PathBuf>,

    /// Overwrite an existing build (the four PNGs and meta.json)
    #[arg(short, long)]
    force: bool,

    /// Also export the built maps into this world directory
    #[arg(short, long, value_name = "DIR")]
    world: Option<PathBuf>,

    /// Verify the exported world (requires --world)
    #[arg(long)]
    verify: bool,

    /// Minecraft version to tag the exported world for (same values as `merna export`
    /// `--mc-version`; default 1.18.2)
    #[arg(long = "mc-version", visible_alias = "mcv", value_name = "VERSION")]
    mc_version: Option<String>,

    /// Tree scatter for the exported world (same values as `merna export --trees`)
    #[arg(long, value_name = "KIND[:PERCENT]")]
    trees: Option<String>,

    /// Suppress progress lines
    #[arg(short, long)]
    quiet: bool,

    /// Print the report as JSON (progress is suppressed)
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct VerifyArgs {
    /// Maps directory the world was exported from
    #[arg(short, long, value_name = "DIR")]
    maps: PathBuf,

    /// World directory to check (contains region/*.mca)
    #[arg(short, long, value_name = "DIR")]
    world: PathBuf,

    /// Optional WorldPainter reference world to compare against
    #[arg(long, value_name = "DIR")]
    reference: Option<PathBuf>,

    /// World seed used for cave carving (default: FNV-1a of the scene id)
    #[arg(short, long)]
    seed: Option<i64>,

    /// Print the report as JSON
    #[arg(long)]
    json: bool,

    /// Suppress the progress spinner
    #[arg(short, long)]
    quiet: bool,
}

#[derive(Args, Debug)]
struct BenchArgs {
    /// Maps directory to benchmark
    #[arg(short, long, value_name = "DIR")]
    maps: PathBuf,

    /// Worker threads (default: all logical CPUs)
    #[arg(short = 'j', long, value_name = "N")]
    threads: Option<usize>,

    /// Compression levels to test, comma separated (default: 1,3,6,9)
    #[arg(long, value_name = "L1,L2,...", value_delimiter = ',')]
    levels: Option<Vec<i32>>,

    /// Test only this single compression level
    #[arg(short, long, value_name = "1..12", conflicts_with = "levels")]
    compression: Option<i32>,

    /// Verify every benchmarked export
    #[arg(long)]
    verify: bool,

    /// WorldPainter reference world for --verify
    #[arg(long, value_name = "DIR")]
    reference: Option<PathBuf>,

    /// Keep the benchmark output worlds under the temp directory
    #[arg(long)]
    keep: bool,

    /// Print results as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct InfoArgs {
    /// Maps directory to inspect
    #[arg(short, long, value_name = "DIR")]
    maps: PathBuf,

    /// Print the summary as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct DatapackArgs {
    /// Maps directory (height/water/materials/biomes.png + meta.json)
    #[arg(short, long, value_name = "DIR")]
    maps: PathBuf,

    /// Output datapack directory (created if missing)
    #[arg(short, long, value_name = "DIR")]
    out: PathBuf,

    /// Print the summary as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct SchemArgs {
    /// Schematic file to inspect (.schem, .nbt, .schematic, .litematic)
    #[arg(value_name = "FILE")]
    file: PathBuf,

    /// Print the summary as JSON
    #[arg(long)]
    json: bool,
}

#[derive(Args, Debug)]
struct ServeArgs {
    /// Address to listen on
    #[arg(long, value_name = "HOST:PORT", default_value = "127.0.0.1:7878")]
    addr: String,
}

#[derive(Args, Debug, Default)]
struct GuiArgs {
    /// Maps directory to prefill in the GUI
    #[arg(short, long, value_name = "DIR")]
    maps: Option<PathBuf>,

    /// Output world directory to prefill in the GUI
    #[arg(short, long, value_name = "DIR")]
    out: Option<PathBuf>,

    /// WorldPainter reference world to prefill in the GUI
    #[arg(long, value_name = "DIR")]
    reference: Option<PathBuf>,
}

#[derive(Args, Debug)]
struct ScriptArgs {
    #[command(subcommand)]
    cmd: ScriptCmd,
}

#[derive(Subcommand, Debug)]
enum ScriptCmd {
    /// Run a script: apply its steps (saving and exporting as it says)
    Run {
        /// Script file (.rhai)
        file: PathBuf,
        /// Print the steps and stop before touching any files
        #[arg(long)]
        dry_run: bool,
        /// Machine-readable output
        #[arg(long)]
        json: bool,
    },
    /// Parse a script and report what it would do, without writing anything
    Check {
        /// Script file (.rhai)
        file: PathBuf,
    },
    /// Print the canonical TOML pipeline a script produces
    Show {
        /// Script file (.rhai)
        file: PathBuf,
    },
    /// Translate a script into another engine (WorldPainter `wpscript`)
    Emit {
        /// Script file (.rhai)
        file: PathBuf,
        /// Target engine: only `wpscript` is supported
        #[arg(long, default_value = "wpscript")]
        target: String,
        /// Output directory (default: `<script>-wpscript` next to the script)
        #[arg(short, long, value_name = "DIR")]
        out: Option<PathBuf>,
    },
}

#[derive(Args, Debug)]
struct CompletionsArgs {
    /// Shell to generate completions for
    #[arg(value_enum)]
    shell: Shell,
}

// ---------------------------------------------------------------------------
// Value parsers
// ---------------------------------------------------------------------------

fn parse_pair(s: &str) -> Result<(i32, i32), String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 2 {
        return Err(format!("expected X,Z but got {s:?}"));
    }
    let a = parts[0]
        .trim()
        .parse::<i32>()
        .map_err(|_| format!("bad number {:?}", parts[0]))?;
    let b = parts[1]
        .trim()
        .parse::<i32>()
        .map_err(|_| format!("bad number {:?}", parts[1]))?;
    Ok((a, b))
}

fn parse_quad(s: &str) -> Result<((i32, i32), (i32, i32)), String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err(format!("expected X1,Z1,X2,Z2 but got {s:?}"));
    }
    let mut n = [0i32; 4];
    for (i, p) in parts.iter().enumerate() {
        n[i] = p
            .trim()
            .parse::<i32>()
            .map_err(|_| format!("bad number {:?}", p))?;
    }
    Ok(((n[0], n[1]), (n[2], n[3])))
}

impl ExportArgs {
    fn options(&self) -> ExportOptions {
        let mut o = ExportOptions::new(&self.maps, &self.out);
        o.threads = self.threads;
        o.compression = self.compression;
        o.force = self.force;
        o.regions = self.region.clone();
        o.region_range = self.range;
        o.seed = self.seed;
        o.level_name = self.name.clone();
        o.spawn = self.spawn.map(|(x, z)| (x, 0, z));
        o.level_template = self.level_template.clone();
        o.mc_version = self.mc_version.clone();
        o.trees = self.trees.clone();
        o.no_level = self.no_level;
        o.mtime = self.mtime;
        o
    }
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn main() {
    let mut argv: Vec<std::ffi::OsString> = std::env::args_os().collect();
    // No arguments: print the CLI command list. Never launch the GUI implicitly — the desktop
    // app is `merna gui`, so a terminal `merna` always behaves like a normal command-line tool.
    if argv.len() == 1 {
        let mut cmd = Cli::command();
        let _ = cmd.print_help();
        println!(
            "\nRun `merna <command> --help` for a command's options; `merna gui` opens the desktop \
             world editor.\nTip: `merna install` copies the CLI and desktop app into \
             %LOCALAPPDATA%\\Programs\\merna and adds it to your user PATH."
        );
        pause_if_double_clicked();
        return;
    }
    // Backwards-compatible shorthand: `merna --maps DIR --out DIR ...` == `merna export ...`.
    if argv.len() > 1 {
        let first = argv[1].to_string_lossy().to_string();
        if first.starts_with('-') && !matches!(first.as_str(), "-h" | "--help" | "-V" | "--version")
        {
            argv.insert(1, "export".into());
        }
    }
    let cli = Cli::parse_from(argv);
    let result = match cli.command {
        Command::Export(a) => cmd_export(a),
        Command::Build(a) => cmd_build(a),
        Command::Verify(a) => cmd_verify(a),
        Command::Bench(a) => cmd_bench(a),
        Command::Info(a) => cmd_info(a),
        Command::Datapack(a) => cmd_datapack(a),
        Command::Schem(a) => cmd_schem(a),
        Command::Serve(a) => serve::serve(&a.addr),
        Command::Script(a) => cmd_script(a),
        Command::Gui(a) => cmd_gui(a),
        Command::Install(a) => install::cmd_install(a),
        Command::Uninstall(a) => install::cmd_uninstall(a),
        Command::Completions(a) => cmd_completions(a),
    };
    if let Err(e) = result {
        eprintln!("error: {e}");
        pause_if_double_clicked();
        std::process::exit(1);
    }
}

/// True when this process was started from Explorer / a double-click, i.e. it owns its console
/// alone and the window would vanish the moment we exit.
#[cfg(windows)]
fn launched_from_explorer() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    let mut buf = [0u32; 8];
    let n = unsafe { GetConsoleProcessList(buf.as_mut_ptr(), buf.len() as u32) };
    n <= 1
}

#[cfg(not(windows))]
fn launched_from_explorer() -> bool {
    false
}

/// Keep a double-clicked console open so an error message can be read.
fn pause_if_double_clicked() {
    // Never pause when stdin is redirected or piped: only a real double-clicked console waits.
    if launched_from_explorer() && std::io::stdin().is_terminal() {
        println!();
        println!("Press Enter to close this window...");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
}

// ---------------------------------------------------------------------------
// Progress helpers
// ---------------------------------------------------------------------------

fn progress_bar(quiet: bool) -> Option<ProgressBar> {
    if quiet || !std::io::stderr().is_terminal() {
        return None;
    }
    let pb = ProgressBar::new(1000);
    pb.set_style(
        ProgressStyle::with_template(
            "{spinner:.green} [{bar:32.cyan/blue}] {percent:>3}%  {wide_msg}",
        )
        .unwrap()
        .progress_chars("=> "),
    );
    Some(pb)
}

fn spinner(quiet: bool, msg: &'static str) -> Option<ProgressBar> {
    if quiet || !std::io::stderr().is_terminal() {
        return None;
    }
    let pb = ProgressBar::new_spinner();
    pb.set_style(ProgressStyle::with_template("{spinner:.green} {wide_msg}").unwrap());
    pb.enable_steady_tick(Duration::from_millis(100));
    pb.set_message(msg);
    Some(pb)
}

fn progress_pct(p: &Progress) -> f64 {
    if p.regions_total == 0 {
        100.0
    } else {
        p.regions_done as f64 * 100.0 / p.regions_total as f64
    }
}

fn progress_line(p: &Progress) -> String {
    format!(
        "regions {}/{} ({} skipped) · chunks {} · {:.1} MB · {:.2} s",
        p.regions_done,
        p.regions_total,
        p.regions_skipped,
        p.chunks_done,
        p.bytes_written as f64 / (1024.0 * 1024.0),
        p.elapsed_ms / 1000.0
    )
}

// ---------------------------------------------------------------------------
// export
// ---------------------------------------------------------------------------

fn print_export_report(r: &ExportReport) {
    println!(
        "exported {}: {} chunks in {} region(s) ({} skipped), {:.2} MB, {:.0} ms, {:.0} chunks/s",
        r.scene,
        r.chunks,
        r.regions_written,
        r.regions_skipped,
        r.bytes_written as f64 / (1024.0 * 1024.0),
        r.elapsed_ms,
        r.chunks_per_sec
    );
    println!(
        "  world: {}  (level.dat: {})  spawn: ({}, {}, {})  seed: {}  threads: {}  compression: {}",
        r.out,
        if r.level_dat {
            "written"
        } else {
            "not written"
        },
        r.spawn.0,
        r.spawn.1,
        r.spawn.2,
        r.seed,
        r.threads,
        r.compression
    );
    let payload_pct = if r.bytes_written > 0 {
        r.payload_bytes as f64 * 100.0 / r.bytes_written as f64
    } else {
        0.0
    };
    println!(
        "  payload: {:.2} MB compressed ({:.1}% of the region files; the rest is chunk headers and 4 KiB sector padding)",
        r.payload_bytes as f64 / (1024.0 * 1024.0),
        payload_pct
    );
    if let Some(t) = &r.trees {
        if t == "painted" {
            println!("  trees: painted from trees.png (no scatter)");
        } else if t.ends_with("+ painted") {
            println!("  trees: {t} (painted trees from trees.png plus deterministic scatter)");
        } else {
            println!("  trees: {t} (deterministic scatter, derived from the seed and terrain)");
        }
    }
}

fn cmd_export(a: ExportArgs) -> Result<(), String> {
    let opts = a.options();
    let do_verify = a.verify || a.reference.is_some();

    if a.dry_run {
        return export_dry_run(&opts, a.json);
    }

    let pb = progress_bar(a.quiet || a.json);
    let cb = |p: &Progress| {
        if let Some(pb) = &pb {
            pb.set_position((progress_pct(p) * 10.0).min(1000.0) as u64);
            pb.set_message(progress_line(p));
        }
    };
    let progress: Option<&(dyn Fn(&Progress) + Send + Sync)> =
        if pb.is_some() { Some(&cb) } else { None };
    let result = export(&opts, progress, None);
    if let Some(pb) = &pb {
        pb.finish_and_clear();
    }
    let report = result.map_err(|e| e.to_string())?;

    let vrep = if do_verify {
        let sp = spinner(a.quiet || a.json, "verifying exported world…");
        let r = verify(&VerifyOptions {
            maps: opts.maps.clone(),
            world: opts.out.clone(),
            reference: a.reference.clone(),
            seed: opts.seed,
        })
        .map_err(|e| e.to_string());
        if let Some(sp) = &sp {
            sp.finish_and_clear();
        }
        Some(r?)
    } else {
        None
    };

    if a.json {
        let mut v = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        if let Some(vr) = &vrep {
            v["verify"] = serde_json::to_value(vr).map_err(|e| e.to_string())?;
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?
        );
    } else {
        print_export_report(&report);
        if let Some(vr) = &vrep {
            print_verify_report(vr);
        }
    }
    if let Some(vr) = &vrep {
        if !vr.ok {
            return Err("verification failed".into());
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// build
// ---------------------------------------------------------------------------

fn cmd_build(a: BuildArgs) -> Result<(), String> {
    if a.verify && a.world.is_none() {
        return Err("build: --verify needs --world DIR".into());
    }
    let scene = merna_build::SceneFile::load(&a.scene)?;
    let out = a.out.clone().unwrap_or_else(|| {
        a.scene
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .join(&scene.scene.id)
    });
    let opts = merna_build::BuildOptions {
        out: out.clone(),
        force: a.force,
        quiet: a.quiet || a.json,
        base: PathBuf::new(),
    };
    let report = merna_build::build_scene(&scene, &opts)?;

    let vrep = if let Some(world) = &a.world {
        let mut eopts = ExportOptions::new(&out, world);
        eopts.mc_version = a.mc_version.clone();
        eopts.trees = a.trees.clone();
        let pb = progress_bar(a.quiet || a.json);
        let cb = |p: &Progress| {
            if let Some(pb) = &pb {
                pb.set_position((progress_pct(p) * 10.0).min(1000.0) as u64);
                pb.set_message(progress_line(p));
            }
        };
        let progress: Option<&(dyn Fn(&Progress) + Send + Sync)> =
            if pb.is_some() { Some(&cb) } else { None };
        let result = export(&eopts, progress, None);
        if let Some(pb) = &pb {
            pb.finish_and_clear();
        }
        let exp = result.map_err(|e| e.to_string())?;
        if a.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&serde_json::json!({
                    "build": report,
                    "export": exp,
                }))
                .map_err(|e| e.to_string())?
            );
        } else {
            println!("maps:  {}", out.display());
            print_build_report(&report);
            print_export_report(&exp);
        }
        if a.verify {
            let sp = spinner(a.quiet || a.json, "verifying exported world…");
            let r = verify(&VerifyOptions {
                maps: out.clone(),
                world: world.clone(),
                reference: None,
                seed: None,
            })
            .map_err(|e| e.to_string());
            if let Some(sp) = &sp {
                sp.finish_and_clear();
            }
            let vr = r?;
            if !a.json {
                print_verify_report(&vr);
            }
            Some(vr)
        } else {
            None
        }
    } else {
        if a.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?
            );
        } else {
            println!("maps:  {}", out.display());
            print_build_report(&report);
        }
        None
    };
    if let Some(vr) = &vrep {
        if !vr.ok {
            return Err("verification failed".into());
        }
    }
    Ok(())
}

fn print_build_report(r: &merna_build::BuildReport) {
    println!(
        "built {} in {} band(s): {}x{} blocks, height {}..{} (hoff {}), water {}..{}, {} water cells, {} nodata cells",
        r.title.is_empty().then(|| r.id.clone()).unwrap_or_else(|| r.title.clone()),
        r.bands,
        r.width,
        r.height,
        r.hmin,
        r.hmax,
        r.hoff,
        r.wse_min,
        r.wse_max,
        r.water_cells,
        r.nodata_cells
    );
    if r.height_clamped > 0 {
        println!(
            "  warning: {} height pixels were clamped to the 8-bit range; set a larger scene.hoff or a datum",
            r.height_clamped
        );
    }
    println!("  {} vector features, {:.1} s", r.vectors, r.seconds);
    println!(
        "  water: {} channel, {} lake/area, {} sea; dry bank {} / shore {} cells",
        r.river_cells, r.lake_cells, r.sea_cells, r.bank_cells, r.shore_cells
    );
}

/// `--dry-run`: validate the maps and print the export plan without writing anything.
fn export_dry_run(o: &ExportOptions, json_out: bool) -> Result<(), String> {
    let meta = SceneMeta::load(&o.maps).map_err(|e| e.to_string())?;
    if let Some(s) = &o.trees {
        merna_core::tree::parse(s).map_err(|e| format!("--trees: {e}"))?;
    }
    let mut dims: Option<(u32, u32)> = None;
    for name in ["height.png", "water.png", "materials.png", "biomes.png"] {
        let p = o.maps.join(name);
        let r = merna_core::png::RowReader::open(&p).map_err(|e| e.to_string())?;
        let d = (r.width(), r.height());
        if let Some(prev) = dims {
            if prev != d {
                return Err(format!(
                    "{name} is {}x{} but height.png is {}x{}",
                    d.0, d.1, prev.0, prev.1
                ));
            }
        } else {
            dims = Some(d);
        }
    }
    let (w, h) = dims.ok_or("no maps found")?;
    let nrgx = w.div_ceil(512) as usize;
    let nrgz = h.div_ceil(512) as usize;
    let ncx = w.div_ceil(16) as usize;
    let ncz = h.div_ceil(16) as usize;
    let (regions, chunks, skipped) = if !o.regions.is_empty() || o.region_range.is_some() {
        let mut planned = Vec::new();
        for rz in 0..nrgz as i32 {
            for rx in 0..nrgx as i32 {
                let hit = o.regions.contains(&(rx, rz))
                    || o.region_range.map_or(false, |((x1, z1), (x2, z2))| {
                        rx >= x1.min(x2) && rx <= x1.max(x2) && rz >= z1.min(z2) && rz <= z1.max(z2)
                    });
                if hit {
                    planned.push((rx, rz));
                }
            }
        }
        let skipped = planned
            .iter()
            .filter(|(rx, rz)| !o.force && merna_core::region_path(&o.out, *rx, *rz).is_file())
            .count();
        let chunks: usize = planned
            .iter()
            .map(|&(rx, rz)| {
                let cx0 = (rx as usize * 32).min(ncx);
                let cx1 = ((rx as usize + 1) * 32).min(ncx);
                let cz0 = (rz as usize * 32).min(ncz);
                let cz1 = ((rz as usize + 1) * 32).min(ncz);
                (cx1 - cx0) * (cz1 - cz0)
            })
            .sum();
        (planned.len(), chunks, skipped)
    } else {
        let skipped = (0..nrgz as i32)
            .flat_map(|rz| (0..nrgx as i32).map(move |rx| (rx, rz)))
            .filter(|(rx, rz)| !o.force && merna_core::region_path(&o.out, *rx, *rz).is_file())
            .count();
        (nrgx * nrgz, ncx * ncz, skipped)
    };
    let plan = json!({
        "dry_run": true,
        "scene": meta.id,
        "width": w,
        "height": h,
        "chunks": chunks,
        "regions": regions,
        "regions_skipped": skipped,
        "out": o.out.display().to_string(),
        "threads": o.threads.unwrap_or_else(|| std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0)),
        "compression": o.compression,
        "trees": o.trees,
        "force": o.force,
    });
    if json_out {
        println!(
            "{}",
            serde_json::to_string_pretty(&plan).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "dry run: {}  {}x{} blocks  {} chunks in {} region(s) ({} already exist{})",
            meta.id,
            w,
            h,
            chunks,
            regions,
            skipped,
            if skipped > 0 && !o.force {
                ", would be skipped"
            } else {
                ""
            }
        );
        println!(
            "  out: {}  threads: {}  compression: {}",
            o.out.display(),
            plan["threads"],
            o.compression
        );
        println!("  nothing was written (--dry-run)");
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// verify
// ---------------------------------------------------------------------------

fn print_verify_report(r: &VerifyReport) {
    println!(
        "verify: {}  ({} world chunks / {} map chunks, {} missing, {} extra)",
        if r.ok { "OK" } else { "FAILED" },
        r.world_chunks,
        r.map_chunks,
        r.missing_chunks,
        r.extra_chunks
    );
    println!(
        "  blocks checked: {}  mismatches: {}",
        r.blocks_checked, r.block_mismatches
    );
    println!(
        "  heightmap mismatches: {}   biome cells checked: {}  mismatches: {}",
        r.heightmap_mismatches, r.biome_cells_checked, r.biome_mismatches
    );
    if let Some(rr) = &r.reference {
        println!(
            "  vs WorldPainter reference ({} chunks): compared {} chunks / {} columns / {} biome cells",
            rr.ref_chunks, rr.chunks_compared, rr.columns_compared, rr.biome_cells_compared
        );
        println!(
            "    top height mismatches: {}  top block mismatches: {} (mesa strata skipped: {})  water top mismatches: {} (decorated skipped: {})  biome cell mismatches: {}  missing: {} / {}",
            rr.top_height_mismatches,
            rr.top_block_mismatches,
            rr.mesa_strata_skipped,
            rr.water_top_mismatches,
            rr.water_top_decorated_skipped,
            rr.biome_cell_mismatches,
            rr.missing_in_world,
            rr.missing_in_reference
        );
        for s in rr.samples.iter().take(8) {
            println!("    ref: {s}");
        }
    }
    for s in r.meta_errors.iter().take(12) {
        println!("  note: {s}");
    }
    println!("  elapsed: {:.0} ms", r.elapsed_ms);
}

fn cmd_verify(a: VerifyArgs) -> Result<(), String> {
    let opts = VerifyOptions {
        maps: a.maps,
        world: a.world,
        reference: a.reference,
        seed: a.seed,
    };
    let sp = spinner(a.quiet || a.json, "verifying world against maps…");
    let result = verify(&opts);
    if let Some(sp) = &sp {
        sp.finish_and_clear();
    }
    let rep = result.map_err(|e| e.to_string())?;
    if a.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&rep).map_err(|e| e.to_string())?
        );
    } else {
        print_verify_report(&rep);
    }
    if !rep.ok {
        return Err("verification failed".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// bench
// ---------------------------------------------------------------------------

fn cmd_bench(a: BenchArgs) -> Result<(), String> {
    let levels: Vec<i32> = match (&a.levels, a.compression) {
        (Some(l), _) => l.clone(),
        (None, Some(c)) => vec![c],
        (None, None) => vec![1, 3, 6, 9],
    };
    if levels.is_empty() {
        return Err("no compression levels given".into());
    }
    for &l in &levels {
        if !(1..=12).contains(&l) {
            return Err(format!("compression level {l} out of range (1..=12)"));
        }
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let base = std::env::temp_dir().join(format!("merna-bench-{stamp}"));
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);
    let threads_used = a.threads.unwrap_or(logical);

    let mut results: Vec<serde_json::Value> = Vec::new();
    let mut failed = false;
    for &level in &levels {
        let out = base.join(format!("l{level}"));
        let mut o = ExportOptions::new(&a.maps, &out);
        o.threads = a.threads;
        o.compression = level;
        o.force = true;
        let report = export(&o, None, None).map_err(|e| e.to_string())?;
        let mut entry = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        if a.verify {
            let vr = verify(&VerifyOptions {
                maps: a.maps.clone(),
                world: out.clone(),
                reference: a.reference.clone(),
                seed: None,
            })
            .map_err(|e| e.to_string())?;
            if !vr.ok {
                failed = true;
            }
            entry["verify_ok"] = json!(vr.ok);
            entry["block_mismatches"] = json!(vr.block_mismatches);
            if let Some(rr) = &vr.reference {
                entry["ref_ok"] = json!(rr.ok);
                entry["ref_top_height_mismatches"] = json!(rr.top_height_mismatches);
                entry["ref_top_block_mismatches"] = json!(rr.top_block_mismatches);
                entry["ref_mesa_strata_skipped"] = json!(rr.mesa_strata_skipped);
                entry["ref_water_top_mismatches"] = json!(rr.water_top_mismatches);
                entry["ref_biome_cell_mismatches"] = json!(rr.biome_cell_mismatches);
            }
        }
        results.push(entry);
        if !a.keep {
            let _ = std::fs::remove_dir_all(&out);
        }
    }
    if !a.keep {
        let _ = std::fs::remove_dir_all(&base);
    }

    if a.json {
        let v = json!({
            "logical_cpus": logical,
            "threads": threads_used,
            "scene": a.maps.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
            "results": results,
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?
        );
    } else {
        println!(
            "scene: {}   logical CPUs: {}   threads: {}",
            a.maps
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
            logical,
            threads_used
        );
        println!(
            "{:>5}  {:>9}  {:>10}  {:>8}  {:>9}  {:>6}  {:>7}  {:>6}",
            "level", "core ms", "chunks/s", "MB", "payload", "pad %", "chunks", "verify"
        );
        for r in &results {
            let bytes = r["bytes_written"].as_u64().unwrap_or(0) as f64;
            let payload = r["payload_bytes"].as_u64().unwrap_or(0) as f64;
            let pad_pct = if bytes > 0.0 {
                (1.0 - payload / bytes) * 100.0
            } else {
                0.0
            };
            println!(
                "{:>5}  {:>9.1}  {:>10.0}  {:>8.2}  {:>6.2} MB  {:>5.1}%  {:>7}  {:>6}",
                r["compression"].as_i64().unwrap_or(0),
                r["elapsed_ms"].as_f64().unwrap_or(0.0),
                r["chunks_per_sec"].as_f64().unwrap_or(0.0),
                bytes / (1024.0 * 1024.0),
                payload / (1024.0 * 1024.0),
                pad_pct,
                r["chunks"].as_u64().unwrap_or(0),
                r.get("verify_ok")
                    .and_then(|v| v.as_bool())
                    .map(|b| if b { "ok" } else { "FAILED" })
                    .unwrap_or("-"),
            );
        }
    }
    if failed {
        return Err("verification failed".into());
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// info
// ---------------------------------------------------------------------------

fn cmd_schem(a: SchemArgs) -> Result<(), String> {
    let bp = merna_core::schem::load_model(&a.file)?;
    let states: std::collections::HashSet<&str> =
        bp.palette.iter().map(|d| d.name.as_str()).collect();
    if a.json {
        let v = json!({
            "name": bp.name,
            "size": bp.size,
            "blocks": bp.blocks.len(),
            "states": bp.palette.len(),
            "distinct_blocks": states.len(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?
        );
    } else {
        println!("{}: {}", bp.name, a.file.display());
        println!(
            "  size: {} x {} x {} blocks",
            bp.size[0], bp.size[1], bp.size[2]
        );
        println!(
            "  {} non-air blocks, {} states, {} distinct block names",
            bp.blocks.len(),
            bp.palette.len(),
            states.len()
        );
        let mut top: Vec<(&str, usize)> = Vec::new();
        for d in &bp.palette {
            if let Some(e) = top.iter_mut().find(|(n, _)| *n == d.name.as_str()) {
                e.1 += 1;
            } else {
                top.push((d.name.as_str(), 1));
            }
        }
        top.sort_by(|a, b| b.1.cmp(&a.1));
        println!("  most common:");
        for (name, _) in top.iter().take(8) {
            println!("    {name}");
        }
    }
    Ok(())
}

fn cmd_info(a: InfoArgs) -> Result<(), String> {
    let meta = SceneMeta::load(&a.maps).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for name in ["height.png", "water.png", "materials.png", "biomes.png"] {
        let p = a.maps.join(name);
        let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        let dims = merna_core::png::RowReader::open(&p)
            .map(|r| (r.width(), r.height()))
            .unwrap_or((0, 0));
        files.push(json!({"name": name, "bytes": size, "width": dims.0, "height": dims.1}));
    }
    let (w, h) = (meta.width, meta.height);
    let chunks = w.div_ceil(16) as u64 * h.div_ceil(16) as u64;
    let regions = w.div_ceil(512) as u64 * h.div_ceil(512) as u64;
    let v = json!({
        "id": meta.id,
        "title": meta.title,
        "width": w,
        "height": h,
        "hoff": meta.hoff,
        "hmin": meta.hmin,
        "hmax": meta.hmax,
        "terrain": meta.terrain,
        "biomes": meta.biomes,
        "features": meta.features,
        "textures": meta.textures,
        "feature_count": meta.features.len(),
        "texture_count": meta.textures.len(),
        "chunks": chunks,
        "regions": regions,
        "files": files,
    });
    if a.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?
        );
    } else {
        println!("scene: {} ({})", meta.id, meta.title);
        println!(
            "  size: {}x{}  hoff: {}  hmin: {}  hmax: {}",
            meta.width, meta.height, meta.hoff, meta.hmin, meta.hmax
        );
        println!("  chunks: {chunks}   regions: {regions}");
        println!("  terrain: {}", meta.terrain.join(", "));
        let bs: Vec<String> = meta
            .biomes
            .iter()
            .map(|b| format!("{}={} ({})", b.key, b.id, b.name))
            .collect();
        println!("  biomes: {}", bs.join(", "));
        println!("  features: {} in the catalog", meta.features.len());
        for f in &meta.features {
            println!(
                "    {} ({:?}, density {}%, spacing {})",
                f.id, f.kind, f.density, f.spacing
            );
        }
        for b in &meta.biomes {
            let used: Vec<String> = b
                .style
                .as_ref()
                .map(|s| s.features.iter().map(|u| u.feature.clone()).collect())
                .unwrap_or_default();
            if !used.is_empty() {
                println!("    {} uses: {}", b.key, used.join(", "));
            }
        }
        println!("  textures: {} custom block(s)", meta.textures.len());
        for t in &meta.textures {
            let base = if t.base.trim().is_empty() {
                "minecraft:stone"
            } else {
                t.base.trim()
            };
            let file = if t.file.trim().is_empty() {
                format!("textures/{}.png", t.name.to_ascii_lowercase())
            } else {
                t.file.clone()
            };
            println!("    custom:{} -> {base} ({file})", t.name);
        }
        for fl in &files {
            println!(
                "  {}: {} bytes, {}x{}",
                fl["name"].as_str().unwrap_or(""),
                fl["bytes"],
                fl["width"],
                fl["height"]
            );
        }
    }
    Ok(())
}

fn cmd_datapack(a: DatapackArgs) -> Result<(), String> {
    let meta = SceneMeta::load(&a.maps).map_err(|e| e.to_string())?;
    let opts = merna_core::DatapackOptions {
        scene_dir: Some(a.maps.as_path()),
        pixels: None,
        fidelity: None,
    };
    let rep = merna_core::write_datapack_with(&a.out, &meta, &opts)?;
    if a.json {
        println!(
            "{}",
            serde_json::to_string_pretty(&json!({
                "out": a.out,
                "biomes": rep.biomes,
                "features": rep.features,
                "dimensions": rep.dimensions,
                "fidelity_dimensions": rep.fidelity_dimensions,
                "resource_pack": rep.resource_pack,
                "skipped": rep.skipped,
            }))
            .map_err(|e| e.to_string())?
        );
    } else {
        println!("wrote datapack to {}", a.out.display());
        println!("  biomes: {}", rep.biomes);
        println!("  features: {}", rep.features);
        println!(
            "  dimensions: {} ({} with painted fidelity)",
            rep.dimensions, rep.fidelity_dimensions
        );
        if rep.resource_pack > 0 {
            println!(
                "  resource pack: {} custom texture(s) in resourcepack/",
                rep.resource_pack
            );
        }
        for s in &rep.skipped {
            println!("  skipped: {s}");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// gui / completions
// ---------------------------------------------------------------------------

fn find_gui() -> Option<PathBuf> {
    let exe_name = if cfg!(windows) {
        "merna-gui.exe"
    } else {
        "merna-gui"
    };
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            candidates.push(dir.join(exe_name));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            candidates.push(dir.join(exe_name));
        }
    }
    candidates.into_iter().find(|p| p.is_file())
}

fn cmd_gui(a: GuiArgs) -> Result<(), String> {
    let exe_name = if cfg!(windows) {
        "merna-gui.exe"
    } else {
        "merna-gui"
    };
    let exe = find_gui().ok_or_else(|| {
        format!(
            "{exe_name} was not found next to this executable or on PATH. Build it with `cargo build --release` \
             (or install it with `cargo install --path crates/merna-gui`)."
        )
    })?;
    let mut args: Vec<std::ffi::OsString> = Vec::new();
    if let Some(m) = &a.maps {
        args.push("--maps".into());
        args.push(m.clone().into());
    }
    if let Some(o) = &a.out {
        args.push("--out".into());
        args.push(o.clone().into());
    }
    if let Some(r) = &a.reference {
        args.push("--reference".into());
        args.push(r.clone().into());
    }
    // Detach the GUI: it must outlive this process, and it must not inherit any of our handles.
    // A child that inherits the caller's stdout/stderr pipe keeps that pipe open until the
    // window closes, so `merna` in a script or a pipeline would hang.
    spawn_detached(&exe, &args).map_err(|e| format!("cannot start {}: {e}", exe.display()))?;
    println!("opened merna-gui ({})", exe.display());
    Ok(())
}

/// Start `exe` with `args` as a detached process that inherits none of our handles.
///
/// `std::process::Command` on Windows still lets the child inherit every inheritable handle of
/// this process (even with all three stdio streams set to null), which is what kept a caller's
/// pipe open. `CreateProcessW` with `bInheritHandles = FALSE` gives the GUI no console and no
/// stdio handles at all, which is all a windows-subsystem app needs.
#[cfg(windows)]
pub(crate) fn spawn_detached(exe: &Path, args: &[std::ffi::OsString]) -> Result<(), String> {
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;

    const DETACHED_PROCESS: u32 = 0x0000_0008;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

    #[repr(C)]
    struct StartupInfoW {
        cb: u32,
        lp_reserved: *mut u16,
        lp_desktop: *mut u16,
        lp_title: *mut u16,
        dw_x: u32,
        dw_y: u32,
        dw_x_size: u32,
        dw_y_size: u32,
        dw_x_count_chars: u32,
        dw_y_count_chars: u32,
        dw_fill_attribute: u32,
        dw_flags: u32,
        w_show_window: u16,
        cb_reserved2: u16,
        lp_reserved2: *mut u8,
        h_std_input: *mut c_void,
        h_std_output: *mut c_void,
        h_std_error: *mut c_void,
    }

    #[repr(C)]
    struct ProcessInformation {
        h_process: *mut c_void,
        h_thread: *mut c_void,
        dw_process_id: u32,
        dw_thread_id: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateProcessW(
            lp_application_name: *const u16,
            lp_command_line: *mut u16,
            lp_process_attributes: *mut c_void,
            lp_thread_attributes: *mut c_void,
            b_inherit_handles: i32,
            dw_creation_flags: u32,
            lp_environment: *mut c_void,
            lp_current_directory: *const u16,
            lp_startup_info: *mut StartupInfoW,
            lp_process_information: *mut ProcessInformation,
        ) -> i32;
        fn CloseHandle(h_object: *mut c_void) -> i32;
    }

    /// Quote one argument the way the MSVC runtime splits `CommandLineToArgvW` input.
    fn quote_arg(arg: &OsStr) -> Vec<u16> {
        let units: Vec<u16> = arg.encode_wide().collect();
        let plain = !units.is_empty()
            && !units
                .iter()
                .any(|&u| u == ' ' as u16 || u == '\t' as u16 || u == '"' as u16);
        if plain {
            return units;
        }
        let bs = '\\' as u16;
        let quote = '"' as u16;
        let mut out = Vec::with_capacity(units.len() + 2);
        out.push(quote);
        let mut backslashes = 0usize;
        for &u in &units {
            if u == bs {
                backslashes += 1;
            } else if u == quote {
                out.extend(std::iter::repeat(bs).take(backslashes * 2 + 1));
                out.push(u);
                backslashes = 0;
            } else {
                out.extend(std::iter::repeat(bs).take(backslashes));
                out.push(u);
                backslashes = 0;
            }
        }
        out.extend(std::iter::repeat(bs).take(backslashes * 2));
        out.push(quote);
        out
    }

    let exe_w: Vec<u16> = exe
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut cmdline = quote_arg(exe.as_os_str());
    for a in args {
        cmdline.push(' ' as u16);
        cmdline.extend(quote_arg(a));
    }
    cmdline.push(0);

    let mut si: StartupInfoW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<StartupInfoW>() as u32;
    let mut pi: ProcessInformation = unsafe { std::mem::zeroed() };
    // SAFETY: `exe_w` and `cmdline` are NUL-terminated UTF-16 buffers that outlive the call, the
    // structs match the Win32 layout, and no handles are inherited.
    let ok = unsafe {
        CreateProcessW(
            exe_w.as_ptr(),
            cmdline.as_mut_ptr(),
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            0,
            DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP,
            std::ptr::null_mut(),
            std::ptr::null(),
            &mut si,
            &mut pi,
        )
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error().to_string());
    }
    unsafe {
        CloseHandle(pi.h_process);
        CloseHandle(pi.h_thread);
    }
    Ok(())
}

#[cfg(not(windows))]
pub(crate) fn spawn_detached(exe: &Path, args: &[std::ffi::OsString]) -> Result<(), String> {
    use std::process::{Command, Stdio};
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Scripts
// ---------------------------------------------------------------------------

fn cmd_script(a: ScriptArgs) -> Result<(), String> {
    match a.cmd {
        ScriptCmd::Run {
            file,
            dry_run,
            json,
        } => {
            let run = merna_script::run_file(&file)?;
            let base = file.parent().unwrap_or_else(|| Path::new("."));
            if dry_run {
                for p in &run.pipelines {
                    println!("{}", p.to_toml());
                }
                return Ok(());
            }
            let mut lines = run.prints;
            let mut failed: Option<String> = None;
            for p in &run.pipelines {
                let (_, report) = p.run(base)?;
                lines.extend(report.lines);
                if let Some(vr) = &report.verify {
                    if !vr.ok {
                        failed = Some(format!(
                            "verify failed: {} block mismatches, {} heightmap mismatches",
                            vr.block_mismatches, vr.heightmap_mismatches
                        ));
                    }
                }
            }
            if json {
                println!("{}", json!({ "ok": failed.is_none(), "lines": lines }));
            } else {
                for line in &lines {
                    println!("{line}");
                }
            }
            if let Some(msg) = failed {
                return Err(msg);
            }
            Ok(())
        }
        ScriptCmd::Check { file } => {
            let run = merna_script::run_file(&file)?;
            for p in &run.pipelines {
                let scene = match &p.scene {
                    merna_script::SceneSource::New {
                        id, width, height, ..
                    } => format!("new scene {id:?} {width}x{height}"),
                    merna_script::SceneSource::Open { dir } => format!("open {}", dir.display()),
                };
                println!("{} steps on {scene}", p.steps.len());
                for (i, step) in p.steps.iter().enumerate() {
                    println!("  {:>2}. {}", i + 1, step_line(step));
                }
            }
            println!(
                "{} pipeline(s) parsed, nothing written",
                run.pipelines.len()
            );
            Ok(())
        }
        ScriptCmd::Show { file } => {
            let run = merna_script::run_file(&file)?;
            for (i, p) in run.pipelines.iter().enumerate() {
                if i > 0 {
                    println!();
                }
                print!("{}", p.to_toml());
            }
            Ok(())
        }
        ScriptCmd::Emit { file, target, out } => {
            if target != "wpscript" {
                return Err(format!(
                    "emit: unknown target {target:?} (supported: wpscript)"
                ));
            }
            let run = merna_script::run_file(&file)?;
            let base = file.parent().unwrap_or_else(|| Path::new("."));
            let out = out.unwrap_or_else(|| {
                let stem = file
                    .file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "script".into());
                base.join(format!("{stem}-wpscript"))
            });
            let name = file
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| file.display().to_string());
            for (i, p) in run.pipelines.iter().enumerate() {
                let dir = if i == 0 {
                    out.clone()
                } else {
                    out.join(format!("scene{}", i + 1))
                };
                let rep = merna_script::emit(p, base, &dir, &name)?;
                println!("wrote {}", rep.script.display());
                println!("  heights: {}", rep.heights.display());
                for line in &rep.carried {
                    println!("  carried: {line}");
                }
                for line in &rep.skipped {
                    println!("  skipped: {line}");
                }
            }
            Ok(())
        }
    }
}

fn step_line(step: &merna_script::Step) -> String {
    use merna_script::Step;
    match step {
        Step::HeightSet { rect, height } => {
            format!("height_set {:?} -> {height}", rect_array(*rect))
        }
        Step::HeightAdd { rect, delta } => format!("height_add {:?} {delta:+}", rect_array(*rect)),
        Step::Noise {
            rect,
            amplitude,
            scale,
            seed,
            octaves,
        } => format!(
            "noise {:?} amplitude {amplitude} scale {scale} seed {seed} octaves {octaves}",
            rect_array(*rect)
        ),
        Step::Terrain { rect, material } => {
            format!("terrain {:?} {material}", rect_array(*rect))
        }
        Step::Water { rect, level } => match level {
            Some(l) => format!("water {:?} level {l}", rect_array(*rect)),
            None => format!("water {:?} drained", rect_array(*rect)),
        },
        Step::Biome { rect, biome } => format!("biome {:?} {biome}", rect_array(*rect)),
        Step::Filter {
            above,
            below,
            only_on,
            set_terrain,
            add_height,
        } => {
            let mut parts = Vec::new();
            if let Some(a) = above {
                parts.push(format!("above {a}"));
            }
            if let Some(b) = below {
                parts.push(format!("below {b}"));
            }
            if let Some(m) = only_on {
                parts.push(format!("only_on {m}"));
            }
            if let Some(m) = set_terrain {
                parts.push(format!("set {m}"));
            }
            if let Some(d) = add_height {
                parts.push(format!("height {d:+}"));
            }
            format!("filter {}", parts.join(", "))
        }
        Step::Tree {
            rect,
            kind,
            spacing,
            density,
        } => {
            let mut line = format!("tree {:?} kind {kind}", rect_array(*rect));
            if *spacing > 1 {
                line += &format!(" spacing {spacing}");
            }
            if *density < 100 {
                line += &format!(" density {density}%");
            }
            line
        }
        Step::Stamp {
            key, x, z, offset, ..
        } => format!("stamp {key} at ({x}, {z}) {offset:+}"),
        Step::Note { message } => format!("note {message}"),
        Step::Feature { def } => format!(
            "feature {} ({:?}, density {}%, spacing {})",
            def.id, def.kind, def.density, def.spacing
        ),
        Step::UseFeature {
            biome,
            feature,
            density,
            spacing,
            weight,
            offset,
        } => {
            let mut parts = vec![format!("use_feature {feature} in {biome}")];
            if let Some(d) = density {
                parts.push(format!("density {d}%"));
            }
            if let Some(s) = spacing {
                parts.push(format!("spacing {s}"));
            }
            if let Some(w) = weight {
                parts.push(format!("weight {w}"));
            }
            if let Some(o) = offset {
                parts.push(format!("offset {o:+}"));
            }
            parts.join(", ")
        }
        Step::Texture {
            name,
            base,
            color,
            file,
        } => {
            let mut line = format!("texture custom:{name} base {base} colour {color:?}");
            if let Some(f) = file {
                line += &format!(" file {}", f.display());
            }
            line
        }
        Step::Save { dir } => format!("save {}", dir.display()),
        Step::Datapack { dir } => format!("datapack {}", dir.display()),
        Step::Export {
            out,
            mc_version,
            seed,
            verify,
        } => {
            let mut parts = vec![format!("export {}", out.display())];
            if let Some(v) = mc_version {
                parts.push(format!("mc {v}"));
            }
            if let Some(s) = seed {
                parts.push(format!("seed {s}"));
            }
            if *verify {
                parts.push("verify".into());
            }
            parts.join(", ")
        }
    }
}

fn rect_array(r: merna_script::Rect) -> [i32; 4] {
    [r.x0, r.z0, r.x1, r.z1]
}

fn cmd_completions(a: CompletionsArgs) -> Result<(), String> {
    let mut cmd = Cli::command();
    let name = cmd.get_name().to_string();
    clap_complete::generate(a.shell, &mut cmd, name, &mut std::io::stdout());
    Ok(())
}
