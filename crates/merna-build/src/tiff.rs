//! Windowed GeoTIFF / BigTIFF reader.
//!
//! Supports classic and BigTIFF, striped and tiled layouts, contiguous and
//! planar samples, 1/2/4/8/16/32/64-bit samples, unsigned/signed/float data,
//! LZW, deflate and PackBits compression, horizontal (2) / floating-point (3)
//! prediction, and reduced-resolution overviews stored in `SubIFDs`.
//!
//! Reads are windowed: a build band decodes only the source rows it needs, so
//! memory is proportional to the output band, not the DEM.
//!
//! Georeferencing comes from `ModelPixelScale` + `ModelTiepoint` (or
//! `ModelTransformation`) and the GeoKey directory (projected/geographic EPSG).

use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoTransform {
    /// Coordinate of the left edge of column 0.
    pub x0: f64,
    /// CRS units per column (may be negative for flipped rasters).
    pub sx: f64,
    /// Coordinate of the top edge of row 0.
    pub y0: f64,
    /// CRS units per row (negative for north-up rasters).
    pub sy: f64,
}

impl GeoTransform {
    pub fn x(&self, col: f64) -> f64 {
        self.x0 + col * self.sx
    }
    pub fn y(&self, row: f64) -> f64 {
        self.y0 + row * self.sy
    }
    pub fn col(&self, x: f64) -> f64 {
        (x - self.x0) / self.sx
    }
    pub fn row(&self, y: f64) -> f64 {
        (y - self.y0) / self.sy
    }
}

#[derive(Debug, Clone)]
pub struct TiffInfo {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub bands: u16,
    pub bits: u16,
    pub sample_format: u16,
    pub epsg: Option<u32>,
    pub transform: GeoTransform,
    pub nodata: Option<f64>,
    pub tiled: bool,
    pub tile_w: u32,
    pub tile_h: u32,
    /// Number of reduced-resolution images found through `SubIFDs`.
    pub overviews: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Type {
    Byte,
    Ascii,
    Short,
    Long,
    Rational,
    SByte,
    Undefined,
    SShort,
    SLong,
    SRational,
    Float,
    Double,
    Long8,
    SLong8,
}

impl Type {
    fn size(self) -> usize {
        match self {
            Type::Byte | Type::Ascii | Type::SByte | Type::Undefined => 1,
            Type::Short | Type::SShort => 2,
            Type::Long | Type::SLong | Type::Float => 4,
            Type::Rational | Type::SRational | Type::Double | Type::Long8 | Type::SLong8 => 8,
        }
    }
    fn from_u16(v: u16) -> Option<Type> {
        Some(match v {
            1 => Type::Byte,
            2 => Type::Ascii,
            3 => Type::Short,
            4 => Type::Long,
            5 => Type::Rational,
            6 => Type::SByte,
            7 => Type::Undefined,
            8 => Type::SShort,
            9 => Type::SLong,
            10 => Type::SRational,
            11 => Type::Float,
            12 => Type::Double,
            16 => Type::Long8,
            17 => Type::SLong8,
            _ => return None,
        })
    }
}

struct Entry {
    ty: Type,
    count: u64,
    data: Vec<u8>,
}

impl Entry {
    fn u64s(&self) -> Vec<u64> {
        let mut out = Vec::with_capacity(self.count as usize);
        for i in 0..self.count as usize {
            out.push(match self.ty {
                Type::Byte | Type::Undefined | Type::Ascii => {
                    self.data.get(i).copied().unwrap_or(0) as u64
                }
                Type::Short => u16::from_le_bytes([self.data[i * 2], self.data[i * 2 + 1]]) as u64,
                Type::Long => u32::from_le_bytes([
                    self.data[i * 4],
                    self.data[i * 4 + 1],
                    self.data[i * 4 + 2],
                    self.data[i * 4 + 3],
                ]) as u64,
                Type::Long8 => u64::from_le_bytes(self.data[i * 8..i * 8 + 8].try_into().unwrap()),
                _ => 0,
            });
        }
        out
    }

    fn u64_first(&self) -> u64 {
        self.u64s().first().copied().unwrap_or(0)
    }

    fn f64s(&self) -> Vec<f64> {
        let mut out = Vec::with_capacity(self.count as usize);
        for i in 0..self.count as usize {
            out.push(match self.ty {
                Type::Float => {
                    f32::from_le_bytes(self.data[i * 4..i * 4 + 4].try_into().unwrap()) as f64
                }
                Type::Double => f64::from_le_bytes(self.data[i * 8..i * 8 + 8].try_into().unwrap()),
                Type::Rational => {
                    let n =
                        u32::from_le_bytes(self.data[i * 8..i * 8 + 4].try_into().unwrap()) as f64;
                    let d = u32::from_le_bytes(self.data[i * 8 + 4..i * 8 + 8].try_into().unwrap())
                        as f64;
                    if d == 0.0 {
                        0.0
                    } else {
                        n / d
                    }
                }
                Type::SRational => {
                    let n =
                        i32::from_le_bytes(self.data[i * 8..i * 8 + 4].try_into().unwrap()) as f64;
                    let d = i32::from_le_bytes(self.data[i * 8 + 4..i * 8 + 8].try_into().unwrap())
                        as f64;
                    if d == 0.0 {
                        0.0
                    } else {
                        n / d
                    }
                }
                Type::Short => u16::from_le_bytes([self.data[i * 2], self.data[i * 2 + 1]]) as f64,
                Type::SShort => i16::from_le_bytes([self.data[i * 2], self.data[i * 2 + 1]]) as f64,
                Type::Long => {
                    u32::from_le_bytes(self.data[i * 4..i * 4 + 4].try_into().unwrap()) as f64
                }
                Type::SLong => {
                    i32::from_le_bytes(self.data[i * 4..i * 4 + 4].try_into().unwrap()) as f64
                }
                Type::Byte => self.data[i] as f64,
                Type::SByte => self.data[i] as i8 as f64,
                Type::Long8 => {
                    u64::from_le_bytes(self.data[i * 8..i * 8 + 8].try_into().unwrap()) as f64
                }
                _ => 0.0,
            });
        }
        out
    }

    fn ascii(&self) -> String {
        let end = self
            .data
            .iter()
            .position(|&b| b == 0)
            .unwrap_or(self.data.len());
        String::from_utf8_lossy(&self.data[..end])
            .trim()
            .to_string()
    }
}

struct Ifd {
    entries: HashMap<u16, Entry>,
}

impl Ifd {
    fn get(&self, tag: u16) -> Option<&Entry> {
        self.entries.get(&tag)
    }
    fn u64(&self, tag: u16) -> Option<u64> {
        self.get(tag).map(|e| e.u64_first())
    }
    fn u32(&self, tag: u16) -> Option<u32> {
        self.u64(tag).map(|v| v as u32)
    }
    fn f64s(&self, tag: u16) -> Option<Vec<f64>> {
        self.get(tag).map(|e| e.f64s())
    }
}

fn read_ifd(f: &mut File, off: u64, big: bool) -> Result<Ifd, String> {
    f.seek(SeekFrom::Start(off)).map_err(io_err)?;
    let mut entries = HashMap::new();
    if big {
        let mut b8 = [0u8; 8];
        f.read_exact(&mut b8).map_err(io_err)?;
        let count = u64::from_le_bytes(b8);
        if count > 100_000 {
            return Err(format!("tiff: implausible IFD entry count {count}"));
        }
        for _ in 0..count {
            let mut e = [0u8; 20];
            f.read_exact(&mut e).map_err(io_err)?;
            let tag = u16::from_le_bytes([e[0], e[1]]);
            let ty = u16::from_le_bytes([e[2], e[3]]);
            let n = u64::from_le_bytes(e[4..12].try_into().unwrap());
            let value_or_off = u64::from_le_bytes(e[12..20].try_into().unwrap());
            let Some(ty) = Type::from_u16(ty) else {
                continue;
            };
            let size = ty.size() as u64 * n;
            if size > 512 * 1024 * 1024 {
                return Err(format!("tiff: tag {tag} value too large ({size} bytes)"));
            }
            let data = if size <= 8 {
                e[12..12 + size as usize].to_vec()
            } else {
                let after = f.stream_position().map_err(io_err)?;
                let d = read_at(f, value_or_off, size as usize)?;
                f.seek(SeekFrom::Start(after)).map_err(io_err)?;
                d
            };
            entries.insert(tag, Entry { ty, count: n, data });
        }
    } else {
        let mut b2 = [0u8; 2];
        f.read_exact(&mut b2).map_err(io_err)?;
        let count = u16::from_le_bytes(b2);
        for _ in 0..count {
            let mut e = [0u8; 12];
            f.read_exact(&mut e).map_err(io_err)?;
            let tag = u16::from_le_bytes([e[0], e[1]]);
            let ty = u16::from_le_bytes([e[2], e[3]]);
            let n = u32::from_le_bytes(e[4..8].try_into().unwrap()) as u64;
            let value_or_off = u32::from_le_bytes(e[8..12].try_into().unwrap()) as u64;
            let Some(ty) = Type::from_u16(ty) else {
                continue;
            };
            let size = ty.size() as u64 * n;
            if size > 512 * 1024 * 1024 {
                return Err(format!("tiff: tag {tag} value too large ({size} bytes)"));
            }
            let data = if size <= 4 {
                e[8..8 + size as usize].to_vec()
            } else {
                let after = f.stream_position().map_err(io_err)?;
                let d = read_at(f, value_or_off, size as usize)?;
                f.seek(SeekFrom::Start(after)).map_err(io_err)?;
                d
            };
            entries.insert(tag, Entry { ty, count: n, data });
        }
    }
    Ok(Ifd { entries })
}

fn read_at(f: &mut File, off: u64, len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    f.seek(SeekFrom::Start(off)).map_err(io_err)?;
    f.read_exact(&mut buf).map_err(io_err)?;
    Ok(buf)
}

fn io_err(e: std::io::Error) -> String {
    format!("tiff: io error: {e}")
}

#[derive(Clone)]
struct Level {
    width: u32,
    height: u32,
    bits: u16,
    sample_format: u16,
    bands: u16,
    compression: u16,
    predictor: u16,
    planar: u16,
    tiled: bool,
    tile_w: u32,
    tile_h: u32,
    rows_per_strip: u32,
    offsets: Vec<u64>,
    sizes: Vec<u64>,
    transform: GeoTransform,
}

impl Level {
    fn bytes_per_sample(&self) -> usize {
        ((self.bits as usize) + 7) / 8
    }
    fn row_bytes(&self, width: u32) -> usize {
        let samples = if self.planar == 1 {
            self.bands as usize
        } else {
            1
        };
        ((width as usize * samples * self.bits as usize) + 7) / 8
    }
    fn strips_per_band(&self) -> usize {
        let rps = self.rows_per_strip.max(1);
        ((self.height + rps - 1) / rps) as usize
    }
    fn tiles_across(&self) -> usize {
        ((self.width + self.tile_w - 1) / self.tile_w) as usize
    }
    fn tiles_down(&self) -> usize {
        ((self.height + self.tile_h - 1) / self.tile_h) as usize
    }
    fn strip_rows(&self, strip: usize) -> u32 {
        let rps = self.rows_per_strip.max(1);
        let first = strip as u32 * rps;
        (self.height.saturating_sub(first)).min(rps)
    }
}

pub struct TiffReader {
    file: File,
    pub info: TiffInfo,
    levels: Vec<Level>,
    level_index: usize,
    transform: GeoTransform,
    /// One decoded strip (or one tile-row) as f64 samples.
    cache: Vec<f64>,
    cache_key: Option<(i64, u16)>,
    cache_rows: u32,
    row_cache: [Option<(u32, u16, Vec<f64>)>; 2],
    /// LRU of native rows (as f32) for point sampling during vector preparation.
    point_rows: HashMap<(u32, u16), Vec<f32>>,
    point_order: VecDeque<(u32, u16)>,
    point_capacity: usize,
}

impl TiffReader {
    pub fn open(path: &Path) -> Result<TiffReader, String> {
        let mut f =
            File::open(path).map_err(|e| format!("tiff: cannot open {}: {e}", path.display()))?;
        let mut hdr = [0u8; 16];
        f.read_exact(&mut hdr).map_err(io_err)?;
        let (big, first) = match &hdr[0..2] {
            b"II" => {
                let magic = u16::from_le_bytes([hdr[2], hdr[3]]);
                match magic {
                    42 => (
                        false,
                        u32::from_le_bytes(hdr[4..8].try_into().unwrap()) as u64,
                    ),
                    43 => {
                        let off_size = u16::from_le_bytes([hdr[4], hdr[5]]);
                        if off_size != 8 {
                            return Err(format!(
                                "tiff: {}: BigTIFF offset size {off_size} unsupported",
                                path.display()
                            ));
                        }
                        (true, u64::from_le_bytes(hdr[8..16].try_into().unwrap()))
                    }
                    m => return Err(format!("tiff: {}: bad magic {m}", path.display())),
                }
            }
            b"MM" => {
                return Err(format!(
                    "tiff: {}: big-endian TIFFs are not supported (convert with gdal_translate -co BYTE_ORDER=LITTLE)",
                    path.display()
                ));
            }
            _ => return Err(format!("tiff: {}: not a TIFF file", path.display())),
        };
        let ifd = read_ifd(&mut f, first, big)?;
        let base = level_from_ifd(&ifd)?;
        let (transform, epsg) = georef(&ifd, &base)?;
        let mut base = base;
        base.transform = transform;
        let mut levels = vec![base];
        // SubIFDs (tag 330) hold overviews; each has its own strips/tiles and a
        // transform scaled from the base image.
        let mut overviews = 0usize;
        if let Some(offs) = ifd.get(330).map(|e| e.u64s()) {
            for off in offs {
                if let Ok(sub) = read_ifd(&mut f, off, big) {
                    if let Ok(mut l) = level_from_ifd(&sub) {
                        if l.width == 0 || l.height == 0 || l.width > levels[0].width {
                            continue;
                        }
                        l.transform = GeoTransform {
                            x0: transform.x0,
                            y0: transform.y0,
                            sx: transform.sx * levels[0].width as f64 / l.width as f64,
                            sy: transform.sy * levels[0].height as f64 / l.height as f64,
                        };
                        levels.push(l);
                        overviews += 1;
                    }
                }
            }
        }
        let nodata = ifd
            .get(42113)
            .map(|e| e.ascii())
            .and_then(|s| s.parse::<f64>().ok());
        let info = TiffInfo {
            path: path.to_path_buf(),
            width: levels[0].width,
            height: levels[0].height,
            bands: levels[0].bands,
            bits: levels[0].bits,
            sample_format: levels[0].sample_format,
            epsg,
            transform,
            nodata,
            tiled: levels[0].tiled,
            tile_w: levels[0].tile_w,
            tile_h: levels[0].tile_h,
            overviews,
        };
        let point_capacity = (64 * 1024 * 1024 / (levels[0].width as usize * 4)).clamp(8, 4096);
        Ok(TiffReader {
            file: f,
            info,
            levels,
            level_index: 0,
            transform,
            cache: Vec::new(),
            cache_key: None,
            cache_rows: 0,
            row_cache: [None, None],
            point_rows: HashMap::new(),
            point_order: VecDeque::new(),
            point_capacity,
        })
    }

    pub fn overview_count(&self) -> usize {
        self.levels.len() - 1
    }

    fn activate(&mut self, idx: usize) {
        if idx == self.level_index {
            return;
        }
        self.level_index = idx;
        self.transform = self.levels[idx].transform;
        self.cache.clear();
        self.cache_key = None;
        self.row_cache = [None, None];
        self.point_rows.clear();
        self.point_order.clear();
        self.point_capacity =
            (64 * 1024 * 1024 / (self.levels[idx].width as usize * 4)).clamp(8, 4096);
    }

    /// Pick an overview that keeps at least one source pixel per output pixel
    /// but is not much finer than needed. Returns the level index used.
    fn choose_level(&mut self, window: [f64; 4], out_w: usize, out_h: usize) -> usize {
        if self.levels.len() == 1 || out_w == 0 || out_h == 0 {
            self.activate(0);
            return 0;
        }
        let scale_x = (window[2] - window[0]).abs() / out_w as f64 / self.info.transform.sx.abs();
        let scale_y = (window[3] - window[1]).abs() / out_h as f64 / self.info.transform.sy.abs();
        let need = scale_x.max(scale_y).max(1.0);
        let mut best = 0;
        let mut best_ratio = 1.0f64;
        for (i, l) in self.levels.iter().enumerate().skip(1) {
            let ratio = self.levels[0].width as f64 / l.width as f64;
            if l.width as usize >= out_w
                && l.height as usize >= out_h
                && ratio <= need * 1.6
                && ratio > best_ratio
            {
                best = i;
                best_ratio = ratio;
            }
        }
        self.activate(best);
        best
    }

    fn load_block(&mut self, block: usize, band: u16) -> Result<(), String> {
        let lv = self.levels[self.level_index].clone();
        let off = *lv
            .offsets
            .get(block)
            .ok_or_else(|| format!("tiff: block {block} out of range"))?;
        let size = *lv.sizes.get(block).unwrap_or(&0) as usize;
        let raw = read_at(&mut self.file, off, size)?;
        let strip = if lv.planar == 2 {
            block % lv.strips_per_band()
        } else {
            block
        };
        let rows = if lv.tiled {
            lv.tile_h
        } else {
            lv.strip_rows(strip)
        };
        let width = if lv.tiled { lv.tile_w } else { lv.width };
        let expected = lv.row_bytes(width) * rows as usize;
        let mut bytes = decompress(lv.compression, &raw, expected)?;
        if bytes.len() < expected {
            bytes.resize(expected, 0);
        }
        let row_bytes = lv.row_bytes(width);
        undo_prediction(&mut bytes, row_bytes, &lv)?;
        self.cache.clear();
        self.cache.reserve(expected / lv.bytes_per_sample().max(1));
        convert_samples(&bytes, &lv, &mut self.cache)?;
        self.cache_rows = rows;
        let _ = band;
        Ok(())
    }

    fn load_tile_row(&mut self, ty: u32, band: u16) -> Result<(), String> {
        let lv = self.levels[self.level_index].clone();
        let across = lv.tiles_across();
        let th = lv.tile_h as usize;
        let tw = lv.tile_w as usize;
        let bpc = if lv.planar == 1 {
            lv.bands.max(1) as usize
        } else {
            1
        };
        let total = across * tw * th * bpc;
        self.cache.clear();
        self.cache.resize(total, 0.0);
        let band_tiles = across * lv.tiles_down();
        for tx in 0..across {
            let tile_idx = ty as usize * across + tx;
            let block = if lv.planar == 2 {
                (band.saturating_sub(1) as usize) * band_tiles + tile_idx
            } else {
                tile_idx
            };
            let off = *lv
                .offsets
                .get(block)
                .ok_or_else(|| format!("tiff: missing tile {tx},{ty} (block {block})"))?;
            let size = *lv.sizes.get(block).unwrap_or(&0) as usize;
            let raw = read_at(&mut self.file, off, size)?;
            let expected = lv.row_bytes(lv.tile_w) * th;
            let mut bytes = decompress(lv.compression, &raw, expected)?;
            if bytes.len() < expected {
                bytes.resize(expected, 0);
            }
            let row_bytes = lv.row_bytes(lv.tile_w);
            undo_prediction(&mut bytes, row_bytes, &lv)?;
            let mut vals = Vec::with_capacity(expected / lv.bytes_per_sample().max(1));
            convert_samples(&bytes, &lv, &mut vals)?;
            for y in 0..th {
                let src = y * tw * bpc;
                let dst = (tx * tw * th + y * tw) * bpc;
                if dst + tw * bpc <= self.cache.len() && src + tw * bpc <= vals.len() {
                    self.cache[dst..dst + tw * bpc].copy_from_slice(&vals[src..src + tw * bpc]);
                }
            }
        }
        let _ = band;
        Ok(())
    }

    fn source_row(&mut self, y: u32, band: u16) -> Result<Vec<f64>, String> {
        let lv = self.levels[self.level_index].clone();
        if y >= lv.height {
            return Err(format!("tiff: row {y} out of range (height {})", lv.height));
        }
        let bpc = if lv.planar == 1 {
            lv.bands.max(1) as usize
        } else {
            1
        };
        let band_off = if lv.planar == 1 {
            (band.saturating_sub(1)) as usize
        } else {
            0
        };
        let n = lv.width as usize;
        let mut out = Vec::with_capacity(n);
        if lv.tiled {
            let ty = y / lv.tile_h;
            let key = (-(ty as i64) - 1, band);
            if self.cache_key != Some(key) {
                self.load_tile_row(ty, band)?;
                self.cache_key = Some(key);
            }
            let row_in_tile = (y % lv.tile_h) as usize;
            let tw = lv.tile_w as usize;
            for tx in 0..lv.tiles_across() {
                let row_base = (tx * tw * lv.tile_h as usize + row_in_tile * tw) * bpc;
                for x in 0..tw {
                    let xx = tx as u32 * lv.tile_w + x as u32;
                    if xx >= lv.width {
                        break;
                    }
                    out.push(
                        *self
                            .cache
                            .get(row_base + x * bpc + band_off)
                            .unwrap_or(&0.0),
                    );
                }
            }
            Ok(out)
        } else {
            let rps = lv.rows_per_strip.max(1);
            let strip = (y / rps) as usize;
            let block = if lv.planar == 2 {
                (band.saturating_sub(1) as usize) * lv.strips_per_band() + strip
            } else {
                strip
            };
            let key = (block as i64, band);
            if self.cache_key != Some(key) {
                // `load_block` computes rows from the block index; pass the strip.
                self.load_block(block, band)?;
                self.cache_key = Some(key);
            }
            let row_in_strip = (y % rps) as usize;
            if row_in_strip >= self.cache_rows as usize {
                return Err(format!("tiff: strip {block} does not contain row {y}"));
            }
            let start = row_in_strip * n * bpc;
            for x in 0..n {
                out.push(*self.cache.get(start + x * bpc + band_off).unwrap_or(&0.0));
            }
            Ok(out)
        }
    }

    /// Bilinear point sample in CRS coordinates, using an LRU of decoded native
    /// rows. This is the access pattern vector preparation needs (stations along
    /// a line), without materialising a window per feature.
    pub fn sample_point(&mut self, x: f64, y: f64, band: u16) -> Result<Option<f64>, String> {
        let tr = self.transform;
        let lw = self.levels[self.level_index].width as f64;
        let lh = self.levels[self.level_index].height as f64;
        let cx = tr.col(x) - 0.5;
        let ry = tr.row(y) - 0.5;
        if cx < -0.5 || ry < -0.5 || cx > lw - 0.5 || ry > lh - 0.5 {
            return Ok(None);
        }
        let c0 = cx.floor().clamp(0.0, lw - 1.0);
        let r0 = ry.floor().clamp(0.0, lh - 1.0);
        let c0u = c0 as usize;
        let r0u = r0 as u32;
        let c1u = (c0u + 1).min(lw as usize - 1);
        let r1u = (r0u + 1).min(lh as u32 - 1);
        let fx = (cx - c0).clamp(0.0, 1.0);
        let fy = (ry - r0).clamp(0.0, 1.0);
        self.ensure_point_row(r0u, band)?;
        if r1u != r0u {
            self.ensure_point_row(r1u, band)?;
        }
        let row0 = self.point_rows.get(&(r0u, band)).expect("row ensured");
        let row1 = self.point_rows.get(&(r1u, band)).unwrap_or(row0);
        let nodata = self.info.nodata;
        let mut wsum = 0.0;
        let mut vsum = 0.0;
        for (row, c, wy, wx) in [
            (row0, c0u, 1.0 - fy, 1.0 - fx),
            (row0, c1u, 1.0 - fy, fx),
            (row1, c0u, fy, 1.0 - fx),
            (row1, c1u, fy, fx),
        ] {
            let v = row.get(c).copied().unwrap_or(f32::NAN) as f64;
            if is_valid(v, nodata) {
                wsum += wx * wy;
                vsum += v * wx * wy;
            }
        }
        if wsum > 1e-9 {
            Ok(Some(vsum / wsum))
        } else {
            Ok(None)
        }
    }

    fn ensure_point_row(&mut self, y: u32, band: u16) -> Result<(), String> {
        let key = (y, band);
        if self.point_rows.contains_key(&key) {
            if let Some(pos) = self.point_order.iter().position(|k| *k == key) {
                self.point_order.remove(pos);
            }
            self.point_order.push_back(key);
            return Ok(());
        }
        let row = self.source_row(y, band)?;
        let row: Vec<f32> = row.into_iter().map(|v| v as f32).collect();
        self.point_rows.insert(key, row);
        self.point_order.push_back(key);
        while self.point_order.len() > self.point_capacity {
            if let Some(old) = self.point_order.pop_front() {
                self.point_rows.remove(&old);
            }
        }
        Ok(())
    }

    fn row_cached(&mut self, y: u32, band: u16) -> Result<Vec<f64>, String> {
        for slot in &self.row_cache {
            if let Some((yy, bb, v)) = slot {
                if *yy == y && *bb == band {
                    return Ok(v.clone());
                }
            }
        }
        let row = self.source_row(y, band)?;
        self.row_cache[1] = self.row_cache[0].take();
        self.row_cache[0] = Some((y, band, row.clone()));
        Ok(row)
    }

    /// Read a window and resample it to `out_w x out_h` values.
    ///
    /// `window` is `[xmin, ymin, xmax, ymax]` in the raster CRS; output pixel
    /// centres are sampled. Nodata values and NaNs are flagged in the returned
    /// mask; bilinear/average combine only valid neighbours.
    pub fn read_window(
        &mut self,
        window: [f64; 4],
        out_w: usize,
        out_h: usize,
        resample: Resample,
        band: u16,
    ) -> Result<RasterWindow, String> {
        let bands = self.levels[0].bands.max(1);
        if band == 0 || band > bands {
            return Err(format!(
                "tiff: {}: band {band} out of range ({bands} band(s))",
                self.info.path.display()
            ));
        }
        self.choose_level(window, out_w, out_h);
        self.read_window_current(window, out_w, out_h, resample, band)
    }

    fn read_window_current(
        &mut self,
        window: [f64; 4],
        out_w: usize,
        out_h: usize,
        resample: Resample,
        band: u16,
    ) -> Result<RasterWindow, String> {
        let [wx0, wy0, wx1, wy1] = window;
        let mut data = vec![0f64; out_w * out_h];
        let mut valid = vec![0u8; out_w * out_h];
        if out_w == 0 || out_h == 0 {
            return Ok(RasterWindow {
                data,
                valid,
                width: out_w,
                height: out_h,
            });
        }
        let tr = self.transform;
        let lh = self.levels[self.level_index].height;
        let lw = self.levels[self.level_index].width;
        let scale_x = (wx1 - wx0) / out_w as f64;
        let scale_y = (wy1 - wy0) / out_h as f64;
        let nodata = self.info.nodata;

        match resample {
            Resample::Nearest => {
                for oy in 0..out_h {
                    let y = wy1 - (oy as f64 + 0.5) * scale_y;
                    let r = tr.row(y).floor().clamp(0.0, lh as f64 - 1.0) as u32;
                    let row = self.row_cached(r, band)?;
                    for ox in 0..out_w {
                        let x = wx0 + (ox as f64 + 0.5) * scale_x;
                        let c = tr.col(x).floor().clamp(0.0, lw as f64 - 1.0) as usize;
                        let v = row[c];
                        let o = oy * out_w + ox;
                        if is_valid(v, nodata) {
                            data[o] = v;
                            valid[o] = 1;
                        }
                    }
                }
            }
            Resample::Bilinear => {
                for oy in 0..out_h {
                    let y = wy1 - (oy as f64 + 0.5) * scale_y;
                    let ry = (tr.row(y) - 0.5).clamp(0.0, lh as f64 - 1.0);
                    let r0 = ry.floor() as u32;
                    let r1 = (r0 + 1).min(lh - 1);
                    let fy = ry - r0 as f64;
                    let row0 = self.row_cached(r0, band)?;
                    let row1 = if r1 != r0 {
                        Some(self.row_cached(r1, band)?)
                    } else {
                        None
                    };
                    let r1r = row1.as_ref().unwrap_or(&row0);
                    for ox in 0..out_w {
                        let x = wx0 + (ox as f64 + 0.5) * scale_x;
                        let rx = (tr.col(x) - 0.5).clamp(0.0, lw as f64 - 1.0);
                        let c0 = rx.floor() as usize;
                        let c1 = (c0 + 1).min(lw as usize - 1);
                        let fx = rx - c0 as f64;
                        let mut wsum = 0.0;
                        let mut vsum = 0.0;
                        for ((row, ci), wy) in [
                            ((&row0, c0), 1.0 - fy),
                            ((&row0, c1), 1.0 - fy),
                            ((r1r, c0), fy),
                            ((r1r, c1), fy),
                        ] {
                            let v = row[ci];
                            if is_valid(v, nodata) {
                                let wx = if ci == c0 { 1.0 - fx } else { fx };
                                let w = wx * wy;
                                wsum += w;
                                vsum += v * w;
                            }
                        }
                        let o = oy * out_w + ox;
                        if wsum > 1e-9 {
                            data[o] = vsum / wsum;
                            valid[o] = 1;
                        }
                    }
                }
            }
            Resample::Average => {
                if scale_x < tr.sx.abs() || scale_y < tr.sy.abs() {
                    return self.read_window_current(
                        window,
                        out_w,
                        out_h,
                        Resample::Bilinear,
                        band,
                    );
                }
                for oy in 0..out_h {
                    let y_max = wy1 - oy as f64 * scale_y;
                    let y_min = y_max - scale_y;
                    let r0 = tr.row(y_max).floor().max(0.0) as u32;
                    let r1 = tr.row(y_min).ceil().min(lh as f64).max(r0 as f64 + 1.0) as u32;
                    let mut acc = vec![0f64; out_w];
                    let mut cnt = vec![0u32; out_w];
                    for r in r0..r1.min(lh) {
                        let row = self.row_cached(r, band)?;
                        for ox in 0..out_w {
                            let x_min = wx0 + ox as f64 * scale_x;
                            let x_max = x_min + scale_x;
                            let c0 = tr.col(x_min).floor().max(0.0) as usize;
                            let c1 =
                                tr.col(x_max).ceil().min(lw as f64).max(c0 as f64 + 1.0) as usize;
                            for c in c0..c1.min(lw as usize) {
                                let v = row[c];
                                if is_valid(v, nodata) {
                                    acc[ox] += v;
                                    cnt[ox] += 1;
                                }
                            }
                        }
                    }
                    for ox in 0..out_w {
                        if cnt[ox] > 0 {
                            let o = oy * out_w + ox;
                            data[o] = acc[ox] / cnt[ox] as f64;
                            valid[o] = 1;
                        }
                    }
                }
            }
        }
        Ok(RasterWindow {
            data,
            valid,
            width: out_w,
            height: out_h,
        })
    }
}

fn is_valid(v: f64, nodata: Option<f64>) -> bool {
    if v.is_nan() {
        return false;
    }
    if let Some(n) = nodata {
        if !n.is_nan() && v == n {
            return false;
        }
    }
    true
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resample {
    Nearest,
    Bilinear,
    Average,
}

#[derive(Debug, Clone)]
pub struct RasterWindow {
    pub data: Vec<f64>,
    pub valid: Vec<u8>,
    pub width: usize,
    pub height: usize,
}

fn level_from_ifd(ifd: &Ifd) -> Result<Level, String> {
    let width = ifd.u32(256).ok_or("tiff: missing ImageWidth (256)")?;
    let height = ifd.u32(257).ok_or("tiff: missing ImageLength (257)")?;
    if width == 0 || height == 0 {
        return Err("tiff: empty image".into());
    }
    let bits = ifd.u32(258).unwrap_or(8) as u16;
    let sample_format = ifd.u32(339).unwrap_or(1) as u16;
    let bands = ifd.u32(277).unwrap_or(1) as u16;
    let compression = ifd.u32(259).unwrap_or(1) as u16;
    let predictor = ifd.u32(317).unwrap_or(1) as u16;
    let planar = ifd.u32(284).unwrap_or(1) as u16;
    if planar != 1 && planar != 2 {
        return Err(format!("tiff: planar configuration {planar} unsupported"));
    }
    if bands == 0 {
        return Err("tiff: zero samples per pixel".into());
    }
    let tiled = ifd.get(322).is_some();
    let (tile_w, tile_h, rows_per_strip) = if tiled {
        (ifd.u32(322).unwrap_or(256), ifd.u32(323).unwrap_or(256), 0)
    } else {
        (0, 0, ifd.u32(278).unwrap_or(height))
    };
    let (offsets, sizes) = if tiled {
        (
            ifd.get(324).map(|e| e.u64s()).unwrap_or_default(),
            ifd.get(325).map(|e| e.u64s()).unwrap_or_default(),
        )
    } else {
        (
            ifd.get(273).map(|e| e.u64s()).unwrap_or_default(),
            ifd.get(279).map(|e| e.u64s()).unwrap_or_default(),
        )
    };
    if offsets.is_empty() {
        return Err("tiff: missing strip/tile offsets".into());
    }
    Ok(Level {
        width,
        height,
        bits,
        sample_format,
        bands,
        compression,
        predictor,
        planar,
        tiled,
        tile_w,
        tile_h,
        rows_per_strip,
        offsets,
        sizes,
        transform: GeoTransform {
            x0: 0.0,
            sx: 1.0,
            y0: height as f64,
            sy: -1.0,
        },
    })
}

fn georef(ifd: &Ifd, level: &Level) -> Result<(GeoTransform, Option<u32>), String> {
    let mut epsg = None;
    let mut pixel_is_point = false;
    if let Some(keys) = ifd.get(34735) {
        let vals = keys.u64s();
        if vals.len() >= 4 {
            let n = vals[3] as usize;
            for i in 0..n {
                let base = 4 + i * 4;
                if base + 3 >= vals.len() {
                    break;
                }
                let key = vals[base] as u16;
                let loc = vals[base + 1];
                let value = vals[base + 3] as u32;
                if loc == 0 {
                    match key {
                        3072 | 2048 => epsg = Some(value),
                        1025 => pixel_is_point = value == 2,
                        _ => {}
                    }
                }
            }
        }
    }
    let mut transform = GeoTransform {
        x0: 0.0,
        sx: 1.0,
        y0: level.height as f64,
        sy: -1.0,
    };
    let mut have = false;
    if let Some(scale) = ifd.f64s(33550) {
        if scale.len() >= 2 {
            transform.sx = scale[0];
            transform.sy = -scale[1];
            have = true;
        }
    }
    if let Some(tie) = ifd.f64s(33922) {
        if tie.len() >= 6 {
            let i = tie[0];
            let j = tie[1];
            let x = tie[3];
            let y = tie[4];
            if have {
                transform.x0 = x - i * transform.sx;
                transform.y0 = y - j * transform.sy;
            } else {
                transform.x0 = x;
                transform.y0 = y;
            }
            have = true;
        }
    }
    if let Some(m) = ifd.f64s(34264) {
        if m.len() >= 16 {
            if m[1].abs() > 1e-12 || m[4].abs() > 1e-12 {
                return Err("tiff: rotated GeoTransforms are not supported".into());
            }
            transform.sx = m[0];
            transform.sy = m[5];
            transform.x0 = m[3];
            transform.y0 = m[7];
            have = true;
        }
    }
    if !have {
        transform = GeoTransform {
            x0: 0.0,
            sx: 1.0,
            y0: level.height as f64,
            sy: -1.0,
        };
    }
    if pixel_is_point {
        transform.x0 -= 0.5 * transform.sx;
        transform.y0 -= 0.5 * transform.sy;
    }
    Ok((transform, epsg))
}

fn decompress(code: u16, input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    match code {
        1 => Ok(input.to_vec()),
        5 => lzw_decode(input, expected),
        8 | 32946 => {
            use flate2::read::{DeflateDecoder, ZlibDecoder};
            let mut out = Vec::with_capacity(expected);
            if ZlibDecoder::new(input).read_to_end(&mut out).is_ok() && !out.is_empty() {
                return Ok(out);
            }
            out.clear();
            DeflateDecoder::new(input)
                .read_to_end(&mut out)
                .map_err(|e| format!("tiff: deflate error: {e}"))?;
            Ok(out)
        }
        32773 => packbits_decode(input),
        other => Err(format!(
            "tiff: compression {other} unsupported (supported: none, LZW, deflate, PackBits)"
        )),
    }
}

/// TIFF LZW: MSB-first codes, 9..12 bits, early change, Clear=256, EOI=257.
fn lzw_decode(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected.max(input.len() * 2));
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    let mut first = [0u8; 4096];
    let mut len = [0u16; 4096];
    for i in 0..256usize {
        suffix[i] = i as u8;
        first[i] = i as u8;
        len[i] = 1;
    }
    let mut next = 258u16;
    let mut width = 9u32;
    let mut bit = 0usize;
    let total_bits = input.len() * 8;
    let mut prev: Option<u16> = None;
    let mut stack = [0u8; 4096];
    loop {
        if bit + width as usize > total_bits {
            break;
        }
        let mut code = 0u16;
        for _ in 0..width {
            let byte = input[bit >> 3];
            let b = (byte >> (7 - (bit & 7))) & 1;
            code = (code << 1) | b as u16;
            bit += 1;
        }
        if code == 256 {
            next = 258;
            width = 9;
            prev = None;
            continue;
        }
        if code == 257 {
            break;
        }
        if code < next {
            let n = len[code as usize] as usize;
            let mut c = code;
            for i in (0..n).rev() {
                stack[i] = suffix[c as usize];
                c = prefix[c as usize];
            }
            out.extend_from_slice(&stack[..n]);
            if let Some(p) = prev {
                if next < 4096 {
                    prefix[next as usize] = p;
                    suffix[next as usize] = first[code as usize];
                    first[next as usize] = first[p as usize];
                    len[next as usize] = len[p as usize] + 1;
                    next += 1;
                    if next == (1 << width) - 1 && width < 12 {
                        width += 1;
                    }
                }
            }
            prev = Some(code);
        } else if code == next {
            let p = prev.ok_or("tiff: LZW code out of range (no previous string)")?;
            let n = len[p as usize] as usize;
            let mut c = p;
            for i in (0..n).rev() {
                stack[i] = suffix[c as usize];
                c = prefix[c as usize];
            }
            stack[n] = first[p as usize];
            out.extend_from_slice(&stack[..n + 1]);
            if next < 4096 {
                prefix[next as usize] = p;
                suffix[next as usize] = first[p as usize];
                first[next as usize] = first[p as usize];
                len[next as usize] = len[p as usize] + 1;
                next += 1;
                if next == (1 << width) - 1 && width < 12 {
                    width += 1;
                }
            }
            prev = Some(code);
        } else {
            return Err(format!("tiff: invalid LZW code {code} at bit {bit}"));
        }
        if out.len() > expected.saturating_mul(8) + 65536 {
            return Err("tiff: LZW output longer than expected (corrupt stream?)".into());
        }
    }
    Ok(out)
}

fn packbits_decode(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 2);
    let mut i = 0usize;
    while i < input.len() {
        let n = input[i] as i8;
        i += 1;
        if n >= 0 {
            let count = n as usize + 1;
            if i + count > input.len() {
                return Err("tiff: PackBits literal overruns input".into());
            }
            out.extend_from_slice(&input[i..i + count]);
            i += count;
        } else if n != -128 {
            let count = (1 - n as i32) as usize;
            if i >= input.len() {
                return Err("tiff: PackBits repeat overruns input".into());
            }
            let b = input[i];
            i += 1;
            out.extend(std::iter::repeat(b).take(count));
        }
    }
    Ok(out)
}

fn undo_prediction(bytes: &mut [u8], row_bytes: usize, level: &Level) -> Result<(), String> {
    if level.predictor == 1 {
        return Ok(());
    }
    let spp = if level.planar == 1 {
        level.bands.max(1) as usize
    } else {
        1
    };
    let bps = level.bytes_per_sample();
    if level.predictor == 2 {
        match level.bits {
            8 => {
                for row in bytes.chunks_mut(row_bytes.max(1)) {
                    for i in spp..row.len() {
                        row[i] = row[i].wrapping_add(row[i - spp]);
                    }
                }
            }
            16 => {
                for row in bytes.chunks_mut(row_bytes.max(1)) {
                    let n = row.len() / 2;
                    let mut vals = vec![0u16; n];
                    for i in 0..n {
                        vals[i] = u16::from_le_bytes([row[i * 2], row[i * 2 + 1]]);
                    }
                    for i in spp..n {
                        vals[i] = vals[i].wrapping_add(vals[i - spp]);
                    }
                    for i in 0..n {
                        row[i * 2..i * 2 + 2].copy_from_slice(&vals[i].to_le_bytes());
                    }
                }
            }
            32 => {
                for row in bytes.chunks_mut(row_bytes.max(1)) {
                    let n = row.len() / 4;
                    let mut vals = vec![0u32; n];
                    for i in 0..n {
                        vals[i] = u32::from_le_bytes(row[i * 4..i * 4 + 4].try_into().unwrap());
                    }
                    for i in spp..n {
                        vals[i] = vals[i].wrapping_add(vals[i - spp]);
                    }
                    for i in 0..n {
                        row[i * 4..i * 4 + 4].copy_from_slice(&vals[i].to_le_bytes());
                    }
                }
            }
            64 => {
                for row in bytes.chunks_mut(row_bytes.max(1)) {
                    let n = row.len() / 8;
                    let mut vals = vec![0u64; n];
                    for i in 0..n {
                        vals[i] = u64::from_le_bytes(row[i * 8..i * 8 + 8].try_into().unwrap());
                    }
                    for i in spp..n {
                        vals[i] = vals[i].wrapping_add(vals[i - spp]);
                    }
                    for i in 0..n {
                        row[i * 8..i * 8 + 8].copy_from_slice(&vals[i].to_le_bytes());
                    }
                }
            }
            b => {
                return Err(format!(
                    "tiff: predictor 2 with {b}-bit samples unsupported"
                ))
            }
        }
        return Ok(());
    }
    if level.predictor == 3 {
        if !matches!(level.bits, 32 | 64) || level.sample_format != 3 {
            return Err(format!(
                "tiff: predictor 3 requires 32/64-bit floats (got {}-bit format {})",
                level.bits, level.sample_format
            ));
        }
        // Floating point predictor: bytes are stored as planes (most significant
        // byte of every sample first), each plane horizontally differenced.
        let row_bytes = row_bytes.max(1);
        let samples_per_row = row_bytes / bps.max(1);
        for row in bytes.chunks_mut(row_bytes) {
            let n = row.len().min(samples_per_row * bps);
            if n < spp * bps {
                continue;
            }
            for p in 0..bps {
                let base = p * samples_per_row;
                for i in spp..samples_per_row {
                    row[base + i] = row[base + i].wrapping_add(row[base + i - spp]);
                }
            }
            let mut tmp = row[..n].to_vec();
            for s in 0..samples_per_row {
                for p in 0..bps {
                    tmp[s * bps + (bps - 1 - p)] = row[p * samples_per_row + s];
                }
            }
            row[..n].copy_from_slice(&tmp);
        }
        return Ok(());
    }
    Err(format!("tiff: predictor {} unsupported", level.predictor))
}

fn convert_samples(bytes: &[u8], level: &Level, out: &mut Vec<f64>) -> Result<(), String> {
    let bits = level.bits;
    let fmt = level.sample_format;
    if bits == 1 || bits == 2 || bits == 4 {
        let per_byte = 8 / bits as usize;
        let mask = (1u16 << bits) - 1;
        for &b in bytes {
            for k in 0..per_byte {
                let shift = 8 - bits as usize * (k + 1);
                out.push(((b as u16 >> shift) & mask) as f64);
            }
        }
        return Ok(());
    }
    match (bits, fmt) {
        (8, 1) => out.extend(bytes.iter().map(|&b| b as f64)),
        (8, 2) => out.extend(bytes.iter().map(|&b| b as i8 as f64)),
        (16, 1) => {
            for c in bytes.chunks_exact(2) {
                out.push(u16::from_le_bytes([c[0], c[1]]) as f64);
            }
        }
        (16, 2) => {
            for c in bytes.chunks_exact(2) {
                out.push(i16::from_le_bytes([c[0], c[1]]) as f64);
            }
        }
        (32, 1) => {
            for c in bytes.chunks_exact(4) {
                out.push(u32::from_le_bytes(c.try_into().unwrap()) as f64);
            }
        }
        (32, 2) => {
            for c in bytes.chunks_exact(4) {
                out.push(i32::from_le_bytes(c.try_into().unwrap()) as f64);
            }
        }
        (32, 3) => {
            for c in bytes.chunks_exact(4) {
                out.push(f32::from_le_bytes(c.try_into().unwrap()) as f64);
            }
        }
        (64, 1) => {
            for c in bytes.chunks_exact(8) {
                out.push(u64::from_le_bytes(c.try_into().unwrap()) as f64);
            }
        }
        (64, 2) => {
            for c in bytes.chunks_exact(8) {
                out.push(i64::from_le_bytes(c.try_into().unwrap()) as f64);
            }
        }
        (64, 3) => {
            for c in bytes.chunks_exact(8) {
                out.push(f64::from_le_bytes(c.try_into().unwrap()));
            }
        }
        _ => return Err(format!("tiff: {bits}-bit sample format {fmt} unsupported")),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lzw_clear_char_eoi() {
        let codes = [256u16, 'A' as u16, 257];
        let mut bits = Vec::new();
        for code in codes {
            for i in (0..9).rev() {
                bits.push(((code >> i) & 1) as u8);
            }
        }
        let mut packed = Vec::new();
        for chunk in bits.chunks(8) {
            let mut b = 0u8;
            for (i, bit) in chunk.iter().enumerate() {
                b |= bit << (7 - i);
            }
            packed.push(b);
        }
        assert_eq!(lzw_decode(&packed, 1).unwrap(), b"A");
    }

    #[test]
    fn packbits_literal_and_repeat() {
        let input = [0x02u8, 1, 2, 3, 0xFF, 9, 0x80];
        assert_eq!(packbits_decode(&input).unwrap(), vec![1, 2, 3, 9, 9]);
    }

    #[test]
    fn transform_roundtrip() {
        let tr = GeoTransform {
            x0: -100.0,
            sx: 10.0,
            y0: 50.0,
            sy: -10.0,
        };
        assert_eq!(tr.x(0.0), -100.0);
        assert_eq!(tr.y(0.0), 50.0);
        assert!((tr.col(tr.x(3.5)) - 3.5).abs() < 1e-12);
        assert!((tr.row(tr.y(2.25)) - 2.25).abs() < 1e-12);
    }
}
