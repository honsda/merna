use super::*;

#[test]
fn lzw_clear_char_eoi() {
    let codes = [256u16, 'A' as u16, 257];
    let mut bits = Vec::new();
    for code in codes {
        for i in (0..9).rev() {
            bits.push(((code >> i) & 1) as u8);
        }
    }
    let mut packed = Vec::new();
    for chunk in bits.chunks(8) {
        let mut b = 0u8;
        for (i, bit) in chunk.iter().enumerate() {
            b |= bit << (7 - i);
        }
        packed.push(b);
    }
    assert_eq!(lzw_decode(&packed, 1).unwrap(), b"A");
}

#[test]
fn packbits_literal_and_repeat() {
    let input = [0x02u8, 1, 2, 3, 0xFF, 9, 0x80];
    assert_eq!(packbits_decode(&input).unwrap(), vec![1, 2, 3, 9, 9]);
}

#[test]
fn transform_roundtrip() {
    let tr = GeoTransform {
        x0: -100.0,
        sx: 10.0,
        y0: 50.0,
        sy: -10.0,
    };
    assert_eq!(tr.x(0.0), -100.0);
    assert_eq!(tr.y(0.0), 50.0);
    assert!((tr.col(tr.x(3.5)) - 3.5).abs() < 1e-12);
    assert!((tr.row(tr.y(2.25)) - 2.25).abs() < 1e-12);
}
