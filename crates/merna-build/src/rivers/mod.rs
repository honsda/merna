use crate::descriptor::{SceneFile, VectorDesc};
use crate::hydro::{self, Channel, Pool, PreparedVectors, Station, WaterGrid};
use crate::vector::{Crs, Part};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

mod sampling;
mod stamp;
#[cfg(test)]
mod tests;
mod types;

pub use sampling::*;
pub use stamp::*;
pub use types::*;
