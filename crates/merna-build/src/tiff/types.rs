use super::*;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GeoTransform {
    pub x0: f64,
    pub sx: f64,
    pub y0: f64,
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
    pub overviews: usize,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Type {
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
    pub fn size(self) -> usize {
        match self {
            Type::Byte | Type::Ascii | Type::SByte | Type::Undefined => 1,
            Type::Short | Type::SShort => 2,
            Type::Long | Type::SLong | Type::Float => 4,
            Type::Rational | Type::SRational | Type::Double | Type::Long8 | Type::SLong8 => 8,
        }
    }
    pub fn from_u16(v: u16) -> Option<Type> {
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

pub struct Entry {
    pub ty: Type,
    pub count: u64,
    pub data: Vec<u8>,
}

impl Entry {
    pub fn u64s(&self) -> Vec<u64> {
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

    pub fn u64_first(&self) -> u64 {
        self.u64s().first().copied().unwrap_or(0)
    }

    pub fn f64s(&self) -> Vec<f64> {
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

    pub fn ascii(&self) -> String {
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

pub struct Ifd {
    pub entries: HashMap<u16, Entry>,
}

impl Ifd {
    pub fn get(&self, tag: u16) -> Option<&Entry> {
        self.entries.get(&tag)
    }
    pub fn u64(&self, tag: u16) -> Option<u64> {
        self.get(tag).map(|e| e.u64_first())
    }
    pub fn u32(&self, tag: u16) -> Option<u32> {
        self.u64(tag).map(|v| v as u32)
    }
    pub fn f64s(&self, tag: u16) -> Option<Vec<f64>> {
        self.get(tag).map(|e| e.f64s())
    }
}

#[derive(Clone)]
pub struct Level {
    pub width: u32,
    pub height: u32,
    pub bits: u16,
    pub sample_format: u16,
    pub bands: u16,
    pub compression: u16,
    pub predictor: u16,
    pub planar: u16,
    pub tiled: bool,
    pub tile_w: u32,
    pub tile_h: u32,
    pub rows_per_strip: u32,
    pub offsets: Vec<u64>,
    pub sizes: Vec<u64>,
    pub transform: GeoTransform,
}

impl Level {
    pub fn bytes_per_sample(&self) -> usize {
        ((self.bits as usize) + 7) / 8
    }
    pub fn row_bytes(&self, width: u32) -> usize {
        let samples = if self.planar == 1 {
            self.bands as usize
        } else {
            1
        };
        ((width as usize * samples * self.bits as usize) + 7) / 8
    }
    pub fn strips_per_band(&self) -> usize {
        let rps = self.rows_per_strip.max(1);
        ((self.height + rps - 1) / rps) as usize
    }
    pub fn tiles_across(&self) -> usize {
        ((self.width + self.tile_w - 1) / self.tile_w) as usize
    }
    pub fn tiles_down(&self) -> usize {
        ((self.height + self.tile_h - 1) / self.tile_h) as usize
    }
    pub fn strip_rows(&self, strip: usize) -> u32 {
        let rps = self.rows_per_strip.max(1);
        let first = strip as u32 * rps;
        (self.height.saturating_sub(first)).min(rps)
    }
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

pub fn read_ifd(f: &mut File, off: u64, big: bool) -> Result<Ifd, String> {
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

pub fn read_at(f: &mut File, off: u64, len: usize) -> Result<Vec<u8>, String> {
    let mut buf = vec![0u8; len];
    f.seek(SeekFrom::Start(off)).map_err(io_err)?;
    f.read_exact(&mut buf).map_err(io_err)?;
    Ok(buf)
}

pub fn io_err(e: std::io::Error) -> String {
    format!("tiff: io error: {e}")
}
