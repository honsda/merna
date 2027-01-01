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

pub const BLOCK_M: f64 = 30.0;

pub const VERSION: &str = "A0.1";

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

pub type Result<T> = std::result::Result<T, MernaError>;
