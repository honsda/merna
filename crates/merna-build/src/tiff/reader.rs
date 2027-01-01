use super::*;

pub struct TiffReader {
    pub file: File,
    pub info: TiffInfo,
    pub levels: Vec<Level>,
    pub level_index: usize,
    pub transform: GeoTransform,
    pub cache: Vec<f64>,
    pub cache_key: Option<(i64, u16)>,
    pub cache_rows: u32,
    pub row_cache: [Option<(u32, u16, Vec<f64>)>; 2],
    pub point_rows: HashMap<(u32, u16), Vec<f32>>,
    pub point_order: VecDeque<(u32, u16)>,
    pub point_capacity: usize,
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

    pub fn activate(&mut self, idx: usize) {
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

    pub fn choose_level(&mut self, window: [f64; 4], out_w: usize, out_h: usize) -> usize {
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

    pub fn load_block(&mut self, block: usize, band: u16) -> Result<(), String> {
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

    pub fn load_tile_row(&mut self, ty: u32, band: u16) -> Result<(), String> {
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

    pub fn source_row(&mut self, y: u32, band: u16) -> Result<Vec<f64>, String> {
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

    pub fn ensure_point_row(&mut self, y: u32, band: u16) -> Result<(), String> {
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

    pub fn row_cached(&mut self, y: u32, band: u16) -> Result<Vec<f64>, String> {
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

    pub fn read_window_current(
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

pub fn is_valid(v: f64, nodata: Option<f64>) -> bool {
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

pub fn level_from_ifd(ifd: &Ifd) -> Result<Level, String> {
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

pub fn georef(ifd: &Ifd, level: &Level) -> Result<(GeoTransform, Option<u32>), String> {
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
