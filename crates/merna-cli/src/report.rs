use super::*;

#[cfg(windows)]
pub fn launched_from_explorer() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
    }
    let mut buf = [0u32; 8];
    let n = unsafe { GetConsoleProcessList(buf.as_mut_ptr(), buf.len() as u32) };
    n <= 1
}

#[cfg(not(windows))]
pub fn launched_from_explorer() -> bool {
    false
}

pub fn pause_if_double_clicked() {
    // Never pause when stdin is redirected or piped: only a real double-clicked console waits.
    if launched_from_explorer() && std::io::stdin().is_terminal() {
        println!();
        println!("Press Enter to close this window...");
        let mut line = String::new();
        let _ = std::io::stdin().read_line(&mut line);
    }
}

pub fn progress_bar(quiet: bool) -> Option<ProgressBar> {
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

pub fn spinner(quiet: bool, msg: &'static str) -> Option<ProgressBar> {
    if quiet || !std::io::stderr().is_terminal() {
        return None;
    }
    let pb = ProgressBar::new_spinner();
    pb.set_style(ProgressStyle::with_template("{spinner:.green} {wide_msg}").unwrap());
    pb.enable_steady_tick(Duration::from_millis(100));
    pb.set_message(msg);
    Some(pb)
}

pub fn progress_pct(p: &Progress) -> f64 {
    if p.regions_total == 0 {
        100.0
    } else {
        p.regions_done as f64 * 100.0 / p.regions_total as f64
    }
}

pub fn progress_line(p: &Progress) -> String {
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

pub fn print_export_report(r: &ExportReport) {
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

pub fn print_build_report(r: &merna_build::BuildReport) {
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

pub fn print_verify_report(r: &VerifyReport) {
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

pub fn find_gui() -> Option<PathBuf> {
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

#[cfg(windows)]
pub(crate) fn spawn_detached(exe: &Path, args: &[std::ffi::OsString]) -> Result<(), String> {
    use std::ffi::{c_void, OsStr};
    use std::os::windows::ffi::OsStrExt;

    pub const DETACHED_PROCESS: u32 = 0x0000_0008;
    pub const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;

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

    pub fn quote_arg(arg: &OsStr) -> Vec<u16> {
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
