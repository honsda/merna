//! `merna install` / `merna uninstall`: put merna on the user's PATH.
//!
//! `merna install` copies the CLI, the desktop app and the example assets into a per-user
//! directory (`%LOCALAPPDATA%\Programs\merna` on Windows), prepends that directory to the user
//! `PATH` in `HKCU\Environment` (so a new terminal resolves `merna` to this build), adds a Start
//! Menu shortcut and registers an "Apps & features" uninstall entry. `merna uninstall` reverses
//! all of it. No administrator rights and no third-party installer runtime are needed.

use clap::Args;
use std::path::{Path, PathBuf};

/// Registry key holding the per-user environment (including `Path`).
#[cfg(windows)]
const ENV_KEY: &str = r"Environment";
/// Registry key of the "Apps & features" entry.
const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\merna";

#[derive(Args, Debug)]
pub struct InstallArgs {
    /// Install directory (default: %LOCALAPPDATA%\Programs\merna)
    #[arg(long, value_name = "DIR")]
    pub dir: Option<PathBuf>,
    /// Do not add the install directory to the user PATH
    #[arg(long)]
    pub no_path: bool,
    /// Do not create a Start Menu shortcut
    #[arg(long)]
    pub no_shortcut: bool,
}

#[derive(Args, Debug)]
pub struct UninstallArgs {
    /// Installation directory to remove (default: the recorded install location)
    #[arg(long, value_name = "DIR")]
    pub dir: Option<PathBuf>,
    /// Leave the user PATH unchanged
    #[arg(long)]
    pub keep_path: bool,
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

pub fn cmd_install(a: InstallArgs) -> Result<(), String> {
    let cur_exe = std::env::current_exe()
        .map_err(|e| format!("cannot locate the running merna executable: {e}"))?;
    let src_dir = cur_exe
        .parent()
        .map(Path::to_path_buf)
        .ok_or("cannot locate the directory containing the merna executable")?;
    let dest = match &a.dir {
        Some(d) => absolute(d)?,
        None => default_install_dir(),
    };
    let (exe_name, gui_name) = binary_names();

    println!(
        "Installing merna {} into {}",
        merna_core::VERSION,
        dest.display()
    );
    std::fs::create_dir_all(&dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;

    let exe_dest = dest.join(exe_name);
    if copy_file_if_needed(&cur_exe, &exe_dest)? {
        println!("  {exe_name}");
    }

    let gui_installed = match find_resource(&src_dir, gui_name) {
        Some(src) => {
            copy_file_if_needed(&src, &dest.join(gui_name))?;
            println!("  {gui_name}");
            true
        }
        None => {
            println!("  note: {gui_name} was not found next to {exe_name}; installed the CLI only");
            false
        }
    };

    for dir_name in ["brushes", "examples"] {
        if let Some(src) = find_resource(&src_dir, dir_name) {
            if src.is_dir() {
                let n = copy_tree(&src, &dest.join(dir_name))?;
                println!("  {dir_name}/ ({n} files)");
            }
        }
    }
    for file_name in ["LICENSE", "NOTICE", "README.txt"] {
        if let Some(src) = find_resource(&src_dir, file_name) {
            if src.is_file() && copy_file_if_needed(&src, &dest.join(file_name))? {
                println!("  {file_name}");
            }
        }
    }

    #[cfg(windows)]
    {
        if a.no_path {
            println!("\nPATH: skipped (--no-path)");
        } else {
            match win::add_to_user_path(&dest) {
                Ok(true) => {
                    println!(
                        "\nPATH: added {} to the user PATH (new terminals only)",
                        dest.display()
                    );
                    win::broadcast_environment_change();
                }
                Ok(false) => println!(
                    "\nPATH: {} is already first on the user PATH",
                    dest.display()
                ),
                Err(e) => {
                    return Err(format!(
                        "the files were installed, but the user PATH could not be updated: {e}"
                    ))
                }
            }
        }
        if a.no_shortcut {
            println!("Start Menu shortcut: skipped (--no-shortcut)");
        } else if gui_installed {
            match win::create_start_menu_shortcut(&dest.join(gui_name)) {
                Ok(Some(lnk)) => println!("Start Menu shortcut: {}", lnk.display()),
                Ok(None) => println!("Start Menu shortcut: skipped (APPDATA is not set)"),
                Err(e) => println!("warning: could not create the Start Menu shortcut: {e}"),
            }
        } else {
            println!("Start Menu shortcut: skipped (merna-gui is not installed)");
        }
        match win::write_uninstall_entry(&dest) {
            Ok(()) => println!("Uninstall entry: Settings > Apps > Installed apps > merna"),
            Err(e) => println!("warning: could not register the uninstall entry: {e}"),
        }
    }

    #[cfg(not(windows))]
    {
        if !a.no_path {
            println!(
                "\nAdd {} to your PATH in your shell profile so `merna` is found from any terminal",
                dest.display()
            );
        }
    }

    println!(
        "\nInstalled merna {} to {}",
        merna_core::VERSION,
        dest.display()
    );
    println!(
        "Open a new terminal and run `merna --version`; `merna` lists the CLI commands, \
         `merna gui` opens the desktop editor."
    );
    Ok(())
}

pub fn cmd_uninstall(a: UninstallArgs) -> Result<(), String> {
    let dir = match &a.dir {
        Some(d) => absolute(d)?,
        None => recorded_install_dir().unwrap_or_else(default_install_dir),
    };
    println!("Uninstalling merna from {}", dir.display());

    #[cfg(windows)]
    {
        if win::delete_start_menu_shortcut() {
            println!("  removed the Start Menu shortcut");
        }
        if a.keep_path {
            println!("  PATH: kept (--keep-path)");
        } else {
            match win::remove_from_user_path(&dir) {
                Ok(true) => {
                    println!("  removed {} from the user PATH", dir.display());
                    win::broadcast_environment_change();
                }
                Ok(false) => println!("  {} was not on the user PATH", dir.display()),
                Err(e) => println!("  warning: could not update the user PATH: {e}"),
            }
        }
        match win::delete_uninstall_entry() {
            Ok(true) => println!("  removed the Apps & features entry"),
            Ok(false) => {}
            Err(e) => println!("  warning: could not remove the Apps & features entry: {e}"),
        }
    }
    #[cfg(not(windows))]
    let _ = a.keep_path;

    if !dir.exists() {
        println!("\nNothing to remove: {} does not exist.", dir.display());
        return Ok(());
    }

    let running_inside = std::env::current_exe()
        .ok()
        .map(|exe| path_is_inside(&dir, &exe))
        .unwrap_or(false);
    if running_inside {
        // Windows cannot delete a running executable; let cmd.exe remove the folder after exit.
        schedule_remove_dir(&dir)?;
        println!("  files will be removed in a moment, after this process exits");
    } else {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => println!("  removed {}", dir.display()),
            Err(_) => {
                // Usually a running merna-gui.exe holds its own image open; retry after exit.
                schedule_remove_dir(&dir)?;
                println!(
                    "  some files are in use; removal will finish in a moment (close the editor if it is open)"
                );
            }
        }
    }
    println!("\nUninstalled merna. Open a new terminal to refresh PATH.");
    Ok(())
}

// ---------------------------------------------------------------------------
// Locations and file copying
// ---------------------------------------------------------------------------

fn binary_names() -> (&'static str, &'static str) {
    if cfg!(windows) {
        ("merna.exe", "merna-gui.exe")
    } else {
        ("merna", "merna-gui")
    }
}

/// Default per-user install directory.
pub fn default_install_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            if !local.is_empty() {
                return PathBuf::from(local).join("Programs").join("merna");
            }
        }
    }
    home_dir()
        .map(|h| h.join(".local").join("bin"))
        .unwrap_or_else(|| PathBuf::from(".merna"))
}

fn home_dir() -> Option<PathBuf> {
    ["USERPROFILE", "HOME"]
        .iter()
        .find_map(|k| std::env::var_os(k))
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[cfg(windows)]
fn recorded_install_dir() -> Option<PathBuf> {
    win::recorded_install_dir()
}

#[cfg(not(windows))]
fn recorded_install_dir() -> Option<PathBuf> {
    None
}

fn absolute(p: &Path) -> Result<PathBuf, String> {
    let p = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|e| format!("cannot read the current directory: {e}"))?
            .join(p)
    };
    Ok(normalize_path(&p))
}

/// Resolve `.` and `..` lexically without touching the filesystem.
fn normalize_path(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(c.as_os_str());
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Locate a resource shipped next to the executable. Also checks the repository root when
/// running from `target\release` and the current directory.
fn find_resource(src_dir: &Path, name: &str) -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = vec![src_dir.to_path_buf()];
    if let Some(repo_root) = src_dir.parent().and_then(|p| p.parent()) {
        if !roots.iter().any(|r| r == repo_root) {
            roots.push(repo_root.to_path_buf());
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        if !roots.iter().any(|r| r == &cwd) {
            roots.push(cwd);
        }
    }
    roots.into_iter().map(|r| r.join(name)).find(|p| p.exists())
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => {
            if cfg!(windows) {
                x.to_string_lossy()
                    .eq_ignore_ascii_case(&y.to_string_lossy())
            } else {
                x == y
            }
        }
        _ => a == b,
    }
}

fn copy_file_if_needed(src: &Path, dest: &Path) -> Result<bool, String> {
    if !src.is_file() || same_file(src, dest) {
        return Ok(false);
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    std::fs::copy(src, dest)
        .map_err(|e| format!("cannot copy {} to {}: {e}", src.display(), dest.display()))?;
    Ok(true)
}

fn copy_tree(src: &Path, dest: &Path) -> Result<usize, String> {
    std::fs::create_dir_all(dest).map_err(|e| format!("cannot create {}: {e}", dest.display()))?;
    let mut copied = 0;
    let entries =
        std::fs::read_dir(src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot read {}: {e}", src.display()))?;
        let from = entry.path();
        let to = dest.join(entry.file_name());
        let ty = entry
            .file_type()
            .map_err(|e| format!("cannot inspect {}: {e}", from.display()))?;
        if ty.is_dir() {
            copied += copy_tree(&from, &to)?;
        } else if ty.is_file() && copy_file_if_needed(&from, &to)? {
            copied += 1;
        }
    }
    Ok(copied)
}

fn path_is_inside(dir: &Path, path: &Path) -> bool {
    let norm = |p: &Path| -> String {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = p.to_string_lossy().replace('\\', "/");
        let s = s.trim_end_matches('/').to_string();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    let d = norm(dir);
    let p = norm(path);
    p == d || p.starts_with(&format!("{d}/"))
}

#[cfg(windows)]
fn schedule_remove_dir(dir: &Path) -> Result<(), String> {
    let comspec = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
    // `ping` is the portable delay: cmd.exe starts after this process has exited and has released
    // its executable image, then removes the directory tree.
    let args: Vec<std::ffi::OsString> = vec![
        "/C".into(),
        "ping".into(),
        "-n".into(),
        "3".into(),
        "127.0.0.1".into(),
        ">".into(),
        "nul".into(),
        "&".into(),
        "rmdir".into(),
        "/s".into(),
        "/q".into(),
        dir.as_os_str().to_os_string(),
    ];
    crate::spawn_detached(Path::new(&comspec), &args)
}

#[cfg(not(windows))]
fn schedule_remove_dir(_dir: &Path) -> Result<(), String> {
    Err("cannot schedule a deferred directory removal on this platform".into())
}

// ---------------------------------------------------------------------------
// PATH editing (pure string helpers, unit tested)
// ---------------------------------------------------------------------------

fn path_separator() -> char {
    if cfg!(windows) {
        ';'
    } else {
        ':'
    }
}

/// Expand `%NAME%` references against the current process environment. Unknown names are left
/// untouched. (On Windows environment names are case-insensitive, which `var_os` honours.)
fn expand_percent_vars(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(i) = rest.find('%') {
        out.push_str(&rest[..i]);
        let after = &rest[i + 1..];
        if let Some(j) = after.find('%') {
            let name = &after[..j];
            if !name.is_empty() {
                if let Some(v) = std::env::var_os(name) {
                    out.push_str(&v.to_string_lossy());
                    rest = &after[j + 1..];
                    continue;
                }
            }
            out.push('%');
            rest = after;
        } else {
            out.push('%');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// Canonical form used only for comparisons: forward slashes, no trailing slash, and lowercase
/// on Windows.
fn norm_entry(s: &str) -> String {
    let mut t = s.trim().trim_matches('"').replace('\\', "/");
    while t.len() > 1 && t.ends_with('/') {
        t.pop();
    }
    if cfg!(windows) {
        t = t.to_lowercase();
    }
    t
}

fn entry_matches(entry: &str, dir: &str) -> bool {
    let e = norm_entry(entry);
    let d = norm_entry(dir);
    if e.is_empty() || d.is_empty() {
        return false;
    }
    e == d || norm_entry(&expand_percent_vars(entry)) == norm_entry(&expand_percent_vars(dir))
}

/// Put `dir` first on a PATH string, removing other occurrences of it. Returns `None` when `dir`
/// is already the first entry (nothing to write back).
fn prepend_to_path(path: &str, dir: &str) -> Option<String> {
    let sep = path_separator();
    let entries: Vec<&str> = path.split(sep).filter(|e| !e.trim().is_empty()).collect();
    if let Some(first) = entries.first() {
        if entry_matches(first, dir) {
            return None;
        }
    }
    let mut out = vec![dir.trim().trim_matches('"')];
    out.extend(entries.into_iter().filter(|e| !entry_matches(e, dir)));
    Some(out.join(&sep.to_string()))
}

/// Remove every occurrence of `dir` from a PATH string. `None` when nothing matched.
fn remove_from_path(path: &str, dir: &str) -> Option<String> {
    let sep = path_separator();
    let entries: Vec<&str> = path.split(sep).filter(|e| !e.trim().is_empty()).collect();
    let kept: Vec<&str> = entries
        .iter()
        .copied()
        .filter(|e| !entry_matches(e, dir))
        .collect();
    if kept.len() == entries.len() {
        return None;
    }
    Some(kept.join(&sep.to_string()))
}

// ---------------------------------------------------------------------------
// Windows integration (HKCU registry, Start Menu shortcut, WM_SETTINGCHANGE)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};

    type Hkey = *mut c_void;
    type Lstatus = i32;
    const HKEY_CURRENT_USER: Hkey = (0x8000_0001u32 as i32) as isize as Hkey;
    const KEY_READ: u32 = 0x20019;
    const KEY_WRITE: u32 = 0x20006;
    const REG_SZ: u32 = 1;
    const REG_EXPAND_SZ: u32 = 2;
    const REG_DWORD: u32 = 4;
    const ERROR_SUCCESS: i32 = 0;
    const ERROR_FILE_NOT_FOUND: i32 = 2;
    const HWND_BROADCAST: Hkey = 0xFFFF as isize as Hkey;
    const WM_SETTINGCHANGE: u32 = 0x001A;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    #[link(name = "advapi32")]
    extern "system" {
        fn RegOpenKeyExW(
            hkey: Hkey,
            sub_key: *const u16,
            options: u32,
            sam: u32,
            result: *mut Hkey,
        ) -> Lstatus;
        fn RegCreateKeyExW(
            hkey: Hkey,
            sub_key: *const u16,
            reserved: u32,
            class: *mut u16,
            options: u32,
            sam: u32,
            security: *mut c_void,
            result: *mut Hkey,
            disposition: *mut u32,
        ) -> Lstatus;
        fn RegQueryValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: *mut u32,
            ty: *mut u32,
            data: *mut u8,
            cb: *mut u32,
        ) -> Lstatus;
        fn RegSetValueExW(
            hkey: Hkey,
            value_name: *const u16,
            reserved: u32,
            ty: u32,
            data: *const u8,
            cb: u32,
        ) -> Lstatus;
        fn RegDeleteTreeW(hkey: Hkey, sub_key: *const u16) -> Lstatus;
        fn RegCloseKey(hkey: Hkey) -> Lstatus;
    }

    #[link(name = "user32")]
    extern "system" {
        fn SendMessageTimeoutW(
            hwnd: Hkey,
            msg: u32,
            wparam: usize,
            lparam: isize,
            flags: u32,
            timeout: u32,
            result: *mut usize,
        ) -> isize;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn win_err(op: &str, code: Lstatus) -> String {
        format!("{op} failed: {}", std::io::Error::from_raw_os_error(code))
    }

    fn read_string(subkey: &str, value: &str) -> Result<Option<(String, u32)>, String> {
        let key = wide(subkey);
        let mut hkey: Hkey = std::ptr::null_mut();
        let rc = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, key.as_ptr(), 0, KEY_READ, &mut hkey) };
        if rc == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if rc != ERROR_SUCCESS {
            return Err(win_err("RegOpenKeyExW", rc));
        }
        let name = wide(value);
        let mut ty: u32 = 0;
        let mut cb: u32 = 0;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut ty,
                std::ptr::null_mut(),
                &mut cb,
            )
        };
        if rc == ERROR_FILE_NOT_FOUND {
            unsafe { RegCloseKey(hkey) };
            return Ok(None);
        }
        if rc != ERROR_SUCCESS {
            unsafe { RegCloseKey(hkey) };
            return Err(win_err("RegQueryValueExW", rc));
        }
        let mut buf = vec![0u8; cb as usize + 2];
        let mut cb2 = buf.len() as u32;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                name.as_ptr(),
                std::ptr::null_mut(),
                &mut ty,
                buf.as_mut_ptr(),
                &mut cb2,
            )
        };
        unsafe { RegCloseKey(hkey) };
        if rc != ERROR_SUCCESS {
            return Err(win_err("RegQueryValueExW", rc));
        }
        let units: Vec<u16> = buf[..cb2 as usize]
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        let end = units.iter().position(|&u| u == 0).unwrap_or(units.len());
        Ok(Some((String::from_utf16_lossy(&units[..end]), ty)))
    }

    fn write_bytes(subkey: &str, value: &str, ty: u32, data: &[u8]) -> Result<(), String> {
        let key = wide(subkey);
        let mut hkey: Hkey = std::ptr::null_mut();
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                key.as_ptr(),
                0,
                std::ptr::null_mut(),
                0,
                KEY_WRITE,
                std::ptr::null_mut(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if rc != ERROR_SUCCESS {
            return Err(win_err("RegCreateKeyExW", rc));
        }
        let name = wide(value);
        let rc =
            unsafe { RegSetValueExW(hkey, name.as_ptr(), 0, ty, data.as_ptr(), data.len() as u32) };
        unsafe { RegCloseKey(hkey) };
        if rc != ERROR_SUCCESS {
            return Err(win_err("RegSetValueExW", rc));
        }
        Ok(())
    }

    fn write_string(subkey: &str, value: &str, ty: u32, text: &str) -> Result<(), String> {
        let mut buf = wide(text);
        // SAFETY: `buf` is a live UTF-16 buffer; the byte view is only used during this call.
        let bytes =
            unsafe { std::slice::from_raw_parts(buf.as_mut_ptr() as *const u8, buf.len() * 2) };
        write_bytes(subkey, value, ty, bytes)
    }

    fn write_dword(subkey: &str, value: &str, n: u32) -> Result<(), String> {
        write_bytes(subkey, value, REG_DWORD, &n.to_le_bytes())
    }

    pub(super) fn add_to_user_path(dir: &Path) -> Result<bool, String> {
        let current = read_string(ENV_KEY, "Path")?;
        let (cur, ty) = current.unwrap_or_else(|| (String::new(), REG_EXPAND_SZ));
        let Some(new_path) = prepend_to_path(&cur, &dir.to_string_lossy()) else {
            return Ok(false);
        };
        let ty = if ty == REG_SZ || ty == REG_EXPAND_SZ {
            ty
        } else {
            REG_EXPAND_SZ
        };
        write_string(ENV_KEY, "Path", ty, &new_path)?;
        Ok(true)
    }

    pub(super) fn remove_from_user_path(dir: &Path) -> Result<bool, String> {
        let Some((cur, ty)) = read_string(ENV_KEY, "Path")? else {
            return Ok(false);
        };
        let Some(new_path) = remove_from_path(&cur, &dir.to_string_lossy()) else {
            return Ok(false);
        };
        let ty = if ty == REG_SZ || ty == REG_EXPAND_SZ {
            ty
        } else {
            REG_EXPAND_SZ
        };
        write_string(ENV_KEY, "Path", ty, &new_path)?;
        Ok(true)
    }

    pub(super) fn broadcast_environment_change() {
        let env = wide("Environment");
        let mut result: usize = 0;
        // SAFETY: the pointer is a valid NUL-terminated UTF-16 string for the duration of the call.
        unsafe {
            SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SETTINGCHANGE,
                0,
                env.as_ptr() as isize,
                SMTO_ABORTIFHUNG,
                5000,
                &mut result,
            );
        }
    }

    pub(super) fn recorded_install_dir() -> Option<PathBuf> {
        match read_string(UNINSTALL_KEY, "InstallLocation") {
            Ok(Some((s, _))) if !s.trim().is_empty() => {
                Some(PathBuf::from(s.trim().trim_matches('"')))
            }
            _ => None,
        }
    }

    pub(super) fn write_uninstall_entry(dir: &Path) -> Result<(), String> {
        let version = merna_core::VERSION;
        let exe = dir.join("merna.exe");
        let gui = dir.join("merna-gui.exe");
        let icon = if gui.is_file() { gui } else { exe.clone() };
        write_string(
            UNINSTALL_KEY,
            "DisplayName",
            REG_SZ,
            &format!("merna {version}"),
        )?;
        write_string(UNINSTALL_KEY, "DisplayVersion", REG_SZ, version)?;
        write_string(UNINSTALL_KEY, "Publisher", REG_SZ, "honsda")?;
        write_string(
            UNINSTALL_KEY,
            "InstallLocation",
            REG_SZ,
            &dir.to_string_lossy(),
        )?;
        write_string(
            UNINSTALL_KEY,
            "DisplayIcon",
            REG_SZ,
            &format!("{},0", icon.display()),
        )?;
        write_string(
            UNINSTALL_KEY,
            "UninstallString",
            REG_SZ,
            &format!("\"{}\" uninstall", exe.display()),
        )?;
        write_string(
            UNINSTALL_KEY,
            "URLInfoAbout",
            REG_SZ,
            "https://github.com/honsda/merna",
        )?;
        write_dword(UNINSTALL_KEY, "NoModify", 1)?;
        write_dword(UNINSTALL_KEY, "NoRepair", 1)?;
        Ok(())
    }

    pub(super) fn delete_uninstall_entry() -> Result<bool, String> {
        let key = wide(UNINSTALL_KEY);
        let rc = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, key.as_ptr()) };
        match rc {
            ERROR_SUCCESS => Ok(true),
            ERROR_FILE_NOT_FOUND => Ok(false),
            _ => Err(win_err("RegDeleteTreeW", rc)),
        }
    }

    fn start_menu_shortcut_path() -> Option<PathBuf> {
        let appdata = std::env::var_os("APPDATA")?;
        Some(
            PathBuf::from(appdata)
                .join("Microsoft")
                .join("Windows")
                .join("Start Menu")
                .join("Programs")
                .join("merna.lnk"),
        )
    }

    pub(super) fn create_start_menu_shortcut(target: &Path) -> Result<Option<PathBuf>, String> {
        let Some(lnk) = start_menu_shortcut_path() else {
            return Ok(None);
        };
        if let Some(parent) = lnk.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        let work = target.parent().unwrap_or_else(|| Path::new("."));
        let script = "$ErrorActionPreference='Stop'; \
            $s=(New-Object -ComObject WScript.Shell).CreateShortcut($env:MERNA_LNK_PATH); \
            $s.TargetPath=$env:MERNA_LNK_TARGET; \
            $s.WorkingDirectory=$env:MERNA_LNK_WORK; \
            $s.Description='merna world editor and exporter'; \
            $s.IconLocation=$env:MERNA_LNK_TARGET+',0'; \
            $s.Save()";
        let out = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-Command",
                script,
            ])
            .env("MERNA_LNK_PATH", &lnk)
            .env("MERNA_LNK_TARGET", target)
            .env("MERNA_LNK_WORK", work)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("cannot run powershell.exe: {e}"))?;
        if !out.status.success() {
            let msg = String::from_utf8_lossy(&out.stderr).trim().to_string();
            return Err(if msg.is_empty() {
                format!("powershell.exe exited with {}", out.status)
            } else {
                msg
            });
        }
        if !lnk.is_file() {
            return Err(format!("the shortcut {} was not created", lnk.display()));
        }
        Ok(Some(lnk))
    }

    pub(super) fn delete_start_menu_shortcut() -> bool {
        start_menu_shortcut_path()
            .map(|p| std::fs::remove_file(p).is_ok())
            .unwrap_or(false)
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn j(parts: &[&str]) -> String {
        parts.join(&path_separator().to_string())
    }

    #[test]
    fn prepend_adds_a_missing_directory_first() {
        let path = j(&["C:\\Windows", "C:\\Tools"]);
        let dir = "C:\\Users\\me\\AppData\\Local\\Programs\\merna";
        let got = prepend_to_path(&path, dir).expect("path should change");
        assert_eq!(got, j(&[dir, "C:\\Windows", "C:\\Tools"]));
    }

    #[test]
    fn prepend_is_a_no_op_when_already_first() {
        let dir = "C:\\Users\\me\\AppData\\Local\\Programs\\merna";
        let path = j(&[dir, "C:\\Windows"]);
        assert_eq!(prepend_to_path(&path, dir), None);
        // A trailing slash or different case still counts as the same directory.
        let variant = if cfg!(windows) {
            "c:/users/me/appdata/local/programs/merna/"
        } else {
            "C:\\Users\\me\\AppData\\Local\\Programs\\merna/"
        };
        let path = j(&[variant, "C:\\Windows"]);
        assert_eq!(prepend_to_path(&path, dir), None);
    }

    #[test]
    fn prepend_moves_an_existing_entry_to_the_front_without_duplicates() {
        let dir = "C:\\Users\\me\\AppData\\Local\\Programs\\merna";
        let path = j(&["C:\\Windows", dir, "C:\\Tools", &format!("{dir}\\")]);
        let got = prepend_to_path(path.as_str(), dir).expect("entry should move to front");
        assert_eq!(got, j(&[dir, "C:\\Windows", "C:\\Tools"]));
    }

    #[test]
    fn prepend_into_an_empty_path() {
        assert_eq!(prepend_to_path("", "C:\\merna"), Some("C:\\merna".into()));
    }

    #[test]
    fn remove_drops_every_occurrence_and_reports_when_absent() {
        let dir = "C:\\Users\\me\\AppData\\Local\\Programs\\merna";
        let path = j(&[dir, "C:\\Windows", "C:\\Tools", dir]);
        let got = remove_from_path(&path, dir).expect("entry should be removed");
        assert_eq!(got, j(&["C:\\Windows", "C:\\Tools"]));
        assert_eq!(remove_from_path(&got, dir), None);
    }

    #[test]
    fn path_entries_can_be_written_with_environment_variables() {
        // `%SystemRoot%` is set on Windows; on other platforms use a variable we set ourselves.
        let var = "MERNA_INSTALL_TEST_VAR";
        std::env::set_var(var, "C:\\Users\\me\\AppData\\Local\\Programs");
        let raw = format!("%{var}%\\merna");
        let dir = "C:\\Users\\me\\AppData\\Local\\Programs\\merna";
        let path = j(&[&raw, "C:\\Windows"]);
        assert_eq!(prepend_to_path(&path, dir), None);
        let with_front = j(&["C:\\Windows", &raw]);
        let got = prepend_to_path(&with_front, dir).expect("duplicate should be removed");
        assert_eq!(got, j(&[dir, "C:\\Windows"]));
        assert_eq!(remove_from_path(&path, dir).as_deref(), Some("C:\\Windows"));
        std::env::remove_var(var);
    }

    #[test]
    fn expand_percent_vars_leaves_unknown_names_alone() {
        assert_eq!(
            expand_percent_vars("%MERNA_DEFINITELY_NOT_SET_42%\\x"),
            "%MERNA_DEFINITELY_NOT_SET_42%\\x"
        );
        assert_eq!(expand_percent_vars("plain/path"), "plain/path");
    }

    #[test]
    fn normalize_path_resolves_dots_lexically() {
        let p = normalize_path(Path::new("C:\\a\\b\\..\\c\\.\\d"));
        assert_eq!(p, PathBuf::from("C:\\a\\c\\d"));
    }

    #[test]
    fn path_is_inside_checks_directory_boundaries() {
        let base = std::env::temp_dir().join("merna_install_inside_test");
        let child = base.join("merna.exe");
        let sibling = base.with_file_name("merna_install_inside_test2");
        assert!(path_is_inside(&base, &child));
        assert!(!path_is_inside(&base, &sibling));
    }
}
