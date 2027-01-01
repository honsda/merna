use super::*;
use crate::terrain::{B_OAK_LEAVES, B_OAK_LOG, MAT_GRASS, MAT_STONE};

fn test_band(width: u32, height: u32, mat: u8, h: i32, wat: i32) -> Band {
    let mut band = Band::new(width, height);
    band.rows = height;
    let n = (width * height) as usize;
    band.h = vec![(h + 64).clamp(0, 255) as u8; n];
    band.w = vec![(wat + 64).clamp(0, 255) as u8; n];
    band.m = vec![mat; n];
    band.b = vec![0; n];
    band.t = vec![0; n];
    band
}

fn flat_cols(h: i32, w: i32) -> ChunkColumns {
    let mut cols = ChunkColumns::default();
    cols.h = [h; 256];
    cols.w = [w; 256];
    cols.depth = [4; 256];
    cols
}

#[test]
fn fill_columns_schedules_a_fluid_tick_for_every_water_column() {
    // Left half: 3-block-deep water (ground Y 64, surface Y 67); right half: dry ground.
    let mut band = test_band(16, 16, MAT_GRASS, 64, 64);
    for z in 0..16usize {
        for x in 0..8usize {
            band.w[z * 16 + x] = (67 + 64) as u8;
        }
    }
    let meta = SceneMeta::parse(
        r#"{"id":"t","width":16,"height":16,"hoff":64,"biomes":[{"key":"plains","id":1}]}"#,
    )
    .unwrap();
    let biomes = BiomeTable::from_meta(&meta);
    let pal = Palette::builtin();
    let mut cols = ChunkColumns::default();
    fill_columns(&mut cols, 0, 0, &band, 64, &biomes, &pal);
    for z in 0..16usize {
        for x in 0..16usize {
            let ci = z * 16 + x;
            assert_eq!(cols.h[ci], 64);
            assert_eq!(cols.fluid_tick[ci], x < 8, "column ({x}, {z})");
            assert_eq!(cols.w[ci], if x < 8 { 67 } else { 64 });
        }
    }
}

fn active_patch(def: FeatureDef, patch: Vec<(u16, u32)>) -> ActiveFeature {
    let (density, spacing, offset, weight) =
        (def.density, def.spacing.max(1), def.offset, def.weight);
    ActiveFeature {
        def,
        density,
        spacing,
        offset,
        weight,
        salt: 7,
        reach: 0,
        patch,
        models: Vec::new(),
        tree_kind: TreeKind::Oak,
        trunk: 0,
        canopy: 0,
    }
}

fn active(def: FeatureDef, offset: i32, models: Vec<(usize, u32)>, reach: i32) -> ActiveFeature {
    let (density, spacing, weight) = (def.density, def.spacing.max(1), def.weight);
    ActiveFeature {
        def,
        density,
        spacing,
        offset,
        weight,
        salt: 7,
        reach,
        patch: Vec::new(),
        models,
        tree_kind: TreeKind::Oak,
        trunk: 0,
        canopy: 0,
    }
}

fn empty_deco() -> Deco {
    Deco {
        trees: Vec::new(),
        schematic_keys: Vec::new(),
        tree_presets: Vec::new(),
        structures: Vec::new(),
        placements: Vec::new(),
        radius: 0,
        feature_models: Vec::new(),
        biome_features: Vec::new(),
    }
}

#[test]
fn fill_trees_scatters_deterministically_over_grass() {
    let mut band = Band::new(16, 16);
    band.rows = 16;
    band.h = vec![128; 256]; // world Y 64 with hoff 64
    band.w = vec![64; 256]; // world Y 0 (dry)
    band.m = vec![0; 256]; // grass
    band.t = vec![0; 256]; // no painted trees
    let baseline = || {
        let mut cols = ChunkColumns::default();
        cols.h = [64; 256];
        cols.w = [0; 256];
        cols.depth = [4; 256];
        cols
    };
    let spec = tree::parse("oak:100").unwrap().unwrap();
    let deco = empty_deco();
    let mut cols = baseline();
    fill_trees(
        &mut cols,
        0,
        0,
        &band,
        64,
        1,
        Some(spec),
        TreeStyle::default(),
        &deco,
    );
    assert!(cols.deco.iter().any(|&b| b != 0));
    assert!(cols.deco_top > 64);

    // The same terrain and seed produce the same overlay.
    let mut again = baseline();
    fill_trees(
        &mut again,
        0,
        0,
        &band,
        64,
        1,
        Some(spec),
        TreeStyle::default(),
        &deco,
    );
    assert_eq!(cols.deco, again.deco);

    // A painted column plants even without a spec (and on any material).
    let mut painted = band;
    painted.t = vec![0; 256];
    painted.t[5 * 16 + 5] = TreeKind::Spruce.code();
    let mut cols = baseline();
    fill_trees(
        &mut cols,
        0,
        0,
        &painted,
        64,
        1,
        None,
        TreeStyle::default(),
        &deco,
    );
    assert!(cols.deco.iter().any(|&b| b == crate::terrain::B_SPRUCE_LOG));
    // Nothing is scattered away from the painted root: every block sits over its column.
    for tz in 0..16usize {
        for tx in 0..16usize {
            if (tx as i32 - 5).abs() > 2 || (tz as i32 - 5).abs() > 2 {
                let ci = tz * 16 + tx;
                let col = &cols.deco[ci * DECO_DY..(ci + 1) * DECO_DY];
                assert!(col.iter().all(|&b| b == 0), "stray tree at {tx},{tz}");
            }
        }
    }
}

#[test]
fn fill_structures_stamps_on_the_surface_with_offset() {
    use crate::palette::parse_block;
    use crate::schem::{Blueprint, SchemBlock};
    let mut band = Band::new(16, 16);
    band.rows = 16;
    band.h = vec![128; 256]; // world Y 64 with hoff 64
    band.w = vec![64; 256]; // world Y 0 (dry)
    band.m = vec![0; 256];
    band.t = vec![0; 256];
    let bp = Blueprint {
        name: "hut".into(),
        size: [3, 2, 3],
        palette: vec![parse_block("minecraft:oak_planks").unwrap()],
        blocks: vec![
            SchemBlock {
                x: 0,
                y: 0,
                z: 0,
                block: 0,
            },
            SchemBlock {
                x: 2,
                y: 1,
                z: 2,
                block: 0,
            },
        ],
    };
    let def = SchematicDef {
        key: "hut".into(),
        file: "schematics/hut.schem".into(),
        kind: "structure".into(),
    };
    let deco = Deco {
        trees: vec![None],
        schematic_keys: Vec::new(),
        tree_presets: Vec::new(),
        structures: vec![(def, DecoModel { bp, ids: vec![42] })],
        placements: vec![StructureDef {
            key: "hut".into(),
            x: 8,
            z: 8,
            offset: 1,
        }],
        radius: 2,
        feature_models: Vec::new(),
        biome_features: Vec::new(),
    };
    let baseline = || {
        let mut cols = ChunkColumns::default();
        cols.h = [64; 256];
        cols.w = [0; 256];
        cols.depth = [4; 256];
        cols
    };

    let mut cols = baseline();
    fill_structures(&mut cols, 0, 0, &band, 64, &deco);
    assert_eq!(cols.deco[(7 * 16 + 7) * DECO_DY + 1], 42);
    // Local (2, 1, 2) -> world (9, 67, 9): dy = 2.
    assert_eq!(cols.deco[(9 * 16 + 9) * DECO_DY + 2], 42);
    assert_eq!(cols.deco_top, 67);

    // A chunk that the model does not overlap is left untouched.
    let mut other = baseline();
    fill_structures(&mut other, 1, 0, &band, 64, &deco);
    assert!(other.deco.iter().all(|&b| b == 0));
}

#[test]
fn fill_features_patches_match_surfaces_and_repeat() {
    let mut band = test_band(16, 16, MAT_GRASS, 64, 0);
    for z in 0..16usize {
        for x in 8..16usize {
            band.m[z * 16 + x] = MAT_STONE;
        }
    }
    let mut def = FeatureDef {
        id: "flowers".into(),
        kind: FeatureKind::Patch,
        density: 100,
        spacing: 1,
        ..Default::default()
    };
    def.surfaces = vec!["grass".into()];
    let pal = Palette::builtin();
    let mut deco = empty_deco();
    deco.biome_features = vec![vec![active_patch(def, vec![(B_OAK_LOG, 1)])]];

    let mut cols = flat_cols(64, 0);
    fill_features(
        &mut cols,
        0,
        0,
        &band,
        64,
        1,
        TreeStyle::default(),
        &deco,
        &pal,
    );
    for z in 0..16usize {
        for x in 0..16usize {
            let ci = z * 16 + x;
            let got = cols.deco[ci * DECO_DY];
            if x < 8 {
                assert_eq!(
                    got, B_OAK_LOG,
                    "grass column {x},{z} should carry the patch"
                );
            } else {
                assert_eq!(got, 0, "stone column {x},{z} should stay bare");
            }
        }
    }

    // Same seed and terrain reproduce the same overlay.
    let mut again = flat_cols(64, 0);
    fill_features(
        &mut again,
        0,
        0,
        &band,
        64,
        1,
        TreeStyle::default(),
        &deco,
        &pal,
    );
    assert_eq!(cols.deco, again.deco);
    assert_eq!(cols.sub, again.sub);
}

#[test]
fn fill_features_water_rules_place_submerged_patches_in_the_sunk_layer() {
    let band = test_band(16, 16, MAT_GRASS, 64, 66);
    let pal = Palette::builtin();
    let build = |water: WaterRule| {
        let def = FeatureDef {
            id: "seagrass".into(),
            kind: FeatureKind::Patch,
            density: 100,
            spacing: 1,
            water,
            ..Default::default()
        };
        let mut deco = empty_deco();
        deco.biome_features = vec![vec![active_patch(def, vec![(B_OAK_LEAVES, 1)])]];
        deco
    };

    // Ground top 64 under water top 66: the patch lands at y = 65 (index 66 - 65 = 1).
    let mut sunk = flat_cols(64, 66);
    fill_features(
        &mut sunk,
        0,
        0,
        &band,
        64,
        1,
        TreeStyle::default(),
        &build(WaterRule::Submerged),
        &pal,
    );
    for ci in 0..256usize {
        assert_eq!(sunk.sub[ci * SUB_DY + 1], B_OAK_LEAVES);
        assert_eq!(sunk.deco[ci * DECO_DY], 0);
    }
    assert_eq!(sunk.sub_bottom, 65);

    let mut dry = flat_cols(64, 66);
    fill_features(
        &mut dry,
        0,
        0,
        &band,
        64,
        1,
        TreeStyle::default(),
        &build(WaterRule::Dry),
        &pal,
    );
    assert!(dry.sub.iter().all(|&b| b == 0));
    assert!(dry.deco.iter().all(|&b| b == 0));

    // `Any` accepts the wet column too.
    let mut any = flat_cols(64, 66);
    fill_features(
        &mut any,
        0,
        0,
        &band,
        64,
        1,
        TreeStyle::default(),
        &build(WaterRule::Any),
        &pal,
    );
    assert_eq!(any.sub[SUB_DY + 1], B_OAK_LEAVES);
}

#[test]
fn fill_features_models_spill_into_neighboring_chunks() {
    use crate::schem::{Blueprint, SchemBlock};
    let mut band = test_band(32, 16, MAT_GRASS, 64, 0);
    // Only column (15, 7) has ground top 65; y_min/y_max isolates it as the single root.
    band.h[7 * 32 + 15] = 65 + 64;
    let bp = Blueprint {
        name: "marker".into(),
        size: [3, 1, 3],
        palette: vec![parse_block("minecraft:oak_log").unwrap()],
        blocks: vec![SchemBlock {
            x: 2,
            y: 0,
            z: 1,
            block: 0,
        }],
    };
    let mut deco = empty_deco();
    deco.feature_models = vec![FeatureModel {
        model: DecoModel {
            bp,
            ids: vec![B_OAK_LOG],
        },
    }];
    let def = FeatureDef {
        id: "marker".into(),
        kind: FeatureKind::Model,
        density: 100,
        spacing: 1,
        y_min: Some(65),
        y_max: Some(65),
        ..Default::default()
    };
    deco.biome_features = vec![vec![active(def, 0, vec![(0, 1)], 2)]];
    let pal = Palette::builtin();

    // Chunk (0,0): the root is inside, but its only block lands at world x=16 (chunk 1).
    let mut c0 = flat_cols(64, 0);
    c0.h[7 * 16 + 15] = 65;
    fill_features(
        &mut c0,
        0,
        0,
        &band,
        64,
        1,
        TreeStyle::default(),
        &deco,
        &pal,
    );
    assert!(c0.deco.iter().all(|&b| b == 0));

    // Chunk (1,0): the same root (now in the margin) writes local (0, 7) at y=66.
    let mut c1 = flat_cols(64, 0);
    fill_features(
        &mut c1,
        1,
        0,
        &band,
        64,
        1,
        TreeStyle::default(),
        &deco,
        &pal,
    );
    assert_eq!(c1.deco[(7 * 16) * DECO_DY + 1], B_OAK_LOG);
}

#[test]
fn fill_features_sinks_models_with_negative_offset() {
    use crate::schem::{Blueprint, SchemBlock};
    let band = test_band(16, 16, MAT_GRASS, 65, 0);
    let bp = Blueprint {
        name: "boulder".into(),
        size: [1, 1, 1],
        palette: vec![parse_block("minecraft:stone").unwrap()],
        blocks: vec![SchemBlock {
            x: 0,
            y: 0,
            z: 0,
            block: 0,
        }],
    };
    let pal = Palette::builtin();
    let run = |offset: i32| {
        let mut deco = empty_deco();
        deco.feature_models = vec![FeatureModel {
            model: DecoModel {
                bp: bp.clone(),
                ids: vec![42],
            },
        }];
        let def = FeatureDef {
            id: "boulder".into(),
            kind: FeatureKind::Model,
            density: 100,
            spacing: 1,
            ..Default::default()
        };
        deco.biome_features = vec![vec![active(def, offset, vec![(0, 1)], 1)]];
        let mut cols = flat_cols(65, 0);
        fill_features(
            &mut cols,
            0,
            0,
            &band,
            64,
            1,
            TreeStyle::default(),
            &deco,
            &pal,
        );
        cols
    };

    // Offset -2: base = 65 + 1 - 2 = 64, one below the surface (sub index 1).
    let sunk = run(-2);
    for ci in 0..256usize {
        assert_eq!(sunk.sub[ci * SUB_DY + 1], 42);
        assert_eq!(sunk.deco[ci * DECO_DY], 0);
    }
    assert_eq!(sunk.sub_bottom, 64);

    // Offset 0 sits on the surface at y=66 (deco dy 0).
    let top = run(0);
    for ci in 0..256usize {
        assert_eq!(top.deco[ci * DECO_DY], 42);
    }
    assert!(top.sub.iter().all(|&b| b == 0));
}

#[test]
fn fill_features_scatters_trees_on_allowed_surfaces() {
    let band = test_band(16, 16, MAT_GRASS, 64, 0);
    let pal = Palette::builtin();
    let mut def = FeatureDef {
        id: "trees".into(),
        kind: FeatureKind::Tree,
        tree: "oak".into(),
        density: 100,
        spacing: 4,
        ..Default::default()
    };
    def.surfaces = vec!["grass".into()];
    let mut deco = empty_deco();
    deco.biome_features = vec![vec![active(def, 0, Vec::new(), tree::TREE_RADIUS)]];

    let mut cols = flat_cols(64, 0);
    fill_features(
        &mut cols,
        0,
        0,
        &band,
        64,
        1,
        TreeStyle::default(),
        &deco,
        &pal,
    );
    assert!(cols.deco.iter().any(|&b| b == B_OAK_LOG));
    assert!(cols.deco.iter().any(|&b| b == B_OAK_LEAVES));
    assert!(cols.deco_top > 64);

    // Stone band: the grass-only surface filter rejects every candidate.
    let stone = test_band(16, 16, MAT_STONE, 64, 0);
    let mut bare = flat_cols(64, 0);
    fill_features(
        &mut bare,
        0,
        0,
        &stone,
        64,
        1,
        TreeStyle::default(),
        &deco,
        &pal,
    );
    assert!(bare.deco.iter().all(|&b| b == 0));
}

#[test]
fn fill_features_applies_cluster_gate_and_slope_limit() {
    let pal = Palette::builtin();

    let band = test_band(16, 16, MAT_GRASS, 64, 0);
    let base = FeatureDef {
        id: "clump".into(),
        kind: FeatureKind::Patch,
        density: 100,
        spacing: 1,
        cluster_scale: 24,
        cluster_threshold: 100,
        ..Default::default()
    };
    let mut gated = empty_deco();
    gated.biome_features = vec![vec![active_patch(base.clone(), vec![(B_OAK_LEAVES, 1)])]];
    let mut cols = flat_cols(64, 0);
    fill_features(
        &mut cols,
        0,
        0,
        &band,
        64,
        1,
        TreeStyle::default(),
        &gated,
        &pal,
    );
    let n = cols.deco.iter().filter(|&&b| b != 0).count();
    assert!(n < 16, "cluster threshold 100 should rarely pass, got {n}");

    let mut cliff = test_band(16, 16, MAT_GRASS, 64, 0);
    for z in 0..16usize {
        for x in 8..16usize {
            cliff.h[z * 16 + x] = 70 + 64;
        }
    }
    let mut def = FeatureDef {
        id: "slope".into(),
        kind: FeatureKind::Patch,
        density: 100,
        spacing: 1,
        max_slope: 1,
        ..Default::default()
    };
    def.surfaces = vec!["grass".into()];
    let mut slope_deco = empty_deco();
    slope_deco.biome_features = vec![vec![active_patch(def, vec![(B_OAK_LEAVES, 1)])]];
    let mut cols = flat_cols(64, 0);
    for z in 0..16usize {
        for x in 8..16usize {
            cols.h[z * 16 + x] = 70;
        }
    }
    fill_features(
        &mut cols,
        0,
        0,
        &cliff,
        64,
        1,
        TreeStyle::default(),
        &slope_deco,
        &pal,
    );
    for z in 0..16usize {
        assert_eq!(
            cols.deco[(z * 16 + 7) * DECO_DY],
            0,
            "cliff edge should reject"
        );
        assert_eq!(
            cols.deco[(z * 16 + 8) * DECO_DY],
            0,
            "cliff edge should reject"
        );
    }
    assert_eq!(cols.deco[(3 * 16 + 3) * DECO_DY], B_OAK_LEAVES);
    assert_eq!(cols.deco[(3 * 16 + 12) * DECO_DY], B_OAK_LEAVES);
}
