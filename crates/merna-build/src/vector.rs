//! Vector ingestion.
//!
//! * GeoPackage: SQLite + the `rtree_<table>_geom` index, so a band only reads
//!   the features that intersect it; WKB in the GPKG geometry blob.
//! * GeoJSON: parsed once with `serde_json`.
//! * Attributes become expression variables, so filters and discharge/elevation
//!   fields are data, not hard-coded column names.
//! * CRS: WGS84 <-> Web Mercator <-> UTM (WGS84) is handled natively; anything
//!   else is refused with a clear message (pre-project the input instead).
//!
//! Per-feature semantics (`channel`, `pool`, `mask`, `boundary`) are carried by
//! the descriptor and interpreted by [`crate::hydro`].

use crate::descriptor::VectorDesc;
use crate::expr::{Env, Expr, MapEnv, Value};
use rusqlite::{types::ValueRef, Connection, OpenFlags};
use serde_json::Value as Json;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crs {
    Wgs84,
    WebMercator,
    Utm {
        zone: u8,
        south: bool,
    },
    /// An EPSG code we can pass through but not convert.
    Other(u32),
}

impl Crs {
    pub fn parse(s: &str) -> Result<Crs, String> {
        let t = s.trim();
        let up = t.to_ascii_uppercase();
        let code = up
            .strip_prefix("EPSG:")
            .or_else(|| up.strip_prefix("EPSG::"))
            .and_then(|n| n.parse::<u32>().ok())
            .or_else(|| up.parse::<u32>().ok());
        if let Some(code) = code {
            return Ok(match code {
                4326 | 4269 | 4258 => Crs::Wgs84, // NAD83/ETRS89 differ by <2 m
                3857 | 900913 | 3785 => Crs::WebMercator,
                32601..=32660 => Crs::Utm {
                    zone: (code - 32600) as u8,
                    south: false,
                },
                32701..=32760 => Crs::Utm {
                    zone: (code - 32700) as u8,
                    south: true,
                },
                other => Crs::Other(other),
            });
        }
        if up.contains("PSEUDO-MERCATOR")
            || up.contains("WEB_MERCATOR")
            || up.contains("WEB MERCATOR")
            || up.contains("AUXILIARY_SPHERE")
        {
            return Ok(Crs::WebMercator);
        }
        if up.contains("WGS_1984") && up.contains("UTM") {
            if let Some(z) = extract_utm_zone(&up) {
                return Ok(Crs::Utm {
                    zone: z,
                    south: up.contains("SOUTH"),
                });
            }
        }
        if up.contains("PROJCS") || up.contains("PROJCRS") {
            return Err(format!(
                "crs: projected CRS in {s:?} not supported without a projection library (supported: EPSG:3857, UTM 326xx/327xx)"
            ));
        }
        if up.contains("WGS 84") || up.contains("WGS_1984") || up.contains("GEOGCS") {
            return Ok(Crs::Wgs84);
        }
        Err(format!(
            "crs: cannot parse {s:?} (use EPSG:4326/3857/326xx/327xx or a WKT naming Web Mercator)"
        ))
    }

    pub fn epsg(&self) -> Option<u32> {
        match self {
            Crs::Wgs84 => Some(4326),
            Crs::WebMercator => Some(3857),
            Crs::Utm { zone, south } => Some(if *south {
                32700 + *zone as u32
            } else {
                32600 + *zone as u32
            }),
            Crs::Other(c) => Some(*c),
        }
    }

    /// Transform one point from `self` to `to`. Only the supported families are
    /// convertible; `Other` only to itself.
    pub fn transform(&self, to: Crs, x: f64, y: f64) -> Result<(f64, f64), String> {
        if self == &to {
            return Ok((x, y));
        }
        let (lon, lat) = self.to_lonlat(x, y)?;
        to.from_lonlat(lon, lat)
    }

    fn to_lonlat(&self, x: f64, y: f64) -> Result<(f64, f64), String> {
        match self {
            Crs::Wgs84 => Ok((x, y)),
            Crs::WebMercator => Ok(webmercator_to_lonlat(x, y)),
            Crs::Utm { zone, south } => Ok(utm_to_lonlat(*zone, *south, x, y)),
            Crs::Other(c) => Err(format!(
                "crs: EPSG:{c} cannot be reprojected (supported: 4326/4269, 3857, UTM 326xx/327xx)"
            )),
        }
    }

    fn from_lonlat(&self, lon: f64, lat: f64) -> Result<(f64, f64), String> {
        match self {
            Crs::Wgs84 => Ok((lon, lat)),
            Crs::WebMercator => Ok(lonlat_to_webmercator(lon, lat)),
            Crs::Utm { zone, south } => Ok(lonlat_to_utm(*zone, *south, lon, lat)),
            Crs::Other(c) => Err(format!(
                "crs: EPSG:{c} cannot be reprojected (supported: 4326/4269, 3857, UTM 326xx/327xx)"
            )),
        }
    }
}

fn extract_utm_zone(s: &str) -> Option<u8> {
    // "UTM_ZONE_11N", "UTM zone 11N", "UTM_11N", "ZONE11N"
    let bytes = s.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b'0' || bytes[i] == b'1' {
            let tail = &s[i..];
            if let Some(z) = tail
                .split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|n| n.parse::<u8>().ok())
            {
                if (1..=60).contains(&z) {
                    return Some(z);
                }
            }
        }
    }
    None
}

const R: f64 = 6378137.0;

pub fn webmercator_to_lonlat(x: f64, y: f64) -> (f64, f64) {
    let lon = x / R * 180.0 / std::f64::consts::PI;
    let lat =
        (2.0 * (y / R).exp().atan() - std::f64::consts::FRAC_PI_2) * 180.0 / std::f64::consts::PI;
    (lon, lat)
}

pub fn lonlat_to_webmercator(lon: f64, lat: f64) -> (f64, f64) {
    let x = lon * std::f64::consts::PI / 180.0 * R;
    let lat = lat.clamp(-85.05112878, 85.05112878);
    let y = (std::f64::consts::FRAC_PI_4 + lat * std::f64::consts::PI / 360.0)
        .tan()
        .ln()
        * R;
    (x, y)
}

// --- UTM (WGS84), standard Transverse Mercator series -----------------------

const WGS_A: f64 = 6378137.0;
const WGS_F: f64 = 1.0 / 298.257223563;

fn utm_meridional_arc(lat: f64) -> f64 {
    let n = WGS_F / (2.0 - WGS_F);
    let e2 = WGS_F * (2.0 - WGS_F);
    let a = WGS_A;
    let e4 = e2 * e2;
    let e6 = e4 * e2;
    let _ = n;
    a * ((1.0 - e2 / 4.0 - 3.0 * e4 / 64.0 - 5.0 * e6 / 256.0) * lat
        - (3.0 * e2 / 8.0 + 3.0 * e4 / 32.0 + 45.0 * e6 / 1024.0) * (2.0 * lat).sin()
        + (15.0 * e4 / 256.0 + 45.0 * e6 / 1024.0) * (4.0 * lat).sin()
        - (35.0 * e6 / 3072.0) * (6.0 * lat).sin())
}

pub fn lonlat_to_utm(zone: u8, south: bool, lon: f64, lat: f64) -> (f64, f64) {
    let lon0 = ((zone as f64 - 1.0) * 6.0 - 180.0 + 3.0).to_radians();
    let lat = lat.to_radians();
    let lon = lon.to_radians();
    let e2 = WGS_F * (2.0 - WGS_F);
    let ep2 = e2 / (1.0 - e2);
    let k0 = 0.9996;
    let n = WGS_A / (1.0 - e2 * lat.sin() * lat.sin()).sqrt();
    let t = lat.tan();
    let t2 = t * t;
    let c = ep2 * lat.cos() * lat.cos();
    let a = (lon - lon0) * lat.cos();
    let m = utm_meridional_arc(lat);
    let x = k0
        * n
        * (a + (1.0 - t2 + c) * a.powi(3) / 6.0
            + (5.0 - 18.0 * t2 + t2 * t2 + 72.0 * c - 58.0 * ep2) * a.powi(5) / 120.0)
        + 500000.0;
    let mut y = k0
        * (m + n
            * t
            * (a.powi(2) / 2.0
                + (5.0 - t2 + 9.0 * c + 4.0 * c * c) * a.powi(4) / 24.0
                + (61.0 - 58.0 * t2 + t2 * t2 + 600.0 * c - 330.0 * ep2) * a.powi(6) / 720.0));
    if south {
        y += 10_000_000.0;
    }
    (x, y)
}

pub fn utm_to_lonlat(zone: u8, south: bool, x: f64, y: f64) -> (f64, f64) {
    let lon0 = ((zone as f64 - 1.0) * 6.0 - 180.0 + 3.0).to_radians();
    let e2 = WGS_F * (2.0 - WGS_F);
    let ep2 = e2 / (1.0 - e2);
    let k0 = 0.9996;
    let x = x - 500000.0;
    let mut y = y;
    if south {
        y -= 10_000_000.0;
    }
    let m = y / k0;
    let mu = m / (WGS_A * (1.0 - e2 / 4.0 - 3.0 * e2 * e2 / 64.0 - 5.0 * e2.powi(3) / 256.0));
    let e1 = (1.0 - (1.0 - e2).sqrt()) / (1.0 + (1.0 - e2).sqrt());
    let j1 = 3.0 * e1 / 2.0 - 27.0 * e1.powi(3) / 32.0;
    let j2 = 21.0 * e1 * e1 / 16.0 - 55.0 * e1.powi(4) / 32.0;
    let j3 = 151.0 * e1.powi(3) / 96.0;
    let j4 = 1097.0 * e1.powi(4) / 512.0;
    let fp = mu
        + j1 * (2.0 * mu).sin()
        + j2 * (4.0 * mu).sin()
        + j3 * (6.0 * mu).sin()
        + j4 * (8.0 * mu).sin();
    let sin_fp = fp.sin();
    let cos_fp = fp.cos();
    let tan_fp = fp.tan();
    let c1 = ep2 * cos_fp * cos_fp;
    let t1 = tan_fp * tan_fp;
    let n1 = WGS_A / (1.0 - e2 * sin_fp * sin_fp).sqrt();
    let r1 = WGS_A * (1.0 - e2) / (1.0 - e2 * sin_fp * sin_fp).powf(1.5);
    let d = x / (n1 * k0);
    let lat = fp
        - (n1 * tan_fp / r1)
            * (d * d / 2.0
                - (5.0 + 3.0 * t1 + 10.0 * c1 - 4.0 * c1 * c1 - 9.0 * ep2) * d.powi(4) / 24.0
                + (61.0 + 90.0 * t1 + 298.0 * c1 + 45.0 * t1 * t1 - 252.0 * ep2 - 3.0 * c1 * c1)
                    * d.powi(6)
                    / 720.0);
    let lon = lon0
        + (d - (1.0 + 2.0 * t1 + c1) * d.powi(3) / 6.0
            + (5.0 - 2.0 * c1 + 28.0 * t1 - 3.0 * c1 * c1 + 8.0 * ep2 + 24.0 * t1 * t1)
                * d.powi(5)
                / 120.0)
            / cos_fp;
    (lon.to_degrees(), lat.to_degrees())
}

// --- geometry ---------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum Part {
    Point([f64; 2]),
    Line(Vec<[f64; 2]>),
    /// Rings; the first ring is the exterior, the rest are holes.
    Polygon(Vec<Vec<[f64; 2]>>),
}

#[derive(Debug, Clone, Default)]
pub struct Geometry {
    pub parts: Vec<Part>,
}

impl Geometry {
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    pub fn bbox(&self) -> Option<[f64; 4]> {
        let mut b = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        let mut any = false;
        for p in &self.parts {
            match p {
                Part::Point(pt) => {
                    any = true;
                    b[0] = b[0].min(pt[0]);
                    b[1] = b[1].min(pt[1]);
                    b[2] = b[2].max(pt[0]);
                    b[3] = b[3].max(pt[1]);
                }
                Part::Line(pts) => {
                    for pt in pts {
                        any = true;
                        b[0] = b[0].min(pt[0]);
                        b[1] = b[1].min(pt[1]);
                        b[2] = b[2].max(pt[0]);
                        b[3] = b[3].max(pt[1]);
                    }
                }
                Part::Polygon(rings) => {
                    for ring in rings {
                        for pt in ring {
                            any = true;
                            b[0] = b[0].min(pt[0]);
                            b[1] = b[1].min(pt[1]);
                            b[2] = b[2].max(pt[0]);
                            b[3] = b[3].max(pt[1]);
                        }
                    }
                }
            }
        }
        any.then_some(b)
    }

    pub fn transform(&mut self, from: Crs, to: Crs) -> Result<(), String> {
        if from == to {
            return Ok(());
        }
        let f = |pt: &mut [f64; 2]| -> Result<(), String> {
            let (x, y) = from.transform(to, pt[0], pt[1])?;
            pt[0] = x;
            pt[1] = y;
            Ok(())
        };
        for p in &mut self.parts {
            match p {
                Part::Point(pt) => f(pt)?,
                Part::Line(pts) => {
                    for pt in pts {
                        f(pt)?;
                    }
                }
                Part::Polygon(rings) => {
                    for ring in rings {
                        for pt in ring {
                            f(pt)?;
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

pub struct Feature {
    pub geom: Geometry,
    pub props: MapEnv,
    /// Bounding box in the scene CRS.
    pub bbox: [f64; 4],
}

impl Feature {
    pub fn num(&self, name: &str) -> Option<f64> {
        self.props.get(name).num()
    }
    pub fn text(&self, name: &str) -> Option<String> {
        match self.props.get(name) {
            Value::Str(s) => Some(s),
            Value::Null => None,
            v => Some(v.to_string()),
        }
    }
}

// --- WKB --------------------------------------------------------------------

fn parse_wkb(buf: &[u8], pos: &mut usize, part: &mut Vec<Part>) -> Result<(), String> {
    let endian = *buf
        .get(*pos)
        .ok_or_else(|| "wkb: truncated byte-order byte".to_string())?;
    *pos += 1;
    let le = endian == 1;
    let read_u32 = |pos: &mut usize| -> Result<u32, String> {
        let b = buf
            .get(*pos..*pos + 4)
            .ok_or_else(|| "wkb: truncated uint32".to_string())?;
        *pos += 4;
        Ok(if le {
            u32::from_le_bytes(b.try_into().unwrap())
        } else {
            u32::from_be_bytes(b.try_into().unwrap())
        })
    };
    let mut read_f64 = |pos: &mut usize| -> Result<f64, String> {
        let b = buf
            .get(*pos..*pos + 8)
            .ok_or_else(|| "wkb: truncated double".to_string())?;
        *pos += 8;
        Ok(if le {
            f64::from_le_bytes(b.try_into().unwrap())
        } else {
            f64::from_be_bytes(b.try_into().unwrap())
        })
    };
    let mut ty = read_u32(pos)?;
    // EWKB flags: 0x80000000 SRID, 0x40000000 M, 0x20000000 Z.
    let ewkb_srid = ty & 0x8000_0000 != 0;
    let ewkb_m = ty & 0x4000_0000 != 0;
    let ewkb_z = ty & 0x2000_0000 != 0;
    ty &= 0x0FFF_FFFF;
    if ewkb_srid {
        let _ = read_u32(pos)?;
    }
    let mut dims = 2usize;
    if ty >= 3000 {
        dims = 4;
        ty -= 3000;
    } else if ty >= 2000 {
        dims = 3;
        ty -= 2000;
    } else if ty >= 1000 {
        dims = 3;
        ty -= 1000;
    }
    if ewkb_z {
        dims = dims.max(3);
    }
    if ewkb_m {
        dims = 4.max(dims);
    }
    let read_point = |pos: &mut usize, rf: &mut dyn FnMut(&mut usize) -> Result<f64, String>| {
        let x = rf(pos)?;
        let y = rf(pos)?;
        for _ in 2..dims {
            let _ = rf(pos)?;
        }
        Ok::<[f64; 2], String>([x, y])
    };
    match ty {
        1 => {
            let pt = read_point(pos, &mut read_f64)?;
            part.push(Part::Point(pt));
        }
        2 => {
            let n = read_u32(pos)? as usize;
            let mut pts = Vec::with_capacity(n);
            for _ in 0..n {
                pts.push(read_point(pos, &mut read_f64)?);
            }
            part.push(Part::Line(pts));
        }
        3 => {
            let nr = read_u32(pos)? as usize;
            let mut rings = Vec::with_capacity(nr);
            for _ in 0..nr {
                let n = read_u32(pos)? as usize;
                let mut pts = Vec::with_capacity(n);
                for _ in 0..n {
                    pts.push(read_point(pos, &mut read_f64)?);
                }
                rings.push(pts);
            }
            part.push(Part::Polygon(rings));
        }
        4 => {
            let n = read_u32(pos)? as usize;
            for _ in 0..n {
                parse_wkb(buf, pos, part)?;
            }
        }
        5 | 6 | 7 => {
            let n = read_u32(pos)? as usize;
            for _ in 0..n {
                parse_wkb(buf, pos, part)?;
            }
        }
        other => return Err(format!("wkb: geometry type {other} unsupported")),
    }
    Ok(())
}

pub fn parse_geometry(blob: &[u8]) -> Result<Geometry, String> {
    let mut pos = 0usize;
    if blob.len() >= 8 && &blob[0..2] == b"GP" {
        // GeoPackage geometry blob.
        let flags = blob[3];
        let env = (flags >> 1) & 0x07;
        let env_bytes = match env {
            0 => 0,
            1 => 32,
            2 | 3 => 48,
            4 => 64,
            _ => return Err(format!("gpkg: bad envelope indicator {env}")),
        };
        pos = 8 + env_bytes;
        if blob.len() < pos + 5 {
            return Err("gpkg: geometry header truncated".into());
        }
    }
    let mut parts = Vec::new();
    parse_wkb(blob, &mut pos, &mut parts)?;
    Ok(Geometry { parts })
}

// --- layers -----------------------------------------------------------------

enum Backend {
    Gpkg(GpkgSource),
    GeoJson(Vec<GeoJsonFeature>),
    Shapefile(ShipSource),
}

struct GeoJsonFeature {
    geom: Geometry,
    props: MapEnv,
    bbox: [f64; 4],
}

struct ShipSource {
    /// Directory the `.shp` lives in (kept for error messages and future sidecars).
    #[allow(dead_code)]
    dir: PathBuf,
    features: Vec<GeoJsonFeature>,
}

struct GpkgSource {
    conn: Connection,
    table: String,
    rtree: Option<String>,
    /// All attribute columns, used to validate filters.
    #[allow(dead_code)]
    columns: Vec<String>,
    needed: Vec<String>,
    geom_col: String,
    /// Where clause from the attribute filter, pushed down when it is simple.
    where_sql: Option<String>,
}

pub struct VectorLayer {
    pub desc: VectorDesc,
    pub name: String,
    pub source_label: String,
    backend: Backend,
    filter: Option<Expr>,
    from: Crs,
    to: Crs,
    feature_count: usize,
}

impl VectorLayer {
    pub fn open(desc: &VectorDesc, scene_crs: &Crs) -> Result<VectorLayer, String> {
        let (path, table) = split_source(&desc.source)?;
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let source_label = desc.source.clone();
        let (backend, from, feature_count) = match ext.as_str() {
            "gpkg" => {
                let (src, from, n) = GpkgSource::open(&path, table.as_deref(), desc)?;
                (Backend::Gpkg(src), from, n)
            }
            "geojson" | "json" => {
                let (feats, from) = load_geojson(&path, desc.crs.as_deref())?;
                let n = feats.len();
                (Backend::GeoJson(feats), from, n)
            }
            "shp" => {
                let (feats, from) = load_shapefile(&path, desc.crs.as_deref())?;
                let n = feats.len();
                (
                    Backend::Shapefile(ShipSource { dir: path.parent().unwrap_or(Path::new(".")).to_path_buf(), features: feats }),
                    from,
                    n,
                )
            }
            "parquet" | "geoparquet" => {
                return Err(format!(
                    "vector: {}: GeoParquet is not supported yet; export it to GeoPackage or GeoJSON (ogr2ogr -f GPKG)",
                    path.display()
                ))
            }
            other => {
                return Err(format!(
                    "vector: {}: unsupported format {other:?} (gpkg, geojson, shp)",
                    path.display()
                ))
            }
        };
        let filter = match &desc.filter {
            Some(f) if !f.trim().is_empty() => Some(Expr::parse(f)?),
            _ => None,
        };
        let name = desc.name.clone().or(table.clone()).unwrap_or_else(|| {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("vector")
                .to_string()
        });
        Ok(VectorLayer {
            desc: desc.clone(),
            name,
            source_label,
            backend,
            filter,
            from,
            to: *scene_crs,
            feature_count,
        })
    }

    pub fn feature_count(&self) -> usize {
        self.feature_count
    }

    /// Features intersecting `bbox` (in the scene CRS) that pass the attribute
    /// filter, transformed to the scene CRS.
    pub fn features(&mut self, bbox: [f64; 4]) -> Result<Vec<Feature>, String> {
        let (sx0, sy0) = self.from.transform(self.to, bbox[0], bbox[1])?;
        let (sx1, sy1) = self.from.transform(self.to, bbox[2], bbox[3])?;
        let q = [sx0.min(sx1), sy0.min(sy1), sx0.max(sx1), sy0.max(sy1)];
        let raw: Vec<(Geometry, MapEnv, Option<[f64; 4]>)> = match &mut self.backend {
            Backend::Gpkg(src) => src.query(q)?,
            Backend::GeoJson(feats) => feats
                .iter()
                .filter(|f| bbox_overlap(&f.bbox, &q))
                .map(|f| (f.geom.clone(), f.props.clone(), Some(f.bbox)))
                .collect(),
            Backend::Shapefile(src) => src
                .features
                .iter()
                .filter(|f| bbox_overlap(&f.bbox, &q))
                .map(|f| (f.geom.clone(), f.props.clone(), Some(f.bbox)))
                .collect(),
        };
        let mut out = Vec::new();
        for (mut geom, props, _b) in raw {
            if let Some(filter) = &self.filter {
                if !filter.truthy(&props) {
                    continue;
                }
            }
            geom.transform(self.from, self.to)?;
            match geom.bbox() {
                Some(b) if bbox_overlap(&b, &bbox) => out.push(Feature {
                    geom,
                    props,
                    bbox: b,
                }),
                _ => {}
            }
        }
        Ok(out)
    }
}

fn bbox_overlap(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[2] >= b[0] && a[0] <= b[2] && a[3] >= b[1] && a[1] <= b[3]
}

fn split_source(src: &str) -> Result<(PathBuf, Option<String>), String> {
    // `path.gpkg:table`. A Windows drive colon is not a table separator.
    if let Some((p, t)) = src.rsplit_once(':') {
        if !t.contains(['\\', '/']) && !t.is_empty() && !p.is_empty() && p.len() > 1 {
            let pb = PathBuf::from(p);
            if pb.extension().is_some() || pb.exists() {
                return Ok((pb, Some(t.trim_matches('"').to_string())));
            }
        }
    }
    Ok((PathBuf::from(src), None))
}

fn value_from_sql(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Num(i as f64),
        ValueRef::Real(f) => Value::Num(f),
        ValueRef::Text(t) => Value::Str(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(_) => Value::Null,
    }
}

impl GpkgSource {
    fn open(
        path: &Path,
        table: Option<&str>,
        desc: &VectorDesc,
    ) -> Result<(GpkgSource, Crs, usize), String> {
        if !path.is_file() {
            return Err(format!("vector: {}: file not found", path.display()));
        }
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
        )
        .map_err(|e| format!("gpkg: {}: {e}", path.display()))?;
        // Feature tables from gpkg_contents, preferring geometry tables.
        let mut tables: Vec<String> = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT table_name, data_type FROM gpkg_contents ORDER BY table_name")
                .map_err(|e| format!("gpkg: not a GeoPackage? {e}"))?;
            let rows = stmt
                .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
                .map_err(|e| e.to_string())?;
            for r in rows {
                let (name, kind) = r.map_err(|e| e.to_string())?;
                if kind == "features" {
                    tables.push(name);
                }
            }
        }
        if tables.is_empty() {
            return Err(format!("gpkg: {}: no feature tables", path.display()));
        }
        let table = match table {
            Some(t) => {
                if !tables.iter().any(|x| x == t) {
                    return Err(format!(
                        "gpkg: {}: table {t:?} not found (have: {})",
                        path.display(),
                        tables.join(", ")
                    ));
                }
                t.to_string()
            }
            None if tables.len() == 1 => tables[0].clone(),
            None => {
                return Err(format!(
                    "gpkg: {} has several feature tables; use path.gpkg:table (have: {})",
                    path.display(),
                    tables.join(", ")
                ))
            }
        };
        // Geometry column and SRS.
        let (geom_col, srs_id): (String, u32) = conn
            .query_row(
                "SELECT column_name, srs_id FROM gpkg_geometry_columns WHERE lower(table_name)=lower(?1)",
                [&table],
                |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u32)),
            )
            .map_err(|e| format!("gpkg: no geometry column for {table}: {e}"))?;
        // Columns.
        let mut cols = Vec::new();
        {
            let mut s = conn
                .prepare(&format!("PRAGMA table_info(\"{}\")", quote_ident(&table)))
                .map_err(|e| e.to_string())?;
            let it = s
                .query_map([], |r| r.get::<_, String>(1))
                .map_err(|e| e.to_string())?;
            for c in it {
                cols.push(c.map_err(|e| e.to_string())?);
            }
        }
        let filter = desc.filter.as_deref().unwrap_or("");
        let mut needed = Vec::new();
        for src in [filter, desc.stream_filter.as_deref().unwrap_or("")] {
            if let Ok(expr) = Expr::parse(src) {
                let mut vars = Vec::new();
                expr.vars(&mut vars);
                for v in vars {
                    if cols.iter().any(|c| c.eq_ignore_ascii_case(&v))
                        && !needed.iter().any(|n: &String| n.eq_ignore_ascii_case(&v))
                    {
                        needed.push(v);
                    }
                }
            }
        }
        // A width field is optional: a layer without that column just keeps its
        // hydraulic width instead of failing to open.
        if let Some(f) = desc.width_field.as_deref() {
            if let Some(hit) = cols.iter().find(|c| c.eq_ignore_ascii_case(f)).cloned() {
                if !needed.iter().any(|n| n.eq_ignore_ascii_case(&hit)) {
                    needed.push(hit);
                }
            }
        }
        for f in [desc.q_field.as_deref(), desc.elev_field.as_deref()]
            .into_iter()
            .flatten()
        {
            let hit = cols.iter().find(|c| c.eq_ignore_ascii_case(f)).cloned();
            match hit {
                Some(c) => {
                    if !needed.iter().any(|n| n.eq_ignore_ascii_case(&c)) {
                        needed.push(c);
                    }
                }
                None => {
                    return Err(format!(
                        "gpkg: {}: field {f:?} not found in {table} (have: {})",
                        path.display(),
                        cols.join(", ")
                    ))
                }
            }
        }
        // rtree index?
        let mut rtree = None;
        {
            let mut s = conn
                .prepare(
                    "SELECT name FROM sqlite_master WHERE type='table' AND name LIKE 'rtree_%'",
                )
                .map_err(|e| e.to_string())?;
            let it = s
                .query_map([], |r| r.get::<_, String>(0))
                .map_err(|e| e.to_string())?;
            let want = format!("rtree_{}", table.to_ascii_lowercase());
            for n in it {
                let n = n.map_err(|e| e.to_string())?;
                if n.to_ascii_lowercase().starts_with(&want) {
                    rtree = Some(n);
                    break;
                }
            }
        }
        let from = if let Some(c) = &desc.crs {
            Crs::parse(c)?
        } else if srs_id == 0 || srs_id == 4326 {
            Crs::Wgs84
        } else if srs_id == 3857 {
            Crs::WebMercator
        } else {
            Crs::parse(&format!("EPSG:{srs_id}"))?
        };
        let count: i64 = conn
            .query_row(
                &format!("SELECT count(*) FROM \"{}\"", quote_ident(&table)),
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        let where_sql = simple_where(desc.filter.as_deref());
        Ok((
            GpkgSource {
                conn,
                table,
                rtree,
                columns: cols,
                needed,
                geom_col,
                where_sql,
            },
            from,
            count.max(0) as usize,
        ))
    }

    fn query(
        &mut self,
        bbox: [f64; 4],
    ) -> Result<Vec<(Geometry, MapEnv, Option<[f64; 4]>)>, String> {
        let mut select = vec![format!("f.\"{}\"", quote_ident(&self.geom_col))];
        for c in &self.needed {
            select.push(format!("f.\"{}\"", quote_ident(c)));
        }
        let mut sql = format!(
            "SELECT {} FROM \"{}\" f",
            select.join(", "),
            quote_ident(&self.table)
        );
        let mut params: Vec<f64> = Vec::new();
        if let Some(rt) = &self.rtree {
            sql.push_str(&format!(
                " JOIN \"{}\" r ON r.id = f.fid WHERE r.maxx >= ?1 AND r.minx <= ?2 AND r.maxy >= ?3 AND r.miny <= ?4",
                quote_ident(rt)
            ));
            params.extend_from_slice(&[bbox[0], bbox[2], bbox[1], bbox[3]]);
        } else {
            sql.push_str(" WHERE 1=1");
        }
        if let Some(w) = &self.where_sql {
            sql.push_str(" AND (");
            sql.push_str(w);
            sql.push(')');
        }
        let mut stmt = self
            .conn
            .prepare(&sql)
            .map_err(|e| format!("gpkg: query failed: {e}"))?;
        let mut rows = stmt
            .query(rusqlite::params_from_iter(params.iter()))
            .map_err(|e| format!("gpkg: query failed: {e}"))?;
        let mut out = Vec::new();
        while let Some(row) = rows.next().map_err(|e| e.to_string())? {
            let blob = match row.get_ref(0).map_err(|e| e.to_string())? {
                ValueRef::Blob(b) => b,
                ValueRef::Null => continue,
                _ => continue,
            };
            let geom = match parse_geometry(blob) {
                Ok(g) => g,
                Err(e) => return Err(format!("gpkg: {e}")),
            };
            let mut props = MapEnv::new();
            for (i, name) in self.needed.iter().enumerate() {
                if let Ok(v) = row.get_ref(i + 1) {
                    props.set(name.clone(), value_from_sql(v));
                }
            }
            let b = geom.bbox();
            out.push((geom, props, b));
        }
        Ok(out)
    }
}

/// Push a subset of SQL-like filters straight into SQLite. This is an
/// optimisation only: features are always re-checked by the expression engine.
fn simple_where(filter: Option<&str>) -> Option<String> {
    let f = filter?;
    // Allow only tokens that are safe inline: identifiers, numbers, strings,
    // comparison/boolean operators, parentheses, commas and a few keywords.
    let mut out = String::new();
    let mut chars = f.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\'' => {
                out.push(c);
                let mut closed = false;
                for d in chars.by_ref() {
                    out.push(d);
                    if d == '\'' {
                        closed = true;
                        break;
                    }
                }
                if !closed {
                    return None;
                }
            }
            c if c.is_alphanumeric()
                || matches!(
                    c,
                    '_' | '.'
                        | ' '
                        | '('
                        | ')'
                        | ','
                        | '+'
                        | '-'
                        | '*'
                        | '/'
                        | '='
                        | '<'
                        | '>'
                        | '!'
                        | '%'
                ) =>
            {
                out.push(c)
            }
            _ => return None,
        }
    }
    // Neutralise functions/keywords SQLite does not have (coalesce/if/clamp).
    let lower = out.to_ascii_lowercase();
    for bad in [
        "coalesce(",
        "clamp(",
        "if(",
        "isnull(",
        "between",
        "case ",
        ";",
        "--",
    ] {
        if lower.contains(bad) {
            return None;
        }
    }
    Some(out)
}

fn quote_ident(s: &str) -> String {
    s.replace('"', "\"\"")
}

// --- GeoJSON ----------------------------------------------------------------

fn load_geojson(path: &Path, crs: Option<&str>) -> Result<(Vec<GeoJsonFeature>, Crs), String> {
    let text = std::fs::read_to_string(path)
        .map_err(|e| format!("geojson: cannot read {}: {e}", path.display()))?;
    let v: Json =
        serde_json::from_str(&text).map_err(|e| format!("geojson: {}: {e}", path.display()))?;
    let from = match crs {
        Some(c) => Crs::parse(c)?,
        None => {
            // GeoJSON is RFC 7946 WGS84 unless the (older) `crs` member says otherwise.
            let named = v
                .get("crs")
                .and_then(|c| c.get("properties"))
                .and_then(|p| p.get("name"))
                .and_then(|n| n.as_str())
                .unwrap_or("");
            if named.is_empty() {
                Crs::Wgs84
            } else {
                Crs::parse(named).unwrap_or(Crs::Wgs84)
            }
        }
    };
    let mut out = Vec::new();
    match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
        "FeatureCollection" => {
            if let Some(arr) = v.get("features").and_then(|f| f.as_array()) {
                for feat in arr {
                    if let Some(f) = geojson_feature(feat)? {
                        out.push(f);
                    }
                }
            }
        }
        "Feature" => {
            if let Some(f) = geojson_feature(&v)? {
                out.push(f);
            }
        }
        "Point" | "LineString" | "Polygon" | "MultiPoint" | "MultiLineString" | "MultiPolygon"
        | "GeometryCollection" => {
            let geom = geojson_geometry(&v)?;
            let bbox = geom.bbox().ok_or("geojson: empty geometry")?;
            out.push(GeoJsonFeature {
                geom,
                props: MapEnv::new(),
                bbox,
            });
        }
        other => return Err(format!("geojson: unknown top-level type {other:?}")),
    }
    Ok((out, from))
}

fn geojson_feature(v: &Json) -> Result<Option<GeoJsonFeature>, String> {
    let g = match v.get("geometry") {
        Some(Json::Null) | None => return Ok(None),
        Some(g) => g,
    };
    let geom = geojson_geometry(g)?;
    let Some(bbox) = geom.bbox() else {
        return Ok(None);
    };
    let mut props = MapEnv::new();
    if let Some(Json::Object(o)) = v.get("properties") {
        for (k, val) in o {
            let val = match val {
                Json::Null => Value::Null,
                Json::Bool(b) => Value::Bool(*b),
                Json::Number(n) => Value::Num(n.as_f64().unwrap_or(0.0)),
                Json::String(s) => Value::Str(s.clone()),
                _ => Value::Null,
            };
            props.set(k.clone(), val);
        }
    }
    Ok(Some(GeoJsonFeature { geom, props, bbox }))
}

fn geojson_geometry(v: &Json) -> Result<Geometry, String> {
    let ty = v.get("type").and_then(|t| t.as_str()).unwrap_or("");
    let coords = v.get("coordinates");
    let mut parts = Vec::new();
    let read_pt = |c: &Json| -> Option<[f64; 2]> {
        let a = c.as_array()?;
        Some([a.first()?.as_f64()?, a.get(1)?.as_f64()?])
    };
    match ty {
        "Point" => {
            if let Some(p) = coords.and_then(read_pt) {
                parts.push(Part::Point(p));
            }
        }
        "MultiPoint" => {
            if let Some(a) = coords.and_then(|c| c.as_array()) {
                for c in a {
                    if let Some(p) = read_pt(c) {
                        parts.push(Part::Point(p));
                    }
                }
            }
        }
        "LineString" => {
            if let Some(a) = coords.and_then(|c| c.as_array()) {
                parts.push(Part::Line(a.iter().filter_map(read_pt).collect()));
            }
        }
        "MultiLineString" => {
            if let Some(a) = coords.and_then(|c| c.as_array()) {
                for line in a {
                    if let Some(l) = line.as_array() {
                        parts.push(Part::Line(l.iter().filter_map(read_pt).collect()));
                    }
                }
            }
        }
        "Polygon" => {
            if let Some(a) = coords.and_then(|c| c.as_array()) {
                let rings: Vec<Vec<[f64; 2]>> = a
                    .iter()
                    .filter_map(|r| r.as_array())
                    .map(|r| r.iter().filter_map(read_pt).collect())
                    .collect();
                parts.push(Part::Polygon(rings));
            }
        }
        "MultiPolygon" => {
            if let Some(a) = coords.and_then(|c| c.as_array()) {
                for poly in a {
                    if let Some(rings) = poly.as_array() {
                        let rings: Vec<Vec<[f64; 2]>> = rings
                            .iter()
                            .filter_map(|r| r.as_array())
                            .map(|r| r.iter().filter_map(read_pt).collect())
                            .collect();
                        parts.push(Part::Polygon(rings));
                    }
                }
            }
        }
        "GeometryCollection" => {
            if let Some(gs) = v.get("geometries").and_then(|g| g.as_array()) {
                for g in gs {
                    let sub = geojson_geometry(g)?;
                    parts.extend(sub.parts);
                }
            }
        }
        other => return Err(format!("geojson: geometry type {other:?} unsupported")),
    }
    Ok(Geometry { parts })
}

// --- Shapefile --------------------------------------------------------------

fn load_shapefile(path: &Path, crs: Option<&str>) -> Result<(Vec<GeoJsonFeature>, Crs), String> {
    let shp = std::fs::read(path).map_err(|e| format!("shp: {}: {e}", path.display()))?;
    if shp.len() < 100 {
        return Err("shp: file too short".into());
    }
    let file_code = be_i32(&shp, 0);
    if file_code != 9994 {
        return Err(format!("shp: bad file code {file_code}"));
    }
    let _shape_type = le_i32(&shp, 32);
    // .dbf attributes (optional).
    let dbf_path = path.with_extension("dbf");
    let records = if dbf_path.is_file() {
        read_dbf(&dbf_path).unwrap_or_default()
    } else {
        Vec::new()
    };
    let mut from = Crs::Wgs84;
    let prj_path = path.with_extension("prj");
    if let Some(c) = crs {
        from = Crs::parse(c)?;
    } else if let Ok(wkt) = std::fs::read_to_string(&prj_path) {
        from = Crs::parse(&wkt).unwrap_or(Crs::Other(0));
    }
    let mut out = Vec::new();
    let mut pos = 100usize;
    let mut idx = 0usize;
    while pos + 8 <= shp.len() {
        let _num = be_i32(&shp, pos);
        let len_words = be_i32(&shp, pos + 4) as usize;
        pos += 8;
        let end = (pos + len_words * 2).min(shp.len());
        let rec = &shp[pos..end];
        pos = end;
        if rec.len() < 4 {
            continue;
        }
        let st = le_i32_slice(rec, 0);
        let mut parts = Vec::new();
        match st {
            1 => {
                if rec.len() >= 20 {
                    parts.push(Part::Point([le_f64_slice(rec, 4), le_f64_slice(rec, 12)]));
                }
            }
            3 | 5 | 13 | 15 => {
                if rec.len() >= 44 {
                    let n_parts = le_i32_slice(rec, 36) as usize;
                    let n_pts = le_i32_slice(rec, 40) as usize;
                    let mut p = 44usize;
                    let mut starts = Vec::with_capacity(n_parts);
                    for _ in 0..n_parts {
                        starts.push(le_i32_slice(rec, p) as usize);
                        p += 4;
                    }
                    let pts: Vec<[f64; 2]> = (0..n_pts)
                        .filter_map(|i| {
                            let o = p + i * 16;
                            if o + 16 <= rec.len() {
                                Some([le_f64_slice(rec, o), le_f64_slice(rec, o + 8)])
                            } else {
                                None
                            }
                        })
                        .collect();
                    let is_poly = st == 5 || st == 15;
                    let mut rings: Vec<Vec<[f64; 2]>> = Vec::new();
                    for (k, &s) in starts.iter().enumerate() {
                        let e = starts.get(k + 1).copied().unwrap_or(pts.len());
                        let ring = pts.get(s..e).unwrap_or(&[]).to_vec();
                        if is_poly {
                            rings.push(ring);
                        } else if ring.len() >= 2 {
                            parts.push(Part::Line(ring));
                        }
                    }
                    if is_poly && !rings.is_empty() {
                        parts.push(Part::Polygon(rings));
                    }
                }
            }
            _ => {}
        }
        if !parts.is_empty() {
            let geom = Geometry { parts };
            if let Some(bbox) = geom.bbox() {
                let props = records.get(idx).cloned().unwrap_or_default();
                out.push(GeoJsonFeature { geom, props, bbox });
            }
        }
        idx += 1;
    }
    Ok((out, from))
}

fn read_dbf(path: &Path) -> Result<Vec<MapEnv>, String> {
    let b = std::fs::read(path).map_err(|e| format!("dbf: {e}"))?;
    if b.len() < 32 {
        return Err("dbf: too short".into());
    }
    let n_rec = le_i32(&b, 4) as usize;
    let header = le_i16(&b, 8) as usize;
    let rec_len = le_i16(&b, 10) as usize;
    let mut fields = Vec::new();
    let mut p = 32usize;
    while p + 32 <= header && b[p] != 0x0D {
        let name_end = b[p..p + 11].iter().position(|&c| c == 0).unwrap_or(11);
        let name = String::from_utf8_lossy(&b[p..p + name_end]).to_string();
        let ty = b[p + 11] as char;
        let len = b[p + 16] as usize;
        fields.push((name, ty, len));
        p += 32;
    }
    let mut out = Vec::with_capacity(n_rec);
    let mut pos = header;
    for _ in 0..n_rec {
        if pos + rec_len > b.len() {
            break;
        }
        let rec = &b[pos + 1..pos + rec_len];
        pos += rec_len;
        let mut env = MapEnv::new();
        let mut off = 0usize;
        for (name, ty, len) in &fields {
            if off + len > rec.len() {
                break;
            }
            let raw = String::from_utf8_lossy(&rec[off..off + len])
                .trim()
                .to_string();
            off += len;
            let v = match ty {
                'N' | 'F' => raw.parse::<f64>().map(Value::Num).unwrap_or(Value::Null),
                'L' => match raw.to_ascii_uppercase().as_str() {
                    "T" | "Y" => Value::Bool(true),
                    "F" | "N" => Value::Bool(false),
                    _ => Value::Null,
                },
                _ => {
                    if raw.is_empty() {
                        Value::Null
                    } else {
                        Value::Str(raw)
                    }
                }
            };
            env.set(name.clone(), v);
        }
        out.push(env);
    }
    Ok(out)
}

fn be_i32(b: &[u8], o: usize) -> i32 {
    i32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn le_i32(b: &[u8], o: usize) -> i32 {
    i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}
fn le_i16(b: &[u8], o: usize) -> i16 {
    i16::from_le_bytes([b[o], b[o + 1]])
}
fn le_i32_slice(b: &[u8], o: usize) -> i32 {
    le_i32(b, o)
}
fn le_f64_slice(b: &[u8], o: usize) -> f64 {
    f64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mercator_roundtrip() {
        let (x, y) = lonlat_to_webmercator(-114.5, 36.1);
        let (lon, lat) = webmercator_to_lonlat(x, y);
        assert!((lon + 114.5).abs() < 1e-9);
        assert!((lat - 36.1).abs() < 1e-9);
    }

    #[test]
    fn utm_roundtrip() {
        for (lon, lat, zone) in [(-114.5, 36.1, 11u8), (12.5, 45.5, 33), (-70.0, -33.0, 19)] {
            let (x, y) = lonlat_to_utm(zone, lat < 0.0, lon, lat);
            let (lo, la) = utm_to_lonlat(zone, lat < 0.0, x, y);
            assert!((lo - lon).abs() < 1e-6, "{lon} {lo}");
            assert!((la - lat).abs() < 1e-6, "{lat} {la}");
        }
    }

    #[test]
    fn wkb_linestring() {
        let mut b = vec![1u8];
        b.extend(2u32.to_le_bytes());
        b.extend(2u32.to_le_bytes());
        for (x, y) in [(0.0f64, 1.0f64), (2.0, 3.0)] {
            b.extend(x.to_le_bytes());
            b.extend(y.to_le_bytes());
        }
        let g = parse_geometry(&b).unwrap();
        assert_eq!(g.bbox(), Some([0.0, 1.0, 2.0, 3.0]));
    }

    #[test]
    fn wkb_polygon_with_hole() {
        let mut b = vec![1u8];
        b.extend(3u32.to_le_bytes());
        b.extend(2u32.to_le_bytes());
        for ring in [
            vec![
                (0.0f64, 0.0f64),
                (10.0, 0.0),
                (10.0, 10.0),
                (0.0, 10.0),
                (0.0, 0.0),
            ],
            vec![(2.0, 2.0), (3.0, 2.0), (3.0, 3.0), (2.0, 2.0)],
        ] {
            b.extend((ring.len() as u32).to_le_bytes());
            for (x, y) in ring {
                b.extend(x.to_le_bytes());
                b.extend(y.to_le_bytes());
            }
        }
        let g = parse_geometry(&b).unwrap();
        assert_eq!(g.bbox(), Some([0.0, 0.0, 10.0, 10.0]));
        match &g.parts[0] {
            Part::Polygon(rings) => assert_eq!(rings.len(), 2),
            _ => panic!("not a polygon"),
        }
    }

    #[test]
    fn gpkg_blob_header() {
        let mut b = b"GP\x00\x01".to_vec();
        b.extend(3857i32.to_le_bytes());
        b.push(1u8); // WKB little endian
        b.extend(1u32.to_le_bytes()); // Point
        b.extend(1.0f64.to_le_bytes());
        b.extend(2.0f64.to_le_bytes());
        let g = parse_geometry(&b).unwrap();
        assert_eq!(g.bbox(), Some([1.0, 2.0, 1.0, 2.0]));
    }
}
