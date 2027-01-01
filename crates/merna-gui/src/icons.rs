use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

pub type Bitmap = &'static [&'static str; 16];

fn palette(c: u8) -> Option<Color32> {
    let rgb = match c {
        b'k' => (26, 28, 33),
        b'w' => (232, 238, 244),
        b's' => (148, 156, 164),
        b'S' => (92, 100, 110),
        b'g' => (104, 176, 72),
        b'G' => (62, 120, 48),
        b'b' => (128, 88, 50),
        b'B' => (78, 52, 30),
        b'c' => (76, 156, 224),
        b'C' => (44, 96, 164),
        b'y' => (232, 196, 84),
        b'r' => (208, 88, 74),
        b'o' => (224, 150, 70),
        b'p' => (150, 110, 200),
        b't' => (86, 180, 168),
        b'a' => (122, 170, 245),
        _ => return None,
    };
    Some(Color32::from_rgb(rgb.0, rgb.1, rgb.2))
}

pub fn draw(p: &egui::Painter, rect: Rect, rows: Bitmap) {
    let cell = (rect.width().min(rect.height()) / 16.0).max(0.25);
    let ox = rect.center().x - 8.0 * cell;
    let oy = rect.center().y - 8.0 * cell;
    for (y, row) in rows.iter().enumerate() {
        for (x, &c) in row.as_bytes().iter().enumerate().take(16) {
            if let Some(col) = palette(c) {
                p.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(ox + x as f32 * cell, oy + y as f32 * cell),
                        Vec2::splat(cell),
                    ),
                    0.0,
                    col,
                );
            }
        }
    }
}

pub fn draw_mask(p: &egui::Painter, rect: Rect, rows: Bitmap, fg: Color32) {
    let cell = (rect.width().min(rect.height()) / 16.0).max(0.25);
    let ox = rect.center().x - 8.0 * cell;
    let oy = rect.center().y - 8.0 * cell;
    for (y, row) in rows.iter().enumerate() {
        for (x, &c) in row.as_bytes().iter().enumerate().take(16) {
            if c == b'#' {
                p.rect_filled(
                    Rect::from_min_size(
                        Pos2::new(ox + x as f32 * cell, oy + y as f32 * cell),
                        Vec2::splat(cell),
                    ),
                    0.0,
                    fg,
                );
            }
        }
    }
}

pub static HEIGHT: [&str; 16] = [
    "                ",
    "                ",
    "       kk       ",
    "      kwwk      ",
    "     kwwwwk     ",
    "    kwwsswwk    ",
    "    kwsssssk    ",
    "   kssssssssk   ",
    "  kgssssssssgk  ",
    " kggssssssssggk ",
    "kggggssssssggggk",
    "kGGggggggggggGGk",
    " GGggggggggggGG ",
    "  GGGGGGGGGGGG  ",
    "                ",
    "                ",
];

pub static WATER: [&str; 16] = [
    "                ",
    "                ",
    "       kk       ",
    "      kcck      ",
    "     kcccck     ",
    "    kcccccck    ",
    "   kccwccccck   ",
    "   kccwccccck   ",
    "  kcccwcccccck  ",
    "  kcccccccccck  ",
    "   kcccccccck   ",
    "    kkkkkkkk    ",
    "  kCck  kCck    ",
    " kCCCCkkCCCCk   ",
    "  kkkk  kkkk    ",
    "                ",
];

pub static MATERIAL: [&str; 16] = [
    "                ",
    "           kk   ",
    "          kbbk  ",
    "         kbbbk  ",
    "        kbbbk   ",
    "       kbbbk    ",
    "      kbbbk     ",
    "     kbbbk      ",
    "    kbbbk       ",
    "   kbbbk        ",
    "  kbbbk         ",
    " ksssk          ",
    " kssk           ",
    "  kk            ",
    "                ",
    "                ",
];

pub static BIOME: [&str; 16] = [
    "     kkkkkk     ",
    "   kkcccccckk   ",
    "  kccggggggcck  ",
    " kcggggggggggck ",
    " kcgggGGGGgggck ",
    "kcggGGGGGGGGggck",
    "kcggGGGGGGGGggck",
    "kcgggGGGGGGgggck",
    "kccgggGGGGgggcck",
    " kccgggggggggck ",
    " kcccgggggggcck ",
    "  kcccccccccck  ",
    "   kkcccccckk   ",
    "     kkkkkk     ",
    "                ",
    "                ",
];

pub static TREE: [&str; 16] = [
    "                ",
    "       kk       ",
    "      kggk      ",
    "     kggggk     ",
    "    kggggggk    ",
    "   kggggggggk   ",
    "  kggggggggggk  ",
    "   kkkgggkkkk   ",
    "      kbbk      ",
    "      kbbk      ",
    "      kbbk      ",
    "      kbbk      ",
    "     kkbbkk     ",
    "    kGGGGGGk    ",
    "                ",
    "                ",
];

pub static STRUCTURE: [&str; 16] = [
    "                ",
    "       kk       ",
    "      kwwk      ",
    "     kwwwwk     ",
    "    kwwwwwwk    ",
    "   kwwwwwwwwk   ",
    "  kwwwwwwwwwwk  ",
    "  kkkkkkkkkkkk  ",
    "  kssssssssssk  ",
    "  ksss kk sssk  ",
    "  ksss kk sssk  ",
    "  ksss kk sssk  ",
    "  kssssssssssk  ",
    "  kkkkkkkkkkkk  ",
    "                ",
    "                ",
];

pub static ROUND: [&str; 16] = [
    "                ",
    "                ",
    "     ######     ",
    "   ##########   ",
    "  ############  ",
    "  ############  ",
    " ############## ",
    " ############## ",
    " ############## ",
    " ############## ",
    "  ############  ",
    "  ############  ",
    "   ##########   ",
    "     ######     ",
    "                ",
    "                ",
];

pub static SQUARE: [&str; 16] = [
    "                ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "  ############  ",
    "                ",
    "                ",
];

pub static DIAMOND: [&str; 16] = [
    "                ",
    "       ##       ",
    "      ####      ",
    "     ######     ",
    "    ########    ",
    "   ##########   ",
    "  ############  ",
    " ############## ",
    " ############## ",
    "  ############  ",
    "   ##########   ",
    "    ########    ",
    "     ######     ",
    "      ####      ",
    "       ##       ",
    "                ",
];

pub static EYE: [&str; 16] = [
    "                ",
    "                ",
    "     kkkkkk     ",
    "   kkwwwwwwkk   ",
    "  kwwwwwwwwwwk  ",
    " kwwwkkkkkkwwwk ",
    " kwwkaaaaaakwwk ",
    "kwwkaawwwaaakwwk",
    "kwwkaawwwaaakwwk",
    " kwwkaaaaaakwwk ",
    " kwwwkkkkkkwwwk ",
    "  kwwwwwwwwwwk  ",
    "   kkwwwwwwkk   ",
    "     kkkkkk     ",
    "                ",
    "                ",
];

pub static EYE_OFF: [&str; 16] = [
    "                ",
    "              r ",
    "     kkkkkk  r  ",
    "   kksssssskr   ",
    "  kssssssssrsk  ",
    " kssskkkkkrsssk ",
    " ksskSSSSrSkssk ",
    "ksskSSSSrSSSkssk",
    "ksskSSSrSSSSkssk",
    " ksskSrSSSSkssk ",
    " ksssrkkkkksssk ",
    "  ksrssssssssk  ",
    "   rksssssskk   ",
    "  r  kkkkkk     ",
    " r              ",
    "                ",
];

pub static LAYER_ADD: [&str; 16] = [
    "                ",
    "                ",
    "      kkkk      ",
    "      kggk      ",
    "      kggk      ",
    "      kggk      ",
    "  kkkkkggkkkkk  ",
    "  kggggggggggk  ",
    "  kggggggggggk  ",
    "  kkkkkggkkkkk  ",
    "      kggk      ",
    "      kggk      ",
    "      kggk      ",
    "      kkkk      ",
    "                ",
    "                ",
];

pub static DUPLICATE: [&str; 16] = [
    "                ",
    "  kkkkkkkk      ",
    "  kaaaaaak      ",
    "  kaaaaaak      ",
    "  kaaaaaak      ",
    "  kaaaaaak      ",
    "  kaaakkkkkkkk  ",
    "  kaaakwwwwwwk  ",
    "  kkkkkwwwwwwk  ",
    "      kwwwwwwk  ",
    "      kwwwwwwk  ",
    "      kwwwwwwk  ",
    "      kwwwwwwk  ",
    "      kkkkkkkk  ",
    "                ",
    "                ",
];

pub static MERGE_DOWN: [&str; 16] = [
    "                ",
    "       yy       ",
    "       yy       ",
    "       yy       ",
    "       yy       ",
    "       yy       ",
    "    kyyyyyyk    ",
    "     kyyyyk     ",
    "      kyyk      ",
    "       kk       ",
    "                ",
    "  kkkkkkkkkkkk  ",
    "  kwwwwwwwwwwk  ",
    "  kkkkkkkkkkkk  ",
    "                ",
    "                ",
];

pub static MERGE_ALL: [&str; 16] = [
    "                ",
    "       kk       ",
    "       yy       ",
    "       yy       ",
    "    kyyyyyyk    ",
    "     kyyyyk     ",
    "      kyyk      ",
    "       kk       ",
    "  kkkkkkkkkkkk  ",
    "  kwwwwwwwwwwk  ",
    "  kkkkkkkkkkkk  ",
    "  kkkkkkkkkkkk  ",
    "  kwwwwwwwwwwk  ",
    "  kkkkkkkkkkkk  ",
    "                ",
    "                ",
];

pub static CHECK: [&str; 16] = [
    "                ",
    "                ",
    "             kk ",
    "            kggk",
    "           kggk ",
    "          kggk  ",
    "  kk     kggk   ",
    " kgk    kggk    ",
    " kggk  kggk     ",
    "  kggkkggk      ",
    "   kggggk       ",
    "    kggk        ",
    "     kk         ",
    "                ",
    "                ",
    "                ",
];

pub static ARROW_UP: [&str; 16] = [
    "                ",
    "       ww       ",
    "      wwww      ",
    "     wwwwww     ",
    "    wwwwwwww    ",
    "   wwwwwwwwww   ",
    "  wwwwwwwwwwww  ",
    "      wwww      ",
    "      wwww      ",
    "      wwww      ",
    "      wwww      ",
    "      wwww      ",
    "      wwww      ",
    "                ",
    "                ",
    "                ",
];

pub static ARROW_DOWN: [&str; 16] = [
    "                ",
    "                ",
    "                ",
    "      wwww      ",
    "      wwww      ",
    "      wwww      ",
    "      wwww      ",
    "      wwww      ",
    "      wwww      ",
    "  wwwwwwwwwwww  ",
    "   wwwwwwwwww   ",
    "    wwwwwwww    ",
    "     wwwwww     ",
    "      wwww      ",
    "       ww       ",
    "                ",
];

pub static LEFT_ARROW: [&str; 16] = [
    "                ",
    "                ",
    "      w         ",
    "     ww         ",
    "    www         ",
    "   wwww         ",
    "  wwwww         ",
    " wwwwwwwwwwwwww ",
    " wwwwwwwwwwwwww ",
    "  wwwww         ",
    "   wwww         ",
    "    www         ",
    "     ww         ",
    "      w         ",
    "                ",
    "                ",
];

pub static RIGHT_ARROW: [&str; 16] = [
    "                ",
    "                ",
    "         w      ",
    "         ww     ",
    "         www    ",
    "         wwww   ",
    "         wwwww  ",
    " wwwwwwwwwwwwww ",
    " wwwwwwwwwwwwww ",
    "         wwwww  ",
    "         wwww   ",
    "         www    ",
    "         ww     ",
    "         w      ",
    "                ",
    "                ",
];

pub static BROOM: [&str; 16] = [
    "                ",
    "           bb   ",
    "          bb    ",
    "         bb     ",
    "        bb      ",
    "       bb       ",
    "      bb        ",
    "   kkkkkkkk     ",
    "  kyyyyyyyyk    ",
    "  kyykyykyyk    ",
    "  kyykyykyyk    ",
    "  kyykyykyyk    ",
    "  kkkkkkkkkk    ",
    "                ",
    "                ",
    "                ",
];

pub static TRASH: [&str; 16] = [
    "                ",
    "      kkkk      ",
    "      kssk      ",
    "  kkkkkkkkkkkk  ",
    "  kssssssssssk  ",
    "   kssksskssk   ",
    "   kssksskssk   ",
    "   kssksskssk   ",
    "   kssksskssk   ",
    "   kssksskssk   ",
    "   kssksskssk   ",
    "    kssssssk    ",
    "     kkkkkk     ",
    "                ",
    "                ",
    "                ",
];

#[cfg(test)]
mod tests {
    use super::*;

    fn tools() -> Vec<Bitmap> {
        vec![
            &HEIGHT,
            &WATER,
            &MATERIAL,
            &BIOME,
            &TREE,
            &STRUCTURE,
            &ROUND,
            &SQUARE,
            &DIAMOND,
            &EYE,
            &EYE_OFF,
            &LAYER_ADD,
            &DUPLICATE,
            &MERGE_DOWN,
            &MERGE_ALL,
            &CHECK,
            &ARROW_UP,
            &ARROW_DOWN,
            &LEFT_ARROW,
            &RIGHT_ARROW,
            &BROOM,
            &TRASH,
        ]
    }

    #[test]
    fn every_icon_is_a_16x16_bitmap() {
        for bmp in tools() {
            assert_eq!(bmp.len(), 16);
            for (y, row) in bmp.iter().enumerate() {
                assert_eq!(row.len(), 16, "row {y} of {row:?} is not 16 characters");
                for c in row.bytes() {
                    assert!(
                        c == b' ' || c == b'#' || palette(c).is_some(),
                        "unknown palette character {:?} in {row:?}",
                        c as char
                    );
                }
            }
        }
    }

    #[test]
    fn tool_icons_use_their_own_outline() {
        // Tool icons keep a transparent bottom row so they sit inside the 30 px button.
        for bmp in [&HEIGHT, &WATER, &MATERIAL, &BIOME, &TREE, &STRUCTURE] {
            assert!(
                bmp[15].trim().is_empty(),
                "bottom row should be empty: {:?}",
                bmp[15]
            );
        }
    }
}
