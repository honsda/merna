//! 16x16 pixel-art GUI icons.
//!
//! Every tool and brush icon is an explicit 16-row bitmap written out as ASCII art, drawn as 16x16
//! coloured squares so it stays crisp at any UI scale (no anti-aliased vector strokes). The palette
//! below is shared by all icons.
//!
//! * `.` / space: transparent
//! * `k` outline, `w` snow/white, `s`/`S` stone, `g`/`G` grass, `b`/`B` wood, `c`/`C` water,
//!   `y` gold, `r` red, `o` orange, `p` purple, `t` teal, `a` accent blue.

use eframe::egui::{self, Color32, Pos2, Rect, Vec2};

/// A 16x16 icon, one string per row.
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

/// Draw a bitmap centred in `rect`, 16x16 cells large.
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

/// Draw a two-tone mask bitmap: `#` is filled with `fg`, everything else is transparent.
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

/// Height / terrain tool: a snowy peak over a grassy base.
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

/// Water tool: a droplet and ripples.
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

/// Material tool: a paint brush.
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

/// Biome tool: a leafy world.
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

/// Tree tool: a round canopy over a trunk.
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

/// Structure tool: a small roofed building.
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

/// Brush mask: round.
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

/// Brush mask: square.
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

/// Brush mask: diamond.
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

// ---------------------------------------------------------------------------
// Layers panel icons
// ---------------------------------------------------------------------------

/// Layer visible: an open eye.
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

/// Layer hidden: a greyed-out eye with a red slash.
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

/// New layer: a green plus.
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

/// Duplicate layer: two overlapping sheets.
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

/// Merge down: an arrow dropping onto one layer.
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

/// Merge all: an arrow dropping through a stack of layers.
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

/// Make active / confirm: a green check mark.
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

/// Move layer up: an upward arrow.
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

/// Move layer down: a downward arrow.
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

/// Undo: a left arrow.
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

/// Redo: a right arrow.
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

/// Clear layer: a broom.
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

/// Delete layer: a trash can.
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
