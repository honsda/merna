//! Crash-recovery backup and dirty-session lock management.
//!
//! While an edited world has unsaved changes, [`write_backup`] periodically snapshots a baked
//! scene into `%LOCALAPPDATA%/merna/recovery/scene` alongside a `session.lock` marker. A clean
//! exit removes both via [`clear_recovery`]; if the process crashes or is killed, the next launch
//! finds them with [`check_recovery`] and offers to load, save, open, or discard the backup.

use crate::world::WorldMap;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct LockMeta {
    title: String,
    saved_dir: Option<String>,
    width: u32,
    height: u32,
    timestamp_secs: u64,
}

/// Metadata for a crash-recovery backup found on startup.
#[derive(Clone, Debug)]
pub struct RecoveryInfo {
    pub title: String,
    pub saved_dir: Option<PathBuf>,
    pub width: u32,
    pub height: u32,
    pub scene_dir: PathBuf,
}

/// Default per-user recovery folder (`%LOCALAPPDATA%/merna/recovery` on Windows).
pub fn default_root() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("merna")
        .join("recovery")
}

/// Return recovery metadata if an unclean-exit lock and scene backup are both present.
pub fn check_recovery(root: &Path) -> Option<RecoveryInfo> {
    let lock_path = root.join("session.lock");
    let scene_dir = root.join("scene");
    if !lock_path.is_file() || !scene_dir.join("height.png").is_file() {
        return None;
    }
    let raw = std::fs::read_to_string(&lock_path).ok()?;
    let meta: LockMeta = serde_json::from_str(&raw).ok()?;
    Some(RecoveryInfo {
        title: meta.title,
        saved_dir: meta.saved_dir.map(PathBuf::from),
        width: meta.width,
        height: meta.height,
        scene_dir,
    })
}

/// Write a recovery scene and lock file into `root` using an atomic scene-folder swap.
pub fn write_backup(
    root: &Path,
    world: &WorldMap,
    saved_dir: Option<&Path>,
) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| format!("create recovery dir: {e}"))?;
    let tmp_scene = root.join("scene.tmp");
    let scene_dir = root.join("scene");
    if tmp_scene.exists() {
        let _ = std::fs::remove_dir_all(&tmp_scene);
    }
    world.save(&tmp_scene)?;
    if scene_dir.exists() {
        std::fs::remove_dir_all(&scene_dir).map_err(|e| format!("replace recovery scene: {e}"))?;
    }
    std::fs::rename(&tmp_scene, &scene_dir).map_err(|e| format!("commit recovery scene: {e}"))?;

    let timestamp_secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let meta = LockMeta {
        title: if world.title.trim().is_empty() {
            "Untitled".into()
        } else {
            world.title.clone()
        },
        saved_dir: saved_dir.map(|p| p.display().to_string()),
        width: world.width,
        height: world.height,
        timestamp_secs,
    };
    let json = serde_json::to_string_pretty(&meta).map_err(|e| format!("encode lock: {e}"))?;
    std::fs::write(root.join("session.lock"), json).map_err(|e| format!("write lock: {e}"))?;
    Ok(())
}

/// Remove the lock file and any staged recovery scene (called on clean exit or discard).
pub fn clear_recovery(root: &Path) {
    let _ = std::fs::remove_file(root.join("session.lock"));
    let _ = std::fs::remove_dir_all(root.join("scene"));
    let _ = std::fs::remove_dir_all(root.join("scene.tmp"));
}

/// Recursively copy a recovery scene folder to `dst` so the user can save it anywhere.
pub fn copy_dir_all(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dst).map_err(|e| format!("create {}: {e}", dst.display()))?;
    let entries = std::fs::read_dir(src).map_err(|e| format!("read {}: {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let ty = entry.file_type().map_err(|e| format!("file type: {e}"))?;
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &target)?;
        } else {
            std::fs::copy(entry.path(), &target)
                .map_err(|e| format!("copy {}: {e}", target.display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("merna_recovery_test_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        p
    }

    #[test]
    fn write_check_copy_and_clear_roundtrip() {
        let root = temp_root("roundtrip");
        let mut w = WorldMap::new_flat("t", "Recovery Test", 32, 24, 64, 0, 0);
        w.heights[0] = 72.0;

        assert!(check_recovery(&root).is_none());
        let saved = PathBuf::from("C:/temp/my_scene");
        write_backup(&root, &w, Some(&saved)).expect("write backup");

        let info = check_recovery(&root).expect("recovery should be detected");
        assert_eq!(info.title, "Recovery Test");
        assert_eq!(info.width, 32);
        assert_eq!(info.height, 24);
        assert_eq!(info.saved_dir.as_deref(), Some(saved.as_path()));
        assert!(info.scene_dir.join("height.png").is_file());

        let export_dst = temp_root("copy_dst");
        copy_dir_all(&info.scene_dir, &export_dst).expect("copy backup");
        assert!(export_dst.join("height.png").is_file());

        clear_recovery(&root);
        assert!(check_recovery(&root).is_none());

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&export_dst);
    }
}
