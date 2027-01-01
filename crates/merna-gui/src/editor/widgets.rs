use super::*;

pub fn ensure_ground_blocks(blocks: &mut Vec<GroundBlock>, mats: &[(String, String)]) {
    for (key, _) in mats {
        if !blocks.iter().any(|b| b.name.eq_ignore_ascii_case(key)) {
            blocks.push(GroundBlock {
                name: key.clone(),
                weight: 0,
            });
        }
    }
}

pub fn pattern_cell(
    ui: &mut egui::Ui,
    selected: bool,
    tip: &str,
    draw: impl FnOnce(&egui::Painter, egui::Rect, Color32),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(32.0, 32.0), egui::Sense::click());
    let bg = if selected {
        Color32::from_rgb(54, 84, 138)
    } else if resp.hovered() {
        Color32::from_rgb(48, 53, 62)
    } else {
        Color32::from_rgb(30, 33, 39)
    };
    let p = ui.painter();
    p.rect_filled(rect, 0.0, bg);
    p.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(
            1.0_f32,
            if selected {
                ACCENT
            } else {
                Color32::from_rgb(58, 63, 72)
            },
        ),
        egui::StrokeKind::Inside,
    );
    draw(p, rect.shrink(5.0), Color32::from_rgb(196, 202, 214));
    resp.on_hover_text(tip)
}

pub fn swatch_grid(
    ui: &mut egui::Ui,
    items: &[(usize, String, [f32; 3])],
    selected: &mut usize,
    cols: usize,
) {
    egui::Grid::new(egui::Id::new(("swatch", items.len())))
        .min_col_width(22.0)
        .spacing([3.0, 3.0])
        .show(ui, |ui| {
            for (i, item) in items.iter().enumerate() {
                let (idx, name, rgb) = item;
                if swatch(ui, *selected == *idx, *rgb, 22.0)
                    .on_hover_text(name)
                    .clicked()
                {
                    *selected = *idx;
                }
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
}

pub fn swatch_grid_codes(
    ui: &mut egui::Ui,
    items: &[(u8, String, [f32; 3])],
    selected: &mut u8,
    cols: usize,
) {
    egui::Grid::new(egui::Id::new(("codes", items.len())))
        .min_col_width(22.0)
        .spacing([3.0, 3.0])
        .show(ui, |ui| {
            for (i, item) in items.iter().enumerate() {
                let (code, name, rgb) = item;
                if swatch(ui, *selected == *code, *rgb, 22.0)
                    .on_hover_text(name)
                    .clicked()
                {
                    *selected = *code;
                }
                if (i + 1) % cols == 0 {
                    ui.end_row();
                }
            }
        });
}

pub fn swatch(ui: &mut egui::Ui, selected: bool, rgb: [f32; 3], size: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(egui::vec2(size, size), egui::Sense::click());
    let col = Color32::from_rgb(
        (rgb[0] * 255.0) as u8,
        (rgb[1] * 255.0) as u8,
        (rgb[2] * 255.0) as u8,
    );
    let p = ui.painter();
    p.rect_filled(rect, 0.0, col);
    p.rect_stroke(
        rect,
        0.0,
        egui::Stroke::new(
            if selected { 2.0_f32 } else { 1.0_f32 },
            if selected {
                ACCENT
            } else {
                Color32::from_rgb(60, 65, 74)
            },
        ),
        egui::StrokeKind::Inside,
    );
    resp
}
