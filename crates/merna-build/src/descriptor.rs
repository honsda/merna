//! The versioned scene descriptor (`scene.toml`).
//!
//! One file describes the *input* of a build: its CRS and bounds, the block
//! size and vertical datum, every raster layer and which of the four maps it
//! feeds, the vector layers and their semantics, and the ordered rule stack.
//! Adding a dataset is editing this file, not writing another script.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Descriptor version understood by this crate. Unknown versions are rejected so
/// that an old binary never silently misreads a newer file.
pub const DESCRIPTOR_VERSION: u32 = 1;

/// The ten materials the exporter's compiled block profile understands.
pub const DEFAULT_MATERIALS: [&str; 10] = [
    "GRASS",
    "PODZOL",
    "STONE",
    "SAND",
    "DEEP_SNOW",
    "GRAVEL",
    "MUD",
    "DESERT",
    "MESA",
    "RED_SAND",
];

/// Default biome table: key, Minecraft id, display label. The PNG stores the
/// *index* in this list, exactly like WorldPainter's biome layer.
pub const DEFAULT_BIOMES: [(&str, u16, &str); 11] = [
    ("ocean", 0, "Ocean"),
    ("deep_ocean", 24, "Deep ocean"),
    ("beach", 16, "Beach"),
    ("river", 7, "River"),
    ("plains", 1, "Plains"),
    ("taiga", 5, "Taiga"),
    ("windswept_hills", 3, "Windswept hills"),
    ("frozen_peaks", 249, "Frozen peaks"),
    ("desert", 2, "Desert"),
    ("badlands", 37, "Badlands"),
    ("savanna", 35, "Savanna"),
];

#[derive(Debug, Clone, Deserialize)]
pub struct SceneFile {
    #[serde(default = "default_version")]
    pub version: u32,
    pub scene: SceneDesc,
    #[serde(default)]
    pub layer: Vec<LayerDesc>,
    #[serde(default)]
    pub vector: Vec<VectorDesc>,
    #[serde(default)]
    pub rule: Vec<RuleDesc>,
    #[serde(default)]
    pub palette: Vec<PaletteEntry>,
    #[serde(default)]
    pub biome: Vec<BiomeEntry>,
}

fn default_version() -> u32 {
    DESCRIPTOR_VERSION
}

fn default_crs() -> String {
    "EPSG:3857".to_string()
}

fn default_block_m() -> f64 {
    30.0
}

fn default_vert_m() -> f64 {
    20.0
}

fn default_datum_y() -> i32 {
    10
}

fn default_tile_rows() -> u32 {
    256
}

fn default_bank_ramp() -> u32 {
    12
}

fn default_bank_slope() -> f64 {
    1.0
}

fn default_stream_q_max() -> f64 {
    30.0
}

fn default_sea_m() -> f64 {
    0.0
}

fn default_true() -> bool {
    true
}

fn default_bank_coeff() -> f64 {
    8.0
}

fn default_depth_coeff() -> f64 {
    0.40
}

fn default_depth_exp() -> f64 {
    0.40
}

fn default_band() -> u32 {
    1
}

fn default_scale() -> f64 {
    1.0
}

fn default_width_m() -> f64 {
    60.0
}

/// Normalise a material name for comparison (`red-sand` == `RED_SAND`).
fn norm_name(s: &str) -> String {
    s.trim()
        .replace('-', "_")
        .trim_start_matches("minecraft:")
        .to_ascii_uppercase()
}

#[derive(Debug, Clone, Deserialize)]
pub struct SceneDesc {
    pub id: String,
    #[serde(default)]
    pub title: String,
    /// CRS of `bounds` and of the output grid, e.g. `EPSG:3857`.
    #[serde(default = "default_crs")]
    pub crs: String,
    /// `[xmin, ymin, xmax, ymax]` in `crs`. The grid has
    /// `width = ceil((xmax-xmin)/block_m)` columns.
    pub bounds: [f64; 4],
    /// Metres per block, horizontal.
    #[serde(default = "default_block_m")]
    pub block_m: f64,
    /// Metres per block, vertical.
    #[serde(default = "default_vert_m")]
    pub vert_m: f64,
    /// Real-world elevation (m) that maps to world Y `datum_y`.
    #[serde(default)]
    pub datum_m: f64,
    #[serde(default = "default_datum_y")]
    pub datum_y: i32,
    /// Sea level in metres. Cells encoded below it become ocean.
    #[serde(default = "default_sea_m")]
    pub sea_m: f64,
    /// Offset added to encoded heights (`world_y = png - hoff`). `None` scans
    /// the height layer first and derives `max(16, 2 - hmin)`.
    #[serde(default)]
    pub hoff: Option<i32>,
    #[serde(default)]
    pub blanket_biome: Option<String>,
    #[serde(default)]
    pub blanket_material: Option<String>,
    /// Rows per build band. Memory is `O(width * tile_rows)` per temporary
    /// grid, independent of the map height.
    #[serde(default = "default_tile_rows")]
    pub tile_rows: u32,
    /// Extra rows materialised above and below a band for neighbourhood
    /// operations (shelf distance, cleanup, banks). The builder raises it when
    /// `bank_ramp` needs more rows.
    #[serde(default)]
    pub halo: Option<u32>,
    /// Width in cells of the graded transition from the river bank shelf up to
    /// the surrounding terrain (default 12). Cuts steep valley sides into a
    /// ramp instead of a vertical wall; `0` disables the ramp.
    #[serde(default = "default_bank_ramp")]
    pub bank_ramp: u32,
    /// Base gradient of the bank ramp in blocks per cell (default 1.0). Ground
    /// close to the water is graded at this slope; steeper valley sides are
    /// spread smoothly over the full `bank_ramp` width.
    #[serde(default = "default_bank_slope")]
    pub bank_slope: f64,
    /// Optional explicit map size, overriding `bounds / block_m` (rare).
    #[serde(default)]
    pub size: Option<[u32; 2]>,
    /// Where relative `source` paths resolve from. Defaults to the directory
    /// containing the descriptor.
    #[serde(default)]
    pub root: Option<PathBuf>,
    /// Spawn point `[x, z]` in map cells (column, row; row 0 = north edge). The
    /// exporter picks the surface height there and records it in `meta.json`.
    #[serde(default)]
    pub spawn: Option<[i32; 2]>,
    /// Terrain noise field used by `noise` in rules.
    #[serde(default)]
    pub noise: NoiseDesc,
}

/// Selects the 0..1 terrain noise written into rule cells.
#[derive(Debug, Clone, Deserialize, Default)]
pub struct NoiseDesc {
    /// `value` = two-octave lattice value noise; anything else = merna's
    /// Perlin field (the default).
    #[serde(default)]
    pub style: String,
    /// Seed. `value` defaults to `sum(id bytes) * 7919 % 100000`; Perlin
    /// defaults to a hash of the id.
    #[serde(default)]
    pub seed: Option<i64>,
}

fn default_map() -> MapKind {
    MapKind::Height
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum MapKind {
    Height,
    Water,
    Materials,
    Biomes,
    Mask,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Resample {
    /// Nearest neighbour (categorical rasters).
    #[default]
    Nearest,
    /// Bilinear (continuous rasters).
    Bilinear,
    /// Area average when downsampling, nearest when upsampling.
    Average,
}

#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum NodataPolicy {
    /// `nearest`, `sea`, `skip`, `zero`, `mask:<layer>`.
    Named(String),
    /// A constant fill value.
    Fixed(f64),
}

impl Default for NodataPolicy {
    fn default() -> Self {
        NodataPolicy::Named("skip".into())
    }
}

impl NodataPolicy {
    /// Normalise the legacy string form into a small enum at build time.
    pub fn parsed(&self) -> Result<ParsedNodata, String> {
        match self {
            NodataPolicy::Fixed(v) => Ok(ParsedNodata::Fixed(*v)),
            NodataPolicy::Named(s) => {
                let t = s.trim();
                if let Some(rest) = t.strip_prefix("fixed:") {
                    return rest
                        .parse::<f64>()
                        .map(ParsedNodata::Fixed)
                        .map_err(|_| format!("nodata: bad value in {t:?}"));
                }
                if let Some(rest) = t.strip_prefix("mask:") {
                    if rest.is_empty() {
                        return Err("nodata: mask policy needs a layer name".into());
                    }
                    return Ok(ParsedNodata::Mask(rest.to_string()));
                }
                match t.to_ascii_lowercase().as_str() {
                    "nearest" | "fill" => Ok(ParsedNodata::Nearest),
                    "sea" | "ocean" => Ok(ParsedNodata::Sea),
                    "skip" | "none" | "keep" => Ok(ParsedNodata::Skip),
                    "zero" | "fixed" => Ok(ParsedNodata::Fixed(0.0)),
                    other => Err(format!(
                        "nodata: unknown policy {other:?} (nearest, sea, skip, zero, fixed:<v>, mask:<layer>)"
                    )),
                }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum ParsedNodata {
    Nearest,
    Sea,
    Skip,
    Fixed(f64),
    Mask(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct LayerDesc {
    /// Identifier used by rules (e.g. `dem`, `nlcd`).
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default = "default_map")]
    pub map: MapKind,
    pub source: PathBuf,
    #[serde(default = "default_band")]
    pub band: u32,
    #[serde(default)]
    pub resample: Resample,
    /// `value * scale + offset` (metres for height, palette value otherwise).
    #[serde(default = "default_scale")]
    pub scale: f64,
    #[serde(default)]
    pub offset: f64,
    #[serde(default)]
    pub nodata: NodataPolicy,
    /// Value -> name table for categorical maps (`materials`, `biomes`, `mask`).
    #[serde(default)]
    pub table: Vec<TableEntry>,
    /// Fallback name when no table entry matches.
    #[serde(default)]
    pub default: Option<String>,
    /// Clamp the (scaled) value before mapping/encoding.
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    /// Read from overviews when present (default true).
    #[serde(default = "default_true")]
    pub use_overviews: bool,
    /// Per-layer "output is water" flag: maps a categorical value to a WSE?
    /// Unused for now; reserved so descriptors stay forward compatible.
    #[serde(default)]
    pub water_value: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct TableEntry {
    pub value: f64,
    pub to: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VectorKind {
    /// A line with discharge: hydraulic width/depth, carved channel.
    Channel,
    /// A polygon with a flat water surface (lake, reservoir, wide river).
    Pool,
    /// A polygon/line that only sets a mask variable for rules.
    Mask,
    /// A polygon that clips other layers (kept as a mask and `clip` flag).
    Boundary,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VectorDesc {
    #[serde(default)]
    pub name: Option<String>,
    /// `path.gpkg:table`, `path.geojson`, or `path.shp`.
    pub source: String,
    #[serde(default)]
    pub crs: Option<String>,
    /// SQL-like attribute filter, e.g. `StreamOrde >= 4 AND FCode NOT IN (46003, 46007)`.
    #[serde(default)]
    pub filter: Option<String>,
    pub kind: VectorKind,
    /// Discharge field (m³/s after `q_scale`; default QBMA, CFS).
    #[serde(default)]
    pub q_field: Option<String>,
    #[serde(default)]
    pub q_scale: Option<f64>,
    /// Elevation field for pools (metres).
    #[serde(default)]
    pub elev_field: Option<String>,
    /// Mask variable name (defaults to the layer name).
    #[serde(default)]
    pub mask: Option<String>,
    /// `hydraulic` (default) or a fixed width in metres.
    #[serde(default)]
    pub width_m: Option<f64>,
    #[serde(default = "default_bank_coeff")]
    pub width_coeff: f64,
    #[serde(default = "default_depth_coeff")]
    pub depth_coeff: f64,
    #[serde(default = "default_depth_exp")]
    pub depth_exp: f64,
    #[serde(default = "default_width_m")]
    pub min_width_m: f64,
    #[serde(default)]
    pub max_width_m: Option<f64>,
    #[serde(default)]
    pub max_depth_m: Option<f64>,
    /// Snap the width to whole blocks: `round(width_m / block_m)`, floored at
    /// two blocks. At coarse blocks a 27 m creek and a 200 m river would
    /// otherwise both be only one block; rounding keeps a main stem visibly
    /// wider than a creek. Every channel is at least two blocks wide.
    #[serde(default)]
    pub round_width: bool,
    /// Extra minimum width in blocks, applied after `round_width`. The two-block
    /// river floor applies regardless.
    #[serde(default)]
    pub min_width_blocks: Option<f64>,
    /// Discharge at or below which a channel (`q_field` present) is a small
    /// stream (m³/s, default 30). A stream is carved as a dry bed one block
    /// below the water surface, with a single water source block at the
    /// upstream head of each branch so the game's flowing water fills it.
    /// Set to `0` to keep every channel filled with water.
    #[serde(default = "default_stream_q_max")]
    pub stream_q_max: f64,
    /// Attribute expression marking a channel as a small stream, for datasets
    /// without discharge (e.g. OpenStreetMap `waterway IN ('stream', 'brook')`).
    #[serde(default)]
    pub stream_filter: Option<String>,
    /// Numeric field holding the channel width in metres (e.g. OSM `width`);
    /// overrides the hydraulic/fixed width when present and positive.
    #[serde(default)]
    pub width_field: Option<String>,
    /// Rasterise every touched cell (`all_touched`), default false.
    #[serde(default)]
    pub all_touched: bool,
    /// Higher priority wins when features overlap (default 0).
    #[serde(default)]
    pub priority: i32,
    /// Water level override: `terrain` (default) or `sea`.
    #[serde(default)]
    pub water: Option<String>,
    /// Optional material/biome override applied to the feature footprint.
    #[serde(default)]
    pub material: Option<String>,
    #[serde(default)]
    pub biome: Option<String>,
    /// Buffer in metres around the feature for the mask.
    #[serde(default)]
    pub buffer_m: Option<f64>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct RuleDesc {
    pub when: String,
    #[serde(default)]
    pub material: Option<String>,
    #[serde(default)]
    pub biome: Option<String>,
    /// Force `water` / `no water` for matching cells (rarely useful).
    #[serde(default)]
    pub water: Option<bool>,
    /// Keep evaluating later rules instead of stopping at the first match.
    #[serde(default)]
    pub r#continue: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct PaletteEntry {
    pub name: String,
    /// Block id for the top layer, e.g. `minecraft:moss_block`.
    pub top: String,
    #[serde(default)]
    pub sub: Option<String>,
    /// Depth-noise profile: `grass`, `stone`, `sand`, `snow`, `gravel`, `mud`,
    /// `mesa`, `terracotta`, or `bare` (default).
    #[serde(default)]
    pub profile: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct BiomeEntry {
    pub key: String,
    pub id: u16,
    #[serde(default)]
    pub name: String,
}

impl SceneFile {
    pub fn load(path: &Path) -> Result<SceneFile, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("scene: cannot read {}: {e}", path.display()))?;
        let mut file: SceneFile =
            toml::from_str(&text).map_err(|e| format!("scene: {}: {e}", path.display()))?;
        if file.version != DESCRIPTOR_VERSION {
            return Err(format!(
                "scene: {}: descriptor version {} is not supported (this merna understands {})",
                path.display(),
                file.version,
                DESCRIPTOR_VERSION
            ));
        }
        file.scene.root = Some(match &file.scene.root {
            Some(r) if r.is_absolute() => r.clone(),
            Some(r) => path.parent().unwrap_or(Path::new(".")).join(r),
            None => path.parent().unwrap_or(Path::new(".")).to_path_buf(),
        });
        Ok(file)
    }

    pub fn root(&self) -> &Path {
        self.scene.root.as_deref().unwrap_or(Path::new("."))
    }

    pub fn resolve(&self, p: &Path) -> PathBuf {
        if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.root().join(p)
        }
    }

    /// Material names in `materials.png` index order: the ten built-ins followed
    /// by every `[[palette]]` entry that does not rename a built-in. This is the
    /// same order `merna_core::Palette::from_meta` resolves, so the PNG indices
    /// and the exporter's block table always agree.
    pub fn material_names(&self) -> Vec<String> {
        let mut names: Vec<String> = DEFAULT_MATERIALS.iter().map(|s| s.to_string()).collect();
        for p in &self.palette {
            let name = p.name.trim();
            if name.is_empty() {
                continue;
            }
            let key = norm_name(name);
            if !names.iter().any(|n| norm_name(n) == key) {
                names.push(name.to_string());
            }
        }
        names
    }

    /// Material name -> palette index (`materials.png` value).
    pub fn material_index(&self, name: &str) -> Option<u8> {
        let want = norm_name(name);
        self.material_names()
            .iter()
            .position(|n| norm_name(n) == want)
            .map(|i| i as u8)
    }

    /// Material index -> name.
    pub fn material_name(&self, index: u8) -> Option<String> {
        self.material_names().get(index as usize).cloned()
    }

    pub fn biomes(&self) -> Vec<BiomeEntry> {
        if self.biome.is_empty() {
            DEFAULT_BIOMES
                .iter()
                .map(|(key, id, name)| BiomeEntry {
                    key: (*key).to_string(),
                    id: *id,
                    name: (*name).to_string(),
                })
                .collect()
        } else {
            self.biome.clone()
        }
    }

    pub fn biome_index(&self, key: &str) -> Option<u8> {
        let want = key.trim().to_ascii_lowercase();
        self.biomes()
            .iter()
            .position(|b| b.key.eq_ignore_ascii_case(&want))
            .map(|i| i as u8)
    }

    /// Validate the descriptor before any heavy I/O.
    pub fn validate(&self) -> Result<(), String> {
        let s = &self.scene;
        if s.id.trim().is_empty() {
            return Err("scene: id must not be empty".into());
        }
        if !(s.block_m.is_finite() && s.block_m > 0.0) {
            return Err("scene: block_m must be > 0".into());
        }
        if !(s.vert_m.is_finite() && s.vert_m > 0.0) {
            return Err("scene: vert_m must be > 0".into());
        }
        if s.bank_ramp > 128 {
            return Err("scene: bank_ramp must be <= 128 cells".into());
        }
        if !(s.bank_slope.is_finite() && s.bank_slope > 0.0) {
            return Err("scene: bank_slope must be > 0".into());
        }
        let [x0, y0, x1, y1] = s.bounds;
        if !(x0.is_finite() && y0.is_finite() && x1.is_finite() && y1.is_finite()) {
            return Err("scene: bounds must be finite".into());
        }
        if x1 <= x0 || y1 <= y0 {
            return Err(format!(
                "scene: bounds must be [xmin, ymin, xmax, ymax] with xmax>xmin and ymax>ymin (got {bounds:?})",
                bounds = s.bounds
            ));
        }
        let w = ((x1 - x0) / s.block_m).ceil();
        let h = ((y1 - y0) / s.block_m).ceil();
        if w < 1.0 || h < 1.0 {
            return Err("scene: bounds are smaller than one block".into());
        }
        if w > 200_000.0 || h > 200_000.0 {
            return Err(format!(
                "scene: refusing a {w:.0} x {h:.0} block grid (max 200000 per side)"
            ));
        }
        for l in &self.layer {
            l.nodata.parsed()?;
            if l.map != MapKind::Mask && !l.table.is_empty() && l.map == MapKind::Height {
                return Err(format!(
                    "layer {}: a height layer cannot carry a value table",
                    l.name.as_deref().unwrap_or(&l.source.display().to_string())
                ));
            }
            if l.band == 0 {
                return Err("layer: band numbers start at 1".into());
            }
        }
        for v in &self.vector {
            if v.kind == VectorKind::Channel && v.q_field.is_none() && v.width_m.is_none() {
                return Err(format!(
                    "vector {}: a channel needs q_field (discharge) or width_m",
                    v.name.as_deref().unwrap_or(&v.source)
                ));
            }
            if let Some(w) = v.width_m {
                if !(w.is_finite() && w > 0.0) {
                    return Err("vector: width_m must be > 0".into());
                }
            }
            if !(v.stream_q_max.is_finite() && v.stream_q_max >= 0.0) {
                return Err("vector: stream_q_max must be a finite value >= 0".into());
            }
            if let Some(name) = &v.material {
                if self.material_index(name).is_none() {
                    return Err(format!("vector: unknown material {name:?}"));
                }
            }
            if let Some(name) = &v.biome {
                if self.biome_index(name).is_none() {
                    return Err(format!("vector: unknown biome {name:?}"));
                }
            }
        }
        for r in &self.rule {
            if r.material.is_none() && r.biome.is_none() && r.water.is_none() {
                return Err(format!(
                    "rule {:?}: needs at least one of material, biome or water",
                    r.when
                ));
            }
            if let Some(name) = &r.material {
                if self.material_index(name).is_none() {
                    return Err(format!("rule {:?}: unknown material {name:?}", r.when));
                }
            }
            if let Some(name) = &r.biome {
                if self.biome_index(name).is_none() {
                    return Err(format!("rule {:?}: unknown biome {name:?}", r.when));
                }
            }
        }
        for p in &self.palette {
            if !p.top.contains(':') {
                return Err(format!(
                    "palette {}: top must be a namespaced block id (minecraft:...)",
                    p.name
                ));
            }
        }
        Ok(())
    }

    /// Grid size in blocks: `(width, height)`.
    pub fn grid_size(&self) -> (u32, u32) {
        if let Some([w, h]) = self.scene.size {
            return (w, h);
        }
        let [x0, y0, x1, y1] = self.scene.bounds;
        (
            ((x1 - x0) / self.scene.block_m).ceil().max(1.0) as u32,
            ((y1 - y0) / self.scene.block_m).ceil().max(1.0) as u32,
        )
    }

    /// Map pixel `(col, row)` to scene coordinates (pixel centres).
    pub fn pixel_centre(&self, col: u32, row: u32) -> (f64, f64) {
        let s = &self.scene;
        (
            s.bounds[0] + (col as f64 + 0.5) * s.block_m,
            s.bounds[3] - (row as f64 + 0.5) * s.block_m,
        )
    }

    /// Real elevation (m) -> encoded grid Y (before the `hoff` shift).
    pub fn encode_y(&self, elev_m: f64) -> f64 {
        let s = &self.scene;
        (elev_m - s.datum_m) / s.vert_m + s.datum_y as f64
    }

    /// Encoded grid Y -> real elevation (m).
    pub fn decode_y(&self, y: f64) -> f64 {
        let s = &self.scene;
        (y - s.datum_y as f64) * s.vert_m + s.datum_m
    }

    /// Encoded Y of sea level.
    pub fn sea_y(&self) -> f64 {
        self.encode_y(self.scene.sea_m)
    }
}
