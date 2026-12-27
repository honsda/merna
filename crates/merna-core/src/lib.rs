//! merna-core — streaming map-to-Minecraft (Anvil) exporter core.
//!
//! # Pipeline
//!
//! ```text
//! height.png ─┐
//! water.png  ─┤  streaming 512-row bands        rayon chunks            libdeflate       Anvil
//! materials  ─┼─► (RowReader, O(width) RAM) ─► packed sections ─► NBT bytes ─► zlib ─► r.x.z.mca
//! biomes.png ─┘                                                                    level.dat (patched)
//! ```
//!
//! * [`maps`] (via [`meta`], [`png`]) — scene metadata and streaming PNG row readers
//! * [`terrain`] — block table, deterministic terrain profile, biome table
//! * [`chunk`] — column data -> 1.18.2 chunk NBT (paletted sections, biomes, heightmaps)
//! * [`nbt`] — direct NBT byte writer + generic value tree (for `level.dat` and verification)
//! * [`region`] — Anvil `.mca` writer/reader
//! * [`level`] — `level.dat` patching from the verified template
//! * [`version`] — supported Minecraft target versions (`DataVersion` of `level.dat`)
//! * [`job`] — the streaming export job (rayon, progress, cancellation)
//! * [`verify`] — verification against the maps and against WorldPainter reference worlds
//!
//! # Example
//!
//! ```no_run
//! use merna_core::{export, ExportOptions};
//!
//! let mut opts = ExportOptions::new("maps/my_scene", "out/my_scene");
//! opts.threads = Some(8);
//! let report = export(&opts, None, None).expect("export failed");
//! println!("{} chunks in {:.1} ms", report.chunks, report.elapsed_ms);
//! ```

pub mod cave;
pub mod chunk;
pub mod datapack;
pub mod feature;
pub mod fidelity;
pub mod job;
pub mod level;
pub mod meta;
pub mod nbt;
pub mod palette;
pub mod png;
pub mod region;
pub mod resourcepack;
pub mod schem;
pub mod terrain;
pub mod tree;
pub mod vanilla;
pub mod verify;
pub mod version;

use std::fmt;

pub use datapack::{write_datapack, write_datapack_with, DatapackOptions, DatapackReport};
pub use fidelity::{BiomeFidelity, ColumnSample, Fidelity};
pub use job::{export, region_path, CancelToken, ExportOptions, ExportReport, Progress};
pub use meta::{CaveSettings, CaveStyle, PaletteDef, SceneMeta};
pub use palette::Palette;
pub use resourcepack::{write_resource_pack, ResourcePackReport};
pub use terrain::block_name;
pub use verify::{verify, VerifyOptions, VerifyReport};
pub use version::{McVersion, DEFAULT_MCV, MC_VERSIONS};

/// Source cell size in metres used by the bundled example (informational; the exporter works in blocks
/// and does not use this constant).
pub const BLOCK_M: f64 = 30.0;

/// Release label shown by the CLI, the GUI and the HTTP API.
///
/// This is the release tag (`A0.1`), not the numeric crate version (`0.1.0`): the latter stays in
/// `Cargo.toml` and the Windows version resource, which only accepts numeric versions.
pub const VERSION: &str = "A0.1";

/// Error type used by the public API.
#[derive(Debug, Clone)]
pub struct MernaError(pub String);

impl MernaError {
    pub fn msg(s: impl Into<String>) -> MernaError {
        MernaError(s.into())
    }
}

impl fmt::Display for MernaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for MernaError {}

impl From<String> for MernaError {
    fn from(s: String) -> MernaError {
        MernaError(s)
    }
}

impl From<&str> for MernaError {
    fn from(s: &str) -> MernaError {
        MernaError(s.to_string())
    }
}

impl From<std::io::Error> for MernaError {
    fn from(e: std::io::Error) -> MernaError {
        MernaError(e.to_string())
    }
}

/// Convenience result alias.
pub type Result<T> = std::result::Result<T, MernaError>;
