//! `merna` — headless map -> Minecraft Anvil exporter: CLI + tiny HTTP API.
//!
//! Subcommands:
//!   merna export  --maps DIR --out DIR [--threads N] [--compression 1..12] [--region X,Z]
//!                 [--range X1,Z1,X2,Z2] [--force] [--seed N] [--name NAME] [--no-level]
//!                 [--verify] [--ref DIR] [--json]
//!   merna verify  --maps DIR --world DIR [--ref DIR] [--json]
//!   merna bench   --maps DIR [--threads N] [--levels 1,3,6,9] [--verify] [--ref DIR] [--json]
//!   merna info    --maps DIR [--json]
//!   merna serve   [--addr 127.0.0.1:7878]
//!
//! The HTTP API exposes `GET /health`, `POST /export`, `GET /status`, `POST /cancel`.

use merna_core::{
    export, verify, ExportOptions, ExportReport, Progress, VerifyOptions, VerifyReport, VERSION,
};
use serde_json::{json, Value as Json};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

const HELP: &str = "\
merna — streaming map -> Minecraft Java (Anvil) exporter

USAGE:
  merna export  --maps DIR --out DIR [options]
  merna verify  --maps DIR --world DIR [--ref DIR] [--json]
  merna bench   --maps DIR [--threads N] [--levels 1,3,6,9] [--json]
  merna info    --maps DIR [--json]
  merna serve   [--addr 127.0.0.1:7878]

EXPORT OPTIONS:
  --maps DIR            maps directory (height/water/materials/biomes.png + meta.js)
  --out DIR             output world directory (region/*.mca + level.dat)
  --threads N           worker threads (default: logical cores)
  --compression 1..12   libdeflate zlib level (default 6)
  --region X,Z          export only this region (repeatable)
  --range X1,Z1,X2,Z2   export only regions in this inclusive range
  --force               re-export regions whose .mca already exists
  --seed N              world seed for level.dat (default: FNV-1a of scene id)
  --name NAME           LevelName for level.dat (default: scene id)
  --level-template FILE custom level.dat template (gzip NBT)
  --no-level            do not write level.dat
  --verify              verify the exported world against the maps afterwards
  --ref DIR             WorldPainter reference world for verify
  --json                machine-readable output

HTTP API (merna serve):
  GET  /health          service info
  POST /export          JSON ExportOptions body -> starts a job, returns {id, state}
  GET  /status[?id=N]   job progress / result
  POST /cancel?id=N     request cancellation
";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Err(e) = run(&args) {
        eprintln!("merna: {e}");
        std::process::exit(1);
    }
}

fn run(args: &[String]) -> Result<(), String> {
    if args.is_empty() {
        print!("{HELP}");
        return Ok(());
    }
    let cmd = args[0].as_str();
    let rest = &args[1..];
    match cmd {
        "export" => cmd_export(rest),
        "verify" => cmd_verify(rest),
        "bench" => cmd_bench(rest),
        "info" => cmd_info(rest),
        "serve" => cmd_serve(rest),
        "help" | "-h" | "--help" => {
            print!("{HELP}");
            Ok(())
        }
        "version" | "-V" | "--version" => {
            println!("merna {VERSION}");
            Ok(())
        }
        // Allow `merna --maps DIR --out DIR ...` as shorthand for export.
        _ if cmd.starts_with("--") => cmd_export(args),
        other => Err(format!("unknown subcommand {other:?} (try `merna help`)")),
    }
}

// ---------------------------------------------------------------------------
// Argument parsing helpers
// ---------------------------------------------------------------------------

struct Flags {
    values: Vec<(String, String)>,
    bools: Vec<String>,
}

impl Flags {
    fn parse(args: &[String], with_value: &[&str]) -> Result<Flags, String> {
        let mut values = Vec::new();
        let mut bools = Vec::new();
        let mut i = 0usize;
        while i < args.len() {
            let a = &args[i];
            if !a.starts_with("--") {
                return Err(format!("unexpected argument {a:?}"));
            }
            let (key, inline) = match a.split_once('=') {
                Some((k, v)) => (k.to_string(), Some(v.to_string())),
                None => (a.clone(), None),
            };
            if with_value.contains(&key.as_str()) {
                let v = match inline {
                    Some(v) => v,
                    None => {
                        i += 1;
                        args.get(i)
                            .cloned()
                            .ok_or_else(|| format!("{key} needs a value"))?
                    }
                };
                values.push((key, v));
            } else {
                bools.push(key);
            }
            i += 1;
        }
        Ok(Flags { values, bools })
    }

    fn has(&self, key: &str) -> bool {
        self.bools.iter().any(|b| b == key) || self.values.iter().any(|(k, _)| k == key)
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.values
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
    }

    fn all(&self, key: &str) -> Vec<&str> {
        self.values
            .iter()
            .filter(|(k, _)| k == key)
            .map(|(_, v)| v.as_str())
            .collect()
    }

    fn allowed(&self, known: &[&str]) -> Result<(), String> {
        for (k, _) in &self.values {
            if !known.contains(&k.as_str()) {
                return Err(format!("unknown option {k}"));
            }
        }
        for k in &self.bools {
            if !known.contains(&k.as_str()) {
                return Err(format!("unknown option {k}"));
            }
        }
        Ok(())
    }
}

fn parse_i32_pair(s: &str, what: &str) -> Result<(i32, i32), String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 2 {
        return Err(format!("{what}: expected X,Z but got {s:?}"));
    }
    let a = parts[0]
        .trim()
        .parse::<i32>()
        .map_err(|_| format!("{what}: bad number {:?}", parts[0]))?;
    let b = parts[1]
        .trim()
        .parse::<i32>()
        .map_err(|_| format!("{what}: bad number {:?}", parts[1]))?;
    Ok((a, b))
}

fn parse_i32_quad(s: &str, what: &str) -> Result<((i32, i32), (i32, i32)), String> {
    let parts: Vec<&str> = s.split(',').collect();
    if parts.len() != 4 {
        return Err(format!("{what}: expected X1,Z1,X2,Z2 but got {s:?}"));
    }
    let mut n = [0i32; 4];
    for (i, p) in parts.iter().enumerate() {
        n[i] = p
            .trim()
            .parse::<i32>()
            .map_err(|_| format!("{what}: bad number {:?}", p))?;
    }
    Ok(((n[0], n[1]), (n[2], n[3])))
}

fn parse_options(args: &[String]) -> Result<(ExportOptions, Flags), String> {
    let known = [
        "--maps",
        "--out",
        "--threads",
        "--compression",
        "--region",
        "--range",
        "--force",
        "--seed",
        "--name",
        "--level-template",
        "--no-level",
        "--verify",
        "--ref",
        "--json",
    ];
    let f = Flags::parse(
        args,
        &[
            "--maps",
            "--out",
            "--threads",
            "--compression",
            "--region",
            "--range",
            "--seed",
            "--name",
            "--level-template",
            "--ref",
        ],
    )?;
    f.allowed(&known)?;
    let maps = f.get("--maps").ok_or("missing --maps DIR")?;
    let out = f.get("--out").ok_or("missing --out DIR")?;
    let mut o = ExportOptions::new(maps, out);
    if let Some(t) = f.get("--threads") {
        o.threads = Some(t.parse().map_err(|_| format!("bad --threads {t:?}"))?);
    }
    if let Some(c) = f.get("--compression") {
        o.compression = c.parse().map_err(|_| format!("bad --compression {c:?}"))?;
    }
    for r in f.all("--region") {
        o.regions.push(parse_i32_pair(r, "--region")?);
    }
    if let Some(r) = f.get("--range") {
        o.region_range = Some(parse_i32_quad(r, "--range")?);
    }
    if let Some(s) = f.get("--seed") {
        o.seed = Some(s.parse().map_err(|_| format!("bad --seed {s:?}"))?);
    }
    if let Some(n) = f.get("--name") {
        o.level_name = Some(n.to_string());
    }
    if let Some(p) = f.get("--level-template") {
        o.level_template = Some(PathBuf::from(p));
    }
    o.force = f.has("--force");
    o.no_level = f.has("--no-level");
    Ok((o, f))
}

// ---------------------------------------------------------------------------
// export
// ---------------------------------------------------------------------------

fn print_progress(p: &Progress) {
    if p.phase == "done" {
        return;
    }
    let pct = if p.regions_total > 0 {
        p.regions_done as f64 * 100.0 / p.regions_total as f64
    } else {
        100.0
    };
    eprintln!(
        "[{:>5.1}%] regions {}/{} ({} skipped)  chunks {}  {:.1} MB  {:.2} s",
        pct,
        p.regions_done,
        p.regions_total,
        p.regions_skipped,
        p.chunks_done,
        p.bytes_written as f64 / (1024.0 * 1024.0),
        p.elapsed_ms / 1000.0
    );
}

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
        if r.level_dat { "written" } else { "not written" },
        r.spawn.0,
        r.spawn.1,
        r.spawn.2,
        r.seed,
        r.threads,
        r.compression
    );
}

fn cmd_export(args: &[String]) -> Result<(), String> {
    let (o, f) = parse_options(args)?;
    let json_out = f.has("--json");
    let do_verify = f.has("--verify");
    let reference = f.get("--ref").map(PathBuf::from);
    let cb = |p: &Progress| print_progress(p);
    let progress: Option<&(dyn Fn(&Progress) + Send + Sync)> = if json_out { None } else { Some(&cb) };
    let report = export(&o, progress, None).map_err(|e| e.to_string())?;
    let vrep = if do_verify {
        Some(
            verify(&VerifyOptions {
                maps: o.maps.clone(),
                world: o.out.clone(),
                reference: reference.clone(),
            })
            .map_err(|e| e.to_string())?,
        )
    } else {
        None
    };

    if json_out {
        let mut v = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        if let Some(vr) = &vrep {
            v["verify"] = serde_json::to_value(vr).map_err(|e| e.to_string())?;
        }
        println!("{}", serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?);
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

fn cmd_verify(args: &[String]) -> Result<(), String> {
    let known = ["--maps", "--world", "--ref", "--json"];
    let f = Flags::parse(args, &["--maps", "--world", "--ref"])?;
    f.allowed(&known)?;
    let maps = f.get("--maps").ok_or("missing --maps DIR")?;
    let world = f.get("--world").ok_or("missing --world DIR")?;
    let opts = VerifyOptions {
        maps: PathBuf::from(maps),
        world: PathBuf::from(world),
        reference: f.get("--ref").map(PathBuf::from),
    };
    let rep = verify(&opts).map_err(|e| e.to_string())?;
    if f.has("--json") {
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

fn cmd_bench(args: &[String]) -> Result<(), String> {
    let known = [
        "--maps", "--threads", "--levels", "--compression", "--verify", "--ref", "--json", "--keep",
    ];
    let f = Flags::parse(args, &["--maps", "--threads", "--levels", "--compression", "--ref"])?;
    f.allowed(&known)?;
    let maps = PathBuf::from(f.get("--maps").ok_or("missing --maps DIR")?);
    let threads: Option<usize> = match f.get("--threads") {
        Some(t) => Some(t.parse().map_err(|_| format!("bad --threads {t:?}"))?),
        None => None,
    };
    let levels: Vec<i32> = match f.get("--levels") {
        Some(s) => s
            .split(',')
            .map(|x| x.trim().parse::<i32>().map_err(|_| format!("bad level {x:?}")))
            .collect::<Result<_, _>>()?,
        None => match f.get("--compression") {
            Some(c) => vec![c.parse().map_err(|_| format!("bad --compression {c:?}"))?],
            None => vec![1, 3, 6, 9],
        },
    };
    let json_out = f.has("--json");
    let do_verify = f.has("--verify");
    let reference = f.get("--ref").map(PathBuf::from);
    let keep = f.has("--keep");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let base = std::env::temp_dir().join(format!("merna-bench-{stamp}"));
    let logical = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(0);

    let mut results: Vec<Json> = Vec::new();
    let mut failed = false;
    for &level in &levels {
        let out = base.join(format!("l{level}"));
        let mut o = ExportOptions::new(&maps, &out);
        o.threads = threads;
        o.compression = level;
        o.force = true;
        let report = export(&o, None, None).map_err(|e| e.to_string())?;
        let mut entry = serde_json::to_value(&report).map_err(|e| e.to_string())?;
        if do_verify {
            let vr = verify(&VerifyOptions {
                maps: maps.clone(),
                world: out.clone(),
                reference: reference.clone(),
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
        if !keep {
            let _ = std::fs::remove_dir_all(&out);
        }
    }
    if !keep {
        let _ = std::fs::remove_dir_all(&base);
    }

    if json_out {
        let v = json!({
            "scene": results.first().and_then(|r| r.get("scene")).cloned().unwrap_or(Json::Null),
            "map_width": results.first().and_then(|r| r.get("map_width")).cloned().unwrap_or(Json::Null),
            "map_height": results.first().and_then(|r| r.get("map_height")).cloned().unwrap_or(Json::Null),
            "logical_cpus": logical,
            "threads": results.first().and_then(|r| r.get("threads")).cloned().unwrap_or(Json::Null),
            "runs": results,
        });
        println!("{}", serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?);
    } else {
        println!(
            "logical CPUs: {}  threads: {}",
            logical,
            threads.map(|t| t.to_string()).unwrap_or_else(|| "auto".into())
        );
        println!(
            "{:<6} {:>10} {:>12} {:>10} {:>10}",
            "level", "ms", "chunks/s", "MB", "chunks"
        );
        for r in &results {
            let ms = r["elapsed_ms"].as_f64().unwrap_or(0.0);
            let chunks = r["chunks"].as_u64().unwrap_or(0);
            let bytes = r["bytes_written"].as_u64().unwrap_or(0);
            let cps = r["chunks_per_sec"].as_f64().unwrap_or(0.0);
            println!(
                "{:<6} {:>10.0} {:>12.0} {:>10.2} {:>10}",
                r["compression"].as_i64().unwrap_or(0),
                ms,
                cps,
                bytes as f64 / (1024.0 * 1024.0),
                chunks,
            );
            if do_verify {
                println!(
                    "       verify_ok={} block_mismatches={} ref_ok={} (top_h={}, top_b={}, mesa_skipped={}, water={}, biome={})",
                    r["verify_ok"],
                    r["block_mismatches"],
                    r.get("ref_ok").map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
                    r.get("ref_top_height_mismatches").map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
                    r.get("ref_top_block_mismatches").map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
                    r.get("ref_mesa_strata_skipped").map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
                    r.get("ref_water_top_mismatches").map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
                    r.get("ref_biome_cell_mismatches").map(|v| v.to_string()).unwrap_or_else(|| "-".into()),
                );
            }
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

fn cmd_info(args: &[String]) -> Result<(), String> {
    let f = Flags::parse(args, &["--maps"])?;
    f.allowed(&["--maps", "--json"])?;
    let dir = PathBuf::from(f.get("--maps").ok_or("missing --maps DIR")?);
    let meta = merna_core::SceneMeta::load(&dir).map_err(|e| e.to_string())?;
    let mut files = Vec::new();
    for name in ["height.png", "water.png", "materials.png", "biomes.png"] {
        let p = dir.join(name);
        let size = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
        let dims = merna_core::png::RowReader::open(&p)
            .map(|r| (r.width(), r.height()))
            .unwrap_or((0, 0));
        files.push(json!({"name": name, "bytes": size, "width": dims.0, "height": dims.1}));
    }
    let v = json!({
        "id": meta.id,
        "title": meta.title,
        "width": meta.width,
        "height": meta.height,
        "hoff": meta.hoff,
        "hmin": meta.hmin,
        "hmax": meta.hmax,
        "terrain": meta.terrain,
        "biomes": meta.biomes,
        "files": files,
    });
    if f.has("--json") {
        println!("{}", serde_json::to_string_pretty(&v).map_err(|e| e.to_string())?);
    } else {
        println!("scene: {} ({})", meta.id, meta.title);
        println!(
            "  size: {}x{}  hoff: {}  hmin: {}  hmax: {}",
            meta.width, meta.height, meta.hoff, meta.hmin, meta.hmax
        );
        println!("  terrain: {}", meta.terrain.join(", "));
        let bs: Vec<String> = meta
            .biomes
            .iter()
            .map(|b| format!("{}={} ({})", b.key, b.id, b.name))
            .collect();
        println!("  biomes: {}", bs.join(", "));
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

// ---------------------------------------------------------------------------
// HTTP API
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Job {
    id: u64,
    state: String,
    opts: ExportOptions,
    progress: Progress,
    report: Option<ExportReport>,
    error: Option<String>,
    cancel: merna_core::CancelToken,
}

type Jobs = Arc<Mutex<Vec<Job>>>;

fn job_json(j: &Job) -> Json {
    json!({
        "id": j.id,
        "state": j.state,
        "scene": j.opts.maps.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default(),
        "maps": j.opts.maps,
        "out": j.opts.out,
        "progress": j.progress,
        "report": j.report,
        "error": j.error,
    })
}

fn cmd_serve(args: &[String]) -> Result<(), String> {
    let f = Flags::parse(args, &["--addr"])?;
    f.allowed(&["--addr"])?;
    let addr = f.get("--addr").unwrap_or("127.0.0.1:7878");
    let listener = TcpListener::bind(addr).map_err(|e| format!("cannot bind {addr}: {e}"))?;
    let local = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_else(|_| addr.to_string());
    eprintln!("merna {VERSION} API listening on http://{local}");
    eprintln!("  GET  /health   POST /export   GET /status[?id=N]   POST /cancel?id=N");

    let jobs: Jobs = Arc::new(Mutex::new(Vec::new()));
    let next_id = Arc::new(Mutex::new(1u64));

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                eprintln!("accept error: {e}");
                continue;
            }
        };
        let jobs = jobs.clone();
        let next_id = next_id.clone();
        std::thread::spawn(move || {
            if let Err(e) = handle_conn(stream, jobs, next_id) {
                eprintln!("connection error: {e}");
            }
        });
    }
    Ok(())
}

fn handle_conn(mut stream: TcpStream, jobs: Jobs, next_id: Arc<Mutex<u64>>) -> Result<(), String> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|e| e.to_string())?);
    let mut line = String::new();
    if reader.read_line(&mut line).map_err(|e| e.to_string())? == 0 {
        return Ok(());
    }
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 2 {
        return respond(&mut stream, 400, &json!({"error": "bad request line"}));
    }
    let method = parts[0].to_uppercase();
    let target = parts[1].to_string();
    let (path, query) = match target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (target.as_str(), ""),
    };
    let mut content_len = 0usize;
    loop {
        line.clear();
        let n = reader.read_line(&mut line).map_err(|e| e.to_string())?;
        if n == 0 || line == "\r\n" || line == "\n" {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
    }
    let mut body = vec![0u8; content_len];
    if content_len > 0 {
        reader.read_exact(&mut body).map_err(|e| e.to_string())?;
    }

    match (method.as_str(), path) {
        ("GET", "/health") => respond(
            &mut stream,
            200,
            &json!({
                "ok": true,
                "service": "merna",
                "version": VERSION,
                "endpoints": ["GET /health", "POST /export", "GET /status", "POST /cancel"],
            }),
        ),
        ("POST", "/export") => {
            let opts: ExportOptions = match serde_json::from_slice(&body) {
                Ok(o) => o,
                Err(e) => return respond(&mut stream, 400, &json!({"error": format!("invalid JSON options: {e}")})),
            };
            if !opts.maps.is_dir() {
                return respond(
                    &mut stream,
                    400,
                    &json!({"error": format!("maps directory not found: {}", opts.maps.display())}),
                );
            }
            let id = {
                let mut n = next_id.lock().map_err(|e| e.to_string())?;
                let id = *n;
                *n += 1;
                id
            };
            let cancel = merna_core::CancelToken::new();
            let job = Job {
                id,
                state: "running".into(),
                opts: opts.clone(),
                progress: Progress {
                    phase: "queued",
                    ..Default::default()
                },
                report: None,
                error: None,
                cancel: cancel.clone(),
            };
            jobs.lock().map_err(|e| e.to_string())?.push(job);

            let jobs2 = jobs.clone();
            std::thread::spawn(move || {
                let jobs_cb = jobs2.clone();
                let cb = move |p: &Progress| {
                    if let Ok(mut list) = jobs_cb.lock() {
                        if let Some(j) = list.iter_mut().find(|j| j.id == id) {
                            j.progress = p.clone();
                        }
                    }
                };
                let res = export(&opts, Some(&cb), Some(&cancel));
                if let Ok(mut list) = jobs2.lock() {
                    if let Some(j) = list.iter_mut().find(|j| j.id == id) {
                        match res {
                            Ok(rep) => {
                                j.state = "done".into();
                                j.report = Some(rep);
                            }
                            Err(e) => {
                                let msg = e.to_string();
                                j.state = if msg == "cancelled" { "cancelled".into() } else { "error".into() };
                                j.error = Some(msg);
                            }
                        }
                    }
                }
            });

            respond(
                &mut stream,
                202,
                &json!({"id": id, "state": "running", "status_url": format!("/status?id={id}")}),
            )
        }
        ("GET", "/status") => {
            let id = query_param(query, "id").and_then(|s| s.parse::<u64>().ok());
            let list = jobs.lock().map_err(|e| e.to_string())?;
            match id {
                Some(id) => match list.iter().find(|j| j.id == id) {
                    Some(j) => respond(&mut stream, 200, &job_json(j)),
                    None => respond(&mut stream, 404, &json!({"error": format!("no job {id}")})),
                },
                None => {
                    let arr: Vec<Json> = list.iter().map(job_json).collect();
                    respond(&mut stream, 200, &json!({"jobs": arr}))
                }
            }
        }
        ("POST", "/cancel") => {
            let id = query_param(query, "id").and_then(|s| s.parse::<u64>().ok());
            let mut list = jobs.lock().map_err(|e| e.to_string())?;
            let Some(id) = id else {
                return respond(&mut stream, 400, &json!({"error": "missing ?id=N"}));
            };
            match list.iter_mut().find(|j| j.id == id) {
                Some(j) => {
                    j.cancel.cancel();
                    respond(&mut stream, 200, &json!({"id": id, "state": j.state, "cancel_requested": true}))
                }
                None => respond(&mut stream, 404, &json!({"error": format!("no job {id}")})),
            }
        }
        _ => respond(&mut stream, 404, &json!({"error": "not found"})),
    }
}

fn query_param<'a>(query: &'a str, key: &str) -> Option<&'a str> {
    for kv in query.split('&') {
        if let Some((k, v)) = kv.split_once('=') {
            if k == key {
                return Some(v);
            }
        }
    }
    None
}

fn respond(stream: &mut TcpStream, status: u16, body: &Json) -> Result<(), String> {
    let reason = match status {
        200 => "OK",
        202 => "Accepted",
        400 => "Bad Request",
        404 => "Not Found",
        500 => "Internal Server Error",
        _ => "OK",
    };
    let text = serde_json::to_string_pretty(body).unwrap_or_else(|_| "{}".into());
    let head = format!(
        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json; charset=utf-8\r\nContent-Length: {}\r\nAccess-Control-Allow-Origin: *\r\nConnection: close\r\n\r\n",
        text.len()
    );
    stream.write_all(head.as_bytes()).map_err(|e| e.to_string())?;
    stream.write_all(text.as_bytes()).map_err(|e| e.to_string())?;
    stream.flush().map_err(|e| e.to_string())?;
    Ok(())
}
