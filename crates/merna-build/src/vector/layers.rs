use super::*;

pub enum Backend {
    Gpkg(GpkgSource),
    GeoJson(Vec<GeoJsonFeature>),
    Shapefile(ShipSource),
}

pub struct GeoJsonFeature {
    pub geom: Geometry,
    pub props: MapEnv,
    pub bbox: [f64; 4],
}

pub struct ShipSource {
    #[allow(dead_code)]
    pub dir: PathBuf,
    pub features: Vec<GeoJsonFeature>,
}

pub struct GpkgSource {
    pub conn: Connection,
    pub table: String,
    pub rtree: Option<String>,
    #[allow(dead_code)]
    pub columns: Vec<String>,
    pub needed: Vec<String>,
    pub geom_col: String,
    pub where_sql: Option<String>,
}

impl GpkgSource {
    pub fn open(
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

    pub fn query(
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

pub struct VectorLayer {
    pub desc: VectorDesc,
    pub name: String,
    pub source_label: String,
    pub backend: Backend,
    pub filter: Option<Expr>,
    pub from: Crs,
    pub to: Crs,
    pub feature_count: usize,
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

pub fn bbox_overlap(a: &[f64; 4], b: &[f64; 4]) -> bool {
    a[2] >= b[0] && a[0] <= b[2] && a[3] >= b[1] && a[1] <= b[3]
}

pub fn split_source(src: &str) -> Result<(PathBuf, Option<String>), String> {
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

pub fn value_from_sql(v: ValueRef<'_>) -> Value {
    match v {
        ValueRef::Null => Value::Null,
        ValueRef::Integer(i) => Value::Num(i as f64),
        ValueRef::Real(f) => Value::Num(f),
        ValueRef::Text(t) => Value::Str(String::from_utf8_lossy(t).into_owned()),
        ValueRef::Blob(_) => Value::Null,
    }
}

pub fn simple_where(filter: Option<&str>) -> Option<String> {
    let f = filter?;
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

pub fn quote_ident(s: &str) -> String {
    s.replace('"', "\"\"")
}
