use super::*;

// --- band geometry ---------------------------------------------------------

pub(super) fn band_window(scene: &SceneFile, w: usize, r0: usize, r1: usize) -> [f64; 4] {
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
pub(super) fn assemble_height(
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
pub(super) fn fill_nearest(y: &mut [f32], want: &[u8], w: usize, wh: usize) {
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

pub(super) fn scan_hmin(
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

pub(super) fn prepare_vectors(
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

pub(super) fn resolve_vector(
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
pub(super) fn poly_spans(rings: &[Vec<[f64; 2]>], z: f64, out: &mut Vec<(f64, f64)>) {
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
pub(super) fn span_cols(lo: f64, hi: f64, x0: f64, block: f64, w: usize) -> (usize, usize) {
    let a = ((lo - x0) / block - 0.5).floor() + 1.0;
    let b = ((hi - x0) / block - 0.5).ceil();
    let a = a.max(0.0) as usize;
    let b = (b.max(0.0) as usize).min(w);
    (a.min(b), b)
}
/// Row range of the band grid touched by a bbox in scene coordinates.
pub(super) fn bbox_rows(
    bb: &[f64; 4],
    ztop: f64,
    block: f64,
    wr0: usize,
    wh: usize,
) -> (usize, usize) {
    let r0 = (((ztop - bb[3]) / block - wr0 as f64).floor()).max(0.0) as usize;
    let r1 = (((ztop - bb[1]) / block - wr0 as f64).ceil()).clamp(0.0, wh as f64) as usize;
    (r0.min(wh), r1)
}
/// Rasterise a pool (flat water surface polygon) into the band grid.
pub(super) fn stamp_pool(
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
pub(super) fn stamp_mask(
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

pub(super) fn seg_dist(a: [f64; 2], b: [f64; 2], p: [f64; 2]) -> f64 {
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
