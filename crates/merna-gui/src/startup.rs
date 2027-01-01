use crate::*;

#[derive(Parser, Debug)]
#[command(name = "merna-gui", version = VERSION, about = "Graphical front end for merna")]
pub(crate) struct Args {
    #[arg(long, value_name = "DIR")]
    pub(crate) maps: Option<PathBuf>,
    #[arg(long, value_name = "DIR")]
    pub(crate) out: Option<PathBuf>,
    #[arg(long, value_name = "DIR")]
    pub(crate) reference: Option<PathBuf>,
}

pub(crate) fn window_icon() -> Option<egui::IconData> {
    const PNG: &[u8] = include_bytes!("../../../assets/merna-256.png");
    const SIZE: usize = 64;
    let mut dec = png::Decoder::new(std::io::Cursor::new(PNG));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let (w, h) = (info.width as usize, info.height as usize);
    let src = &buf[..info.buffer_size()];
    let mut rgba = vec![0u8; SIZE * SIZE * 4];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let (x0, x1) = (
                x * w / SIZE,
                ((x + 1) * w / SIZE).max(x * w / SIZE + 1).min(w),
            );
            let (y0, y1) = (
                y * h / SIZE,
                ((y + 1) * h / SIZE).max(y * h / SIZE + 1).min(h),
            );
            let mut acc = [0u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = (sy * w + sx) * 4;
                    for k in 0..4 {
                        acc[k] += src[i + k] as u32;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)).max(1) as u32;
            let o = (y * SIZE + x) * 4;
            for k in 0..4 {
                rgba[o + k] = (acc[k] / n) as u8;
            }
        }
    }
    Some(egui::IconData {
        rgba,
        width: SIZE as u32,
        height: SIZE as u32,
    })
}

pub(crate) fn logo_image(size: usize) -> Option<egui::ColorImage> {
    const PNG: &[u8] = include_bytes!("../../../docs/mernaiconnotext.png");
    let mut dec = png::Decoder::new(std::io::Cursor::new(PNG));
    dec.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = dec.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    let (w, h) = (info.width as usize, info.height as usize);
    let src = &buf[..info.buffer_size()];
    let mut rgba = vec![0u8; size * size * 4];
    for y in 0..size {
        for x in 0..size {
            let (x0, x1) = (
                x * w / size,
                ((x + 1) * w / size).max(x * w / size + 1).min(w),
            );
            let (y0, y1) = (
                y * h / size,
                ((y + 1) * h / size).max(y * h / size + 1).min(h),
            );
            let mut acc = [0u32; 4];
            for sy in y0..y1 {
                for sx in x0..x1 {
                    let i = (sy * w + sx) * 4;
                    for k in 0..4 {
                        acc[k] += src[i + k] as u32;
                    }
                }
            }
            let n = ((y1 - y0) * (x1 - x0)).max(1) as u32;
            let o = (y * size + x) * 4;
            for k in 0..4 {
                rgba[o + k] = (acc[k] / n) as u8;
            }
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [size, size],
        &rgba,
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn logo_decodes() {
        let img = super::logo_image(64).expect("the shipped logo must decode");
        assert_eq!(img.size, [64, 64]);
    }
}
