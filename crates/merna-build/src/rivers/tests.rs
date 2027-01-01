use super::*;

fn test_ctx(w: usize, h: usize) -> GridCtx {
    GridCtx {
        crs: "EPSG:3857".into(),
        bounds: [0.0, 0.0, w as f64 * 10.0, h as f64 * 10.0],
        block_m: 10.0,
        vert_m: 10.0,
        elev_y0: 0.0,
        width: w,
        height: h,
    }
}

#[test]
fn presets_change_shape_but_keep_mapping_related_fields() {
    let mut s = RiverSettings {
        bed_material: "SAND".into(),
        ..Default::default()
    };
    Preset::Canyon.apply(&mut s);
    assert_eq!(s.bank_ramp, 4);
    assert_eq!(s.width_scale, 7.0);
    assert_eq!(s.bed_material, "SAND");
    Preset::Default.apply(&mut s);
    assert_eq!(s.bank_ramp, 12);
    assert_eq!(s.width_scale, 8.0);
    assert_eq!(s.stream_q_max, 30.0);
}

#[test]
fn dataset_profiles_fill_mapping_and_defaults() {
    let mut c = RiverConfig::for_dataset(Dataset::NhdPlusHr);
    assert_eq!(c.q_field, "QBMA");
    assert_eq!(c.q_unit, QUnit::Cfs);
    assert_eq!(c.order_field, "StreamOrde");
    assert_eq!(c.settings.min_order, 4);
    let f = combined_filter(&c).unwrap();
    assert!(f.contains("StreamOrde >= 4"));
    assert!(f.contains("46003"));
    // cfs → m³/s
    assert!((q_scale(&c) - CFS_TO_CMS).abs() < 1e-12);
    c.set_dataset(Dataset::OpenStreetMap);
    assert!(c.q_field.is_empty());
    assert!(c.stream_filter.contains("stream"));
    assert_eq!(c.q_unit, QUnit::Cms);
    let f = combined_filter(&c).unwrap();
    assert!(
        f.contains("canal"),
        "OSM default filter should exclude canals: {f}"
    );
    assert!(crate::expr::Expr::parse(&c.filter).is_ok());
    c.set_dataset(Dataset::MeritHydro);
    assert_eq!(c.q_unit, QUnit::UpstreamKm2);
    assert!((q_scale(&c) - DEFAULT_RUNOFF).abs() < 1e-12);
}

#[test]
fn detect_reads_geojson_properties() {
    let dir = std::env::temp_dir().join(format!("merna_river_detect_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let p = dir.join("streams.geojson");
    std::fs::write(
            &p,
            r#"{"type":"FeatureCollection","features":[{"type":"Feature","properties":{"DIS_AV_CMS":12,"ORD_STRA":5},"geometry":null}]}"#,
        )
        .unwrap();
    let mut c = RiverConfig::default();
    c.flow_path = p.to_string_lossy().into_owned();
    let (d, why) = detect_dataset(&c).unwrap();
    assert_eq!(d, Dataset::HydroSheds);
    assert!(why.contains("DIS_AV_CMS"));
    c.dataset = Dataset::Auto;
    c.flow_path.clear();
    assert_eq!(c.resolved_dataset().0, Dataset::DemOnly);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn derived_channels_follow_a_valley_and_streams_get_one_source() {
    // A trench running north→south with walls rising to both sides.
    let (w, h) = (21usize, 40usize);
    let ctx = test_ctx(w, h);
    let mut heights = vec![0f32; w * h];
    for r in 0..h {
        for c in 0..w {
            let d = (c as f32 - 10.0).abs();
            let fall = (h - r) as f32 * 0.5; // slopes toward the south (row h-1)
            heights[r * w + c] = d * d * 0.4 + fall;
        }
    }
    let mut s = RiverSettings::default();
    s.derive_threshold_km2 = 0.02;
    s.runoff = 2.0; // strong discharge so the lower reach becomes a river
    let chans = derive_channels(&ctx, &heights, &s);
    assert!(!chans.is_empty(), "no derived channels");
    let all: usize = chans.iter().map(|c| c.stations.len()).sum();
    assert!(all >= 8, "derived network too short: {all}");
    let streams: Vec<_> = chans.iter().filter(|c| c.stream).collect();
    assert!(!streams.is_empty(), "expected stream-class reaches");
    for ch in &streams {
        let sources = ch.stations.iter().filter(|s| s.source).count();
        assert_eq!(sources, 1, "a stream branch needs exactly one source");
        assert!(ch.stations[0].source);
    }
    for ch in chans.iter().filter(|c| !c.stream) {
        assert!(ch.stations.iter().all(|s| !s.source));
    }
}

#[test]
fn stamp_carves_a_two_block_floor_and_dry_bed_for_streams() {
    let (w, h) = (30usize, 20usize);
    let ctx = test_ctx(w, h);
    let heights = vec![20.0f32; w * h];
    // One river (width 30 m = 3 blocks at 10 m) and one stream, both running east.
    let stations = |stream: bool| -> Vec<Station> {
        (0..25)
            .map(|c| Station {
                x: 5.0 + c as f64 * 10.0,
                z: 100.0,
                wse_y: 19.0,
                bed_y: 18.0,
                width_blocks: 3.0,
                depth_blocks: 1.0,
                source: stream && c == 0,
            })
            .collect()
    };
    let river = Channel {
        name: None,
        stations: stations(false),
        bbox: [0.0, 90.0, 300.0, 110.0],
        q_m3s: 200.0,
        width_m: 30.0,
        depth_m: 2.0,
        priority: 0,
        material: None,
        biome: None,
        stream: false,
    };
    let stream = Channel {
        name: None,
        stations: stations(true),
        bbox: [0.0, 90.0, 300.0, 110.0],
        q_m3s: 10.0,
        width_m: 20.0,
        depth_m: 1.0,
        priority: 1,
        material: None,
        biome: None,
        stream: true,
    };
    let mut s = RiverSettings::default();
    s.bank_ramp = 0;
    let mut hs = heights.clone();
    let out = stamp_into(&ctx, &mut hs, &[river], &[], &s, &StampOpts::default());
    assert!(
        out.stats.river_cells >= 3,
        "river cells {}",
        out.stats.river_cells
    );
    assert!(out.stats.water_cells >= 3);
    let wet = out.water.iter().filter(|(_, y)| y.is_finite()).count();
    assert!(wet >= 3);
    assert_eq!(out.stats.stream_bed_cells, 0);

    let mut hs2 = heights.clone();
    let out2 = stamp_into(&ctx, &mut hs2, &[stream], &[], &s, &StampOpts::default());
    assert!(
        out2.stats.stream_bed_cells >= 10,
        "dry bed cells {}",
        out2.stats.stream_bed_cells
    );
    assert_eq!(out2.stats.source_cells, 1, "stream needs one source cell");
    let dry = out2.water.iter().filter(|(_, y)| y.is_nan()).count();
    assert_eq!(dry, out2.stats.stream_bed_cells);
    // Stream bed is carved at least one block below the old ground; the dry
    // bank shelf beside it is cut flush with the water surface (19).
    for &(i, y) in &out2.heights {
        assert!(y <= 19.0 + 1e-4, "cell {i} heights {y}");
    }
    assert!(
        out2.heights.iter().filter(|&&(_, y)| y <= 18.5).count() >= out2.stats.stream_bed_cells,
        "stream bed cells should reach the one-block-deep bed"
    );
}
