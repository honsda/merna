use super::*;

pub fn load_geojson(path: &Path, crs: Option<&str>) -> Result<(Vec<GeoJsonFeature>, Crs), String> {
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

pub fn geojson_feature(v: &Json) -> Result<Option<GeoJsonFeature>, String> {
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

pub fn geojson_geometry(v: &Json) -> Result<Geometry, String> {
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

pub fn load_shapefile(
    path: &Path,
    crs: Option<&str>,
) -> Result<(Vec<GeoJsonFeature>, Crs), String> {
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

pub fn read_dbf(path: &Path) -> Result<Vec<MapEnv>, String> {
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

pub fn be_i32(b: &[u8], o: usize) -> i32 {
    i32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

pub fn le_i32(b: &[u8], o: usize) -> i32 {
    i32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]])
}

pub fn le_i16(b: &[u8], o: usize) -> i16 {
    i16::from_le_bytes([b[o], b[o + 1]])
}

pub fn le_i32_slice(b: &[u8], o: usize) -> i32 {
    le_i32(b, o)
}

pub fn le_f64_slice(b: &[u8], o: usize) -> f64 {
    f64::from_le_bytes(b[o..o + 8].try_into().unwrap())
}
