//! Bit-exact checks for the WorldPainter mesa port.
//!
//! Expected values come from `MesaOracle.java`, a small Java program run against the installed
//! WorldPainter jars (`WPCore.jar` + `Utils.jar`) that calls `Terrain.MESA.getMaterial(...)` and
//! dumps its `LAYERS` table. Both use the WorldPainter world seed 0.

use merna_core::terrain::{
    mesa_offset, mesa_strata, profile, top_layer_depth, BLOCKS, B_TERRACOTTA, MAT_MESA,
};

fn name(b: u16) -> &'static str {
    BLOCKS[b as usize].0.strip_prefix("minecraft:").unwrap_or(BLOCKS[b as usize].0)
}

#[test]
fn mesa_layers_match_worldpainter_oracle() {
    // `java -cp ".;C:\Program Files\WorldPainter\lib\*" MesaOracle` -> LAYERS: ...
    let oracle = "\
terracotta terracotta terracotta terracotta yellow_terracotta yellow_terracotta red_sand red_sand \
terracotta red_sand red_sand terracotta terracotta terracotta terracotta terracotta terracotta \
red_terracotta red_terracotta yellow_terracotta yellow_terracotta terracotta white_terracotta \
white_terracotta red_sand red_sand terracotta terracotta terracotta terracotta terracotta \
terracotta brown_terracotta white_terracotta orange_terracotta orange_terracotta white_terracotta \
terracotta white_terracotta white_terracotta terracotta orange_terracotta orange_terracotta \
terracotta orange_terracotta orange_terracotta terracotta terracotta terracotta \
light_gray_terracotta light_gray_terracotta white_terracotta yellow_terracotta yellow_terracotta \
brown_terracotta red_sand red_sand orange_terracotta terracotta terracotta brown_terracotta \
brown_terracotta terracotta terracotta";
    let want: Vec<&str> = oracle.split_whitespace().collect();
    assert_eq!(want.len(), 64);
    let strata = mesa_strata();
    for (i, w) in want.iter().enumerate() {
        assert_eq!(name(strata.block(0.0, i as f32)), *w, "layer {i}");
    }
}

#[test]
fn mesa_columns_match_worldpainter_oracle() {
    // (x, z, height, expected material) from the same oracle.
    let cases = [
        (0, 0, 69, "terracotta"),
        (1, 0, 70, "terracotta"),
        (2, 0, 71, "brown_terracotta"),
        (3, 0, 71, "brown_terracotta"),
        (4, 0, 71, "brown_terracotta"),
        (122, 91, 43, "terracotta"),
        (247, 125, 52, "terracotta"),
    ];
    let strata = mesa_strata();
    for (x, z, h, want) in cases {
        let off = mesa_offset(x, z);
        let got = name(strata.block(off, h as f32));
        assert_eq!(got, want, "column ({x},{z}) h={h} offset={off}");
    }
    // Mesa profile: the top block is selected per column by the strata, not a fixed block.
    assert_eq!(profile(MAT_MESA), (B_TERRACOTTA, B_TERRACOTTA));
}

#[test]
fn top_layer_depth_is_worldpainter_shaped() {
    // Dimension.getTopLayerDepth = 3 + round((noise + 0.5) * 4): mostly 4..6, never outside 1..=7
    // for the noise range of FastPerlin.
    let mut hist = [0u32; 9];
    for z in 0..64 {
        for x in 0..64 {
            let d = top_layer_depth(x, z, 64);
            assert!((1..=7).contains(&d), "depth {d} at ({x},{z})");
            hist[d as usize] += 1;
        }
    }
    let total: u32 = hist.iter().sum();
    let four_to_six: u32 = hist[4] + hist[5] + hist[6];
    assert!(four_to_six * 100 / total >= 95, "hist {hist:?}");
    assert!(hist[5] > hist[4] && hist[5] > hist[6], "hist {hist:?}");
}
