//! `level.dat` patching: start from the verified 1.18 template (shipped in `assets/level.dat`),
//! update the world name, seed, spawn and timestamp, and gzip it again.

use crate::nbt::{self, Value};
use libdeflater::{CompressionLvl, Compressor, Decompressor};

/// The verified `level.dat` template: a WorldPainter export of a 1.20.5 world (gzip-compressed NBT,
/// DataVersion 3837, `MapHeight` 320). Only `DataVersion`/`Version`/name/seed/spawn are rewritten;
/// the rest of the structure is kept.
pub const DEFAULT_LEVEL_TEMPLATE: &[u8] = include_bytes!("../assets/level.dat");

pub fn gzip_decompress(data: &[u8], limit: usize) -> Result<Vec<u8>, String> {
    let mut d = Decompressor::new();
    let mut cap = 64 * 1024usize;
    loop {
        let mut out = vec![0u8; cap];
        match d.gzip_decompress(data, &mut out) {
            Ok(n) => {
                out.truncate(n);
                return Ok(out);
            }
            Err(libdeflater::DecompressionError::InsufficientSpace) if cap < limit => {
                cap = (cap * 4).min(limit);
            }
            Err(e) => return Err(format!("gzip: {e}")),
        }
    }
}

pub fn gzip_compress(data: &[u8], level: i32) -> Result<Vec<u8>, String> {
    let lvl =
        CompressionLvl::new(level).map_err(|_| format!("invalid compression level {level}"))?;
    let mut c = Compressor::new(lvl);
    let mut out = vec![0u8; c.gzip_compress_bound(data.len())];
    let n = c
        .gzip_compress(data, &mut out)
        .map_err(|e| format!("gzip compress: {e}"))?;
    out.truncate(n);
    Ok(out)
}

#[derive(Debug, Clone)]
pub struct LevelPatch {
    pub level_name: String,
    pub seed: i64,
    /// Spawn block coordinates: feet position (x, y, z) with y = terrain top + 1.
    pub spawn: (i32, i32, i32),
    pub now_ms: i64,
    /// Target `DataVersion`; `None` keeps the template's own version.
    pub data_version: Option<i32>,
    /// `Version.Name` for the target (informational; shown by some tools).
    pub version_name: Option<String>,
}

/// Patch the template and return a gzip-compressed `level.dat`.
pub fn patch_level_dat(template_gz: &[u8], patch: &LevelPatch) -> Result<Vec<u8>, String> {
    let raw = gzip_decompress(template_gz, 64 * 1024 * 1024)?;
    let mut root = nbt::read_compound(&raw)?;

    {
        let data = root
            .get_mut("Data")
            .ok_or_else(|| "level.dat: missing Data compound".to_string())?;
        data.set("LevelName", Value::Str(patch.level_name.clone()));
        data.set("LastPlayed", Value::Long(patch.now_ms));
        data.set("SpawnX", Value::Int(patch.spawn.0));
        data.set("SpawnY", Value::Int(patch.spawn.1));
        data.set("SpawnZ", Value::Int(patch.spawn.2));
        if let Some(dv) = patch.data_version {
            data.set("DataVersion", Value::Int(dv));
            let version = vec![
                ("Id".to_string(), Value::Int(dv)),
                (
                    "Name".to_string(),
                    Value::Str(
                        patch
                            .version_name
                            .clone()
                            .unwrap_or_else(|| format!("DataVersion {dv}")),
                    ),
                ),
                ("Snapshot".to_string(), Value::Byte(0)),
            ];
            data.set("Version", Value::Compound(version));
        }

        if let Some(player) = data.get_mut("Player") {
            player.set("SpawnX", Value::Int(patch.spawn.0));
            player.set("SpawnY", Value::Int(patch.spawn.1));
            player.set("SpawnZ", Value::Int(patch.spawn.2));
            player.set("SpawnForced", Value::Byte(1));
            player.set(
                "Pos",
                Value::List(vec![
                    Value::Double(patch.spawn.0 as f64 + 0.5),
                    Value::Double(patch.spawn.1 as f64),
                    Value::Double(patch.spawn.2 as f64 + 0.5),
                ]),
            );
        }

        if let Some(wgs) = data.get_mut("WorldGenSettings") {
            wgs.set("seed", Value::Long(patch.seed));
            if let Some(Value::Compound(dims)) = wgs.get_mut("dimensions") {
                for (_, dim) in dims.iter_mut() {
                    if let Some(gen) = dim.get_mut("generator") {
                        gen.set("seed", Value::Long(patch.seed));
                        if let Some(bs) = gen.get_mut("biome_source") {
                            if bs.get("seed").is_some() {
                                bs.set("seed", Value::Long(patch.seed));
                            }
                        }
                    }
                }
            }
        }
    }

    let mut out = Vec::with_capacity(raw.len() + 64);
    nbt::write_root(&mut out, "", &root);
    gzip_compress(&out, 6)
}

/// Convenience: read a `level.dat` file and return its `Data` compound.
pub fn read_level_dat(gz: &[u8]) -> Result<Value, String> {
    let raw = gzip_decompress(gz, 64 * 1024 * 1024)?;
    let root = nbt::read_compound(&raw)?;
    root.get("Data")
        .cloned()
        .ok_or_else(|| "level.dat: missing Data compound".to_string())
}
