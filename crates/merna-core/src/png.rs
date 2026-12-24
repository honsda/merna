//! Streaming 8-bit row reader for the map PNGs (one band of rows at a time, so memory stays
//! proportional to the map width, never the map area).

use std::fs::File;
use std::io::BufReader;
use std::path::Path;

pub struct RowReader {
    decoder: png::Reader<BufReader<File>>,
    width: u32,
    height: u32,
    channels: usize,
}

impl RowReader {
    pub fn open(path: &Path) -> Result<RowReader, String> {
        let file = File::open(path).map_err(|e| format!("png: cannot open {}: {e}", path.display()))?;
        let mut decoder = png::Decoder::new(BufReader::with_capacity(1 << 16, file));
        // Expand palettes to RGB, strip 16-bit to 8-bit; 8-bit grey stays 1 channel.
        decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
        let reader = decoder
            .read_info()
            .map_err(|e| format!("png: {}: {e}", path.display()))?;
        let (ct, bd) = reader.output_color_type();
        if bd != png::BitDepth::Eight {
            return Err(format!("png: {}: unsupported output bit depth {bd:?}", path.display()));
        }
        let channels = match ct {
            png::ColorType::Grayscale => 1,
            png::ColorType::GrayscaleAlpha => 2,
            png::ColorType::Rgb => 3,
            png::ColorType::Rgba => 4,
            png::ColorType::Indexed => {
                return Err(format!("png: {}: palette could not be expanded", path.display()))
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

    /// Read the next row, writing `width` bytes (first channel of each pixel) into `dst`.
    /// Returns `Ok(false)` at end of image.
    pub fn read_row_into(&mut self, dst: &mut [u8]) -> Result<bool, String> {
        let w = self.width as usize;
        if dst.len() < w {
            return Err("png: destination row buffer too small".into());
        }
        let row = match self.decoder.next_row().map_err(|e| format!("png: decode error: {e}"))? {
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
