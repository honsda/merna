use super::apply::AppliedSession;
use super::georef::{prefill_georef, to_web_mercator};
use super::preview::{render_preview_image, sample_region};
use super::state::{resolve_biome, resolve_material, Done, RiverDialog, RiverView};
use crate::world::WorldMap;
use eframe::egui;
use merna_build::rivers::{Dataset, Georef, RiverDeltas, RiverStats};
use std::collections::HashMap;

fn flat(n: u32) -> WorldMap {
    WorldMap::new_flat("t", "Test", n, n, 64, 0, 0)
}

#[test]
fn session_restores_first_apply_before_second() {
    let mut w = WorldMap::new_flat("t", "T", 8, 8, 64, 0, 0);
    let idx = |x: u32, z: u32| (z * 8 + x) as usize;
    // First Apply: carve cell 9 to 50, water 55, mat 2.
    let d1 = RiverDeltas {
        heights: vec![(9, 50.0)],
        water: vec![(9, 55.0)],
        mat: vec![(9, 2)],
        biome: vec![(9, 3)],
        stats: RiverStats::default(),
    };
    let mut session = AppliedSession {
        h: HashMap::new(),
        w: HashMap::new(),
        m: HashMap::new(),
        b: HashMap::new(),
    };
    session.apply(&mut w, &d1);
    assert_eq!(w.heights[idx(1, 1)], 50.0);
    assert_eq!(w.water[idx(1, 1)], 55.0);
    assert_eq!(w.mat[idx(1, 1)], 2);
    assert_eq!(w.biome[idx(1, 1)], 3);
    // Second Apply: different cells; the first Apply's cells revert.
    let d2 = RiverDeltas {
        heights: vec![(10, 40.0)],
        water: vec![(10, f32::NAN), (9, f32::NAN)],
        mat: vec![(10, 4)],
        biome: vec![],
        stats: RiverStats::default(),
    };
    session.apply(&mut w, &d2);
    assert_eq!(w.heights[idx(1, 1)], 64.0, "first-apply cell reverts");
    assert_eq!(w.water[idx(1, 1)], 64.0);
    assert_eq!(w.mat[idx(1, 1)], 0);
    assert_eq!(w.biome[idx(1, 1)], 0);
    assert_eq!(w.heights[idx(2, 1)], 40.0);
    assert_eq!(w.water[idx(2, 1)], 40.0, "NaN water dries at ground level");
    assert_eq!(w.mat[idx(2, 1)], 4);
    // Third Apply touching an untouched cell keeps its pre-Apply value saved.
    let d3 = RiverDeltas {
        heights: vec![(20, 30.0)],
        water: vec![],
        mat: vec![],
        biome: vec![],
        stats: RiverStats::default(),
    };
    session.apply(&mut w, &d3);
    assert_eq!(w.heights[idx(4, 2)], 30.0);
    assert_eq!(w.heights[idx(2, 1)], 64.0, "second-apply cell reverts");
}

#[test]
fn resolve_materials_and_biomes() {
    let w = flat(4);
    let view = RiverView::of(&w, &None);
    assert_eq!(resolve_material(&view, "Sand"), Some(3));
    assert_eq!(resolve_material(&view, "stone"), Some(2));
    assert_eq!(resolve_material(&view, "GRASS"), Some(0));
    assert_eq!(resolve_material(&view, ""), None);
    assert_eq!(resolve_material(&view, "unobtainium"), None);
    assert!(resolve_biome(&view, "plains").is_some());
    assert!(resolve_biome(&view, "nope").is_none());
}

#[test]
fn prefill_georef_reads_meta() {
    let dir = std::env::temp_dir().join(format!("merna_river_meta_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("meta.json"),
        r#"{"id":"x","width":10,"height":4,"block_m":120.0,"blockV_m":20.0,
            "datumBlock":5,"seaLevelBlock":10,"seaLevelM":100.0,
            "bounds":{"lon":[-123.5,-111.0],"lat":[34.0,37.0],"epsg":3857}}"#,
    )
    .unwrap();
    let g = prefill_georef(Some(&dir));
    assert_eq!(g.block_m, 120.0);
    assert_eq!(g.vert_m, 20.0);
    // datum_m = 100 - (10-5)*20 = 0; elev at Y=0 = 0 - 5*20 = -100.
    assert!((g.elev_y0 + 100.0).abs() < 1e-9);
    let (x, _) = to_web_mercator(-123.5, 0.0);
    assert!((g.xmin - x).abs() < 1e-6);
    let (_, y) = to_web_mercator(0.0, 37.0);
    assert!((g.ymax - y).abs() < 1e-6);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn sample_and_render_smoke() {
    let w = flat(50);
    let g = Georef {
        block_m: 30.0,
        ..Default::default()
    };
    let s = sample_region(&w, &g).unwrap();
    assert!(s.stride >= 1);
    assert_eq!(s.heights.len(), s.pw * s.ph);
    assert!(s.heights.iter().all(|&h| h == 64.0));
    let view = RiverView::of(&w, &None);
    let img = render_preview_image(&s, &s.heights, &s.water, &s.mat, &s.biome, &view.tints);
    assert_eq!(img.size, [s.pw, s.ph]);
    assert!(img.pixels.iter().any(|p| p.a() != 0));
}

#[test]
fn worker_preview_and_apply_round_trip_on_derived_channels() {
    // A tilted plane draining to one corner so D8 derivation finds a channel network.
    let mut w = flat(64);
    for z in 0..64u32 {
        for x in 0..64u32 {
            w.heights[(z * 64 + x) as usize] = 64.0 + (63 - x) as f32 * 0.3 + (63 - z) as f32 * 0.2;
        }
    }
    let ctx = egui::Context::default();
    let mut d = RiverDialog::new(&ctx, &None);
    d.cfg.set_dataset(Dataset::DemOnly);
    d.cfg.georef = Georef {
        crs: "EPSG:3857".into(),
        block_m: 30.0,
        vert_m: 20.0,
        elev_y0: 0.0,
        xmin: 0.0,
        ymax: 64.0 * 30.0,
    };
    d.cfg.settings.derive_threshold_km2 = 0.05;
    d.resolved = d.cfg.resolved_dataset();
    let view = RiverView::of(&w, &None);

    d.send_preview(&w, &view);
    let done =
        d.rx.recv_timeout(std::time::Duration::from_secs(60))
            .expect("preview result");
    match done {
        Done::Preview {
            image,
            stats,
            stride,
            ..
        } => {
            assert_eq!(stride, 1);
            assert_eq!(image.size, [64, 64]);
            assert!(stats.channels > 0, "no derived channels: {stats:?}");
            assert!(stats.streams > 0, "no derived streams: {stats:?}");
        }
        Done::Applied { .. } => panic!("preview job answered with an Apply"),
        Done::Failed { error, .. } => panic!("preview failed: {error}"),
    }

    // Apply runs on the worker at full resolution and returns non-empty deltas
    // that a session can stamp into the map (dry beds become ground water).
    d.send_apply(&w, &view);
    let done =
        d.rx.recv_timeout(std::time::Duration::from_secs(60))
            .expect("apply result");
    match done {
        Done::Applied { deltas, .. } => {
            assert!(!deltas.heights.is_empty());
            assert!(deltas.stats.channels > 0);
            let mut t = w.clone();
            let mut session = AppliedSession::new();
            session.apply(&mut t, &deltas);
            assert_ne!(t.heights, w.heights);
            assert!(t.water.iter().zip(&w.water).any(|(a, b)| a != b));
        }
        _ => panic!("apply job answered with a non-Apply result"),
    }
}
