use super::*;

#[test]
fn mercator_roundtrip() {
    let (x, y) = lonlat_to_webmercator(-114.5, 36.1);
    let (lon, lat) = webmercator_to_lonlat(x, y);
    assert!((lon + 114.5).abs() < 1e-9);
    assert!((lat - 36.1).abs() < 1e-9);
}

#[test]
fn utm_roundtrip() {
    for (lon, lat, zone) in [(-114.5, 36.1, 11u8), (12.5, 45.5, 33), (-70.0, -33.0, 19)] {
        let (x, y) = lonlat_to_utm(zone, lat < 0.0, lon, lat);
        let (lo, la) = utm_to_lonlat(zone, lat < 0.0, x, y);
        assert!((lo - lon).abs() < 1e-6, "{lon} {lo}");
        assert!((la - lat).abs() < 1e-6, "{lat} {la}");
    }
}

#[test]
fn wkb_linestring() {
    let mut b = vec![1u8];
    b.extend(2u32.to_le_bytes());
    b.extend(2u32.to_le_bytes());
    for (x, y) in [(0.0f64, 1.0f64), (2.0, 3.0)] {
        b.extend(x.to_le_bytes());
        b.extend(y.to_le_bytes());
    }
    let g = parse_geometry(&b).unwrap();
    assert_eq!(g.bbox(), Some([0.0, 1.0, 2.0, 3.0]));
}

#[test]
fn wkb_polygon_with_hole() {
    let mut b = vec![1u8];
    b.extend(3u32.to_le_bytes());
    b.extend(2u32.to_le_bytes());
    for ring in [
        vec![
            (0.0f64, 0.0f64),
            (10.0, 0.0),
            (10.0, 10.0),
            (0.0, 10.0),
            (0.0, 0.0),
        ],
        vec![(2.0, 2.0), (3.0, 2.0), (3.0, 3.0), (2.0, 2.0)],
    ] {
        b.extend((ring.len() as u32).to_le_bytes());
        for (x, y) in ring {
            b.extend(x.to_le_bytes());
            b.extend(y.to_le_bytes());
        }
    }
    let g = parse_geometry(&b).unwrap();
    assert_eq!(g.bbox(), Some([0.0, 0.0, 10.0, 10.0]));
    match &g.parts[0] {
        Part::Polygon(rings) => assert_eq!(rings.len(), 2),
        _ => panic!("not a polygon"),
    }
}

#[test]
fn gpkg_blob_header() {
    let mut b = b"GP\x00\x01".to_vec();
    b.extend(3857i32.to_le_bytes());
    b.push(1u8); // WKB little endian
    b.extend(1u32.to_le_bytes()); // Point
    b.extend(1.0f64.to_le_bytes());
    b.extend(2.0f64.to_le_bytes());
    let g = parse_geometry(&b).unwrap();
    assert_eq!(g.bbox(), Some([1.0, 2.0, 1.0, 2.0]));
}
