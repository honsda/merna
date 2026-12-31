//! `merna-build` — turn a declarative `scene.toml` into the four maps that
//! [`merna_core`] exports.
//!
//! The crate is deliberately split by data source so each piece can be tested
//! on its own:
//!
//! * [`descriptor`] — the versioned scene descriptor (`scene.toml`);
//! * [`expr`] — the attribute filter / rule expression language;
//! * [`tiff`] — windowed GeoTIFF/BigTIFF reads (any band, any dtype, LZW /
//!   deflate / PackBits, predictor 2/3);
//! * [`vector`] — GeoPackage / GeoJSON / Shapefile features with CRS
//!   transform and rtree-cropped reads;
//! * [`hydro`] — metric hydraulic geometry, channels, pools and masks;
//! * [`rules`] — ordered material/biome rules over per-cell variables;
//! * [`builder`] — the banded (halo-tiled) map builder.

pub mod builder;
pub mod descriptor;
pub mod expr;
pub mod hydro;
pub mod rivers;
pub mod rules;
pub mod tiff;
pub mod vector;

pub use builder::{build_scene, BuildOptions, BuildReport};
pub use descriptor::SceneFile;
