//! Brush patterns: built-in shapes plus custom PNG/SVG masks from a `brushes/` folder.
//!
//! A mask is a grayscale image sampled in normalized brush coordinates (`u, v` in `0..1`,
//! origin top-left). PNG alpha (or luminance for greyscale images) is the brush strength; SVG
//! files are rasterized once at load time with `resvg`, so painted strength is reproducible.
//! SVG is the better format for crisp parametric shapes (a star, a leaf outline, a text stencil);
//! PNG is better for smooth/photographic masks (noise, splatter, hand-painted strokes).

use eframe::egui::{self, Color32};
use merna_core::png::RowReader;
use std::path::{Path, PathBuf};

/// Cap on the stored mask resolution (both axes). Larger files are downsampled on sampling.
pub const MAX_MASK: usize = 256;

/// A named brush mask.
pub struct Mask {
    pub name: String,
    pub width: usize,
    pub height: usize,
    /// Row-major strength in `0..=255`.
    pub alpha: Vec<u8>,
    tex: Option<egui::TextureHandle>,
}

impl Mask {
    /// Strength at normalized position `(u, v)` in `0..1`.
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        if !(0.0..=1.0).contains(&u) || !(0.0..=1.0).contains(&v) || self.alpha.is_empty() {
            return 0.0;
        }
        let x = ((u * self.width as f32) as usize).min(self.width - 1);
        let y = ((v * self.height as f32) as usize).min(self.height - 1);
        self.alpha[y * self.width + x] as f32 / 255.0
    }

    /// Lazily built 48x48 thumbnail texture for the pattern picker.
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

/// Load every `.png`/`.svg`/`.svgz` file directly inside `dirs` (missing folders are ignored).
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
            if let Ok(mask) = load_mask(&path) {
                seen.push(canon);
                out.push(mask);
            }
        }
    }
    out
}

/// Load one mask from a PNG or SVG file.
pub fn load_mask(path: &Path) -> Result<Mask, String> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let (width, height, alpha) = if ext == "svg" || ext == "svgz" {
        load_svg(path)?
    } else {
        load_png(path)?
    };
    Ok(Mask {
        name: path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "brush".into()),
        width,
        height,
        alpha,
        tex: None,
    })
}

fn load_png(path: &Path) -> Result<(usize, usize, Vec<u8>), String> {
    let mut r = RowReader::open(path)?;
    let w = r.width() as usize;
    let h = r.height() as usize;
    if w == 0 || h == 0 {
        return Err(format!("brush: {} is empty", path.display()));
    }
    let channels = r.channels();
    let mut row = vec![0u8; w * channels];
    let mut alpha = vec![0u8; w * h];
    for y in 0..h {
        if !r.read_row_into(&mut row)? {
            return Err(format!("brush: {} ended early", path.display()));
        }
        for x in 0..w {
            let o = x * channels;
            let v = match channels {
                1 => row[o],
                2 => {
                    let a = row[o + 1] as u16;
                    ((row[o] as u16 * a) / 255) as u8
                }
                3 => {
                    ((row[o] as u16 * 299 + row[o + 1] as u16 * 587 + row[o + 2] as u16 * 114)
                        / 1000) as u8
                }
                _ => row[o + 3],
            };
            alpha[y * w + x] = v;
        }
    }
    let (w, h, alpha) = downscale(w, h, alpha);
    Ok((w, h, alpha))
}

fn load_svg(path: &Path) -> Result<(usize, usize, Vec<u8>), String> {
    let data =
        std::fs::read(path).map_err(|e| format!("brush: cannot read {}: {e}", path.display()))?;
    let opt = resvg::usvg::Options::default();
    let resolvers = resvg::usvg::Resolvers::default();
    let tree = resvg::usvg::Tree::from_data(&data, &opt, &resolvers)
        .map_err(|e| format!("brush: {} is not valid SVG: {e}", path.display()))?;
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

/// Box-downsample a mask whose long side exceeds [`MAX_MASK`].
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

/// Draw a built-in pattern thumbnail into a `rect`.
pub fn paint_builtin(painter: &egui::Painter, rect: egui::Rect, kind: Builtin, col: Color32) {
    let r = rect.shrink(4.0);
    match kind {
        Builtin::Round => {
            painter.circle_filled(r.center(), r.width().min(r.height()) * 0.5, col);
        }
        Builtin::Square => {
            painter.rect_filled(r, 0.0, col);
        }
        Builtin::Diamond => {
            let c = r.center();
            let pts = vec![
                c + egui::vec2(0.0, -r.height() * 0.5),
                c + egui::vec2(r.width() * 0.5, 0.0),
                c + egui::vec2(0.0, r.height() * 0.5),
                c + egui::vec2(-r.width() * 0.5, 0.0),
            ];
            painter.add(egui::Shape::convex_polygon(pts, col, egui::Stroke::NONE));
        }
    }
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

    #[test]
    fn missing_folders_are_ignored() {
        let dirs = vec![temp("no-such-folder")];
        assert!(load_dirs(&dirs).is_empty());
    }

    #[test]
    fn shipped_example_brushes_load() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../brushes");
        let names: Vec<String> = load_dirs(&[dir]).into_iter().map(|m| m.name).collect();
        assert!(names.iter().any(|n| n == "star"), "star.svg missing: {names:?}");
        assert!(
            names.iter().any(|n| n == "splatter"),
            "splatter.png missing: {names:?}"
        );
    }
}
