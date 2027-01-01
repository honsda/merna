use super::*;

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

pub(super) fn gpkg_open(path: &Path) -> Option<rusqlite::Connection> {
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

pub(super) fn split_source_table(src: &str) -> (&str, Option<&str>) {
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

pub(super) fn q_scale(cfg: &RiverConfig) -> f64 {
    match cfg.q_unit {
        QUnit::Cms => 1.0,
        QUnit::Cfs => CFS_TO_CMS,
        QUnit::UpstreamKm2 => cfg.settings.runoff.max(0.0001),
    }
}

pub(super) fn combined_filter(cfg: &RiverConfig) -> Option<String> {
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

pub(super) fn nonempty(s: &str) -> Option<String> {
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

pub(super) fn smooth_mean(v: &mut [f32], radius: usize) {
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
    pub(super) load_key: Option<String>,
    pub(super) loaded: Option<hydro::LoadedFeatures>,
    pub(super) prep_key: Option<String>,
    pub(super) prepared: Option<Prepared>,
}

impl PrepareCache {
    pub fn clear(&mut self) {
        *self = PrepareCache::default();
    }
}

pub(super) fn empty_prepared() -> Prepared {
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
