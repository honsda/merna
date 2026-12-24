//! merna-core — streaming map-to-Minecraft (Anvil) exporter core.
//!
//! Skeleton only: the pipeline is specified in `docs/worldpainter-analysis.md` and `README.md`.
//! Planned modules:
//!
//! * `maps`   — banded readers for height / water / materials / biomes (+ `meta.js` / `meta.json`)
//! * `chunk`  — column -> packed sections (block states, biomes, heightmaps)
//! * `nbt`    — direct NBT writer (no tag object graph)
//! * `region` — Anvil `.mca` writer (sector allocation, zlib-ng, resume/force)
//! * `world`  — `level.dat` patching + directory layout
//! * `job`    — rayon scheduling, progress and cancellation hooks (GUI-agnostic)

/// One map pixel is one Minecraft block column (30 m x 30 m in the source data).
pub const BLOCK_M: f64 = 30.0;

/// Version string shown by the CLI.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
