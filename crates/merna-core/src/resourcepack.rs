//! Best-effort resource pack for custom 16x16 block textures painted in the editor.
//!
//! Minecraft cannot register new blocks from a plain resource pack, so a custom block exported to
//! a world/datapack is its chosen vanilla `base` block. This module writes a 1.18.x resource pack
//! (pack_format 8) that overrides the block textures of that base block with the painted PNG:
//!
//! * `resourcepack/pack.mcmeta`
//! * `resourcepack/assets/minecraft/textures/block/<block>.png`
//!
//! Simple cube blocks map directly (`minecraft:moss_block` -> `moss_block.png`); a small table
//! covers blocks whose top/side textures have their own names (`grass_block`, `podzol`, logs).
//! Textures are read from in-memory pixels when the editor has them, otherwise from `t.file`
//! relative to the scene directory.

use crate::meta::{SceneMeta, TextureDef};
use crate::palette::parse_block;
use crate::png::{write_rgba_png, RowReader};
use serde_json::json;
use std::collections::HashMap;
use std::path::Path;

/// What [`write_resource_pack`] produced.
#[derive(Debug, Clone, Default)]
pub struct ResourcePackReport {
    /// Custom textures whose pixels were found and written.
    pub textures: usize,
    /// Number of PNG files written into `assets/`.
    pub files: usize,
    /// Textures that could not be written (missing PNG, unusable base block, ...).
    pub skipped: Vec<String>,
}

/// Write a resource pack for the custom textures in `meta` into `dir` (normally
/// `<datapack>/resourcepack`). Does nothing when there are no custom textures.
pub fn write_resource_pack(
    dir: &Path,
    meta: &SceneMeta,
    scene_dir: Option<&Path>,
    pixels: Option<&HashMap<String, Vec<u8>>>,
) -> Result<ResourcePackReport, String> {
    let mut report = ResourcePackReport::default();
    if meta.textures.is_empty() {
        return Ok(report);
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("resource pack: cannot create {}: {e}", dir.display()))?;
    write_json(
        &dir.join("pack.mcmeta"),
        &json!({
            "pack": {
                "pack_format": 8,
                "description": format!(
                    "merna custom block textures for {} (Minecraft Java 1.18.x)",
                    meta.id
                ),
            }
        }),
    )?;

    for tex in &meta.textures {
        let name = tex.name.trim();
        if name.is_empty() {
            continue;
        }
        let base = if tex.base.trim().is_empty() {
            "minecraft:stone"
        } else {
            tex.base.trim()
        };
        let def = match parse_block(base) {
            Ok(d) => d,
            Err(e) => {
                report.skipped.push(format!(
                    "texture {:?}: unusable base block {base:?}: {e}",
                    tex.name
                ));
                continue;
            }
        };
        let def_name = def.name.to_ascii_lowercase();
        let (ns, path) = match def_name.split_once(':') {
            Some((ns, path)) => (ns, path),
            None => ("minecraft", def_name.as_str()),
        };
        if ns.is_empty() || path.is_empty() {
            report.skipped.push(format!(
                "texture {:?}: unusable base block {base:?}",
                tex.name
            ));
            continue;
        }
        let targets = block_texture_files(ns, path);
        let Some((w, h, rgba)) = read_pixels(tex, scene_dir, pixels) else {
            report.skipped.push(format!(
                "texture {:?}: no painted pixels (expected textures/{}.png or an in-memory texture)",
                tex.name, name
            ));
            continue;
        };
        for rel in targets {
            let out = dir
                .join("assets")
                .join(ns)
                .join("textures/block")
                .join(&rel);
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).map_err(|e| {
                    format!("resource pack: cannot create {}: {e}", parent.display())
                })?;
            }
            write_rgba_png(&out, w, h, &rgba)?;
            report.files += 1;
        }
        report.textures += 1;
    }
    Ok(report)
}

/// Texture file names (relative to `assets/<namespace>/textures/block/`) overridden for a base
/// block. Most blocks share the block id as their texture name; the multi-texture exceptions
/// listed here get their top and side textures overwritten as well.
pub fn block_texture_files(ns: &str, path: &str) -> Vec<String> {
    let _ = ns;
    let p = path.to_ascii_lowercase();
    match p.as_str() {
        "grass_block" => vec!["grass_block_top.png".into(), "grass_block_side.png".into()],
        "podzol" => vec!["podzol.png".into(), "podzol_side.png".into()],
        "mycelium" => vec!["mycelium.png".into(), "mycelium_side.png".into()],
        "dirt_path" => vec!["dirt_path_top.png".into(), "dirt_path_side.png".into()],
        "snow_block" => vec!["snow.png".into()],
        "red_sandstone" | "sandstone" => {
            vec![format!("{p}.png"), format!("{p}_top.png")]
        }
        _ if p.ends_with("_log") => vec![format!("{p}.png"), format!("{p}_top.png")],
        _ => vec![format!("{p}.png")],
    }
}

/// Look up RGBA pixels for a custom texture: in-memory pixels first, then `scene_dir/t.file`.
fn read_pixels(
    tex: &TextureDef,
    scene_dir: Option<&Path>,
    pixels: Option<&HashMap<String, Vec<u8>>>,
) -> Option<(u32, u32, Vec<u8>)> {
    if let Some(map) = pixels {
        let key = tex.name.trim().to_ascii_lowercase();
        if let Some(data) = map.get(key.as_str()).or_else(|| map.get(tex.name.trim())) {
            if data.len() >= 4 && data.len() % 4 == 0 {
                let count = data.len() / 4;
                let side = (count as f64).sqrt().round() as u32;
                if side > 0 && (side as usize) * (side as usize) == count {
                    return Some((side, side, data.clone()));
                }
            }
        }
    }
    let dir = scene_dir?;
    let rel = if tex.file.trim().is_empty() {
        format!("textures/{}.png", tex.name.trim())
    } else {
        tex.file.trim().to_string()
    };
    let path = Path::new(&rel);
    let path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        dir.join(path)
    };
    let mut rd = RowReader::open(&path).ok()?;
    let (w, h) = (rd.width(), rd.height());
    if w == 0 || h == 0 || w > 1024 || h > 1024 {
        return None;
    }
    let mut rgba = vec![0u8; w as usize * h as usize * 4];
    let stride = w as usize * 4;
    for y in 0..h as usize {
        if !rd
            .read_row_rgba(&mut rgba[y * stride..(y + 1) * stride])
            .ok()?
        {
            return None;
        }
    }
    Some((w, h, rgba))
}

fn write_json(path: &Path, value: &serde_json::Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("resource pack: cannot create {}: {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| format!("resource pack: cannot encode {}: {e}", path.display()))?;
    std::fs::write(path, text)
        .map_err(|e| format!("resource pack: cannot write {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base_blocks_map_to_vanilla_texture_names() {
        assert_eq!(
            block_texture_files("minecraft", "moss_block"),
            vec!["moss_block.png"]
        );
        assert_eq!(
            block_texture_files("minecraft", "grass_block"),
            vec!["grass_block_top.png", "grass_block_side.png"]
        );
        assert_eq!(
            block_texture_files("minecraft", "oak_log"),
            vec!["oak_log.png", "oak_log_top.png"]
        );
        assert_eq!(
            block_texture_files("minecraft", "snow_block"),
            vec!["snow.png"]
        );
    }

    #[test]
    fn writes_painted_pixels_from_memory() {
        let dir = std::env::temp_dir().join(format!("merna-rp-mem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let meta = crate::meta::SceneMeta::parse(
            r#"{"id":"rp","width":16,"height":16,"hoff":0,
                "textures":[{"name":"mossy_rock","file":"textures/mossy_rock.png",
                             "color":[10,20,30],"base":"minecraft:moss_block"}]}"#,
        )
        .unwrap();
        let mut pixels = HashMap::new();
        pixels.insert("mossy_rock".to_string(), vec![200u8; 16 * 16 * 4]);
        let report = write_resource_pack(&dir, &meta, None, Some(&pixels)).unwrap();
        assert_eq!(report.textures, 1);
        assert_eq!(report.files, 1);
        let pack: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("pack.mcmeta")).unwrap())
                .unwrap();
        assert_eq!(pack["pack"]["pack_format"], 8);
        let png = dir.join("assets/minecraft/textures/block/moss_block.png");
        assert!(png.is_file());
        let got = crate::png::read_rgba_png(&png, 16, 16).unwrap().unwrap();
        assert_eq!(got[0], 200);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn reads_png_files_from_scene_dir_and_skips_missing() {
        let dir = std::env::temp_dir().join(format!("merna-rp-files-{}", std::process::id()));
        let scene = dir.join("scene");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(scene.join("textures")).unwrap();
        let mut px = vec![0u8; 16 * 16 * 4];
        for (i, chunk) in px.chunks_mut(4).enumerate() {
            chunk[0] = (i % 256) as u8;
            chunk[1] = 40;
            chunk[2] = 80;
            chunk[3] = 255;
        }
        write_rgba_png(&scene.join("textures/grass.png"), 16, 16, &px).unwrap();
        let meta = crate::meta::SceneMeta::parse(
            r#"{"id":"rp","width":16,"height":16,"hoff":0,
                "textures":[
                  {"name":"grass","file":"textures/grass.png","color":[1,2,3],"base":"minecraft:grass_block"},
                  {"name":"missing","file":"textures/missing.png","color":[1,2,3],"base":"minecraft:sand"}
                ]}"#,
        )
        .unwrap();
        let out = dir.join("resourcepack");
        let report = write_resource_pack(&out, &meta, Some(&scene), None).unwrap();
        assert_eq!(report.textures, 1);
        assert_eq!(report.files, 2);
        assert!(out
            .join("assets/minecraft/textures/block/grass_block_top.png")
            .is_file());
        assert!(out
            .join("assets/minecraft/textures/block/grass_block_side.png")
            .is_file());
        assert!(!out
            .join("assets/minecraft/textures/block/sand.png")
            .is_file());
        assert!(report.skipped.iter().any(|s| s.contains("missing")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_textures_writes_nothing() {
        let dir = std::env::temp_dir().join(format!("merna-rp-none-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let meta = crate::meta::SceneMeta::parse(r#"{"id":"rp","width":16,"height":16,"hoff":0}"#)
            .unwrap();
        let report = write_resource_pack(&dir, &meta, None, None).unwrap();
        assert_eq!(report.textures, 0);
        assert!(!dir.exists());
    }
}
