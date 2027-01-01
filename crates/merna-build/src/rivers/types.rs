use super::*;

pub const CFS_TO_CMS: f64 = 0.028316846592;
pub const DEFAULT_RUNOFF: f64 = 0.03;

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

    pub(super) fn vert_m_for_key(&self) -> f64 {
        self.georef.vert_m
    }
}
