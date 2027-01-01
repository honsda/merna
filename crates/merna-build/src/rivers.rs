//! River conversion: dataset profiles, channel/lake preparation and stamping on
//! a height grid, shared by the GUI's "River conversion…" tool and (in future)
//! the CLI.
//!
//! The engine is the same hydrology `merna build` uses ([`crate::hydro`]): the
//! same hydraulic geometry, the same two-block minimum width, the same
//! discharge-based small-stream rule (dry bed below the water surface, one
//! water source block at each branch head) and the same shelf + graded bank
//! ramp. What this module adds is a way to run it on an arbitrary block grid
//! (the editor's map, or a reduced-resolution preview of part of it) from a
//! user-chosen dataset profile, plus a terrain-only derivation for maps with
//! no flow data at all.
//!
//! A [`RiverConfig`] holds everything the user can change: the dataset used,
//! the data slots and field mapping, the geometry/classification/bank/lake
//! settings and the map georeference. It serialises to JSON so the GUI can
//! store it next to the scene.

use crate::descriptor::{SceneFile, VectorDesc};
use crate::hydro::{self, Channel, Pool, PreparedVectors, Station, WaterGrid};
use crate::vector::{Crs, Part};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// Cubic feet to cubic metres per second.
pub const CFS_TO_CMS: f64 = 0.028316846592;
/// Default estimated runoff used to turn upstream area (km²) into discharge:
/// 0.03 m³/s per km².
pub const DEFAULT_RUNOFF: f64 = 0.03;

// ---------------------------------------------------------------------------
// Datasets
// ---------------------------------------------------------------------------

/// Dataset profile selected in the "Dataset used" dropdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Dataset {
    #[default]
    Auto,
    NhdPlusHr,
    HydroSheds,
    OpenStreetMap,
    MeritHydro,
    DemOnly,
    Custom,
}

impl Dataset {
    pub const ALL: [Dataset; 7] = [
        Dataset::Auto,
        Dataset::NhdPlusHr,
        Dataset::HydroSheds,
        Dataset::OpenStreetMap,
        Dataset::MeritHydro,
        Dataset::DemOnly,
        Dataset::Custom,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Dataset::Auto => "Auto-detect",
            Dataset::NhdPlusHr => "NHDPlus HR",
            Dataset::HydroSheds => "HydroSHEDS / HydroRIVERS",
            Dataset::OpenStreetMap => "OpenStreetMap",
            Dataset::MeritHydro => "MERIT Hydro / Basins",
            Dataset::DemOnly => "DEM only (derive)",
            Dataset::Custom => "Custom",
        }
    }

    pub fn summary(self) -> &'static str {
        match self {
            Dataset::Auto => {
                "Inspects the loaded files and picks a profile from their tables/columns. \
                 With no flow data at all, streams are derived from the terrain."
            }
            Dataset::NhdPlusHr => {
                "NHDPlus HR flowlines: QBMA discharge (ft³/s), StreamOrde, dry FCode 46003/46007 \
                 skipped; waterbodies FType 390/436 and areas FType 460 as lakes."
            }
            Dataset::HydroSheds => {
                "HydroRIVERS flowlines: DIS_AV_CMS discharge (m³/s), ORD_STRA order; \
                 HydroLAKES polygons as lakes."
            }
            Dataset::OpenStreetMap => {
                "OSM waterway lines and water polygons (GeoJSON/GPKG/SHP). Streams are \
                 classified by the waterway tag, not discharge; width from the width tag."
            }
            Dataset::MeritHydro => {
                "MERIT-Basins river shapefile: discharge estimated from UPLAND_SKM (upstream \
                 area, km²) with the runoff setting; ORD_STRA order."
            }
            Dataset::DemOnly => {
                "No flow data: drainage direction and accumulation are computed from the \
                 terrain. Channels are estimates and labelled as derived."
            }
            Dataset::Custom => {
                "No preset mapping: assign any supported flowline/waterbody file and its fields."
            }
        }
    }
}

/// Units of the discharge field (or upstream area mapped to an estimated discharge).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum QUnit {
    #[default]
    Cms,
    Cfs,
    UpstreamKm2,
}

impl QUnit {
    pub const ALL: [QUnit; 3] = [QUnit::Cms, QUnit::Cfs, QUnit::UpstreamKm2];

    pub fn label(self) -> &'static str {
        match self {
            QUnit::Cms => "m³/s",
            QUnit::Cfs => "ft³/s (cfs)",
            QUnit::UpstreamKm2 => "upstream area (km²)",
        }
    }
}

/// Wiring defaults for one dataset profile.
#[derive(Debug, Clone)]
pub struct Profile {
    pub dataset: Dataset,
    pub q_field: &'static str,
    pub q_unit: QUnit,
    pub order_field: &'static str,
    pub filter: &'static str,
    pub stream_filter: &'static str,
    pub width_field: &'static str,
    pub lake_filter: &'static str,
    pub lake_elev_field: &'static str,
    pub area_filter: &'static str,
    pub area_elev_field: &'static str,
    /// GeoPackage table hints used when a `.gpkg` holds several feature tables.
    pub flow_table: &'static str,
    pub lakes_table: &'static str,
    pub areas_table: &'static str,
    pub width_scale: f64,
    pub width_m: f64,
    pub stream_q_max: f64,
    pub min_order: i64,
    pub has_lakes: bool,
    pub derived: bool,
}

pub fn profile(dataset: Dataset) -> Profile {
    match dataset {
        Dataset::NhdPlusHr => Profile {
            dataset,
            q_field: "QBMA",
            q_unit: QUnit::Cfs,
            order_field: "StreamOrde",
            filter: "FCode NOT IN (46003, 46007)",
            stream_filter: "",
            width_field: "",
            lake_filter: "FType IN (390, 436)",
            lake_elev_field: "Elevation",
            area_filter: "FType = 460",
            area_elev_field: "Elevation",
            flow_table: "flowlines",
            lakes_table: "waterbodies",
            areas_table: "areas",
            width_scale: 8.0,
            width_m: 0.0,
            stream_q_max: 30.0,
            min_order: 4,
            has_lakes: true,
            derived: false,
        },
        Dataset::HydroSheds => Profile {
            dataset,
            q_field: "DIS_AV_CMS",
            q_unit: QUnit::Cms,
            order_field: "ORD_STRA",
            filter: "",
            stream_filter: "",
            width_field: "",
            lake_filter: "",
            lake_elev_field: "Elevation",
            area_filter: "",
            area_elev_field: "Elevation",
            flow_table: "",
            lakes_table: "",
            areas_table: "",
            width_scale: 8.0,
            width_m: 0.0,
            stream_q_max: 30.0,
            min_order: 4,
            has_lakes: true,
            derived: false,
        },
        Dataset::OpenStreetMap => Profile {
            dataset,
            q_field: "",
            q_unit: QUnit::Cms,
            order_field: "",
            // Canals are man-made waterways (can be very wide on a map); keep them
            // out of the channel pass by default. `IS NULL` keeps lines that have
            // no waterway tag, matching the expression engine (SQL `NOT IN` alone
            // would drop NULL rows when the filter is pushed down to SQLite).
            filter: "waterway IS NULL OR waterway NOT IN ('canal')",
            stream_filter: "waterway IN ('stream', 'brook', 'ditch', 'drain')",
            width_field: "width",
            lake_filter: "natural = 'water'",
            lake_elev_field: "",
            area_filter: "",
            area_elev_field: "",
            flow_table: "",
            lakes_table: "",
            areas_table: "",
            width_scale: 8.0,
            width_m: 6.0,
            stream_q_max: 30.0,
            min_order: 0,
            has_lakes: true,
            derived: false,
        },
        Dataset::MeritHydro => Profile {
            dataset,
            q_field: "UPLAND_SKM",
            q_unit: QUnit::UpstreamKm2,
            order_field: "ORD_STRA",
            filter: "",
            stream_filter: "",
            width_field: "",
            lake_filter: "",
            lake_elev_field: "",
            area_filter: "",
            area_elev_field: "",
            flow_table: "",
            lakes_table: "",
            areas_table: "",
            width_scale: 8.0,
            width_m: 0.0,
            stream_q_max: 30.0,
            min_order: 4,
            has_lakes: false,
            derived: false,
        },
        Dataset::DemOnly | Dataset::Auto => Profile {
            dataset: Dataset::DemOnly,
            q_field: "",
            q_unit: QUnit::UpstreamKm2,
            order_field: "",
            filter: "",
            stream_filter: "",
            width_field: "",
            lake_filter: "",
            lake_elev_field: "",
            area_filter: "",
            area_elev_field: "",
            flow_table: "",
            lakes_table: "",
            areas_table: "",
            width_scale: 8.0,
            width_m: 0.0,
            stream_q_max: 30.0,
            min_order: 0,
            has_lakes: false,
            derived: true,
        },
        Dataset::Custom => Profile {
            dataset,
            q_field: "",
            q_unit: QUnit::Cms,
            order_field: "",
            filter: "",
            stream_filter: "",
            width_field: "",
            lake_filter: "",
            lake_elev_field: "",
            area_filter: "",
            area_elev_field: "",
            flow_table: "",
            lakes_table: "",
            areas_table: "",
            width_scale: 8.0,
            width_m: 0.0,
            stream_q_max: 30.0,
            min_order: 0,
            has_lakes: true,
            derived: false,
        },
    }
}

// ---------------------------------------------------------------------------
// Settings, presets, georeference, configuration
// ---------------------------------------------------------------------------

/// Geometry, classification, bank and lake settings. Bank materials are
/// material/biome names from the scene's own tables (empty = unchanged).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RiverSettings {
    /// Bankfull width coefficient: `w = width_scale * sqrt(Q)` metres.
    pub width_scale: f64,
    /// Mean depth coefficient: `d = depth_scale * Q^depth_exp` metres.
    pub depth_scale: f64,
    pub depth_exp: f64,
    /// Extra minimum width in blocks (the engine's two-block floor is always kept).
    pub min_width_blocks: f64,
    /// Cap on hydraulic width in metres (0 = no cap).
    pub max_width_m: f64,
    /// Cap on depth in metres (0 = no cap).
    pub max_depth_m: f64,
    /// Snap widths to whole blocks (`round(w / block)`); off keeps fractional widths.
    pub round_width: bool,
    /// Discharge (m³/s) at or below which a channel is a small stream: dry carved
    /// bed with a single water source block at the branch head. 0 = every channel
    /// stays filled with water.
    pub stream_q_max: f64,
    /// Minimum Strahler order of flowline features (needs an order field).
    pub min_order: i64,
    /// Fixed channel width in metres when there is no discharge (0 = hydraulic).
    pub width_m: f64,
    /// Estimated runoff (m³/s per km²) used when discharge comes from upstream area
    /// or from DEM-derived drainage area.
    pub runoff: f64,
    /// Minimum drainage area (km²) for a DEM-derived channel.
    pub derive_threshold_km2: f64,
    /// Graded valley-side ramp width in blocks (0 = off).
    pub bank_ramp: u32,
    /// Ramp base slope in blocks of rise per block.
    pub bank_slope: f64,
    /// Material for river/stream beds (empty = unchanged).
    pub bed_material: String,
    /// Material for the dry walkable bank shelf (empty = unchanged).
    pub bank_material: String,
    /// Biome for water, stream beds and bank shelves (empty = unchanged).
    pub river_biome: String,
    /// Stamp lake/reservoir polygons from the waterbodies slots.
    pub lakes_enabled: bool,
    /// Cap on lake depth in metres (0 = automatic from area).
    pub lake_max_depth_m: f64,
}

impl Default for RiverSettings {
    fn default() -> Self {
        RiverSettings {
            width_scale: 8.0,
            depth_scale: 0.4,
            depth_exp: 0.4,
            min_width_blocks: 2.0,
            max_width_m: 0.0,
            max_depth_m: 0.0,
            round_width: true,
            stream_q_max: 30.0,
            min_order: 4,
            width_m: 0.0,
            runoff: DEFAULT_RUNOFF,
            derive_threshold_km2: 5.0,
            bank_ramp: 12,
            bank_slope: 1.0,
            bed_material: String::new(),
            bank_material: String::new(),
            river_biome: String::new(),
            lakes_enabled: true,
            lake_max_depth_m: 0.0,
        }
    }
}

/// Preset looks. Only the shape/classification settings change; mapping, lakes
/// and bank materials are left alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Preset {
    #[default]
    Default,
    MountainStreams,
    Canyon,
    Lowland,
    DryWashes,
}

impl Preset {
    pub const ALL: [Preset; 5] = [
        Preset::Default,
        Preset::MountainStreams,
        Preset::Canyon,
        Preset::Lowland,
        Preset::DryWashes,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Preset::Default => "Default",
            Preset::MountainStreams => "Mountain streams",
            Preset::Canyon => "Canyon",
            Preset::Lowland => "Lowland",
            Preset::DryWashes => "Dry washes",
        }
    }

    pub fn apply(self, s: &mut RiverSettings) {
        match self {
            Preset::Default => {
                let d = RiverSettings::default();
                s.width_scale = d.width_scale;
                s.depth_scale = d.depth_scale;
                s.depth_exp = d.depth_exp;
                s.stream_q_max = d.stream_q_max;
                s.bank_ramp = d.bank_ramp;
                s.bank_slope = d.bank_slope;
                s.max_width_m = d.max_width_m;
                s.max_depth_m = d.max_depth_m;
            }
            Preset::MountainStreams => {
                s.width_scale = 6.0;
                s.depth_scale = 0.35;
                s.depth_exp = 0.38;
                s.stream_q_max = 25.0;
                s.bank_ramp = 16;
                s.bank_slope = 1.6;
            }
            Preset::Canyon => {
                s.width_scale = 7.0;
                s.depth_scale = 0.55;
                s.depth_exp = 0.4;
                s.stream_q_max = 20.0;
                s.bank_ramp = 4;
                s.bank_slope = 3.0;
            }
            Preset::Lowland => {
                s.width_scale = 10.0;
                s.depth_scale = 0.45;
                s.depth_exp = 0.42;
                s.stream_q_max = 35.0;
                s.bank_ramp = 20;
                s.bank_slope = 0.4;
            }
            Preset::DryWashes => {
                s.width_scale = 8.0;
                s.depth_scale = 0.4;
                s.depth_exp = 0.4;
                s.stream_q_max = 150.0;
                s.bank_ramp = 10;
                s.bank_slope = 1.2;
            }
        }
    }
}

/// Where the block grid sits in the real world. Block `(c, r)` has its centre at
/// `x = xmin + (c + 0.5) * block_m`, `z = ymax - (r + 0.5) * block_m`.
/// Elevation in metres at world height `Y` is `elev_y0 + Y * vert_m`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Georef {
    pub crs: String,
    pub xmin: f64,
    pub ymax: f64,
    pub block_m: f64,
    pub vert_m: f64,
    /// Real elevation (metres) at world Y = 0.
    pub elev_y0: f64,
}

impl Default for Georef {
    fn default() -> Self {
        Georef {
            crs: "EPSG:3857".into(),
            xmin: 0.0,
            ymax: 0.0,
            block_m: 1.0,
            vert_m: 1.0,
            elev_y0: 0.0,
        }
    }
}

impl Georef {
    pub fn validate(&self) -> Result<(), String> {
        if !self.xmin.is_finite()
            || !self.ymax.is_finite()
            || !self.block_m.is_finite()
            || !self.vert_m.is_finite()
            || !self.elev_y0.is_finite()
        {
            return Err("georeference: all numbers must be finite".into());
        }
        if self.block_m <= 0.0 {
            return Err("georeference: block size must be positive".into());
        }
        if self.vert_m <= 0.0 {
            return Err("georeference: vertical scale must be positive".into());
        }
        Crs::parse(&self.crs).map_err(|e| format!("georeference: {e}"))?;
        Ok(())
    }
}

/// Everything the River conversion dialog remembers: dataset, data slots,
/// field mapping, settings and georeference. Persisted as `rivers.json` next to
/// the scene.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RiverConfig {
    pub dataset: Dataset,
    pub flow_path: String,
    pub q_field: String,
    pub q_unit: QUnit,
    pub order_field: String,
    pub filter: String,
    pub stream_filter: String,
    pub width_field: String,
    pub lakes_path: String,
    pub lakes_filter: String,
    pub lake_elev_field: String,
    pub areas_path: String,
    pub areas_filter: String,
    pub area_elev_field: String,
    pub settings: RiverSettings,
    pub georef: Georef,
}

impl Default for RiverConfig {
    fn default() -> Self {
        let mut c = RiverConfig {
            dataset: Dataset::Auto,
            flow_path: String::new(),
            q_field: String::new(),
            q_unit: QUnit::Cms,
            order_field: String::new(),
            filter: String::new(),
            stream_filter: String::new(),
            width_field: String::new(),
            lakes_path: String::new(),
            lakes_filter: String::new(),
            lake_elev_field: String::new(),
            areas_path: String::new(),
            areas_filter: String::new(),
            area_elev_field: String::new(),
            settings: RiverSettings::default(),
            georef: Georef::default(),
        };
        c.apply_profile_defaults(Dataset::Auto);
        c
    }
}

impl RiverConfig {
    /// A fresh configuration for `dataset` (empty slots, default georef).
    pub fn for_dataset(dataset: Dataset) -> RiverConfig {
        let mut c = RiverConfig::default();
        c.set_dataset(dataset);
        c
    }

    /// Select a dataset profile: fills in its mapping fields and resets the
    /// settings to that profile's defaults. Slot paths and the georeference are kept.
    pub fn set_dataset(&mut self, dataset: Dataset) {
        self.dataset = dataset;
        self.apply_profile_defaults(dataset);
    }

    pub fn apply_profile_defaults(&mut self, dataset: Dataset) {
        let p = profile(dataset);
        let d = RiverSettings::default();
        self.q_field = p.q_field.into();
        self.q_unit = p.q_unit;
        self.order_field = p.order_field.into();
        self.filter = p.filter.into();
        self.stream_filter = p.stream_filter.into();
        self.width_field = p.width_field.into();
        self.lakes_filter = p.lake_filter.into();
        self.lake_elev_field = p.lake_elev_field.into();
        self.areas_filter = p.area_filter.into();
        self.area_elev_field = p.area_elev_field.into();
        self.settings = RiverSettings {
            width_scale: p.width_scale,
            width_m: p.width_m,
            stream_q_max: p.stream_q_max,
            min_order: p.min_order,
            ..d
        };
    }

    /// Resolve `Auto` into a concrete profile from the loaded files.
    pub fn resolved_dataset(&self) -> (Dataset, Option<String>) {
        if self.dataset != Dataset::Auto {
            return (self.dataset, None);
        }
        if let Some((d, why)) = detect_dataset(self) {
            return (d, Some(why));
        }
        let has_flow = !self.flow_path.trim().is_empty();
        let has_lakes = !self.lakes_path.trim().is_empty() || !self.areas_path.trim().is_empty();
        if !has_flow && !has_lakes {
            (
                Dataset::DemOnly,
                Some("No data loaded — streams derived from the terrain.".into()),
            )
        } else if has_flow {
            (
                Dataset::Custom,
                Some("Unrecognised flowline schema — using Custom mappings.".into()),
            )
        } else {
            (
                Dataset::Custom,
                Some("Only waterbodies loaded — using Custom mappings.".into()),
            )
        }
    }

    /// True when there is no flowline data and channels are derived from the DEM.
    pub fn is_derived(&self, resolved: Dataset) -> bool {
        resolved == Dataset::DemOnly
    }

    /// True when lakes/areas are available for this config.
    pub fn has_lakes_slot(&self) -> bool {
        !self.lakes_path.trim().is_empty() || !self.areas_path.trim().is_empty()
    }

    /// Key of everything that affects which features are loaded (I/O stage).
    pub fn load_key(&self, resolved: Dataset, ctx: &GridCtx) -> String {
        format!(
            "{:?}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            resolved,
            self.flow_path,
            self.q_field,
            self.q_unit.label(),
            self.order_field,
            self.filter,
            self.stream_filter,
            self.width_field,
            self.lakes_path,
            self.lakes_filter,
            self.lake_elev_field,
            self.areas_path,
            self.areas_filter,
            self.area_elev_field,
            self.settings.lakes_enabled,
            ctx.crs,
            ctx.bounds
                .iter()
                .map(|v| format!("{v:.3}"))
                .collect::<Vec<_>>()
                .join(","),
            ctx.block_m,
        )
    }

    /// Key of the vector → stations stage (feature geometry is sampled against
    /// the DEM and hydraulic geometry is applied).
    pub fn prepare_key(&self, resolved: Dataset, ctx: &GridCtx) -> String {
        format!(
            "{}|{:?}|{}|{:?}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.load_key(resolved, ctx),
            self.dataset,
            ctx.block_m,
            ctx.bounds,
            self.vert_m_for_key(),
            ctx.elev_y0,
            self.settings.width_scale,
            self.settings.depth_scale,
            self.settings.depth_exp,
            self.settings.min_width_blocks,
            self.settings.max_width_m,
            self.settings.max_depth_m,
        ) + &format!(
            "|{}|{}|{}|{}|{}|{}|{}|{}|{}",
            self.settings.round_width,
            self.settings.stream_q_max,
            self.settings.min_order,
            self.settings.width_m,
            self.settings.runoff,
            self.settings.derive_threshold_km2,
            self.settings.lake_max_depth_m,
            ctx.width,
            ctx.height,
        )
    }

    fn vert_m_for_key(&self) -> f64 {
        self.georef.vert_m
    }
}

// ---------------------------------------------------------------------------
// Grid context
// ---------------------------------------------------------------------------

/// A block grid in the CRS: bounds, cell size and world-Y encoding.
#[derive(Debug, Clone, PartialEq)]
pub struct GridCtx {
    pub crs: String,
    /// `[xmin, ymin, xmax, ymax]` in CRS units covered by this grid.
    pub bounds: [f64; 4],
    /// Metres per cell of this grid.
    pub block_m: f64,
    /// Metres per world Y unit.
    pub vert_m: f64,
    /// Real elevation (m) at world Y = 0.
    pub elev_y0: f64,
    pub width: usize,
    pub height: usize,
}

impl GridCtx {
    /// Grid context of the whole map from its georeference.
    pub fn from_georef(g: &Georef, width: usize, height: usize) -> GridCtx {
        GridCtx {
            crs: g.crs.clone(),
            bounds: [
                g.xmin,
                g.ymax - height as f64 * g.block_m,
                g.xmin + width as f64 * g.block_m,
                g.ymax,
            ],
            block_m: g.block_m,
            vert_m: g.vert_m,
            elev_y0: g.elev_y0,
            width,
            height,
        }
    }

    /// Sub-grid of cells `[x0, x1) x [z0, z1)` (row 0 at the top) sampled every
    /// `stride` cells. The result's cells have block size `block_m * stride`.
    pub fn subregion(&self, x0: usize, z0: usize, x1: usize, z1: usize, stride: usize) -> GridCtx {
        let stride = stride.max(1);
        let x1 = x1.min(self.width).max(x0);
        let z1 = z1.min(self.height).max(z0);
        let xmax = self.bounds[0] + x1 as f64 * self.block_m;
        let ytop = self.bounds[3] - z0 as f64 * self.block_m;
        let ybot = self.bounds[3] - z1 as f64 * self.block_m;
        GridCtx {
            crs: self.crs.clone(),
            bounds: [self.bounds[0] + x0 as f64 * self.block_m, ybot, xmax, ytop],
            block_m: self.block_m * stride as f64,
            vert_m: self.vert_m,
            elev_y0: self.elev_y0,
            width: (x1 - x0).div_ceil(stride),
            height: (z1 - z0).div_ceil(stride),
        }
    }

    /// World Y (encoded grid height) for an elevation in metres.
    pub fn encode(&self, elev_m: f64) -> f32 {
        ((elev_m - self.elev_y0) / self.vert_m) as f32
    }

    /// Elevation in metres for a world Y.
    pub fn decode(&self, y: f32) -> f64 {
        self.elev_y0 + y as f64 * self.vert_m
    }

    /// Centre of cell `(c, r)` in CRS units.
    pub fn cell_center(&self, c: usize, r: usize) -> (f64, f64) {
        (
            self.bounds[0] + (c as f64 + 0.5) * self.block_m,
            self.bounds[3] - (r as f64 + 0.5) * self.block_m,
        )
    }

    /// Elevation (metres) at a CRS coordinate from a height grid in world Y.
    pub fn sample(&self, heights: &[f32], x: f64, z: f64) -> Option<f64> {
        if self.width == 0 || self.height == 0 || heights.len() != self.width * self.height {
            return None;
        }
        let cf = (x - self.bounds[0]) / self.block_m - 0.5;
        let rf = (self.bounds[3] - z) / self.block_m - 0.5;
        if cf < -0.5 || rf < -0.5 || cf > self.width as f64 - 0.5 || rf > self.height as f64 - 0.5 {
            return None;
        }
        let c = (cf.round() as isize).clamp(0, self.width as isize - 1) as usize;
        let r = (rf.round() as isize).clamp(0, self.height as isize - 1) as usize;
        Some(self.decode(heights[r * self.width + c]))
    }
}

/// Build the minimal scene descriptor the hydrology code needs (bounds, block
/// size, vertical encoding and bank ramp) for a grid.
pub fn scene_for(ctx: &GridCtx, bank_ramp: u32, bank_slope: f64) -> Result<SceneFile, String> {
    let [x0, y0, x1, y1] = ctx.bounds;
    let text = format!(
        "version = 1\n[scene]\nid = \"river\"\ncrs = {:?}\nbounds = [{:?}, {:?}, {:?}, {:?}]\nblock_m = {:?}\nvert_m = {:?}\ndatum_m = {:?}\ndatum_y = 0\nsea_m = 0.0\nbank_ramp = {}\nbank_slope = {:?}\n",
        ctx.crs, x0, y0, x1, y1, ctx.block_m, ctx.vert_m, ctx.elev_y0, bank_ramp, bank_slope
    );
    toml::from_str::<SceneFile>(&text).map_err(|e| format!("river scene: {e}"))
}

// ---------------------------------------------------------------------------
// GeoPackage helpers and dataset detection
// ---------------------------------------------------------------------------

fn gpkg_open(path: &Path) -> Option<rusqlite::Connection> {
    rusqlite::Connection::open_with_flags(
        path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()
}

/// Feature table names in a GeoPackage (`gpkg_contents`).
pub fn gpkg_feature_tables(path: &Path) -> Vec<String> {
    let Some(conn) = gpkg_open(path) else {
        return Vec::new();
    };
    let Ok(mut stmt) =
        conn.prepare("SELECT table_name FROM gpkg_contents WHERE lower(data_type) = 'features' ORDER BY table_name")
    else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(0)) else {
        return Vec::new();
    };
    rows.filter_map(|r| r.ok()).collect()
}

/// Column names of a GeoPackage table.
pub fn gpkg_columns(path: &Path, table: &str) -> Vec<String> {
    let Some(conn) = gpkg_open(path) else {
        return Vec::new();
    };
    let escaped = table.replace('"', "\"\"");
    let Ok(mut stmt) = conn.prepare(&format!("PRAGMA table_info(\"{escaped}\")")) else {
        return Vec::new();
    };
    let Ok(rows) = stmt.query_map([], |r| r.get::<_, String>(1)) else {
        return Vec::new();
    };
    rows.filter_map(|r| r.ok()).collect()
}

fn split_source_table(src: &str) -> (&str, Option<&str>) {
    if let Some(i) = src.rfind(':') {
        let (a, b) = (&src[..i], &src[i + 1..]);
        if !b.is_empty()
            && !b.contains(['\\', '/'])
            && Path::new(a)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("gpkg"))
        {
            return (a, Some(b));
        }
    }
    (src, None)
}

/// Resolve a slot source: a `.gpkg` with several feature tables gets the
/// profile's table hint appended (`path.gpkg:table`) when it exists. Explicit
/// `path.gpkg:table` sources are returned unchanged.
pub fn resolve_slot(source: &str, table_hint: &str) -> String {
    let s = source.trim();
    if s.is_empty() {
        return String::new();
    }
    let (path, table) = split_source_table(s);
    if table.is_some() {
        return s.to_string();
    }
    let p = Path::new(path);
    let is_gpkg = p
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("gpkg"));
    if is_gpkg && !table_hint.is_empty() {
        let tables = gpkg_feature_tables(p);
        if tables.len() > 1 && tables.iter().any(|t| t.eq_ignore_ascii_case(table_hint)) {
            return format!("{s}:{table_hint}");
        }
    }
    s.to_string()
}

/// Inspect the loaded flowline/waterbody files and guess the dataset profile.
/// Returns the profile and a human-readable reason.
pub fn detect_dataset(cfg: &RiverConfig) -> Option<(Dataset, String)> {
    let flow = cfg.flow_path.trim();
    if flow.is_empty() {
        return None;
    }
    let (path_str, table) = split_source_table(flow);
    let path = Path::new(path_str);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "gpkg" => {
            let tables = gpkg_feature_tables(path);
            let table = match table {
                Some(t) => t.to_string(),
                None => {
                    let hint = ["flowlines", "rivers", "hydrography", "streams", "river"];
                    tables
                        .iter()
                        .find(|t| hint.iter().any(|h| t.eq_ignore_ascii_case(h)))
                        .or_else(|| (tables.len() == 1).then(|| &tables[0]))?
                        .clone()
                }
            };
            let cols = gpkg_columns(path, &table);
            let has = |name: &str| cols.iter().any(|c| c.eq_ignore_ascii_case(name));
            let (d, why) = if has("QBMA") || (has("StreamOrde") && has("NHDPlusID")) {
                (Dataset::NhdPlusHr, "has QBMA / StreamOrde".to_string())
            } else if has("DIS_AV_CMS") {
                (Dataset::HydroSheds, "has DIS_AV_CMS / ORD_STRA".to_string())
            } else if has("UPLAND_SKM") {
                (Dataset::MeritHydro, "has UPLAND_SKM / ORD_STRA".to_string())
            } else if has("waterway") {
                (Dataset::OpenStreetMap, "has waterway tags".to_string())
            } else {
                return None;
            };
            Some((d, format!("Flowlines table {table} {why} → {}.", d.label())))
        }
        "geojson" | "json" => {
            let text = std::fs::read(path).ok()?;
            let head = String::from_utf8_lossy(&text[..text.len().min(262_144)]);
            let has = |k: &str| head.contains(&format!("\"{k}\""));
            let (d, why) = if has("DIS_AV_CMS") {
                (Dataset::HydroSheds, "has DIS_AV_CMS")
            } else if has("UPLAND_SKM") {
                (Dataset::MeritHydro, "has UPLAND_SKM")
            } else if has("QBMA") || has("StreamOrde") {
                (Dataset::NhdPlusHr, "has QBMA / StreamOrde")
            } else if has("waterway") {
                (Dataset::OpenStreetMap, "has waterway properties")
            } else {
                return None;
            };
            Some((d, format!("{} properties {why} → {}.", path_str, d.label())))
        }
        _ => None,
    }
}

// ---------------------------------------------------------------------------
// Layer descriptions built from the config
// ---------------------------------------------------------------------------

fn q_scale(cfg: &RiverConfig) -> f64 {
    match cfg.q_unit {
        QUnit::Cms => 1.0,
        QUnit::Cfs => CFS_TO_CMS,
        QUnit::UpstreamKm2 => cfg.settings.runoff.max(0.0001),
    }
}

fn combined_filter(cfg: &RiverConfig) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    if !cfg.filter.trim().is_empty() {
        parts.push(format!("({})", cfg.filter.trim()));
    }
    let order = cfg.order_field.trim();
    if !order.is_empty() && cfg.settings.min_order > 0 {
        parts.push(format!("({order} >= {})", cfg.settings.min_order));
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(" AND "))
    }
}

fn nonempty(s: &str) -> Option<String> {
    let t = s.trim();
    (!t.is_empty()).then(|| t.to_string())
}

/// Descriptions of the vector layers to load for this configuration: the
/// flowlines slot (when present and not derived) and the lake/area pool slots.
/// Lake/area slots are skipped when lakes are disabled.
pub fn layer_descs(
    cfg: &RiverConfig,
    resolved: Dataset,
    ctx: &GridCtx,
) -> Result<Vec<VectorDesc>, String> {
    let _ = ctx;
    if cfg.is_derived(resolved) {
        return Ok(Vec::new());
    }
    let p = profile(resolved);
    let s = &cfg.settings;
    let mut descs = Vec::new();
    let flow = resolve_slot(&cfg.flow_path, p.flow_table);
    if !flow.is_empty() {
        let mut v = serde_json::json!({
            "name": "flowlines",
            "source": flow,
            "kind": "channel",
            "q_scale": q_scale(cfg),
            "width_m": (s.width_m > 0.0).then_some(s.width_m),
            "width_coeff": s.width_scale,
            "depth_coeff": s.depth_scale,
            "depth_exp": s.depth_exp,
            "min_width_m": 2.0,
            "max_width_m": (s.max_width_m > 0.0).then_some(s.max_width_m),
            "max_depth_m": (s.max_depth_m > 0.0).then_some(s.max_depth_m),
            "round_width": s.round_width,
            "min_width_blocks": s.min_width_blocks.max(2.0),
            "stream_q_max": s.stream_q_max.max(0.0),
            "priority": 0,
        });
        let obj = v.as_object_mut().unwrap();
        if let Some(f) = nonempty(&cfg.q_field) {
            obj.insert("q_field".into(), serde_json::json!(f));
        }
        if let Some(f) = combined_filter(cfg) {
            obj.insert("filter".into(), serde_json::json!(f));
        }
        if let Some(f) = nonempty(&cfg.stream_filter) {
            obj.insert("stream_filter".into(), serde_json::json!(f));
        }
        if let Some(f) = nonempty(&cfg.width_field) {
            obj.insert("width_field".into(), serde_json::json!(f));
        }
        let desc: VectorDesc =
            serde_json::from_value(v).map_err(|e| format!("flowlines layer: {e}"))?;
        descs.push(desc);
    }
    if s.lakes_enabled {
        for (which, path, hint, filter, elev) in [
            (
                "lakes",
                &cfg.lakes_path,
                p.lakes_table,
                &cfg.lakes_filter,
                &cfg.lake_elev_field,
            ),
            (
                "flooded areas",
                &cfg.areas_path,
                p.areas_table,
                &cfg.areas_filter,
                &cfg.area_elev_field,
            ),
        ] {
            let src = resolve_slot(path, hint);
            if src.is_empty() {
                continue;
            }
            let mut v = serde_json::json!({
                "name": which,
                "source": src,
                "kind": "pool",
                "priority": 1,
                "max_depth_m": (s.lake_max_depth_m > 0.0).then_some(s.lake_max_depth_m),
            });
            let obj = v.as_object_mut().unwrap();
            if let Some(f) = nonempty(filter) {
                obj.insert("filter".into(), serde_json::json!(f));
            }
            if let Some(f) = nonempty(elev) {
                obj.insert("elev_field".into(), serde_json::json!(f));
            }
            let desc: VectorDesc =
                serde_json::from_value(v).map_err(|e| format!("{which} layer: {e}"))?;
            descs.push(desc);
        }
    }
    Ok(descs)
}

// ---------------------------------------------------------------------------
// Derived channels (DEM only)
// ---------------------------------------------------------------------------

fn smooth_mean(v: &mut [f32], radius: usize) {
    if radius == 0 || v.len() < 3 {
        return;
    }
    let mut out = vec![0.0f32; v.len()];
    for i in 0..v.len() {
        let lo = i.saturating_sub(radius);
        let hi = (i + radius + 1).min(v.len());
        let s: f64 = v[lo..hi].iter().map(|&x| x as f64).sum();
        out[i] = (s / (hi - lo) as f64) as f32;
    }
    v.copy_from_slice(&out);
}

/// Derive channel reaches from the terrain: D8 steepest descent, drainage
/// accumulation, then every flow path with at least `derive_threshold_km2` of
/// upstream area becomes a channel. Discharge is estimated as `area_km² *
/// runoff`; reaches are split where a stream (≤ `stream_q_max`) becomes a river.
/// Network resolution is one grid cell, so a reduced-resolution preview shows
/// an approximate network and Apply at full resolution the exact one.
pub fn derive_channels(ctx: &GridCtx, heights: &[f32], settings: &RiverSettings) -> Vec<Channel> {
    let w = ctx.width;
    let h = ctx.height;
    let n = w * h;
    if n == 0 || heights.len() != n || ctx.block_m <= 0.0 || ctx.vert_m <= 0.0 {
        return Vec::new();
    }
    let cell_km2 = ctx.block_m * ctx.block_m / 1_000_000.0;
    // A coarse preview cell covers a lot of ground; never let every cell be a channel.
    let thresh = settings.derive_threshold_km2.max(6.0 * cell_km2);
    let runoff = settings.runoff.max(0.0);

    // D8 steepest descent.
    let mut down = vec![u32::MAX; n];
    for r in 0..h {
        for c in 0..w {
            let i = r * w + c;
            let hi = heights[i];
            let mut best = 0.0f32;
            let mut bi = u32::MAX;
            for dr in -1i32..=1 {
                for dc in -1i32..=1 {
                    if dr == 0 && dc == 0 {
                        continue;
                    }
                    let rr = r as i32 + dr;
                    let cc = c as i32 + dc;
                    if rr < 0 || cc < 0 || rr >= h as i32 || cc >= w as i32 {
                        continue;
                    }
                    let j = rr as usize * w + cc as usize;
                    let drop = hi - heights[j];
                    if drop > 0.0 {
                        let dist = if dr != 0 && dc != 0 { 1.414_213_6 } else { 1.0 };
                        let s = drop / dist;
                        if s > best {
                            best = s;
                            bi = j as u32;
                        }
                    }
                }
            }
            down[i] = bi;
        }
    }

    // Accumulate drainage area (km²): process cells high to low so every
    // contributor is complete before it flows into its downstream neighbour.
    let mut order: Vec<u32> = (0..n as u32).collect();
    order.sort_unstable_by(|&a, &b| heights[b as usize].total_cmp(&heights[a as usize]));
    let mut acc = vec![cell_km2 as f32; n];
    for &i in &order {
        let d = down[i as usize];
        if d != u32::MAX {
            acc[d as usize] += acc[i as usize];
        }
    }
    drop(order);

    let is_net = |i: usize| acc[i] as f64 >= thresh;
    let mut has_up = vec![false; n];
    for i in 0..n {
        if is_net(i) {
            let d = down[i];
            if d != u32::MAX && is_net(d as usize) {
                has_up[d as usize] = true;
            }
        }
    }
    let mut heads: Vec<u32> = (0..n as u32)
        .filter(|&i| is_net(i as usize) && !has_up[i as usize])
        .collect();
    // Trace the trunk (largest drainage area) first so confluences end the
    // smaller tributary reaches instead of the other way round.
    heads.sort_unstable_by(|&a, &b| acc[b as usize].total_cmp(&acc[a as usize]));

    let mut claimed = vec![false; n];
    let mut out: Vec<Channel> = Vec::new();
    let radius = ((45.0 / ctx.block_m).round() as usize).max(1);
    let cell_of = |i: usize| (i / w, i % w);

    for head in heads {
        let mut path: Vec<u32> = Vec::new();
        let mut cur = head;
        loop {
            if claimed[cur as usize] {
                break;
            }
            claimed[cur as usize] = true;
            path.push(cur);
            let d = down[cur as usize];
            if d == u32::MAX || !is_net(d as usize) {
                break;
            }
            cur = d;
        }
        let m = path.len();
        if m == 0 {
            continue;
        }
        // WSE profile: min(center DEM, bank - 1), smoothed and monotone downstream.
        let mut enc: Vec<f32> = path.iter().map(|&i| heights[i as usize]).collect();
        let mut bank: Vec<f32> = Vec::with_capacity(m);
        for &i in &path {
            let (r, c) = cell_of(i as usize);
            let mut bmax = heights[i as usize];
            for dr in -1i32..=1 {
                for dc in -1i32..=1 {
                    let rr = r as i32 + dr;
                    let cc = c as i32 + dc;
                    if rr < 0 || cc < 0 || rr >= h as i32 || cc >= w as i32 {
                        continue;
                    }
                    bmax = bmax.max(heights[rr as usize * w + cc as usize]);
                }
            }
            bank.push(bmax);
        }
        smooth_mean(&mut enc, radius);
        smooth_mean(&mut bank, radius);
        let mut wse = vec![0f32; m];
        let mut prev: Option<f32> = None;
        for k in 0..m {
            let mut y = enc[k].min(bank[k] - 1.0);
            if let Some(p) = prev {
                y = y.min(p);
            }
            prev = Some(y);
            wse[k] = y;
        }
        let qs: Vec<f64> = path
            .iter()
            .map(|&i| acc[i as usize] as f64 * runoff)
            .collect();

        // Per-station geometry; consecutive stations with the same stream/river
        // class form one Channel (the stamp applies the class per channel).
        let mut stations: Vec<Station> = Vec::with_capacity(m);
        let mut stream_flags: Vec<bool> = Vec::with_capacity(m);
        let mut xs: Vec<f64> = Vec::with_capacity(m);
        let mut zs: Vec<f64> = Vec::with_capacity(m);
        for k in 0..m {
            let (r, c) = cell_of(path[k] as usize);
            let (x, z) = ctx.cell_center(c, r);
            xs.push(x);
            zs.push(z);
            let q = qs[k];
            let (wm, dm) = hydro::hydraulic(
                q,
                settings.width_scale,
                settings.depth_scale,
                settings.depth_exp,
                2.0,
                (settings.max_width_m > 0.0).then_some(settings.max_width_m),
                (settings.max_depth_m > 0.0).then_some(settings.max_depth_m),
            );
            let wb = hydro::channel_width_blocks(
                wm,
                ctx.block_m,
                settings.round_width,
                Some(settings.min_width_blocks.max(2.0)),
            );
            let stream = settings.stream_q_max > 0.0 && q <= settings.stream_q_max;
            let depth_blocks = if stream {
                1.0
            } else {
                (dm / ctx.vert_m).clamp(0.35, 24.0) as f32
            };
            stream_flags.push(stream);
            stations.push(Station {
                x,
                z,
                wse_y: wse[k],
                bed_y: wse[k] - depth_blocks,
                width_blocks: wb,
                depth_blocks,
                source: false,
            });
        }
        let mut start = 0usize;
        while start < m {
            let flag = stream_flags[start];
            let mut end = start + 1;
            while end < m && stream_flags[end] == flag {
                end += 1;
            }
            let seg: Vec<Station> = stations[start..end]
                .iter()
                .cloned()
                .enumerate()
                .map(|(j, mut st)| {
                    st.source = flag && j == 0;
                    st
                })
                .collect();
            let mut bbox = [
                f64::INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::NEG_INFINITY,
            ];
            for k in start..end {
                bbox[0] = bbox[0].min(xs[k]);
                bbox[1] = bbox[1].min(zs[k]);
                bbox[2] = bbox[2].max(xs[k]);
                bbox[3] = bbox[3].max(zs[k]);
            }
            let qmax = qs[start..end].iter().cloned().fold(0.0f64, f64::max);
            let (wm, dm) = hydro::hydraulic(
                qmax,
                settings.width_scale,
                settings.depth_scale,
                settings.depth_exp,
                2.0,
                (settings.max_width_m > 0.0).then_some(settings.max_width_m),
                (settings.max_depth_m > 0.0).then_some(settings.max_depth_m),
            );
            out.push(Channel {
                name: None,
                stations: seg,
                bbox,
                q_m3s: qmax,
                width_m: wm,
                depth_m: dm,
                priority: qmax.min(1.0e9) as i32,
                material: None,
                biome: None,
                stream: flag,
            });
            start = end;
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Preparation
// ---------------------------------------------------------------------------

/// Prepared rivers for one grid: vector channels + pools, or derived channels.
#[derive(Clone)]
pub struct Prepared {
    pub vectors: PreparedVectors,
    pub derived: bool,
}

/// Reusable caches for interactive use (the live preview): the expensive
/// feature read is kept while only channel geometry or stamping settings
/// change, and the prepared stations are kept while only stamping settings
/// change. Keys include the grid, so a different preview region reloads.
#[derive(Default)]
pub struct PrepareCache {
    load_key: Option<String>,
    loaded: Option<hydro::LoadedFeatures>,
    prep_key: Option<String>,
    prepared: Option<Prepared>,
}

impl PrepareCache {
    pub fn clear(&mut self) {
        *self = PrepareCache::default();
    }
}

fn empty_prepared() -> Prepared {
    Prepared {
        vectors: PreparedVectors::default(),
        derived: false,
    }
}

/// Load and prepare rivers for `cfg` on `ctx`/`heights`, reusing the parts
/// that did not change since the last call with the same `cache`.
pub fn prepare_cached<'a>(
    cfg: &RiverConfig,
    resolved: Dataset,
    ctx: &GridCtx,
    heights: &[f32],
    cache: &'a mut PrepareCache,
    cancel: Option<&AtomicBool>,
) -> Result<&'a Prepared, String> {
    if cfg.is_derived(resolved) {
        cache.load_key = None;
        cache.loaded = None;
        cache.prep_key = None;
        let mut channels = derive_channels(ctx, heights, &cfg.settings);
        channels.sort_by(|a, b| a.priority.cmp(&b.priority));
        let mut vectors = PreparedVectors::default();
        vectors.channels = channels;
        vectors.warnings.push(
            "Channels are derived from the terrain: flow paths and discharge are estimates.".into(),
        );
        cache.prepared = Some(Prepared {
            vectors,
            derived: true,
        });
        return Ok(cache.prepared.as_ref().unwrap());
    }
    let is_cancelled = || cancel.is_some_and(|c| c.load(Ordering::Relaxed));
    if is_cancelled() {
        return Err("cancelled".into());
    }
    let descs = layer_descs(cfg, resolved, ctx)?;
    if descs.is_empty() {
        cache.load_key = None;
        cache.loaded = None;
        cache.prep_key = None;
        cache.prepared = Some(empty_prepared());
        return Ok(cache.prepared.as_ref().unwrap());
    }
    let load_key = cfg.load_key(resolved, ctx);
    if cache.load_key.as_deref() != Some(load_key.as_str()) || cache.loaded.is_none() {
        cache.load_key = None;
        cache.prep_key = None;
        cache.loaded = None;
        cache.prepared = None;
        let crs = Crs::parse(&ctx.crs)?;
        let loaded = hydro::load_features(&crs, &descs, ctx.bounds)?;
        if is_cancelled() {
            return Err("cancelled".into());
        }
        cache.loaded = Some(loaded);
        cache.load_key = Some(load_key);
    }
    let prep_key = cfg.prepare_key(resolved, ctx);
    if cache.prep_key.as_deref() != Some(prep_key.as_str()) || cache.prepared.is_none() {
        cache.prep_key = None;
        cache.prepared = None;
        let scene = scene_for(ctx, 0, 0.0)?;
        let vectors = {
            let loaded = cache.loaded.as_ref().unwrap();
            let mut elev = |x: f64, z: f64| ctx.sample(heights, x, z);
            hydro::prepare_features(&scene, loaded, &mut elev)?
        };
        if is_cancelled() {
            return Err("cancelled".into());
        }
        cache.prepared = Some(Prepared {
            vectors,
            derived: false,
        });
        cache.prep_key = Some(prep_key);
    }
    Ok(cache.prepared.as_ref().unwrap())
}

/// Load and prepare rivers for `cfg` on `ctx`/`heights` in one call.
pub fn prepare_for(
    cfg: &RiverConfig,
    resolved: Dataset,
    ctx: &GridCtx,
    heights: &[f32],
    cancel: Option<&AtomicBool>,
) -> Result<Prepared, String> {
    let mut cache = PrepareCache::default();
    prepare_cached(cfg, resolved, ctx, heights, &mut cache, cancel).cloned()
}

// ---------------------------------------------------------------------------
// Stamping
// ---------------------------------------------------------------------------

/// Optional per-grid stamping parameters. `scale` is the preview stride (1 for
/// the full-resolution map): bank shelf/ramp widths are converted from blocks
/// to this grid's cells. Materials/biomes are resolved indices, `None` leaves
/// them unchanged.
#[derive(Debug, Clone)]
pub struct StampOpts {
    pub scale: f64,
    pub bed_material: Option<u8>,
    pub bank_material: Option<u8>,
    pub river_biome: Option<u8>,
}

impl Default for StampOpts {
    fn default() -> Self {
        StampOpts {
            scale: 1.0,
            bed_material: None,
            bank_material: None,
            river_biome: None,
        }
    }
}

/// Sparse changes a stamp makes to a grid.
#[derive(Debug, Clone, Default)]
pub struct RiverDeltas {
    /// New heights (world Y) for cells whose height changed.
    pub heights: Vec<(u32, f32)>,
    /// Water surface (world Y) per cell touched by a channel/pool/stream bed;
    /// `f32::NAN` marks a dry stream bed (set water to the new ground height).
    pub water: Vec<(u32, f32)>,
    pub mat: Vec<(u32, u8)>,
    pub biome: Vec<(u32, u8)>,
    pub stats: RiverStats,
}

/// Summary of what a stamp did on a grid.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RiverStats {
    pub channels: usize,
    pub streams: usize,
    pub pools: usize,
    pub water_cells: usize,
    pub river_cells: usize,
    pub pool_cells: usize,
    pub stream_bed_cells: usize,
    pub source_cells: usize,
    pub bank_cells: usize,
    pub ramp_cells: usize,
    pub carved_cells: usize,
}

fn overlap(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[2] >= b[0] && a[0] <= b[2] && a[3] >= b[1] && a[1] <= b[3]
}

fn poly_spans(rings: &[Vec<[f64; 2]>], z: f64, out: &mut Vec<(f64, f64)>) {
    out.clear();
    let mut xs: Vec<f64> = Vec::new();
    for ring in rings {
        let n = ring.len();
        if n < 3 {
            continue;
        }
        for i in 0..n {
            let a = ring[i];
            let b = ring[(i + 1) % n];
            if (a[1] > z) != (b[1] > z) {
                let t = (z - a[1]) / (b[1] - a[1]);
                xs.push(a[0] + t * (b[0] - a[0]));
            }
        }
    }
    if xs.len() < 2 {
        return;
    }
    xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    for pair in xs.chunks(2) {
        if pair.len() == 2 && pair[1] > pair[0] {
            out.push((pair[0], pair[1]));
        }
    }
}

fn span_cols(lo: f64, hi: f64, x0: f64, block: f64, w: usize) -> (usize, usize) {
    let a = ((lo - x0) / block - 0.5).floor() + 1.0;
    let b = ((hi - x0) / block - 0.5).ceil();
    let a = a.max(0.0) as usize;
    let b = (b.max(0.0) as usize).min(w);
    (a.min(b), b)
}

fn stamp_pool(p: &Pool, grid: &mut WaterGrid, ctx: &GridCtx) {
    let block = ctx.block_m;
    let x0 = ctx.bounds[0];
    let ztop = ctx.bounds[3];
    let (w, h) = (ctx.width, ctx.height);
    let r0 = ((ztop - p.bbox[3]) / block).floor().max(0.0) as usize;
    let r1 = (((ztop - p.bbox[1]) / block).ceil()).clamp(0.0, h as f64) as usize;
    if r0 >= r1 {
        return;
    }
    let mut spans = Vec::new();
    for r in r0..r1 {
        let z = ztop - r as f64 * block - block * 0.5;
        for part in &p.parts {
            let Part::Polygon(rings) = part else { continue };
            poly_spans(rings, z, &mut spans);
            for &(lo, hi) in &spans {
                let (c0, c1) = span_cols(lo, hi, x0, block, w);
                for c in c0..c1 {
                    let i = r * w + c;
                    if p.priority < grid.priority[i] {
                        continue;
                    }
                    grid.priority[i] = p.priority;
                    grid.wse[i] = Some(p.wse_y);
                    grid.bed[i] = Some(p.wse_y - p.depth_blocks);
                    grid.kind[i] = 2;
                    grid.material[i] = p.material;
                    grid.biome[i] = p.biome;
                }
            }
        }
    }
}

/// Channel copies sized for this grid: at full resolution the prepared
/// two-block minimum applies; at reduced preview resolution the physical width
/// is kept (at least a fraction of a cell so the centreline still paints) so a
/// wide river still looks wider than a creek.
fn reblock_channels(
    channels: &[Channel],
    block_m: f64,
    full_res: bool,
    settings: &RiverSettings,
) -> Vec<Channel> {
    channels
        .iter()
        .map(|c| {
            let mut c2 = c.clone();
            let wb = if full_res {
                hydro::channel_width_blocks(
                    c.width_m,
                    block_m,
                    settings.round_width,
                    Some(settings.min_width_blocks.max(2.0)),
                )
            } else {
                ((c.width_m / block_m) as f32).max(0.75)
            };
            for st in &mut c2.stations {
                st.width_blocks = wb;
            }
            c2
        })
        .collect()
}

/// Stamp prepared channels and pools into `heights` (world Y, in place) and
/// return the sparse changes (height, water, material, biome) plus statistics.
///
/// Mirrors the builder: channel/pool beds are carved to the bed level (never
/// raised), filled channels and pools get their water surface, streams are
/// carved dry one block below the surface with a single source cell, a dry
/// bank shelf is cut flush with the water surface, and the valley side is
/// graded with the bank ramp.
pub fn stamp_into(
    ctx: &GridCtx,
    heights: &mut [f32],
    channels: &[Channel],
    pools: &[Pool],
    settings: &RiverSettings,
    opts: &StampOpts,
) -> RiverDeltas {
    let w = ctx.width;
    let h = ctx.height;
    let n = w * h;
    let mut out = RiverDeltas::default();
    if n == 0 || heights.len() != n {
        return out;
    }
    let scale = if opts.scale > 0.0 && opts.scale.is_finite() {
        opts.scale
    } else {
        1.0
    };
    let full_res = (scale - 1.0).abs() < 1e-9;
    let ramp_c: f32 = if settings.bank_ramp == 0 || settings.bank_slope <= 0.0 {
        0.0
    } else {
        (settings.bank_ramp as f32 / scale as f32).max(1.0)
    };
    let slope_c: f32 = (settings.bank_slope * scale).max(0.0) as f32;
    let ramp_int = if ramp_c > 0.0 {
        ramp_c.round().max(1.0) as u32
    } else {
        0
    };
    let scene = match scene_for(ctx, ramp_int, slope_c as f64) {
        Ok(s) => s,
        Err(_) => return out,
    };
    let orig = heights.to_vec();
    let mut grid = WaterGrid::new(w, h, 0);
    let chans = reblock_channels(channels, ctx.block_m, full_res, settings);
    for ch in &chans {
        if overlap(&ch.bbox, &ctx.bounds) {
            hydro::stamp_channel(ch, &mut grid, &scene);
            out.stats.channels += 1;
            if ch.stream {
                out.stats.streams += 1;
            }
        }
    }
    let mut pool_n = 0usize;
    for p in pools {
        if overlap(&p.bbox, &ctx.bounds) {
            stamp_pool(p, &mut grid, ctx);
            pool_n += 1;
        }
    }
    out.stats.pools = pool_n;

    let mut stream_bed = vec![false; n];
    let mut water_flag = vec![false; n];
    let mut bank = vec![false; n];
    let mut mat_d: Vec<(u32, u8)> = Vec::new();
    let mut bio_d: Vec<(u32, u8)> = Vec::new();

    for i in 0..n {
        if let Some(ws) = grid.wse[i] {
            water_flag[i] = true;
            out.water.push((i as u32, ws));
            out.stats.water_cells += 1;
            if grid.kind[i] == 2 {
                out.stats.pool_cells += 1;
            } else {
                out.stats.river_cells += 1;
            }
            if let Some(bd) = grid.bed[i] {
                if bd < heights[i] {
                    heights[i] = bd;
                }
            }
            if let Some(m) = opts.bed_material.or(grid.material[i]) {
                mat_d.push((i as u32, m));
            }
            if let Some(b) = opts.river_biome.or(grid.biome[i]) {
                bio_d.push((i as u32, b));
            }
        } else if let Some(bd) = grid.bed[i] {
            stream_bed[i] = true;
            out.stats.stream_bed_cells += 1;
            // A dry carved bed: water surface marks it dry at ground level.
            out.water.push((i as u32, f32::NAN));
            if bd < heights[i] {
                heights[i] = bd;
            }
            if let Some(m) = opts.bed_material.or(grid.material[i]) {
                mat_d.push((i as u32, m));
            }
            if let Some(b) = opts.river_biome.or(grid.biome[i]) {
                bio_d.push((i as u32, b));
            }
        }
    }
    // Stream source cells: water surface on a channel cell whose channel is a
    // stream. They are the filled cells that sit on a carved streamline bed:
    // detected by kind == 1 where the water is exactly one block over the bed.
    for i in 0..n {
        if water_flag[i] && grid.kind[i] == 1 {
            if let (Some(ws), Some(bd)) = (grid.wse[i], grid.bed[i]) {
                if (ws - bd - 1.0).abs() < 0.01 {
                    out.stats.source_cells += 1;
                }
            }
        }
    }

    // Dry bank shelf: stream beds count as bank (river biome, already bed mat),
    // filled channel shelves are cut flush with the water surface.
    for i in 0..n {
        if !water_flag[i] && stream_bed[i] {
            bank[i] = true;
        } else if !water_flag[i] && grid.bank[i] != 0 {
            bank[i] = true;
            if grid.bank_wse[i] < heights[i] {
                heights[i] = grid.bank_wse[i];
            }
        }
    }
    if let Some(m) = opts.bank_material {
        for i in 0..n {
            if bank[i] && !stream_bed[i] {
                mat_d.push((i as u32, m));
            }
        }
    }
    if let Some(b) = opts.river_biome {
        for i in 0..n {
            if bank[i] && !stream_bed[i] {
                bio_d.push((i as u32, b));
            }
        }
    }
    for i in 0..n {
        if bank[i] && !water_flag[i] {
            out.stats.bank_cells += 1;
        }
    }

    // Graded valley-side ramp outside the shelf.
    if ramp_c > 0.0 {
        for i in 0..n {
            if water_flag[i] || bank[i] || grid.ramp_pri[i] == i32::MIN {
                continue;
            }
            let d = grid.ramp_d[i].clamp(0.0, ramp_c);
            let new = hydro::ramp_grade(heights[i], grid.ramp_wse[i], d, ramp_c, slope_c);
            if new != heights[i] {
                heights[i] = new;
                out.stats.ramp_cells += 1;
            }
        }
    }

    let mut carved = 0usize;
    for i in 0..n {
        if (heights[i] - orig[i]).abs() > 1e-6 || heights[i] != orig[i] {
            out.heights.push((i as u32, heights[i]));
            if heights[i] < orig[i] {
                carved += 1;
            }
        }
    }
    out.stats.carved_cells = carved;
    out.mat = mat_d;
    out.biome = bio_d;
    out
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    fn test_ctx(w: usize, h: usize) -> GridCtx {
        GridCtx {
            crs: "EPSG:3857".into(),
            bounds: [0.0, 0.0, w as f64 * 10.0, h as f64 * 10.0],
            block_m: 10.0,
            vert_m: 10.0,
            elev_y0: 0.0,
            width: w,
            height: h,
        }
    }

    #[test]
    fn presets_change_shape_but_keep_mapping_related_fields() {
        let mut s = RiverSettings {
            bed_material: "SAND".into(),
            ..Default::default()
        };
        Preset::Canyon.apply(&mut s);
        assert_eq!(s.bank_ramp, 4);
        assert_eq!(s.width_scale, 7.0);
        assert_eq!(s.bed_material, "SAND");
        Preset::Default.apply(&mut s);
        assert_eq!(s.bank_ramp, 12);
        assert_eq!(s.width_scale, 8.0);
        assert_eq!(s.stream_q_max, 30.0);
    }

    #[test]
    fn dataset_profiles_fill_mapping_and_defaults() {
        let mut c = RiverConfig::for_dataset(Dataset::NhdPlusHr);
        assert_eq!(c.q_field, "QBMA");
        assert_eq!(c.q_unit, QUnit::Cfs);
        assert_eq!(c.order_field, "StreamOrde");
        assert_eq!(c.settings.min_order, 4);
        let f = combined_filter(&c).unwrap();
        assert!(f.contains("StreamOrde >= 4"));
        assert!(f.contains("46003"));
        // cfs → m³/s
        assert!((q_scale(&c) - CFS_TO_CMS).abs() < 1e-12);
        c.set_dataset(Dataset::OpenStreetMap);
        assert!(c.q_field.is_empty());
        assert!(c.stream_filter.contains("stream"));
        assert_eq!(c.q_unit, QUnit::Cms);
        let f = combined_filter(&c).unwrap();
        assert!(
            f.contains("canal"),
            "OSM default filter should exclude canals: {f}"
        );
        assert!(crate::expr::Expr::parse(&c.filter).is_ok());
        c.set_dataset(Dataset::MeritHydro);
        assert_eq!(c.q_unit, QUnit::UpstreamKm2);
        assert!((q_scale(&c) - DEFAULT_RUNOFF).abs() < 1e-12);
    }

    #[test]
    fn detect_reads_geojson_properties() {
        let dir = std::env::temp_dir().join(format!("merna_river_detect_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("streams.geojson");
        std::fs::write(
            &p,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"DIS_AV_CMS":12,"ORD_STRA":5},"geometry":null}]}"#,
        )
        .unwrap();
        let mut c = RiverConfig::default();
        c.flow_path = p.to_string_lossy().into_owned();
        let (d, why) = detect_dataset(&c).unwrap();
        assert_eq!(d, Dataset::HydroSheds);
        assert!(why.contains("DIS_AV_CMS"));
        c.dataset = Dataset::Auto;
        c.flow_path.clear();
        assert_eq!(c.resolved_dataset().0, Dataset::DemOnly);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn derived_channels_follow_a_valley_and_streams_get_one_source() {
        // A trench running north→south with walls rising to both sides.
        let (w, h) = (21usize, 40usize);
        let ctx = test_ctx(w, h);
        let mut heights = vec![0f32; w * h];
        for r in 0..h {
            for c in 0..w {
                let d = (c as f32 - 10.0).abs();
                let fall = (h - r) as f32 * 0.5; // slopes toward the south (row h-1)
                heights[r * w + c] = d * d * 0.4 + fall;
            }
        }
        let mut s = RiverSettings::default();
        s.derive_threshold_km2 = 0.02;
        s.runoff = 2.0; // strong discharge so the lower reach becomes a river
        let chans = derive_channels(&ctx, &heights, &s);
        assert!(!chans.is_empty(), "no derived channels");
        let all: usize = chans.iter().map(|c| c.stations.len()).sum();
        assert!(all >= 8, "derived network too short: {all}");
        let streams: Vec<_> = chans.iter().filter(|c| c.stream).collect();
        assert!(!streams.is_empty(), "expected stream-class reaches");
        for ch in &streams {
            let sources = ch.stations.iter().filter(|s| s.source).count();
            assert_eq!(sources, 1, "a stream branch needs exactly one source");
            assert!(ch.stations[0].source);
        }
        for ch in chans.iter().filter(|c| !c.stream) {
            assert!(ch.stations.iter().all(|s| !s.source));
        }
    }

    #[test]
    fn stamp_carves_a_two_block_floor_and_dry_bed_for_streams() {
        let (w, h) = (30usize, 20usize);
        let ctx = test_ctx(w, h);
        let heights = vec![20.0f32; w * h];
        // One river (width 30 m = 3 blocks at 10 m) and one stream, both running east.
        let stations = |stream: bool| -> Vec<Station> {
            (0..25)
                .map(|c| Station {
                    x: 5.0 + c as f64 * 10.0,
                    z: 100.0,
                    wse_y: 19.0,
                    bed_y: 18.0,
                    width_blocks: 3.0,
                    depth_blocks: 1.0,
                    source: stream && c == 0,
                })
                .collect()
        };
        let river = Channel {
            name: None,
            stations: stations(false),
            bbox: [0.0, 90.0, 300.0, 110.0],
            q_m3s: 200.0,
            width_m: 30.0,
            depth_m: 2.0,
            priority: 0,
            material: None,
            biome: None,
            stream: false,
        };
        let stream = Channel {
            name: None,
            stations: stations(true),
            bbox: [0.0, 90.0, 300.0, 110.0],
            q_m3s: 10.0,
            width_m: 20.0,
            depth_m: 1.0,
            priority: 1,
            material: None,
            biome: None,
            stream: true,
        };
        let mut s = RiverSettings::default();
        s.bank_ramp = 0;
        let mut hs = heights.clone();
        let out = stamp_into(&ctx, &mut hs, &[river], &[], &s, &StampOpts::default());
        assert!(
            out.stats.river_cells >= 3,
            "river cells {}",
            out.stats.river_cells
        );
        assert!(out.stats.water_cells >= 3);
        let wet = out.water.iter().filter(|(_, y)| y.is_finite()).count();
        assert!(wet >= 3);
        assert_eq!(out.stats.stream_bed_cells, 0);

        let mut hs2 = heights.clone();
        let out2 = stamp_into(&ctx, &mut hs2, &[stream], &[], &s, &StampOpts::default());
        assert!(
            out2.stats.stream_bed_cells >= 10,
            "dry bed cells {}",
            out2.stats.stream_bed_cells
        );
        assert_eq!(out2.stats.source_cells, 1, "stream needs one source cell");
        let dry = out2.water.iter().filter(|(_, y)| y.is_nan()).count();
        assert_eq!(dry, out2.stats.stream_bed_cells);
        // Stream bed is carved at least one block below the old ground; the dry
        // bank shelf beside it is cut flush with the water surface (19).
        for &(i, y) in &out2.heights {
            assert!(y <= 19.0 + 1e-4, "cell {i} heights {y}");
        }
        assert!(
            out2.heights.iter().filter(|&&(_, y)| y <= 18.5).count() >= out2.stats.stream_bed_cells,
            "stream bed cells should reach the one-block-deep bed"
        );
    }
}
