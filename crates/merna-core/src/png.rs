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
