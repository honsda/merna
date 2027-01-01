use super::*;

// --- metadata --------------------------------------------------------------

pub(super) fn write_meta(
    scene: &SceneFile,
    out: &Path,
    report: &BuildReport,
    stats: &Stats,
    hoff: i32,
) -> Result<(), String> {
    let biomes: Vec<serde_json::Value> = scene
        .biomes()
        .into_iter()
        .map(|b| serde_json::json!({"key": b.key, "id": b.id, "name": b.name}))
        .collect();
    let palette: Vec<serde_json::Value> = scene
        .palette
        .iter()
        .map(|p| {
            serde_json::json!({
                "name": p.name,
                "top": p.top,
                "sub": p.sub,
                "profile": p.profile,
            })
        })
        .collect();
    let material_names = scene.material_names();
    let mats: Vec<String> = material_names
        .iter()
        .enumerate()
        .map(|(i, n)| {
            match i {
                0 => "Grass",
                1 => "Forest floor (podzol)",
                2 => "Stone",
                3 => "Sand",
                4 => "Snow",
                5 => "Gravel / cobble",
                6 => "Mud / silt",
                7 => "Desert scrub",
                8 => "Red rock (mesa)",
                9 => "Red sand",
                _ => n.as_str(),
            }
            .to_string()
        })
        .collect();
    let [x0, y0, x1, y1] = scene.scene.bounds;
    let crs = Crs::parse(&scene.scene.crs).ok();
    let epsg = crs.and_then(|c| c.epsg()).unwrap_or(0);
    // Geographic corners put the map in GIS tools without a side-car file.
    let georef = crs
        .and_then(|c| {
            match (
                c.transform(Crs::Wgs84, x0, y0),
                c.transform(Crs::Wgs84, x1, y1),
            ) {
                (Ok((w, s)), Ok((e, n))) => Some((w, s, e, n)),
                _ => None,
            }
        })
        .map(|(w, s, e, n)| {
            serde_json::json!({
                "epsg": 4326,
                "lonMin": w, "latMin": s, "lonMax": e, "latMax": n,
            })
        });
    // `y` is left for the exporter: it knows the assembled surface.
    let spawn = scene.scene.spawn.map(|[x, z]| {
        serde_json::json!({
            "x": x.clamp(0, report.width as i32 - 1),
            "z": z.clamp(0, report.height as i32 - 1),
        })
    });
    let meta = serde_json::json!({
        "id": report.id,
        "title": scene.scene.title,
        "title": report.title,
        "size": [report.width, report.height],
        "width": report.width,
        "height": report.height,
        "hoff": hoff,
        "hmin": report.hmin,
        "hmax": report.hmax,
        "wseMin": report.wse_min,
        "wseMax": report.wse_max,
        "terrain": material_names,
        "mats": mats,
        "biomes": biomes,
        "palette": palette,
        "waterCells": stats.water,
        "waterKinds": {
            "river": stats.river, "lake": stats.lake, "sea": stats.sea
        },
        "bankCells": stats.bank,
        "shoreCells": stats.shore,
        "nodataCells": stats.nodata,
        "block_m": scene.scene.block_m,
        "blockV_m": scene.scene.vert_m,
        "datum_m": scene.scene.datum_m,
        "datumBlock": scene.scene.datum_y,
        "seaLevelBlock": scene.sea_y(),
        "seaLevelM": scene.scene.sea_m,
        "bounds": {
            "xmin": x0, "ymin": y0, "xmax": x1, "ymax": y1, "epsg": epsg
        },
        "georef": georef,
        "spawn": spawn,
        "generator": format!("merna-build {} ({})", env!("CARGO_PKG_VERSION"), scene.scene.crs),
    });
    let text = serde_json::to_string_pretty(&meta).map_err(|e| format!("meta: {e}"))?;
    fs::write(out.join("meta.json"), format!("{text}\n")).map_err(|e| {
        format!(
            "meta: cannot write {}: {e}",
            out.join("meta.json").display()
        )
    })?;
    fs::write(out.join("meta.js"), format!("var WP_SCENE = {text};\n"))
        .map_err(|e| format!("meta: cannot write {}: {e}", out.join("meta.js").display()))?;
    Ok(())
}
