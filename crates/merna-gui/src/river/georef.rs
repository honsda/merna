use merna_build::rivers::Georef;
use merna_core::meta::SceneMeta;
use std::path::{Path, PathBuf};
pub(super) fn to_web_mercator(lon: f64, lat: f64) -> (f64, f64) {
    const R: f64 = 6_378_137.0;
    let x = lon * std::f64::consts::PI * R / 180.0;
    let lat = lat.clamp(-85.06, 85.06);
    let y = R
        * ((std::f64::consts::PI / 4.0) + lat * std::f64::consts::PI / 360.0)
            .tan()
            .ln();
    (x, y)
}

pub fn prefill_georef(dir: Option<&Path>) -> Georef {
    let mut g = Georef {
        crs: "EPSG:3857".into(),
        xmin: 0.0,
        ymax: 0.0,
        block_m: 30.0,
        vert_m: 20.0,
        elev_y0: 0.0,
    };
    let Some(dir) = dir else {
        return g;
    };
    let Ok(meta) = SceneMeta::load(dir) else {
        return g;
    };
    let x = &meta.extra;
    let f = |k: &str| x.get(k).and_then(|v| v.as_f64());
    if let Some(b) = f("block_m") {
        g.block_m = b;
    }
    if let Some(b) = f("blockV_m") {
        g.vert_m = b;
    }
    let datum_block = f("datumBlock");
    let datum_m = f("datum_m").or_else(|| {
        // seaM = datum_m + (seaLevelBlock - datumBlock) * blockV
        let db = datum_block?;
        let sea_m = f("seaLevelM")?;
        let sea_b = f("seaLevelBlock")?;
        Some(sea_m - (sea_b - db) * g.vert_m)
    });
    if let Some(dm) = datum_m {
        // Elevation at world Y = 0: encode_y(elev) = (elev - elev_y0) / vert_m.
        g.elev_y0 = dm - datum_block.unwrap_or(0.0) * g.vert_m;
    }
    if let Some(b) = x.get("bounds") {
        let num = |k: &str| b.get(k).and_then(|v| v.as_f64());
        let arr = |k: &str| -> Option<(f64, f64)> {
            let a = b.get(k)?.as_array()?;
            if a.len() != 2 {
                return None;
            }
            Some((a[0].as_f64()?, a[1].as_f64()?))
        };
        let epsg = b.get("epsg").and_then(|v| v.as_i64());
        if let (Some(x0), Some(y1)) = (num("xmin"), num("ymax")) {
            if epsg == Some(4326) {
                g.xmin = to_web_mercator(x0, 0.0).0;
                g.ymax = to_web_mercator(0.0, y1).1;
            } else {
                g.xmin = x0;
                g.ymax = y1;
            }
        } else if let (Some((lon0, _)), Some((_, lat1))) = (arr("lon"), arr("lat")) {
            let (mx, _) = to_web_mercator(lon0, 0.0);
            let (_, my) = to_web_mercator(0.0, lat1);
            g.xmin = mx;
            g.ymax = my;
        }
    }
    g
}

pub(super) fn pick_hydro_file(pick_dir: &mut Option<PathBuf>) -> Option<PathBuf> {
    let mut dlg =
        rfd::FileDialog::new().add_filter("Hydrography", &["gpkg", "geojson", "json", "shp"]);
    if let Some(d) = pick_dir {
        if d.is_dir() {
            dlg = dlg.set_directory(d);
        }
    }
    let p = dlg.pick_file();
    if let Some(d) = p.as_ref().and_then(|p| p.parent()) {
        *pick_dir = Some(d.to_path_buf());
    }
    p
}
