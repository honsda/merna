//! 8-bit PNG helpers for the map rasters: a streaming row reader (one band of rows at a time,
//! so memory stays proportional to the map width, never the map area) and a grayscale writer.

use std::fs::File;
use std::io::{BufReader, BufWriter};
use std::path::Path;

pub struct RowReader {
    decoder: png::Reader<BufReader<File>>,
    width: u32,
    height: u32,
    channels: usize,
}

impl RowReader {
    pub fn open(path: &Path) -> Result<RowReader, String> {
        let file =
            File::open(path).map_err(|e| format!("png: cannot open {}: {e}", path.display()))?;
        let mut decoder = png::Decoder::new(BufReader::with_capacity(1 << 16, file));
        // Expand palettes to RGB, strip 16-bit to 8-bit; 8-bit grey stays 1 channel.
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let reader = decoder
            .read_info()
            .map_err(|e| format!("png: {}: {e}", path.display()))?;
        let (ct, bd) = reader.output_color_type();
        if bd != png::BitDepth::Eight {
            return Err(format!(
                "png: {}: unsupported output bit depth {bd:?}",
                path.display()
            ));
        }
        let channels = match ct {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            png::ColorType::Indexed => {
                return Err(format!(
                    "png: {}: palette could not be expanded",
                    path.display()
                ))
            }
        };
        let info = reader.info();
        let width = info.width;
        let height = info.height;
        Ok(RowReader {
            decoder: reader,
            width,
            height,
            channels,
        })
    }

    #[inline]
    pub fn width(&self) -> u32 {
        self.width
    }
    #[inline]
    pub fn height(&self) -> u32 {
        self.height
    }
    /// Channels per pixel in the rows returned by [`RowReader::read_row_into`].
    #[inline]
    pub fn channels(&self) -> usize {
        self.channels
    }

    /// Read the next row, writing `width` bytes (first channel of each pixel) into `dst`.
    /// Returns `Ok(false)` at end of image.
    pub fn read_row_into(&mut self, dst: &mut [u8]) -> Result<bool, String> {
        let w = self.width as usize;
        if dst.len() < w {
            return Err("png: destination row buffer too small".into());
        }
        let row = match self
            .decoder
            .next_row()
            .map_err(|e| format!("png: decode error: {e}"))?
        {
            Some(r) => r,
            None => return Ok(false),
        };
        let d = row.data();
        if self.channels == 1 {
            dst[..w].copy_from_slice(&d[..w]);
        } else {
            let ch = self.channels;
            if d.len() < w * ch {
                return Err("png: short row".into());
            }
            for (i, o) in dst[..w].iter_mut().enumerate() {
                *o = d[i * ch];
            }
        }
        Ok(true)
    }

    /// Read the next row converted to RGBA8 (`width * 4` bytes). Returns `Ok(false)` at end of
    /// image. Used for loading custom block textures.
    pub fn read_row_rgba(&mut self, dst: &mut [u8]) -> Result<bool, String> {
        let w = self.width as usize;
        if dst.len() < w * 4 {
            return Err("png: destination RGBA row buffer too small".into());
        }
        let row = match self
            .decoder
            .next_row()
            .map_err(|e| format!("png: decode error: {e}"))?
        {
            Some(r) => r,
            None => return Ok(false),
        };
        let d = row.data();
        let ch = self.channels;
        if d.len() < w * ch {
            return Err("png: short row".into());
        }
        for i in 0..w {
            let px = &d[i * ch..i * ch + ch];
            let (r, g, b, a) = match ch {
                1 => (px[0], px[0], px[0], 255),
                2 => (px[0], px[0], px[0], px[1]),
                3 => (px[0], px[1], px[2], 255),
                _ => (px[0], px[1], px[2], px[3]),
            };
            dst[i * 4..i * 4 + 4].copy_from_slice(&[r, g, b, a]);
        }
        Ok(true)
    }
}

/// Write an 8-bit grayscale PNG (`width * height` bytes, row-major, first channel per pixel).
///
/// This is the inverse of [`RowReader`] for single-channel map rasters and is what the editor
/// uses to save edited maps.
pub fn write_gray_png(path: &Path, width: u32, height: u32, data: &[u8]) -> Result<(), String> {
    let n = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| "png: image dimensions overflow".to_string())?;
    if data.len() < n {
        return Err(format!(
            "png: {}: need {n} bytes for {width}x{height}, got {}",
            path.display(),
            data.len()
        ));
    }
    let file =
        File::create(path).map_err(|e| format!("png: cannot create {}: {e}", path.display()))?;
    let w = std::io::BufWriter::with_capacity(1 << 16, file);
    let mut enc = png::Encoder::new(w, width, height);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .map_err(|e| format!("png: {}: {e}", path.display()))?;
    writer
        .write_image_data(&data[..n])
        .map_err(|e| format!("png: {}: {e}", path.display()))?;
    writer
        .finish()
        .map_err(|e| format!("png: {}: {e}", path.display()))?;
    Ok(())
}

/// Write an 8-bit RGBA PNG (`width * height * 4` bytes, row-major). Used for custom block
/// textures painted in the editor.
pub fn write_rgba_png(path: &Path, width: u32, height: u32, data: &[u8]) -> Result<(), String> {
    let px = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "png: image dimensions overflow".to_string())?;
    if data.len() < px {
        return Err(format!(
            "png: {}: need {px} bytes for {width}x{height} RGBA, got {}",
            path.display(),
            data.len()
        ));
    }
    let file =
        File::create(path).map_err(|e| format!("png: cannot create {}: {e}", path.display()))?;
    let w = std::io::BufWriter::with_capacity(1 << 16, file);
    let mut enc = png::Encoder::new(w, width, height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc
        .write_header()
        .map_err(|e| format!("png: {}: {e}", path.display()))?;
    writer
        .write_image_data(&data[..px])
        .map_err(|e| format!("png: {}: {e}", path.display()))?;
    writer
        .finish()
        .map_err(|e| format!("png: {}: {e}", path.display()))?;
    Ok(())
}

/// Read a whole RGBA image into `width * height * 4` bytes (grey/RGB images are expanded,
/// alpha defaults to 255; the result is `None` when the image is not `width` x `height`).
pub fn read_rgba_png(path: &Path, width: u32, height: u32) -> Result<Option<Vec<u8>>, String> {
    let mut rd = RowReader::open(path)?;
    if rd.width() != width || rd.height() != height {
        return Ok(None);
    }
    let mut out = vec![0u8; (width * height * 4) as usize];
    let stride = width as usize * 4;
    for y in 0..height as usize {
        if !rd.read_row_rgba(&mut out[y * stride..(y + 1) * stride])? {
            return Ok(None);
        }
    }
    Ok(Some(out))
}

/// A streaming grayscale PNG writer: one `width`-byte row at a time, so a
/// 2 G-cell map never has to be held in memory.
pub struct RowWriter {
    inner: png::StreamWriter<'static, BufWriter<File>>,
    width: u32,
    height: u32,
    rows: u32,
}

impl RowWriter {
    pub fn create(path: &Path, width: u32, height: u32) -> Result<RowWriter, String> {
        let file = File::create(path)
            .map_err(|e| format!("png: cannot create {}: {e}", path.display()))?;
        let w = std::io::BufWriter::with_capacity(1 << 16, file);
        let mut enc = png::Encoder::new(w, width, height);
        enc.set_color(png::ColorType::Grayscale);
        enc.set_depth(png::BitDepth::Eight);
        let writer = enc
            .write_header()
            .map_err(|e| format!("png: {}: {e}", path.display()))?;
        let inner = writer
            .into_stream_writer()
            .map_err(|e| format!("png: {}: {e}", path.display()))?;
        Ok(RowWriter {
            inner,
            width,
            height,
            rows: 0,
        })
    }

    pub fn write_row(&mut self, row: &[u8]) -> Result<(), String> {
        if row.len() != self.width as usize {
            return Err(format!(
                "png: row has {} bytes, expected {}",
                row.len(),
                self.width
            ));
        }
        if self.rows >= self.height {
            return Err("png: too many rows".into());
        }
        use std::io::Write;
        self.inner
            .write_all(row)
            .map_err(|e| format!("png: write failed: {e}"))?;
        self.rows += 1;
        Ok(())
    }

    pub fn finish(self) -> Result<(), String> {
        if self.rows != self.height {
            return Err(format!("png: wrote {} of {} rows", self.rows, self.height));
        }
        self.inner
            .finish()
            .map_err(|e| format!("png: finish failed: {e}"))?;
        Ok(())
    }
}
