//! Probe a GeoTIFF: `cargo run -p merna-build --example probe -- <file> [x0 y0 x1 y1]`
use merna_build::tiff::{Resample, TiffReader};
use std::path::Path;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let path = Path::new(
        args.get(1)
            .expect("usage: probe <tif> [xmin ymin xmax ymax]"),
    );
    let mut r = TiffReader::open(path).expect("open");
    println!("{:?}", r.info);
    println!("overviews {}", r.overview_count());
    let (window, w, h) = if args.len() >= 6 {
        (
            [
                args[2].parse().unwrap(),
                args[3].parse().unwrap(),
                args[4].parse().unwrap(),
                args[5].parse().unwrap(),
            ],
            64,
            64,
        )
    } else {
        let t = r.info.transform;
        (
            [
                t.x(0.0),
                t.y(r.info.height as f64),
                t.x(r.info.width as f64),
                t.y(0.0),
            ],
            64,
            64,
        )
    };
    for (name, resample) in [
        ("nearest", Resample::Nearest),
        ("bilinear", Resample::Bilinear),
        ("average", Resample::Average),
    ] {
        let t0 = std::time::Instant::now();
        let win = r.read_window(window, w, h, resample, 1).expect("read");
        let valid = win.valid.iter().filter(|&&v| v != 0).count();
        let vals: Vec<f64> = win
            .data
            .iter()
            .zip(&win.valid)
            .filter(|(_, &v)| v != 0)
            .map(|(d, _)| *d)
            .collect();
        let min = vals.iter().copied().fold(f64::INFINITY, f64::min);
        let max = vals.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let sum: f64 = vals.iter().sum();
        println!(
            "{name}: {w}x{h} valid {valid}/{} min {min:.3} max {max:.3} mean {:.3} in {:?}",
            w * h,
            sum / vals.len().max(1) as f64,
            t0.elapsed()
        );
        if name == "bilinear" {
            for (i, v) in win.data.iter().take(6).enumerate() {
                println!("  [{i}] {v:.6} valid={}", win.valid[i]);
            }
        }
    }
}
