#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Crs {
    Wgs84,
    WebMercator,
    Utm { zone: u8, south: bool },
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

    pub fn transform(&self, to: Crs, x: f64, y: f64) -> Result<(f64, f64), String> {
        if self == &to {
            return Ok((x, y));
        }
        let (lon, lat) = self.to_lonlat(x, y)?;
        to.from_lonlat(lon, lat)
    }

    pub fn to_lonlat(&self, x: f64, y: f64) -> Result<(f64, f64), String> {
        match self {
            Crs::Wgs84 => Ok((x, y)),
            Crs::WebMercator => Ok(webmercator_to_lonlat(x, y)),
            Crs::Utm { zone, south } => Ok(utm_to_lonlat(*zone, *south, x, y)),
            Crs::Other(c) => Err(format!(
                "crs: EPSG:{c} cannot be reprojected (supported: 4326/4269, 3857, UTM 326xx/327xx)"
            )),
        }
    }

    pub fn from_lonlat(&self, lon: f64, lat: f64) -> Result<(f64, f64), String> {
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

pub fn extract_utm_zone(s: &str) -> Option<u8> {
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

pub const R: f64 = 6378137.0;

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

pub const WGS_A: f64 = 6378137.0;

pub const WGS_F: f64 = 1.0 / 298.257223563;

pub fn utm_meridional_arc(lat: f64) -> f64 {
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
