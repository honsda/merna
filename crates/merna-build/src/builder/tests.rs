use super::*;

#[test]
fn value_noise_matches_reference() {
    // Expected values of the two-octave value field at these block indices.
    let s = 66876;
    for (x, z, want) in [
        (0.5, 0.5, 1.0),
        (10.5, 20.5, 1.0),
        (100.5, 3.5, 0.699_755_4),
        (5000.5, 1700.5, 0.123_678_32),
    ] {
        assert!((value_noise(x, z, s) - want).abs() < 1e-6, "{x},{z}");
    }
}

#[test]
fn shore_ring_grows_one_cell() {
    let w = 9;
    let h = 9;
    let mut sea = vec![0u8; w * h];
    sea[4 * w + 4] = 1;
    let ring = shore_ring(&sea, w, h);
    assert_eq!(ring[4 * w + 4], 1);
    assert_eq!(ring[4 * w + 3], 1); // one step west
    assert_eq!(ring[4 * w], 0); // four steps west
    assert_eq!(ring[0], 0);
}

#[test]
fn shelf_grades_away_from_land() {
    let w = 9;
    let h = 3;
    let mut sea = vec![1u8; w * h];
    for r in 0..h {
        sea[r * w] = 0;
    }
    let mut y = vec![0f32; w * h];
    sea_shelf(&mut y, &sea, w, h, 10.0, 24);
    assert!((y[1] - 9.0).abs() < 1e-6);
    assert!((y[2] - 9.0).abs() < 1e-6);
    assert!(y[4] < y[2]);
    assert!((y[8] - 6.0).abs() < 1e-6);
}

#[test]
fn bank_ramp_grades_smoothly_to_the_dem() {
    // A 30-block canyon wall above a river at Y 10 with a 12-cell, 1 block/cell ramp.
    let (t, w, ramp, slope) = (40.0f32, 10.0f32, 12.0f32, 1.0f32);
    assert_eq!(ramp_grade(t, w, 0.0, ramp, slope), 10.0);
    assert_eq!(
        ramp_grade(t, w, ramp, ramp, slope),
        t,
        "meets the DEM at d = ramp"
    );
    assert_eq!(ramp_grade(t, w, ramp + 5.0, ramp, slope), t);
    // The base rises linearly, the wall's excess is spread over the whole ramp with
    // the smoothstep s(u) = u^2 (3 - 2u).
    assert!((ramp_grade(t, w, 1.0, ramp, slope) - (11.0 + 18.0 * 0.019_676)).abs() < 1e-3);
    assert!((ramp_grade(t, w, 4.0, ramp, slope) - (14.0 + 18.0 * 0.259_259)).abs() < 1e-3);
    let mid = ramp_grade(t, w, ramp * 0.5, ramp, slope);
    assert!(
        (mid - (10.0 + 6.0 + (t - 22.0) * 0.5)).abs() < 1e-4,
        "{mid}"
    );
    // Steepest point of the smoothstep is the middle of the excess spread:
    // slope + 1.5 * excess / ramp blocks per cell.
    let steepest = slope + 1.5 * (t - (w + slope * ramp)) / ramp;
    let mut prev = ramp_grade(t, w, 0.0, ramp, slope);
    for k in 1..=24 {
        let cur = ramp_grade(t, w, k as f32 * 0.5, ramp, slope);
        assert!(cur >= prev - 1e-5, "ramp must never go downhill");
        assert!(
            cur - prev <= 0.5 * steepest + 1e-4,
            "ramp is steeper than its bound"
        );
        prev = cur;
    }
    // A lower bank (no excess) rises linearly until it meets the natural ground, and
    // ground already below the ramp line is never raised.
    assert_eq!(ramp_grade(15.0, w, 2.0, ramp, slope), 12.0);
    assert_eq!(ramp_grade(15.0, w, 5.0, ramp, slope), 15.0);
    assert_eq!(ramp_grade(12.0, w, 6.0, ramp, slope), 12.0);
}

#[test]
fn relief_window() {
    let w = 5;
    let h = 5;
    let mut surf = vec![0f32; w * h];
    surf[0] = 10.0;
    let r = relief7(&surf, w, h);
    assert!((r[0] - 10.0).abs() < 1e-6);
    assert!((r[3] - 10.0).abs() < 1e-6);
    assert!((r[4] - 0.0).abs() < 1e-6);
}

#[test]
fn nearest_fill_uses_flags() {
    let w = 3;
    let mut y = vec![f32::NAN; 6];
    y[0] = 5.0;
    let mut want = vec![0u8; 6];
    want[1] = 1;
    want[2] = 2;
    fill_nearest(&mut y, &want, w, 2);
    assert_eq!(y[1], 5.0);
    assert!(y[2].is_nan());
}
