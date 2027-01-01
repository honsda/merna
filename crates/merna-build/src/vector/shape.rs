use super::*;

#[derive(Debug, Clone)]
pub enum Part {
    Point([f64; 2]),
    Line(Vec<[f64; 2]>),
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

pub fn parse_wkb(buf: &[u8], pos: &mut usize, part: &mut Vec<Part>) -> Result<(), String> {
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
