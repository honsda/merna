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

mod assemble;
mod band;
mod fields;
mod meta;
#[cfg(test)]
mod tests;

use assemble::*;
use band::*;
use fields::*;
use meta::*;
const MIN_HALO: usize = 24;

const PNG_MAX: i32 = 255;

#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    pub out: PathBuf,
    pub force: bool,
    pub quiet: bool,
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
