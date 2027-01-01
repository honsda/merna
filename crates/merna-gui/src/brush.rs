use eframe::egui;
use std::io::Cursor;
use std::path::{Path, PathBuf};

pub const MAX_MASK: usize = 256;

const SHIPPED: &[(&str, &str, &[u8])] = &[
    (
        "splatter",
        "png",
        include_bytes!("../../../brushes/splatter.png"),
    ),
    ("star", "svg", include_bytes!("../../../brushes/star.svg")),
];

pub struct Mask {
    pub name: String,
    pub width: usize,
    pub height: usize,
    pub alpha: Vec<u8>,
    tex: Option<egui::TextureHandle>,
}

impl Mask {
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) || self.alpha.is_empty() {
            return 0.0;
        }
        let x = ((u * self.width as f32) as usize).min(self.width - 1);
        let y = ((v * self.height as f32) as usize).min(self.height - 1);
        self.alpha[y * self.width + x] as f32 / 255.0
    }

    pub fn thumb(&mut self, ctx: &egui::Context) -> egui::TextureId {
        if self.tex.is_none() {
            let n = 48usize;
            let mut pixels = vec![0u8; n * n * 4];
            for y in 0..n {
                for x in 0..n {
                    let s = self.sample((x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32);
                    let v = (40.0 + 200.0 * s).clamp(0.0, 255.0) as u8;
                    let o = (y * n + x) * 4;
                    pixels[o] = v;
                    pixels[o + 1] = v;
                    pixels[o + 2] = v;
                    pixels[o + 3] = 255;
                }
            }
            let img = egui::ColorImage::from_rgba_unmultiplied([n, n], &pixels);
            self.tex = Some(ctx.load_texture(
                format!("brush-{}", self.name),
                img,
                egui::TextureOptions::LINEAR,
            ));
        }
        self.tex.as_ref().unwrap().id()
    }
}

pub fn load_dirs(dirs: &[PathBuf]) -> Vec<Mask> {
    let mut out: Vec<Mask> = Vec::new();
    let mut seen: Vec<PathBuf> = Vec::new();
    for dir in dirs {
        let Ok(entries) = std::fs::read_dir(dir) else {
            continue;
        };
        let mut paths: Vec<PathBuf> = entries
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                let ext = p
                    .extension()
                    .map(|e| e.to_string_lossy().to_ascii_lowercase())
                    .unwrap_or_default();
                p.is_file() && matches!(ext.as_str(), "png" | "svg" | "svgz")
            })
            .collect();
        paths.sort();
        for path in paths {
            let canon = std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone());
            if seen.contains(&canon) {
                continue;
            }
            let name = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| "brush".into());
            if out.iter().any(|m| m.name.eq_ignore_ascii_case(&name)) {
                continue;
            }
            if let Ok(mask) = load_mask(&path) {
                seen.push(canon);
                out.push(mask);
            }
        }
    }
    for (name, ext, data) in SHIPPED {
        if out.iter().any(|m| m.name.eq_ignore_ascii_case(name)) {
            continue;
        }
        if let Ok(mask) = load_mask_data(name, ext, data) {
            out.push(mask);
        }
    }
    out
}

pub fn load_mask(path: &Path) -> Result<Mask, String> {
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "brush".into());
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let data =
        std::fs::read(path).map_err(|e| format!("brush: cannot read {}: {e}", path.display()))?;
    load_mask_data(&name, &ext, &data)
}

fn load_mask_data(name: &str, ext: &str, data: &[u8]) -> Result<Mask, String> {
    let (width, height, alpha) = if ext == "svg" || ext == "svgz" {
        load_svg_data(data, name)?
    } else {
        load_png_data(data, name)?
    };
    Ok(Mask {
        name: name.to_string(),
        width,
        height,
        alpha,
        tex: None,
    })
}

fn load_png_data(data: &[u8], name: &str) -> Result<(usize, usize, Vec<u8>), String> {
    let mut dec = png::Decoder::new(Cursor::new(data));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().map_err(|e| format!("brush: {name}: {e}"))?;
    let (ct, bd) = reader.output_color_type();
    if bd != png::BitDepth::Eight {
        return Err(format!("brush: {name}: unsupported bit depth {bd:?}"));
    }
    let channels = match ct {
        png::ColorType::Grayscale => 1,
        png::ColorType::GrayscaleAlpha => 2,
        png::ColorType::Rgb => 3,
        png::ColorType::Rgba => 4,
        png::ColorType::Indexed => {
            return Err(format!("brush: {name}: palette could not be expanded"))
        }
    };
    let w = reader.info().width as usize;
    let h = reader.info().height as usize;
    if w == 0 || h == 0 {
        return Err(format!("brush: {name} is empty"));
    }
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let frame = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("brush: {name}: {e}"))?;
    let row = &buf[..frame.buffer_size()];
    if row.len() < w * h * channels {
        return Err(format!("brush: {name} ended early"));
    }
    let mut alpha = vec![0u8; w * h];
    for i in 0..w * h {
        let o = i * channels;
        alpha[i] = match channels {
            1 => row[o],
            2 => ((row[o] as u16 * row[o + 1] as u16) / 255) as u8,
            3 => luminance(row[o], row[o + 1], row[o + 2]),
            _ => row[o + 3],
        };
    }
    let (w, h, alpha) = downscale(w, h, alpha);
    Ok((w, h, alpha))
}

fn luminance(r: u8, g: u8, b: u8) -> u8 {
    ((r as u32 * 299 + g as u32 * 587 + b as u32 * 114) / 1000) as u8
}

fn load_svg_data(data: &[u8], name: &str) -> Result<(usize, usize, Vec<u8>), String> {
    let opt = resvg::usvg::Options::default();
    let resolvers = resvg::usvg::Resolvers::default();
    let tree = resvg::usvg::Tree::from_data(data, &opt, &resolvers)
        .map_err(|e| format!("brush: {name} is not valid SVG: {e}"))?;
    let size = tree.size();
    let (sw, sh) = (size.width().max(1.0), size.height().max(1.0));
    let scale = (MAX_MASK as f32 / sw.max(sh)).min(1.0);
    let w = ((sw * scale).round() as usize).max(1).min(MAX_MASK);
    let h = ((sh * scale).round() as usize).max(1).min(MAX_MASK);
    let mut pixmap = resvg::tiny_skia::Pixmap::new(w as u32, h as u32)
        .ok_or_else(|| "brush: cannot allocate the SVG pixmap".to_string())?;
    let ts = resvg::tiny_skia::Transform::from_scale(w as f32 / sw, h as f32 / sh);
    resvg::render(&tree, ts, &mut pixmap.as_mut());
    let data = pixmap.data();
    let mut alpha = vec![0u8; w * h];
    for (i, px) in data.chunks_exact(4).enumerate() {
        alpha[i] = px[3];
    }
    Ok((w, h, alpha))
}

fn downscale(w: usize, h: usize, alpha: Vec<u8>) -> (usize, usize, Vec<u8>) {
    if w.max(h) <= MAX_MASK {
        return (w, h, alpha);
    }
    let factor = w.max(h).div_ceil(MAX_MASK);
    let nw = w.div_ceil(factor).max(1);
    let nh = h.div_ceil(factor).max(1);
    let mut out = vec![0u8; nw * nh];
    for y in 0..nh {
        for x in 0..nw {
            let (mut sum, mut cnt) = (0u32, 0u32);
            for sy in (y * factor)..((y + 1) * factor).min(h) {
                for sx in (x * factor)..((x + 1) * factor).min(w) {
                    sum += alpha[sy * w + sx] as u32;
                    cnt += 1;
                }
            }
            out[y * nw + x] = if cnt > 0 { (sum / cnt) as u8 } else { 0 };
        }
    }
    (nw, nh, out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Builtin {
    Round,
    Square,
    Diamond,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("merna_brush_{}_{}", std::process::id(), name))
    }

    #[test]
    fn svg_mask_is_rasterized_and_sampled() {
        let p = temp("half.svg");
        std::fs::write(
            &p,
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64">
                 <rect x="0" y="0" width="32" height="64" fill="#ffffff"/>
               </svg>"##,
        )
        .unwrap();
        let m = load_mask(&p).unwrap();
        assert_eq!((m.width, m.height), (64, 64));
        assert!(m.sample(0.25, 0.5) > 0.9, "filled half must be opaque");
        assert!(m.sample(0.75, 0.5) < 0.1, "empty half must be transparent");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn png_mask_uses_luminance() {
        let p = temp("half.png");
        let (w, h) = (8usize, 8usize);
        let mut px = vec![0u8; w * h];
        for y in 0..h {
            for x in 0..w {
                px[y * w + x] = if x < 4 { 255 } else { 0 };
            }
        }
        merna_core::png::write_gray_png(&p, w as u32, h as u32, &px).unwrap();
        let m = load_mask(&p).unwrap();
        assert_eq!((m.width, m.height), (w, h));
        assert!(m.sample(0.1, 0.5) > 0.9);
        assert!(m.sample(0.9, 0.5) < 0.1);
        let _ = std::fs::remove_file(&p);
    }

    fn write_png(name: &str, color: png::ColorType, w: u32, h: u32, px: &[u8]) -> PathBuf {
        let p = temp(name);
        let file = std::fs::File::create(&p).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
        enc.set_color(color);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(px).unwrap();
        p
    }

    #[test]
    fn missing_folders_still_offer_shipped_brushes() {
        let dirs = vec![temp("no-such-folder")];
        let names: Vec<String> = load_dirs(&dirs).into_iter().map(|m| m.name).collect();
        assert!(names.iter().any(|n| n == "star"), "{names:?}");
        assert!(names.iter().any(|n| n == "splatter"), "{names:?}");
    }

    #[test]
    fn rgba_png_mask_uses_alpha() {
        let mut px = vec![0u8; 8 * 8 * 4];
        for y in 0..8 {
            for x in 0..8 {
                let o = (y * 8 + x) * 4;
                px[o..o + 4].copy_from_slice(&[255, 255, 255, if x < 4 { 255 } else { 0 }]);
            }
        }
        let p = write_png("rgba.png", png::ColorType::Rgba, 8, 8, &px);
        let m = load_mask(&p).unwrap();
        assert!(m.sample(0.1, 0.5) > 0.9, "opaque half must paint");
        assert!(m.sample(0.9, 0.5) < 0.1, "transparent half must not paint");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn rgb_png_mask_uses_luminance() {
        let mut px = vec![0u8; 8 * 8 * 3];
        for y in 0..8 {
            for x in 0..8 {
                let o = (y * 8 + x) * 3;
                let v = if x < 4 { 255 } else { 0 };
                px[o] = v;
                px[o + 1] = v;
                px[o + 2] = v;
            }
        }
        let p = write_png("rgb.png", png::ColorType::Rgb, 8, 8, &px);
        let m = load_mask(&p).unwrap();
        assert!(m.sample(0.1, 0.5) > 0.9);
        assert!(m.sample(0.9, 0.5) < 0.1);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn shipped_example_brushes_load() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brushes");
        let names: Vec<String> = load_dirs(&[dir]).into_iter().map(|m| m.name).collect();
        assert!(
            names.iter().any(|n| n == "star"),
            "star.svg missing: {names:?}"
        );
        assert!(
            names.iter().any(|n| n == "splatter"),
            "splatter.png missing: {names:?}"
        );
    }
}
