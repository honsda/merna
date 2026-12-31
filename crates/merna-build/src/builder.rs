//! Banded scene builder: `scene.toml` in, the four WorldPainter maps out.
//!
//! The map is built in horizontal bands of `scene.tile_rows` rows (plus a halo
//! used by neighbourhood operations), so peak memory is proportional to
//! `width * (tile_rows + 2 * halo)` and independent of the map height. Vector
//! features are prepared **once** for the whole scene (stations, water surface
//! elevations, pools, masks) so every band sees identical water levels; each
//! band then only stamps the features that touch it.
//!
//! Stage order inside a band:
//!
//! 1. masks, heights (first height layer wins, per-layer nodata policy),
//!    raster water surfaces and categorical material/biome layers;
//! 2. vector channels/pools/masks;
//! 3. the sea stage: drown everything encoded below sea level, grade a shelf,
//!    cut the shore ring flush;
//! 4. derived fields (slope, relief, water distance/WSE, noise, lon/lat);
//! 5. material/biome defaults, then the ordered rule stack (rules win);
//! 6. the four PNG rows + statistics.

use crate::descriptor::{MapKind, ParsedNodata, Resample as DResample, SceneFile};
use crate::hydro::{self, PreparedVectors, WaterGrid};
use crate::rules::{CellEnv, RuleSet};
use crate::tiff::{RasterWindow, Resample as TResample, TiffReader};
use crate::vector::{Crs, Part, VectorLayer};
use merna_core::png::RowWriter;
use merna_core::terrain::{FastPerlin, MAT_GRASS, MAT_GRAVEL, MAT_MUD, MAT_SAND};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// How many rows of halo the neighbourhood stages need (sea shelf distance,
/// relief, slope, shore ring). Larger values cost memory, not correctness.
const MIN_HALO: usize = 24;

/// Rendered height of a water/terrain pixel is `blockY - 1 + hoff`, so the map
/// can store world Y from `1 - hoff` to `256 - hoff`.
const PNG_MAX: i32 = 255;

#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    /// Output directory for the four PNGs and `meta.json`.
    pub out: PathBuf,
    /// Overwrite an existing build.
    pub force: bool,
    /// Suppress progress lines.
    pub quiet: bool,
    /// Directory relative sources resolve from (defaults to the descriptor's
    /// directory, which `SceneFile::load` already stores in the scene).
    pub base: PathBuf,
}

#[derive(Debug, Clone, Serialize)]
pub struct BuildReport {
    pub id: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub hmin: i32,
    pub hmax: i32,
    pub hoff: i32,
    pub wse_min: i32,
    pub wse_max: i32,
    pub water_cells: u64,
    /// Water cells by kind (channel / pool / sea) and the dry bank and shore cells.
    pub river_cells: u64,
    pub lake_cells: u64,
    pub sea_cells: u64,
    pub bank_cells: u64,
    pub shore_cells: u64,
    pub nodata_cells: u64,
    pub height_clamped: u64,
    pub bands: u32,
    pub seconds: f64,
    pub vectors: usize,
}

pub fn build_scene(scene: &SceneFile, opts: &BuildOptions) -> Result<BuildReport, String> {
    let t0 = Instant::now();
    scene.validate()?;
    let crs = Crs::parse(&scene.scene.crs)?;
    if matches!(crs, Crs::Other(_)) {
        return Err(format!(
            "scene: CRS {:?} is not supported (EPSG:3857, UTM, WGS84); reproject the inputs first",
            scene.scene.crs
        ));
    }
    let (width, height) = scene.grid_size();
    let w = width as usize;
    let h = height as usize;

    let out = if opts.out.as_os_str().is_empty() {
        PathBuf::from(&scene.scene.id)
    } else {
        opts.out.clone()
    };
    if !opts.force && out.join("meta.json").exists() {
        return Err(format!(
            "build: {} already contains a scene (use --force to overwrite)",
            out.display()
        ));
    }
    fs::create_dir_all(&out).map_err(|e| format!("build: cannot create {}: {e}", out.display()))?;

    let mut inputs = Inputs::open(scene, &crs)?;
    if inputs.height.is_empty() {
        return Err("scene: at least one [[layer]] with map = \"height\" is required".into());
    }

    let band_rows = (scene.scene.tile_rows as usize).max(16);
    // The graded river bank ramp reaches `bank_ramp` cells beyond the shelf, so
    // the halo must cover it for every band to see the complete transition.
    let ramp = scene.scene.bank_ramp as usize;
    let halo = (scene.scene.halo.map(|v| v as usize).unwrap_or(MIN_HALO))
        .max(4)
        .max(if ramp > 0 { ramp + 8 } else { 0 });

    let hoff = match scene.scene.hoff {
        Some(v) => v,
        None => {
            let ts = Instant::now();
            let hmin = scan_hmin(scene, &mut inputs, band_rows, w, h)?;
            let hoff = (2 - hmin).max(16);
            log(
                opts,
                &format!(
                    "height min {} -> hoff {} ({:.1}s)",
                    hmin,
                    hoff,
                    ts.elapsed().as_secs_f64()
                ),
            );
            hoff
        }
    };

    let rules = RuleSet::compile(scene)?;
    let ids = Ids::new(scene);
    let prepared = prepare_vectors(scene, &crs, &mut inputs)?;
    if !opts.quiet {
        for warn in &prepared.warnings {
            eprintln!("merna build: {warn}");
        }
    }

    let mut writers = Writers::create(&out, width, height)?;
    let mut stats = new_stats();
    let t_build = Instant::now();
    let mut band = 0u32;
    let mut r0 = 0usize;
    while r0 < h {
        let r1 = (r0 + band_rows).min(h);
        build_band(
            scene,
            &mut inputs,
            &prepared,
            &rules,
            &ids,
            hoff,
            r0,
            r1,
            halo,
            &mut writers,
            &mut stats,
        )?;
        band += 1;
        if !opts.quiet && (band % 8 == 0 || r1 == h) {
            eprintln!(
                "merna build: rows {}/{} ({:.1}s)",
                r1,
                h,
                t_build.elapsed().as_secs_f64()
            );
        }
        r0 = r1;
    }
    writers.finish()?;

    let seconds = t0.elapsed().as_secs_f64();
    let report = BuildReport {
        id: scene.scene.id.clone(),
        title: scene.scene.title.clone(),
        width,
        height,
        hmin: if stats.hmin == i32::MAX {
            0
        } else {
            stats.hmin
        },
        hmax: if stats.hmax == i32::MIN {
            0
        } else {
            stats.hmax
        },
        hoff,
        wse_min: if stats.wse_min == i32::MAX {
            0
        } else {
            stats.wse_min
        },
        wse_max: if stats.wse_max == i32::MIN {
            0
        } else {
            stats.wse_max
        },
        water_cells: stats.water,
        river_cells: stats.river,
        lake_cells: stats.lake,
        sea_cells: stats.sea,
        bank_cells: stats.bank,
        shore_cells: stats.shore,
        nodata_cells: stats.nodata,
        height_clamped: stats.clamped,
        bands: band,
        seconds,
        vectors: prepared.channels.len() + prepared.pools.len() + prepared.masks.len(),
    };
    write_meta(scene, &out, &report, &stats, hoff)?;
    log(
        opts,
        &format!(
            "wrote {} ({}x{}, hoff={}, {} water cells) in {:.1}s",
            out.display(),
            width,
            height,
            hoff,
            report.water_cells,
            seconds
        ),
    );
    Ok(report)
}

fn log(opts: &BuildOptions, msg: &str) {
    if !opts.quiet {
        eprintln!("merna build: {msg}");
    }
}

// --- inputs ----------------------------------------------------------------

struct Layer {
    desc_name: String,
    reader: TiffReader,
    resample: TResample,
    nodata: ParsedNodata,
    /// Value -> material/biome index (or 0/1 for masks).
    map: Vec<(f64, u8)>,
    default: u8,
    scale: f64,
    offset: f64,
    min: Option<f64>,
    max: Option<f64>,
    band: u16,
}

impl Layer {
    fn open(
        scene: &SceneFile,
        desc: &crate::descriptor::LayerDesc,
        crs: &Crs,
    ) -> Result<Layer, String> {
        let path = scene.resolve(&desc.source);
        let reader = TiffReader::open(&path)?;
        if let (Some(r), Some(s)) = (reader.info.epsg, crs.epsg()) {
            if r != s {
                return Err(format!(
                    "raster {}: EPSG:{} but the scene is EPSG:{}; reproject it first \
                     (gdalwarp -t_srs EPSG:{})",
                    path.display(),
                    r,
                    s,
                    s
                ));
            }
        }
        if desc.band as u16 > reader.info.bands {
            return Err(format!(
                "raster {}: band {} but the file has {} band(s)",
                path.display(),
                desc.band,
                reader.info.bands
            ));
        }
        let categorical = matches!(
            desc.map,
            MapKind::Materials | MapKind::Biomes | MapKind::Mask
        );
        let resample = if categorical {
            TResample::Nearest
        } else {
            match desc.resample {
                DResample::Nearest => TResample::Nearest,
                DResample::Bilinear => TResample::Bilinear,
                DResample::Average => TResample::Average,
            }
        };
        let name = desc.name.clone().unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("layer")
                .to_string()
        });
        // Resolve the value table against the scene's material/biome tables.
        let mut map = Vec::new();
        let mut default = 0u8;
        for t in &desc.table {
            let idx = match desc.map {
                MapKind::Materials => scene.material_index(&t.to),
                MapKind::Biomes => scene.biome_index(&t.to),
                MapKind::Mask => Some(1),
                _ => None,
            }
            .ok_or_else(|| {
                format!(
                    "layer {name}: table value {} -> {:?} is not a known {} name",
                    t.value,
                    t.to,
                    match desc.map {
                        MapKind::Materials => "material",
                        MapKind::Biomes => "biome",
                        _ => "mask",
                    }
                )
            })?;
            if desc.map == MapKind::Materials && idx > 63 {
                return Err(format!(
                    "layer {name}: material {:?} has index {idx}; materials.png can encode 0..=63",
                    t.to
                ));
            }
            map.push((t.value, idx));
        }
        if let Some(d) = &desc.default {
            default = match desc.map {
                MapKind::Materials => scene.material_index(d),
                MapKind::Biomes => scene.biome_index(d),
                MapKind::Mask => Some(1),
                _ => None,
            }
            .ok_or_else(|| format!("layer {name}: default {d:?} is not known"))?;
        }
        Ok(Layer {
            desc_name: name,
            reader,
            resample,
            nodata: desc.nodata.parsed()?,
            map,
            default,
            scale: desc.scale,
            offset: desc.offset,
            min: desc.min,
            max: desc.max,
            band: desc.band as u16,
        })
    }

    fn read(&mut self, win: [f64; 4], w: usize, h: usize) -> Result<RasterWindow, String> {
        self.reader.read_window(win, w, h, self.resample, self.band)
    }

    /// Physical value: `raw * scale + offset`, clamped to `[min, max]`.
    fn metres(&self, raw: f64) -> f64 {
        let mut v = raw * self.scale + self.offset;
        if let Some(m) = self.min {
            v = v.max(m);
        }
        if let Some(m) = self.max {
            v = v.min(m);
        }
        v
    }

    /// Table lookup for a categorical value (ties resolve to the first entry).
    fn index_for(&self, value: f64) -> u8 {
        let v = value.round();
        for (k, idx) in &self.map {
            if (k - v).abs() < 0.5 {
                return *idx;
            }
        }
        self.default
    }
}

struct Inputs {
    height: Vec<Layer>,
    water: Vec<Layer>,
    materials: Vec<Layer>,
    biomes: Vec<Layer>,
    masks: Vec<Layer>,
}

impl Inputs {
    fn open(scene: &SceneFile, crs: &Crs) -> Result<Inputs, String> {
        let mut out = Inputs {
            height: Vec::new(),
            water: Vec::new(),
            materials: Vec::new(),
            biomes: Vec::new(),
            masks: Vec::new(),
        };
        for desc in &scene.layer {
            let layer = Layer::open(scene, desc, crs)?;
            match desc.map {
                MapKind::Height => out.height.push(layer),
                MapKind::Water => out.water.push(layer),
                MapKind::Materials => out.materials.push(layer),
                MapKind::Biomes => out.biomes.push(layer),
                MapKind::Mask => {
                    if out.masks.iter().any(|l| l.desc_name == layer.desc_name) {
                        return Err(format!(
                            "layer {:?}: two mask layers share the name",
                            layer.desc_name
                        ));
                    }
                    out.masks.push(layer);
                }
            }
        }
        Ok(out)
    }
}

// --- band geometry ---------------------------------------------------------

fn band_window(scene: &SceneFile, w: usize, r0: usize, r1: usize) -> [f64; 4] {
    let b = scene.scene.bounds;
    let block = scene.scene.block_m;
    [
        b[0],
        b[3] - r1 as f64 * block,
        b[0] + w as f64 * block,
        b[3] - r0 as f64 * block,
    ]
}

// --- height reading --------------------------------------------------------

/// Composite every height layer over `win`. Earlier layers win per cell; a
/// layer's nodata policy applies to cells it is responsible for. Whatever is
/// still missing is filled from the nearest valid cell (BFS) or, failing that,
/// from sea level and flagged as nodata.
fn assemble_height(
    scene: &SceneFile,
    layers: &mut [Layer],
    win: [f64; 4],
    w: usize,
    wh: usize,
    sea_y: f32,
    masks: &HashMap<String, Vec<u8>>,
) -> Result<(Vec<f32>, Vec<u8>), String> {
    let n = w * wh;
    let mut y = vec![f32::NAN; n];
    let mut want = vec![0u8; n]; // 1 = nearest fill, 2 = leave as nodata
    for layer in layers.iter_mut() {
        let rw = layer.read(win, w, wh)?;
        for i in 0..n {
            if !y[i].is_nan() {
                continue;
            }
            if rw.valid[i] != 0 {
                let v = layer.metres(rw.data[i]);
                if v.is_finite() {
                    // Heights are integer block steps: an elevation of 90 m with a
                    // 20 m step is Y 9.5, and a fractional grid would put the
                    // cell below sea level. Rounding first keeps every cell on an
                    // integer block step.
                    y[i] = scene.encode_y(v).round() as f32;
                    continue;
                }
            }
            match &layer.nodata {
                ParsedNodata::Skip => {}
                // 0 m, not the encoded sea level: the sea stage grades a bed below it.
                ParsedNodata::Sea => y[i] = scene.encode_y(0.0).round() as f32,
                ParsedNodata::Fixed(v) => y[i] = scene.encode_y(*v).round() as f32,
                ParsedNodata::Nearest => want[i] = 1,
                ParsedNodata::Mask(name) => {
                    let on = masks.get(name).map(|m| m[i] != 0).unwrap_or(false);
                    want[i] = if on { 1 } else { 2 };
                }
            }
        }
    }
    if want.iter().any(|&v| v == 1) {
        fill_nearest(&mut y, &want, w, wh);
    }
    let mut nodata = vec![0u8; n];
    for i in 0..n {
        if y[i].is_nan() {
            y[i] = sea_y;
            nodata[i] = 1;
        }
    }
    Ok((y, nodata))
}

/// Fill cells flagged `want == 1` with the value of the nearest finite cell.
fn fill_nearest(y: &mut [f32], want: &[u8], w: usize, wh: usize) {
    let n = w * wh;
    let src_value: Vec<f32> = y.to_vec();
    let mut dist = vec![u16::MAX; n];
    let mut src = vec![0u32; n];
    let mut q: VecDeque<usize> = VecDeque::new();
    for i in 0..n {
        if y[i].is_finite() {
            dist[i] = 0;
            src[i] = i as u32;
            q.push_back(i);
        }
    }
    while let Some(i) = q.pop_front() {
        let d = dist[i];
        if d >= 1024 {
            continue;
        }
        let r = i / w;
        let c = i % w;
        let nd = d + 1;
        let mut cand = [usize::MAX; 4];
        let mut k = 0;
        if c > 0 {
            cand[k] = i - 1;
            k += 1;
        }
        if c + 1 < w {
            cand[k] = i + 1;
            k += 1;
        }
        if r > 0 {
            cand[k] = i - w;
            k += 1;
        }
        if r + 1 < wh {
            cand[k] = i + w;
            k += 1;
        }
        for &j in &cand[..k] {
            if dist[j] == u16::MAX {
                dist[j] = nd;
                src[j] = src[i];
                q.push_back(j);
            }
        }
    }
    for i in 0..n {
        if y[i].is_nan() && want[i] == 1 && dist[i] != u16::MAX {
            let s = src[i] as usize;
            y[i] = src_value[s];
        }
    }
}

fn scan_hmin(
    scene: &SceneFile,
    inputs: &mut Inputs,
    band_rows: usize,
    w: usize,
    h: usize,
) -> Result<i32, String> {
    let sea_y = scene.sea_y() as f32;
    let masks = HashMap::new();
    let mut hmin = i32::MAX;
    let mut r0 = 0usize;
    while r0 < h {
        let r1 = (r0 + band_rows).min(h);
        let win = band_window(scene, w, r0, r1);
        let (y, _) = assemble_height(scene, &mut inputs.height, win, w, r1 - r0, sea_y, &masks)?;
        for v in y {
            if v.is_finite() {
                hmin = hmin.min(v.round() as i32);
            }
        }
        r0 = r1;
    }
    Ok(if hmin == i32::MAX { 0 } else { hmin })
}

// --- vectors ---------------------------------------------------------------

fn prepare_vectors(
    scene: &SceneFile,
    crs: &Crs,
    inputs: &mut Inputs,
) -> Result<PreparedVectors, String> {
    if scene.vector.is_empty() {
        return Ok(PreparedVectors::default());
    }
    let mut layers: Vec<VectorLayer> = Vec::with_capacity(scene.vector.len());
    for desc in &scene.vector {
        layers.push(VectorLayer::open(&resolve_vector(scene, desc), crs)?);
    }
    let mut elev = |x: f64, z: f64| -> Option<f64> {
        let layer = inputs.height.first_mut()?;
        match layer.reader.sample_point(x, z, layer.band) {
            Ok(Some(v)) => Some(layer.metres(v)),
            _ => None,
        }
    };
    hydro::prepare(scene, &mut layers, &mut elev)
}

fn resolve_vector(
    scene: &SceneFile,
    desc: &crate::descriptor::VectorDesc,
) -> crate::descriptor::VectorDesc {
    let mut d = desc.clone();
    // `path.gpkg:table` keeps its trailing table name; only the path part is resolved.
    let (path, table) = match d.source.rsplit_once(':') {
        Some((p, t))
            if !t.contains(['\\', '/'])
                && !t.is_empty()
                && p.len() > 1
                && Path::new(p).extension().is_some() =>
        {
            (p.to_string(), Some(t.to_string()))
        }
        _ => (d.source.clone(), None),
    };
    let resolved = scene.resolve(Path::new(&path));
    d.source = match table {
        Some(t) => format!("{}:{}", resolved.display(), t),
        None => resolved.display().to_string(),
    };
    d
}

/// Even-odd scanline crossings of one polygon (exterior + holes) at z.
/// Appends sorted `(xlo, xhi)` spans to `out`.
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

/// Columns whose centres fall inside the horizontal span `(lo, hi)`.
fn span_cols(lo: f64, hi: f64, x0: f64, block: f64, w: usize) -> (usize, usize) {
    let a = ((lo - x0) / block - 0.5).floor() + 1.0;
    let b = ((hi - x0) / block - 0.5).ceil();
    let a = a.max(0.0) as usize;
    let b = (b.max(0.0) as usize).min(w);
    (a.min(b), b)
}

/// Row range of the band grid touched by a bbox in scene coordinates.
fn bbox_rows(bb: &[f64; 4], ztop: f64, block: f64, wr0: usize, wh: usize) -> (usize, usize) {
    let r0 = (((ztop - bb[3]) / block - wr0 as f64).floor()).max(0.0) as usize;
    let r1 = (((ztop - bb[1]) / block - wr0 as f64).ceil()).clamp(0.0, wh as f64) as usize;
    (r0.min(wh), r1)
}

/// Rasterise a pool (flat water surface polygon) into the band grid.
fn stamp_pool(
    p: &hydro::Pool,
    grid: &mut WaterGrid,
    scene: &SceneFile,
    _win: [f64; 4],
    w: usize,
    wh: usize,
    wr0: usize,
) {
    let block = scene.scene.block_m;
    let x0 = scene.scene.bounds[0];
    let ztop = scene.scene.bounds[3];
    let (r0, r1) = bbox_rows(&p.bbox, ztop, block, wr0, wh);
    if r0 >= r1 {
        return;
    }
    let mut spans = Vec::new();
    for r in r0..r1 {
        let z = ztop - (wr0 + r) as f64 * block - block * 0.5;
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

/// Rasterise a vector mask (any geometry) into the band mask array.
fn stamp_mask(
    m: &hydro::MaskFeature,
    masks: &mut HashMap<String, Vec<u8>>,
    scene: &SceneFile,
    w: usize,
    wh: usize,
    wr0: usize,
) {
    let block = scene.scene.block_m;
    let x0 = scene.scene.bounds[0];
    let ztop = scene.scene.bounds[3];
    let (r0, r1) = bbox_rows(&m.bbox, ztop, block, wr0, wh);
    if r0 >= r1 {
        return;
    }
    let target = masks
        .entry(m.name.clone())
        .or_insert_with(|| vec![0u8; w * wh]);
    let mut spans = Vec::new();
    for part in &m.parts {
        match part {
            Part::Polygon(rings) => {
                for r in r0..r1 {
                    let z = ztop - (wr0 + r) as f64 * block - block * 0.5;
                    poly_spans(rings, z, &mut spans);
                    for &(lo, hi) in &spans {
                        let (c0, c1) = span_cols(lo, hi, x0, block, w);
                        for c in c0..c1 {
                            target[r * w + c] = 1;
                        }
                    }
                }
            }
            Part::Line(pts) => {
                // Lines count when they pass within half a block of the centre.
                let half = block * 0.5;
                for pair in pts.windows(2) {
                    let a = pair[0];
                    let b = pair[1];
                    let bb = [
                        a[0].min(b[0]) - half,
                        a[1].min(b[1]) - half,
                        a[0].max(b[0]) + half,
                        a[1].max(b[1]) + half,
                    ];
                    let (rr0, rr1) = bbox_rows(&bb, ztop, block, wr0, wh);
                    let c0 = (((bb[0] - x0) / block).floor()).max(0.0) as usize;
                    let c1 = (((bb[2] - x0) / block).ceil()).clamp(0.0, w as f64) as usize;
                    for r in rr0..rr1 {
                        let z = ztop - (wr0 + r) as f64 * block - block * 0.5;
                        for c in c0..c1 {
                            let x = x0 + c as f64 * block + block * 0.5;
                            if seg_dist(a, b, [x, z]) <= half {
                                target[r * w + c] = 1;
                            }
                        }
                    }
                }
            }
            Part::Point(pt) => {
                let rr = ((ztop - pt[1]) / block - wr0 as f64).floor();
                let cc = ((pt[0] - x0) / block).floor();
                if rr >= 0.0 && rr < wh as f64 && cc >= 0.0 && cc < w as f64 {
                    target[rr as usize * w + cc as usize] = 1;
                }
            }
        }
    }
}

fn seg_dist(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> f64 {
    let vx = b[0] - a[0];
    let vy = b[1] - a[1];
    let wx = p[0] - a[0];
    let wy = p[1] - a[1];
    let len2 = vx * vx + vy * vy;
    let t = if len2 > 0.0 {
        ((wx * vx + wy * vy) / len2).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let dx = wx - vx * t;
    let dy = wy - vy * t;
    (dx * dx + dy * dy).sqrt()
}

// --- sea stage -------------------------------------------------------------

/// Give every 0 m sea cell a graded bed: one block below the surface at the
/// coast, two blocks deeper every two blocks offshore, capped at nine.
/// `shelf` marks the cells to regrade; the distance is measured to the
/// nearest cell that is not in `shelf` (land or real bathymetry).
fn sea_shelf(y: &mut [f32], shelf: &[u8], w: usize, wh: usize, sea_y: f32, halo: usize) {
    let n = w * wh;
    let cap = (halo as u16).saturating_add(2);
    let mut dist = vec![u16::MAX; n];
    let mut q: VecDeque<usize> = VecDeque::new();
    for i in 0..n {
        if shelf[i] == 0 {
            dist[i] = 0;
            q.push_back(i);
        }
    }
    while let Some(i) = q.pop_front() {
        let d = dist[i];
        if d >= cap {
            continue;
        }
        let r = i / w;
        let c = i % w;
        let nd = d + 1;
        let mut cand = [usize::MAX; 4];
        let mut k = 0;
        if c > 0 {
            cand[k] = i - 1;
            k += 1;
        }
        if c + 1 < w {
            cand[k] = i + 1;
            k += 1;
        }
        if r > 0 {
            cand[k] = i - w;
            k += 1;
        }
        if r + 1 < wh {
            cand[k] = i + w;
            k += 1;
        }
        for &j in &cand[..k] {
            if dist[j] == u16::MAX {
                dist[j] = nd;
                q.push_back(j);
            }
        }
    }
    for i in 0..n {
        if shelf[i] != 0 {
            let d = if dist[i] == u16::MAX { cap } else { dist[i] };
            let depth = (1.0 + ((d as f32 - 1.0) / 2.0).floor()).clamp(1.0, 9.0);
            y[i] = sea_y - depth;
        }
    }
}

/// Sea plus the dry cells touching it (one 4-neighbour dilation): the shore ring.
///
/// Only a single step is grown: the ring is the beach, one block wide. Repeated
/// dilation would turn every coastal plain into sand.
fn shore_ring(is_sea: &[u8], w: usize, wh: usize) -> Vec<u8> {
    let mut ring = is_sea.to_vec();
    for r in 0..wh {
        for c in 0..w {
            let i = r * w + c;
            if is_sea[i] == 0 {
                continue;
            }
            if c > 0 {
                ring[i - 1] = 1;
            }
            if c + 1 < w {
                ring[i + 1] = 1;
            }
            if r > 0 {
                ring[i - w] = 1;
            }
            if r + 1 < wh {
                ring[i + w] = 1;
            }
        }
    }
    ring
}

// --- derived fields --------------------------------------------------------

/// Per-cell max of `|v - neighbour|` over the 4-neighbourhood.
fn slope4(surf: &[f32], w: usize, wh: usize) -> Vec<f32> {
    let mut out = vec![0f32; w * wh];
    for r in 0..wh {
        for c in 0..w {
            let i = r * w + c;
            let v = surf[i];
            let mut m = 0f32;
            if c > 0 {
                m = m.max((v - surf[i - 1]).abs());
            }
            if c + 1 < w {
                m = m.max((v - surf[i + 1]).abs());
            }
            if r > 0 {
                m = m.max((v - surf[i - w]).abs());
            }
            if r + 1 < wh {
                m = m.max((v - surf[i + w]).abs());
            }
            out[i] = m;
        }
    }
    out
}

/// 7x7 max-min relief via two separable passes.
fn relief7(surf: &[f32], w: usize, wh: usize) -> Vec<f32> {
    let radius = 3usize;
    let mut hmax = vec![0f32; w * wh];
    let mut hmin = vec![0f32; w * wh];
    for r in 0..wh {
        for c in 0..w {
            let lo = c.saturating_sub(radius);
            let hi = (c + radius).min(w - 1);
            let mut mx = f32::MIN;
            let mut mn = f32::MAX;
            for cc in lo..=hi {
                let v = surf[r * w + cc];
                if v.is_finite() {
                    mx = mx.max(v);
                    mn = mn.min(v);
                }
            }
            hmax[r * w + c] = mx;
            hmin[r * w + c] = mn;
        }
    }
    let mut out = vec![0f32; w * wh];
    for r in 0..wh {
        let lo = r.saturating_sub(radius);
        let hi = (r + radius).min(wh - 1);
        for c in 0..w {
            let mut mx = f32::MIN;
            let mut mn = f32::MAX;
            for rr in lo..=hi {
                let i = rr * w + c;
                mx = mx.max(hmax[i]);
                mn = mn.min(hmin[i]);
            }
            let v = if mx.is_finite() && mn.is_finite() {
                (mx - mn).max(0.0)
            } else {
                0.0
            };
            out[r * w + c] = v;
        }
    }
    out
}

/// Distance to the nearest water cell (capped) and that cell's water surface.
fn water_distance(water: &[u8], wse: &[f32], w: usize, wh: usize) -> (Vec<u8>, Vec<f32>) {
    let n = w * wh;
    let mut dist = vec![u8::MAX; n];
    let mut wwi = vec![f32::NAN; n];
    let mut q: VecDeque<usize> = VecDeque::new();
    for i in 0..n {
        if water[i] != 0 {
            dist[i] = 0;
            wwi[i] = wse[i].round();
            q.push_back(i);
        }
    }
    while let Some(i) = q.pop_front() {
        let d = dist[i];
        if d >= 3 {
            continue;
        }
        let r = i / w;
        let c = i % w;
        let nd = d + 1;
        let mut cand = [usize::MAX; 4];
        let mut k = 0;
        if c > 0 {
            cand[k] = i - 1;
            k += 1;
        }
        if c + 1 < w {
            cand[k] = i + 1;
            k += 1;
        }
        if r > 0 {
            cand[k] = i - w;
            k += 1;
        }
        if r + 1 < wh {
            cand[k] = i + w;
            k += 1;
        }
        for &j in &cand[..k] {
            if dist[j] == u8::MAX {
                dist[j] = nd;
                wwi[j] = wwi[i];
                q.push_back(j);
            }
        }
    }
    (dist, wwi)
}

/// Lattice hash for the value-noise field (32-bit wraps).
#[inline]
fn hash2(ix: i64, iz: i64, seed: i64) -> f64 {
    const M32: u64 = 0xFFFF_FFFF;
    #[inline]
    fn imul32(a: i64, b: i64) -> u64 {
        (a as u64 & M32).wrapping_mul(b as u64 & M32) & M32
    }
    let mut h = imul32(ix, 374_761_393) ^ imul32(iz, 668_265_263) ^ imul32(seed, 362_437);
    h &= M32;
    h = (h ^ (h >> 13)) & M32;
    h = imul32(h as i64, 1_274_126_177);
    h = (h ^ (h >> 16)) & M32;
    h as f64 / 4_294_967_295.0
}

/// One octave of hashed lattice value noise.
#[inline]
fn value_noise_at(x: f64, z: f64, scale: f64, seed: i64) -> f64 {
    let fx = x / scale;
    let fz = z / scale;
    let ix = fx.floor();
    let iz = fz.floor();
    let mut tx = fx - ix;
    let mut tz = fz - iz;
    tx = tx * tx * (3.0 - 2.0 * tx);
    tz = tz * tz * (3.0 - 2.0 * tz);
    let (ix, iz) = (ix as i64, iz as i64);
    let a = hash2(ix, iz, seed);
    let b = hash2(ix + 1, iz, seed);
    let c = hash2(ix, iz + 1, seed);
    let d = hash2(ix + 1, iz + 1, seed);
    let ab = a + (b - a) * tx;
    ab + ((c + (d - c) * tx) - ab) * tz
}

/// Two-octave value noise in 0..1 over block indices.
#[inline]
fn value_noise(x: f64, z: f64, seed: i64) -> f32 {
    let n1 = value_noise_at(x, z, 7.0, seed);
    let n2 = value_noise_at(x + 99.0, z - 37.0, 2.2, seed + 17);
    (((0.6 * n1 + 0.4 * n2 - 0.28) / 0.44).clamp(0.0, 1.0)) as f32
}

fn fnv1a(s: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(0x1000_0000_01b3);
    }
    h
}

// --- one band --------------------------------------------------------------

struct Ids {
    ocean: u8,
    deep_ocean: u8,
    beach: u8,
    river: u8,
}

impl Ids {
    fn new(scene: &SceneFile) -> Ids {
        let idx = |k: &str, fallback: u8| scene.biome_index(k).unwrap_or(fallback);
        Ids {
            ocean: idx("ocean", 0),
            deep_ocean: idx("deep_ocean", 1),
            beach: idx("beach", 2),
            river: idx("river", 3),
        }
    }
}

struct Writers {
    height: RowWriter,
    water: RowWriter,
    materials: RowWriter,
    biomes: RowWriter,
}

impl Writers {
    fn create(out: &Path, w: u32, h: u32) -> Result<Writers, String> {
        Ok(Writers {
            height: RowWriter::create(&out.join("height.png"), w, h)?,
            water: RowWriter::create(&out.join("water.png"), w, h)?,
            materials: RowWriter::create(&out.join("materials.png"), w, h)?,
            biomes: RowWriter::create(&out.join("biomes.png"), w, h)?,
        })
    }

    fn finish(self) -> Result<(), String> {
        self.height.finish()?;
        self.water.finish()?;
        self.materials.finish()?;
        self.biomes.finish()
    }
}

#[derive(Default)]
struct Stats {
    hmin: i32,
    hmax: i32,
    wse_min: i32,
    wse_max: i32,
    water: u64,
    /// Water cells by kind: 1 = channel, 2 = pool (lake/area), 3 = sea.
    river: u64,
    lake: u64,
    sea: u64,
    /// Dry cells on a channel's bank shelf / on the sea shore ring.
    bank: u64,
    shore: u64,
    nodata: u64,
    clamped: u64,
}

fn new_stats() -> Stats {
    Stats {
        hmin: i32::MAX,
        hmax: i32::MIN,
        wse_min: i32::MAX,
        wse_max: i32::MIN,
        ..Stats::default()
    }
}

/// Graded river-bank ramp: height of a valley-side cell `d` cells beyond the
/// walkable shelf (0..=ramp) given its natural terrain height `t` and the
/// channel water surface `w`. A linear base rises at `slope` blocks per cell
/// from the water; any height above `w + slope * ramp` is spread over the
/// whole ramp with a smoothstep, so the ramp meets the untouched DEM exactly
/// at `d = ramp` (and joins it with the gentle `slope` gradient). The natural
/// terrain is never raised.
fn ramp_grade(t: f32, w: f32, d: f32, ramp: f32, slope: f32) -> f32 {
    let base = w + slope * ramp;
    let excess = (t - base).max(0.0);
    let u = (d / ramp).clamp(0.0, 1.0);
    let s = u * u * (3.0 - 2.0 * u);
    t.min(w + slope * d + excess * s)
}

fn build_band(
    scene: &SceneFile,
    inputs: &mut Inputs,
    prepared: &PreparedVectors,
    rules: &RuleSet,
    ids: &Ids,
    hoff: i32,
    r0: usize,
    r1: usize,
    halo: usize,
    writers: &mut Writers,
    stats: &mut Stats,
) -> Result<(), String> {
    let (gw, gh) = scene.grid_size();
    let w = gw as usize;
    let h = gh as usize;
    let block = scene.scene.block_m;
    let b = scene.scene.bounds;
    let wr0 = r0.saturating_sub(halo);
    let wr1 = (r1 + halo).min(h);
    let wh = wr1 - wr0;
    let n = w * wh;
    // `materials.png` stores the index into `meta.terrain`: 0..=9 for the
    // built-ins plus any palette extensions the descriptor appends.
    let mat_max = scene
        .material_names()
        .len()
        .saturating_sub(1)
        .min(u8::MAX as usize) as u8;
    let win = band_window(scene, w, wr0, wr1);
    let sea_y = scene.sea_y() as f32;

    // --- masks -------------------------------------------------------------
    let mut masks: HashMap<String, Vec<u8>> = HashMap::new();
    for layer in inputs.masks.iter_mut() {
        let rw = layer.read(win, w, wh)?;
        let target = masks
            .entry(layer.desc_name.clone())
            .or_insert_with(|| vec![0u8; n]);
        for i in 0..n {
            if rw.valid[i] == 0 {
                continue;
            }
            let v = layer.metres(rw.data[i]);
            let on = if layer.map.is_empty() {
                v != 0.0
            } else {
                layer.index_for(v) != 0
            };
            if on {
                target[i] = 1;
            }
        }
    }

    // --- heights -----------------------------------------------------------
    let (y, nodata) = assemble_height(scene, &mut inputs.height, win, w, wh, sea_y, &masks)?;

    // --- raster water surfaces --------------------------------------------
    let mut water = vec![0u8; n];
    let mut wse = vec![f32::NAN; n];
    let mut bed = vec![f32::NAN; n];
    let mut kind = vec![0u8; n];
    for layer in inputs.water.iter_mut() {
        let rw = layer.read(win, w, wh)?;
        for i in 0..n {
            if rw.valid[i] == 0 || !wse[i].is_nan() {
                continue;
            }
            let v = layer.metres(rw.data[i]);
            if v.is_finite() {
                wse[i] = scene.encode_y(v) as f32;
                water[i] = 1;
                kind[i] = 1;
            }
        }
    }

    // --- categorical layers ------------------------------------------------
    let mut mat = vec![MAT_GRASS; n];
    let mut mat_set = vec![0u8; n];
    for layer in inputs.materials.iter_mut() {
        let rw = layer.read(win, w, wh)?;
        for i in 0..n {
            if rw.valid[i] != 0 && mat_set[i] == 0 {
                mat[i] = layer.index_for(layer.metres(rw.data[i]));
                mat_set[i] = 1;
            }
        }
    }
    let mut biome = vec![rules.blanket_biome; n];
    let mut biome_set = vec![0u8; n];
    for layer in inputs.biomes.iter_mut() {
        let rw = layer.read(win, w, wh)?;
        for i in 0..n {
            if rw.valid[i] != 0 && biome_set[i] == 0 {
                biome[i] = layer.index_for(layer.metres(rw.data[i]));
                biome_set[i] = 1;
            }
        }
    }

    // --- vectors -----------------------------------------------------------
    // `terrain` is the DEM-encoded surface before any carving; the sea stage
    // and derived fields use it as the reference (i.e. the un-carved surface).
    let y_max = (256 - hoff) as f32;
    let mut terrain = y;
    for v in terrain.iter_mut() {
        if *v > y_max {
            *v = y_max;
            stats.clamped += 1;
        }
        if *v < 1.0 {
            *v = 1.0;
        }
    }
    let mut y = terrain.clone();
    let mut grid = WaterGrid::new(w, wh, wr0 as u32);
    for ch in prepared.query_channels(win) {
        hydro::stamp_channel(ch, &mut grid, scene);
    }
    for p in prepared.query_pools(win) {
        stamp_pool(p, &mut grid, scene, win, w, wh, wr0);
    }
    for m in prepared.query_masks(win) {
        stamp_mask(m, &mut masks, scene, w, wh, wr0);
    }
    // Small streams are carved as a dry bed (no water surface); every other
    // channel/pool cell fills its footprint with water.
    let mut stream_bed = vec![0u8; n];
    for i in 0..n {
        if let Some(ws) = grid.wse[i] {
            water[i] = 1;
            wse[i] = ws;
            kind[i] = grid.kind[i].max(1);
            if let Some(bd) = grid.bed[i] {
                bed[i] = bd;
                // Carve the bed: the channel/pool bowl replaces the terrain, but
                // the bed is never raised above the original ground.
                y[i] = y[i].min(bd);
            }
            if let Some(m) = grid.material[i] {
                mat[i] = m;
                mat_set[i] = 1;
            }
            if let Some(bb) = grid.biome[i] {
                biome[i] = bb;
                biome_set[i] = 1;
            }
        } else if let Some(bd) = grid.bed[i] {
            // Dry carved stream bed; only the source cell at the branch head
            // has a water surface (one block above the bed).
            stream_bed[i] = 1;
            bed[i] = bd;
            y[i] = y[i].min(bd);
            if let Some(m) = grid.material[i] {
                mat[i] = m;
                mat_set[i] = 1;
            }
            if let Some(bb) = grid.biome[i] {
                biome[i] = bb;
                biome_set[i] = 1;
            }
        }
    }

    // --- river bank shelves ------------------------------------------------
    // A dry terrace of half+bw blocks around each channel is cut flush with the
    // water surface so the river is walkable (and defaults to the river biome).
    // A dry stream bed is part of the channel and gets the river biome too, but
    // is never cut up to the water surface: it stays one block below the source.
    let mut bank = vec![0u8; n];
    for i in 0..n {
        if water[i] == 0 && stream_bed[i] != 0 {
            bank[i] = 1;
        } else if water[i] == 0 && grid.bank[i] != 0 {
            bank[i] = 1;
            y[i] = y[i].min(grid.bank_wse[i]);
        }
    }

    // --- graded river bank ramp --------------------------------------------
    // Outside the walkable shelf the valley side is graded from the river WSE
    // up to the natural terrain instead of meeting it in a vertical wall. A
    // linear base rises at `bank_slope` blocks per cell; any taller cliff adds
    // its excess spread over the `bank_ramp` width with a smoothstep, meeting
    // the untouched DEM exactly at the outer edge of the ramp.
    if scene.scene.bank_ramp > 0 {
        let ramp = scene.scene.bank_ramp as f32;
        let slope = scene.scene.bank_slope as f32;
        for i in 0..n {
            if water[i] != 0 || bank[i] != 0 || grid.ramp_pri[i] == i32::MIN {
                continue;
            }
            let d = grid.ramp_d[i].clamp(0.0, ramp);
            y[i] = ramp_grade(y[i], grid.ramp_wse[i], d, ramp, slope);
        }
    }

    // --- sea stage ---------------------------------------------------------
    let zero_y = scene.encode_y(0.0) as f32;
    let mut is_sea = vec![0u8; n];
    let mut shelf = vec![0u8; n];
    for i in 0..n {
        if terrain[i] < sea_y - 0.001 {
            is_sea[i] = 1;
            water[i] = 1;
            wse[i] = sea_y;
            kind[i] = 3;
            y[i] = terrain[i];
            if terrain[i] <= zero_y + 0.001 {
                shelf[i] = 1;
            }
        }
    }
    sea_shelf(&mut y, &shelf, w, wh, sea_y, halo);
    // Dry land and water below the raised sea are lifted to sea level, then a
    // shore ring of dry cells (4 dilation of the sea) is cut flush.
    for i in 0..n {
        if is_sea[i] != 0 {
            bed[i] = y[i];
        } else if water[i] != 0 {
            if wse[i] < sea_y {
                wse[i] = sea_y;
            }
        } else if y[i] < sea_y {
            y[i] = sea_y;
        }
    }
    let ring = shore_ring(&is_sea, w, wh);
    let mut shore = vec![0u8; n];
    for i in 0..n {
        if is_sea[i] != 0 {
            continue;
        }
        if water[i] != 0 {
            continue;
        }
        if ring[i] != 0 {
            shore[i] = 1;
            y[i] = y[i].min(sea_y);
        }
    }
    // Make every dry bank cell flush with the highest water surface it touches.
    {
        let src_water = water.clone();
        let src_wse = wse.clone();
        for r in 0..wh {
            for c in 0..w {
                let i = r * w + c;
                if src_water[i] != 0 || stream_bed[i] != 0 {
                    continue;
                }
                let mut adj = f32::NEG_INFINITY;
                if c > 0 {
                    adj = adj.max(src_wse[i - 1]);
                }
                if c + 1 < w {
                    adj = adj.max(src_wse[i + 1]);
                }
                if r > 0 {
                    adj = adj.max(src_wse[i - w]);
                }
                if r + 1 < wh {
                    adj = adj.max(src_wse[i + w]);
                }
                if adj.is_finite() && y[i] < adj {
                    y[i] = adj;
                }
            }
        }
    }

    // --- derived fields ----------------------------------------------------
    for w in wse.iter_mut() {
        if w.is_finite() && *w > y_max {
            *w = y_max;
            stats.clamped += 1;
        }
    }
    let mut surf = vec![0f32; n];
    let mut depth = vec![0f32; n];
    for i in 0..n {
        // Slope and relief are measured between block heights, like WorldPainter
        // (which classifies integer step differences).
        surf[i] = if water[i] != 0 {
            wse[i].round()
        } else {
            y[i].round()
        };
        if water[i] != 0 {
            depth[i] = if bed[i].is_finite() {
                (wse[i] - bed[i]).max(0.0)
            } else {
                (wse[i] - y[i]).max(0.0)
            };
        }
    }
    let slope = slope4(&surf, w, wh);
    let relief = relief7(&surf, w, wh);
    let (dd, wwi) = water_distance(&water, &wse, w, wh);
    let crs = crs_checked(scene)?;
    let wgs = Crs::Wgs84;
    let mut lon = vec![f64::NAN; w];
    let mut lat = vec![f64::NAN; wh];
    for (c, item) in lon.iter_mut().enumerate() {
        let x = b[0] + (c as f64 + 0.5) * block;
        *item = crs
            .transform(wgs, x, b[1])
            .map(|(lo, _)| lo)
            .unwrap_or(f64::NAN);
    }
    for (r, item) in lat.iter_mut().enumerate() {
        let z = b[3] - (wr0 + r) as f64 * block - block * 0.5;
        *item = crs
            .transform(wgs, b[0], z)
            .map(|(_, la)| la)
            .unwrap_or(f64::NAN);
    }
    let vert = scene.scene.vert_m;
    let mut noise = vec![0f32; n];
    let style = scene.scene.noise.style.trim().to_ascii_lowercase();
    if style == "value" {
        // Value-noise field: two octaves of hashed lattice value noise over
        // block indices.
        let seed = scene.scene.noise.seed.unwrap_or_else(|| {
            let sum: i64 = scene.scene.id.chars().map(|c| c as i64).sum();
            (sum * 7919).rem_euclid(100_000)
        });
        for r in 0..wh {
            let z = (wr0 + r) as f64 + 0.5;
            for c in 0..w {
                noise[r * w + c] = value_noise(c as f64 + 0.5, z, seed);
            }
        }
    } else {
        let seed = scene
            .scene
            .noise
            .seed
            .unwrap_or_else(|| (fnv1a(&scene.scene.id) % 1_000_000) as i64);
        let perlin = FastPerlin::new(seed);
        for r in 0..wh {
            let z = b[3] - (wr0 + r) as f64 * block - block * 0.5;
            for c in 0..w {
                let x = b[0] + c as f64 * block + block * 0.5;
                let n0 = perlin.sample2(x / 380.0, z / 380.0) as f64;
                let n1 = perlin.sample2(x / 95.0 + 17.0, z / 95.0 - 41.0) as f64;
                let v = (n0 * 0.5 + 0.5) * 0.65 + (n1 * 0.5 + 0.5) * 0.35;
                noise[r * w + c] = v.clamp(0.0, 1.0) as f32;
            }
        }
    }

    // --- defaults + rules --------------------------------------------------
    for r in (r0 - wr0)..(r1 - wr0) {
        let z = b[3] - (wr0 + r) as f64 * block - block * 0.5;
        for c in 0..w {
            let i = r * w + c;
            let depth_b = depth[i];
            if mat_set[i] == 0 {
                mat[i] = if water[i] != 0 {
                    if kind[i] == 3 {
                        if depth_b <= 2.0 {
                            MAT_SAND
                        } else if depth_b <= 5.0 {
                            if noise[i] > 0.6 {
                                MAT_MUD
                            } else {
                                MAT_GRAVEL
                            }
                        } else {
                            MAT_MUD
                        }
                    } else if depth_b >= 3.0 {
                        MAT_MUD
                    } else if noise[i] > 0.55 {
                        MAT_GRAVEL
                    } else {
                        MAT_SAND
                    }
                } else {
                    rules.blanket_material
                };
            }
            if biome_set[i] == 0 {
                biome[i] = if is_sea[i] != 0 {
                    if depth_b >= 5.0 {
                        ids.deep_ocean
                    } else {
                        ids.ocean
                    }
                } else if water[i] != 0 {
                    ids.river
                } else if bank[i] != 0 {
                    ids.river
                } else if shore[i] != 0 {
                    ids.beach
                } else {
                    rules.blanket_biome
                };
            }
            let x = b[0] + c as f64 * block + block * 0.5;
            let mut wet = water[i] != 0;
            let mut env = CellEnv {
                x,
                z,
                lon: lon[c],
                lat: lat[r],
                elev_m: scene.decode_y(y[i] as f64),
                terrain_m: scene.decode_y(terrain[i] as f64),
                y: y[i] as f64,
                slope: slope[i] as f64 * vert / block,
                water: wet,
                sea: kind[i] == 3,
                river: wet && kind[i] == 1,
                lake: wet && kind[i] == 2,
                depth: depth_b as f64,
                nodata: nodata[i] != 0,
                shore: shore[i] != 0,
                bank: bank[i] != 0,
                noise: noise[i] as f64,
                relief: relief[i] as f64 * vert,
                dd: dd[i] as f64,
                wwi: wwi[i] as f64,
                material: mat[i],
                biome: biome[i],
                masks: &masks,
                cell: i,
            };
            rules.apply(&mut env, &mut wet);
            mat[i] = env.material;
            biome[i] = env.biome;
            // Bank and beach are assigned last: a channel's dry shelf is `river`
            // even where a forest rule matched, and the one-block shore ring is
            // `beach`. Explicit raster biome layers still win.
            if biome_set[i] == 0 && wet as u8 == 0 {
                if bank[i] != 0 || stream_bed[i] != 0 {
                    biome[i] = ids.river;
                } else if shore[i] != 0 {
                    biome[i] = ids.beach;
                }
            }
            if wet != (water[i] != 0) {
                water[i] = wet as u8;
                if wet && !wse[i].is_finite() {
                    wse[i] = y[i];
                }
            }
        }
    }

    // --- rows --------------------------------------------------------------
    let mut row = vec![0u8; w];
    for r in r0..r1 {
        let base = (r - wr0) * w;
        for c in 0..w {
            let i = base + c;
            let block_y = y[i].round() as i32;
            let png = block_y - 1 + hoff;
            if png < 1 {
                stats.clamped += 1;
            }
            row[c] = png.clamp(1, PNG_MAX) as u8;
            stats.hmin = stats.hmin.min(block_y);
            stats.hmax = stats.hmax.max(block_y);
            if nodata[i] != 0 {
                stats.nodata += 1;
            }
        }
        writers.height.write_row(&row)?;

        for c in 0..w {
            let i = base + c;
            if water[i] != 0 {
                let ws = wse[i].round() as i32;
                row[c] = (ws - 1 + hoff).clamp(1, PNG_MAX) as u8;
                stats.wse_min = stats.wse_min.min(ws);
                stats.wse_max = stats.wse_max.max(ws);
                stats.water += 1;
                match kind[i] {
                    1 => stats.river += 1,
                    2 => stats.lake += 1,
                    3 => stats.sea += 1,
                    _ => {}
                }
            } else {
                row[c] = 0;
                if bank[i] != 0 {
                    stats.bank += 1;
                }
                if shore[i] != 0 {
                    stats.shore += 1;
                }
            }
        }
        writers.water.write_row(&row)?;

        for c in 0..w {
            row[c] = mat[base + c].min(mat_max);
        }
        writers.materials.write_row(&row)?;

        for c in 0..w {
            row[c] = biome[base + c];
        }
        writers.biomes.write_row(&row)?;
    }
    Ok(())
}

fn crs_checked(scene: &SceneFile) -> Result<Crs, String> {
    Crs::parse(&scene.scene.crs)
}

// --- metadata --------------------------------------------------------------

fn write_meta(
    scene: &SceneFile,
    out: &Path,
    report: &BuildReport,
    stats: &Stats,
    hoff: i32,
) -> Result<(), String> {
    let biomes: Vec<serde_json::Value> = scene
        .biomes()
        .into_iter()
        .map(|b| serde_json::json!({"key": b.key, "id": b.id, "name": b.name}))
        .collect();
    let palette: Vec<serde_json::Value> = scene
        .palette
        .iter()
        .map(|p| {
            serde_json::json!({
                "name": p.name,
                "top": p.top,
                "sub": p.sub,
                "profile": p.profile,
            })
        })
        .collect();
    let material_names = scene.material_names();
    let mats: Vec<String> = material_names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            match i {
                0 => "Grass",
                1 => "Forest floor (podzol)",
                2 => "Stone",
                3 => "Sand",
                4 => "Snow",
                5 => "Gravel / cobble",
                6 => "Mud / silt",
                7 => "Desert scrub",
                8 => "Red rock (mesa)",
                9 => "Red sand",
                _ => n.as_str(),
            }
            .to_string()
        })
        .collect();
    let [x0, y0, x1, y1] = scene.scene.bounds;
    let crs = Crs::parse(&scene.scene.crs).ok();
    let epsg = crs.and_then(|c| c.epsg()).unwrap_or(0);
    // Geographic corners put the map in GIS tools without a side-car file.
    let georef = crs
        .and_then(|c| {
            match (
                c.transform(Crs::Wgs84, x0, y0),
                c.transform(Crs::Wgs84, x1, y1),
            ) {
                (Ok((w, s)), Ok((e, n))) => Some((w, s, e, n)),
                _ => None,
            }
        })
        .map(|(w, s, e, n)| {
            serde_json::json!({
                "epsg": 4326,
                "lonMin": w, "latMin": s, "lonMax": e, "latMax": n,
            })
        });
    // `y` is left for the exporter: it knows the assembled surface.
    let spawn = scene.scene.spawn.map(|[x, z]| {
        serde_json::json!({
            "x": x.clamp(0, report.width as i32 - 1),
            "z": z.clamp(0, report.height as i32 - 1),
        })
    });
    let meta = serde_json::json!({
        "id": report.id,
        "title": scene.scene.title,
        "title": report.title,
        "size": [report.width, report.height],
        "width": report.width,
        "height": report.height,
        "hoff": hoff,
        "hmin": report.hmin,
        "hmax": report.hmax,
        "wseMin": report.wse_min,
        "wseMax": report.wse_max,
        "terrain": material_names,
        "mats": mats,
        "biomes": biomes,
        "palette": palette,
        "waterCells": stats.water,
        "waterKinds": {
            "river": stats.river, "lake": stats.lake, "sea": stats.sea
        },
        "bankCells": stats.bank,
        "shoreCells": stats.shore,
        "nodataCells": stats.nodata,
        "block_m": scene.scene.block_m,
        "blockV_m": scene.scene.vert_m,
        "datum_m": scene.scene.datum_m,
        "datumBlock": scene.scene.datum_y,
        "seaLevelBlock": scene.sea_y(),
        "seaLevelM": scene.scene.sea_m,
        "bounds": {
            "xmin": x0, "ymin": y0, "xmax": x1, "ymax": y1, "epsg": epsg
        },
        "georef": georef,
        "spawn": spawn,
        "generator": format!("merna-build {} ({})", env!("CARGO_PKG_VERSION"), scene.scene.crs),
    });
    let text = serde_json::to_string_pretty(&meta).map_err(|e| format!("meta: {e}"))?;
    fs::write(out.join("meta.json"), format!("{text}\n")).map_err(|e| {
        format!(
            "meta: cannot write {}: {e}",
            out.join("meta.json").display()
        )
    })?;
    fs::write(out.join("meta.js"), format!("var WP_SCENE = {text};\n"))
        .map_err(|e| format!("meta: cannot write {}: {e}", out.join("meta.js").display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn value_noise_matches_reference() {
        // Expected values of the two-octave value field at these block indices.
        let s = 66876;
        for (x, z, want) in [
            (0.5, 0.5, 1.0),
            (10.5, 20.5, 1.0),
            (100.5, 3.5, 0.699_755_4),
            (5000.5, 1700.5, 0.123_678_32),
        ] {
            assert!((value_noise(x, z, s) - want).abs() < 1e-6, "{x},{z}");
        }
    }

    #[test]
    fn shore_ring_grows_one_cell() {
        let w = 9;
        let h = 9;
        let mut sea = vec![0u8; w * h];
        sea[4 * w + 4] = 1;
        let ring = shore_ring(&sea, w, h);
        assert_eq!(ring[4 * w + 4], 1);
        assert_eq!(ring[4 * w + 3], 1); // one step west
        assert_eq!(ring[4 * w], 0); // four steps west
        assert_eq!(ring[0], 0);
    }

    #[test]
    fn shelf_grades_away_from_land() {
        let w = 9;
        let h = 3;
        let mut sea = vec![1u8; w * h];
        for r in 0..h {
            sea[r * w] = 0;
        }
        let mut y = vec![0f32; w * h];
        sea_shelf(&mut y, &sea, w, h, 10.0, 24);
        assert!((y[1] - 9.0).abs() < 1e-6);
        assert!((y[2] - 9.0).abs() < 1e-6);
        assert!(y[4] < y[2]);
        assert!((y[8] - 6.0).abs() < 1e-6);
    }

    #[test]
    fn bank_ramp_grades_smoothly_to_the_dem() {
        // A 30-block canyon wall above a river at Y 10 with a 12-cell, 1 block/cell ramp.
        let (t, w, ramp, slope) = (40.0f32, 10.0f32, 12.0f32, 1.0f32);
        assert_eq!(ramp_grade(t, w, 0.0, ramp, slope), 10.0);
        assert_eq!(
            ramp_grade(t, w, ramp, ramp, slope),
            t,
            "meets the DEM at d = ramp"
        );
        assert_eq!(ramp_grade(t, w, ramp + 5.0, ramp, slope), t);
        // The base rises linearly, the wall's excess is spread over the whole ramp with
        // the smoothstep s(u) = u^2 (3 - 2u).
        assert!((ramp_grade(t, w, 1.0, ramp, slope) - (11.0 + 18.0 * 0.019_676)).abs() < 1e-3);
        assert!((ramp_grade(t, w, 4.0, ramp, slope) - (14.0 + 18.0 * 0.259_259)).abs() < 1e-3);
        let mid = ramp_grade(t, w, ramp * 0.5, ramp, slope);
        assert!(
            (mid - (10.0 + 6.0 + (t - 22.0) * 0.5)).abs() < 1e-4,
            "{mid}"
        );
        // Steepest point of the smoothstep is the middle of the excess spread:
        // slope + 1.5 * excess / ramp blocks per cell.
        let steepest = slope + 1.5 * (t - (w + slope * ramp)) / ramp;
        let mut prev = ramp_grade(t, w, 0.0, ramp, slope);
        for k in 1..=24 {
            let cur = ramp_grade(t, w, k as f32 * 0.5, ramp, slope);
            assert!(cur >= prev - 1e-5, "ramp must never go downhill");
            assert!(
                cur - prev <= 0.5 * steepest + 1e-4,
                "ramp is steeper than its bound"
            );
            prev = cur;
        }
        // A lower bank (no excess) rises linearly until it meets the natural ground, and
        // ground already below the ramp line is never raised.
        assert_eq!(ramp_grade(15.0, w, 2.0, ramp, slope), 12.0);
        assert_eq!(ramp_grade(15.0, w, 5.0, ramp, slope), 15.0);
        assert_eq!(ramp_grade(12.0, w, 6.0, ramp, slope), 12.0);
    }

    #[test]
    fn relief_window() {
        let w = 5;
        let h = 5;
        let mut surf = vec![0f32; w * h];
        surf[0] = 10.0;
        let r = relief7(&surf, w, h);
        assert!((r[0] - 10.0).abs() < 1e-6);
        assert!((r[3] - 10.0).abs() < 1e-6);
        assert!((r[4] - 0.0).abs() < 1e-6);
    }

    #[test]
    fn nearest_fill_uses_flags() {
        let w = 3;
        let mut y = vec![f32::NAN; 6];
        y[0] = 5.0;
        let mut want = vec![0u8; 6];
        want[1] = 1;
        want[2] = 2;
        fill_nearest(&mut y, &want, w, 2);
        assert_eq!(y[1], 5.0);
        assert!(y[2].is_nan());
    }
}
