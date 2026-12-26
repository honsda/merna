//! 16 x 16 custom block texture editor.
//!
//! The editor paints RGBA pixels into a texture that is stored in the scene as
//! `textures/<name>.png` plus a `meta.textures` entry (`custom:<name>` in feature patches).
//! It lives in its own floating window opened from the biome editor.

use crate::editor::Editor;
use crate::world::{average_color, TextureEntry, TEXTURE_SIZE};
use eframe::egui::{self, Color32, Pos2, Rect, RichText, Sense, Vec2};
use std::time::Duration;

/// Painting tool in the pixel editor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PixelTool {
    Pencil,
    Eraser,
    Fill,
    Picker,
}

/// Saved palette shown under the canvas.
const PALETTE: [[u8; 3]; 24] = [
    [255, 255, 255],
    [190, 190, 190],
    [120, 120, 120],
    [60, 60, 60],
    [0, 0, 0],
    [96, 160, 64],
    [60, 120, 48],
    [32, 80, 40],
    [134, 96, 67],
    [96, 64, 40],
    [160, 128, 96],
    [230, 220, 160],
    [200, 170, 110],
    [150, 150, 150],
    [110, 130, 170],
    [70, 90, 140],
    [60, 150, 220],
    [40, 100, 180],
    [220, 90, 70],
    [180, 50, 50],
    [240, 180, 60],
    [230, 140, 40],
    [160, 80, 180],
    [240, 140, 170],
];

/// Pixel-editor state owned by the editor.
pub struct PixelEditor {
    pub open: bool,
    /// Index into `world.textures` being edited; `None` means an unsaved new texture.
    pub editing: Option<usize>,
    pub name: String,
    pub base: String,
    pub color: [u8; 3],
    pub tool: PixelTool,
    /// `16 * 16 * 4` RGBA bytes.
    pub pixels: Vec<u8>,
    message: Option<(String, bool)>,
    undo: Vec<Vec<u8>>,
    /// Last painted cell of the current stroke (for continuous drag painting).
    last_cell: Option<(i32, i32)>,
    texture: Option<egui::TextureHandle>,
    texture_dirty: bool,
}

impl Default for PixelEditor {
    fn default() -> Self {
        PixelEditor {
            open: false,
            editing: None,
            name: String::new(),
            base: "minecraft:stone".into(),
            color: [120, 150, 90],
            tool: PixelTool::Pencil,
            pixels: Vec::new(),
            message: None,
            undo: Vec::new(),
            last_cell: None,
            texture: None,
            texture_dirty: true,
        }
    }
}

/// Start a new blank texture in the pixel editor.
pub fn open_new(ed: &mut Editor) {
    let name = next_name(&ed.world.textures);
    let pe = &mut ed.pixel;
    pe.open = true;
    pe.editing = None;
    pe.name = name;
    pe.base = "minecraft:stone".into();
    pe.color = [120, 150, 90];
    pe.tool = PixelTool::Pencil;
    pe.pixels = vec![0u8; TEXTURE_SIZE * TEXTURE_SIZE * 4];
    pe.message = None;
    pe.undo.clear();
    pe.last_cell = None;
    pe.texture_dirty = true;
}

/// Load an existing custom texture into the pixel editor.
pub fn open_existing(ed: &mut Editor, idx: usize) {
    let Some(entry) = ed.world.textures.get(idx) else {
        return;
    };
    let pe = &mut ed.pixel;
    pe.open = true;
    pe.editing = Some(idx);
    pe.name = entry.def.name.clone();
    pe.base = if entry.def.base.trim().is_empty() {
        "minecraft:stone".into()
    } else {
        entry.def.base.clone()
    };
    pe.color = entry.def.color;
    pe.pixels = entry.pixels.clone();
    if pe.pixels.len() != TEXTURE_SIZE * TEXTURE_SIZE * 4 {
        pe.pixels = vec![0u8; TEXTURE_SIZE * TEXTURE_SIZE * 4];
    }
    pe.tool = PixelTool::Pencil;
    pe.message = None;
    pe.undo.clear();
    pe.last_cell = None;
    pe.texture_dirty = true;
}

/// Pick a fresh `block_N` name not used by any existing texture.
fn next_name(textures: &[TextureEntry]) -> String {
    for n in 1..10_000u32 {
        let candidate = format!("block_{n}");
        if !textures.iter().any(|t| t.def.name == candidate) {
            return candidate;
        }
    }
    "block".into()
}

/// Normalise a texture name to a safe file/location slug. Returns `None` when empty.
fn slug_name(raw: &str) -> Option<String> {
    let mut s: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    while s.starts_with('_') {
        s.remove(0);
    }
    while s.ends_with('_') {
        s.pop();
    }
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// Save the pixel editor's current texture into the scene. Returns false with a message on
/// validation errors.
fn save(ed: &mut Editor) -> bool {
    let Some(name) = slug_name(&ed.pixel.name) else {
        ed.pixel.message = Some(("Give the block a name first.".into(), true));
        return false;
    };
    if ed.pixel.pixels.len() != TEXTURE_SIZE * TEXTURE_SIZE * 4 {
        ed.pixel.pixels = vec![0u8; TEXTURE_SIZE * TEXTURE_SIZE * 4];
    }
    let editing = ed.pixel.editing;
    if let Some(other) = ed
        .world
        .textures
        .iter()
        .enumerate()
        .find(|(i, t)| Some(*i) != editing && t.def.name.eq_ignore_ascii_case(&name))
        .map(|(i, _)| i)
    {
        let _ = other;
        ed.pixel.message = Some((
            format!("A custom block named {name} already exists - pick another name."),
            true,
        ));
        return false;
    }
    let base = {
        let b = ed.pixel.base.trim();
        if b.is_empty() {
            "minecraft:stone".to_string()
        } else {
            b.to_string()
        }
    };
    let mut entry = TextureEntry {
        def: merna_core::meta::TextureDef {
            name: name.clone(),
            file: String::new(),
            color: [0, 0, 0],
            base,
        },
        pixels: ed.pixel.pixels.clone(),
    };
    entry.refresh_color();
    let idx = match editing {
        Some(i) if i < ed.world.textures.len() => {
            entry.def.file = ed.world.textures[i].def.file.clone();
            ed.world.textures[i] = entry;
            i
        }
        _ => {
            ed.world.textures.push(entry);
            ed.world.textures.len() - 1
        }
    };
    ed.pixel.editing = Some(idx);
    ed.pixel.name = name.clone();
    ed.pixel.color = ed.world.textures[idx].def.color;
    ed.pixel.message = Some((format!("Saved custom block custom:{name}."), false));
    ed.dirty = true;
    // Force the generation preview to pick up the new colour/pixels.
    ed.biome_preview.new_seed();
    true
}

/// The floating pixel editor window.
pub fn window(ctx: &egui::Context, ed: &mut Editor) {
    if !ed.pixel.open {
        return;
    }
    if ed.pixel.pixels.len() != TEXTURE_SIZE * TEXTURE_SIZE * 4 {
        ed.pixel.pixels = vec![0u8; TEXTURE_SIZE * TEXTURE_SIZE * 4];
        ed.pixel.texture_dirty = true;
    }
    let mut open = true;
    egui::Window::new("Custom block texture - 16 x 16")
        .id(egui::Id::new("merna_pixel_editor"))
        .open(&mut open)
        .default_size([360.0, 600.0])
        .min_width(300.0)
        .resizable(true)
        .collapsible(false)
        .show(ctx, |ui| {
            body(ui, ctx, ed);
        });
    if !open {
        ed.pixel.open = false;
    }
}

fn body(ui: &mut egui::Ui, ctx: &egui::Context, ed: &mut Editor) {
    ui.horizontal(|ui| {
        ui.label("Name");
        let resp = ui.add(
            egui::TextEdit::singleline(&mut ed.pixel.name)
                .desired_width(140.0)
                .hint_text("mossy_rock"),
        );
        if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            save(ed);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Base block");
        ui.add(
            egui::TextEdit::singleline(&mut ed.pixel.base)
                .desired_width(140.0)
                .hint_text("minecraft:stone"),
        )
        .on_hover_text(
            "Vanilla block state used when the scene or datapack is exported. The painted texture is saved as textures/<name>.png.",
        );
        ui.label(RichText::new("custom:").monospace().color(crate::MUTED));
    });
    ui.horizontal(|ui| {
        if ui
            .button("Save texture")
            .on_hover_text("Store the 16 x 16 RGBA PNG and add custom:<name> to the scene")
            .clicked()
        {
            save(ed);
        }
        if ui.button("New").clicked() {
            open_new(ed);
        }
        if let Some(idx) = ed.pixel.editing {
            if ui
                .button("Delete")
                .on_hover_text("Remove this custom block and its PNG")
                .clicked()
            {
                let name = ed.pixel.name.clone();
                if idx < ed.world.textures.len() {
                    ed.world.textures.remove(idx);
                    ed.dirty = true;
                    ed.pixel.editing = None;
                    ed.pixel.message = Some((format!("Deleted custom block {name}."), false));
                    ed.biome_preview.new_seed();
                }
            }
        }
    });
    ui.label(
        RichText::new(
            "Reference the block in a patch feature as custom:<name>. Export uses the base block; ship the PNG in a resource pack to see the texture in game.",
        )
        .small()
        .color(crate::MUTED),
    );
    if let Some((msg, is_err)) = &ed.pixel.message {
        ui.label(
            RichText::new(msg)
                .small()
                .color(if *is_err { crate::RED } else { crate::GREEN }),
        );
    }
    ui.separator();

    // -- tools & colour -----------------------------------------------------
    ui.horizontal(|ui| {
        for (tool, label, hint) in [
            (
                PixelTool::Pencil,
                "Pencil",
                "Paint the selected colour (left-drag)",
            ),
            (
                PixelTool::Eraser,
                "Eraser",
                "Erase to transparent (left-drag or right-drag)",
            ),
            (
                PixelTool::Fill,
                "Fill",
                "Flood-fill the connected area of one colour",
            ),
            (
                PixelTool::Picker,
                "Picker",
                "Pick the colour under the cursor",
            ),
        ] {
            let selected = ed.pixel.tool == tool;
            if ui
                .selectable_label(selected, label)
                .on_hover_text(hint)
                .clicked()
            {
                ed.pixel.tool = tool;
            }
        }
        ui.separator();
        if ui
            .add_enabled(!ed.pixel.undo.is_empty(), egui::Button::new("Undo"))
            .clicked()
        {
            if let Some(prev) = ed.pixel.undo.pop() {
                ed.pixel.pixels = prev;
                ed.pixel.texture_dirty = true;
            }
        }
        if ui
            .button("Clear")
            .on_hover_text("Erase every pixel")
            .clicked()
        {
            push_undo(&mut ed.pixel);
            ed.pixel.pixels.iter_mut().for_each(|b| *b = 0);
            ed.pixel.texture_dirty = true;
        }
    });
    ui.horizontal(|ui| {
        ui.label("Colour");
        ui.color_edit_button_srgb(&mut ed.pixel.color);
        ui.label(RichText::new("Palette").small().color(crate::MUTED));
    });
    ui.horizontal_wrapped(|ui| {
        for rgb in PALETTE {
            let selected = ed.pixel.color == rgb;
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
            let painter = ui.painter_at(rect);
            painter.rect_filled(rect, 0.0, Color32::from_rgb(rgb[0], rgb[1], rgb[2]));
            let stroke = if selected {
                egui::Stroke::new(2.0_f32, Color32::WHITE)
            } else {
                egui::Stroke::new(1.0_f32, Color32::from_gray(30))
            };
            painter.rect_stroke(rect, 0.0, stroke, egui::StrokeKind::Inside);
            if resp.clicked() {
                ed.pixel.color = rgb;
                if ed.pixel.tool == PixelTool::Eraser || ed.pixel.tool == PixelTool::Picker {
                    ed.pixel.tool = PixelTool::Pencil;
                }
            }
        }
    });
    ui.separator();

    // -- canvas -------------------------------------------------------------
    canvas(ui, ctx, ed);
}

/// Paint the 16 x 16 canvas and handle pointer input.
fn canvas(ui: &mut egui::Ui, ctx: &egui::Context, ed: &mut Editor) {
    if ed.pixel.texture_dirty || ed.pixel.texture.is_none() {
        let img = egui::ColorImage::from_rgba_unmultiplied(
            [TEXTURE_SIZE, TEXTURE_SIZE],
            &ed.pixel.pixels,
        );
        match &mut ed.pixel.texture {
            Some(t) => t.set(img, egui::TextureOptions::NEAREST),
            None => {
                ed.pixel.texture = Some(ctx.load_texture(
                    "merna_pixel_editor_tex",
                    img,
                    egui::TextureOptions::NEAREST,
                ));
            }
        }
        ed.pixel.texture_dirty = false;
    }
    let side = ui.available_width().clamp(160.0, 288.0).floor();
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(side), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    let cell = side / TEXTURE_SIZE as f32;

    // Checkerboard behind transparent pixels.
    for z in 0..TEXTURE_SIZE {
        for x in 0..TEXTURE_SIZE {
            let c = if (x + z) % 2 == 0 { 52 } else { 74 };
            let r = Rect::from_min_size(
                rect.min + Vec2::new(x as f32 * cell, z as f32 * cell),
                Vec2::splat(cell),
            );
            painter.rect_filled(r, 0.0, Color32::from_gray(c));
        }
    }
    if let Some(tex) = &ed.pixel.texture {
        painter.image(
            tex.id(),
            rect,
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    for i in 0..=TEXTURE_SIZE {
        let t = i as f32 * cell;
        let col = Color32::from_white_alpha(18);
        painter.line_segment(
            [
                Pos2::new(rect.left() + t, rect.top()),
                Pos2::new(rect.left() + t, rect.bottom()),
            ],
            egui::Stroke::new(1.0_f32, col),
        );
        painter.line_segment(
            [
                Pos2::new(rect.left(), rect.top() + t),
                Pos2::new(rect.right(), rect.top() + t),
            ],
            egui::Stroke::new(1.0_f32, col),
        );
    }

    let pointer = ctx.input(|i| i.pointer.interact_pos());
    let (primary, secondary) =
        ctx.input(|i| (i.pointer.primary_down(), i.pointer.secondary_down()));
    let button_down = resp.is_pointer_button_down_on();
    let mut active_tool: Option<(PixelTool, bool)> = None; // (tool, erase)

    if let Some(p) = pointer {
        if rect.contains(p) {
            let cx = ((p.x - rect.left()) / cell).floor() as i32;
            let cz = ((p.y - rect.top()) / cell).floor() as i32;
            if (0..TEXTURE_SIZE as i32).contains(&cx) && (0..TEXTURE_SIZE as i32).contains(&cz) {
                // Hover outline.
                let hr = Rect::from_min_size(
                    rect.min + Vec2::new(cx as f32 * cell, cz as f32 * cell),
                    Vec2::splat(cell),
                );
                painter.rect_stroke(
                    hr,
                    0.0,
                    egui::Stroke::new(1.5_f32, Color32::from_rgb(255, 230, 120)),
                    egui::StrokeKind::Inside,
                );
                if secondary {
                    active_tool = Some((PixelTool::Eraser, true));
                } else if primary && button_down {
                    let t = ed.pixel.tool;
                    if t == PixelTool::Picker {
                        let px = pixel_at(&ed.pixel.pixels, cx, cz);
                        if px[3] > 0 {
                            ed.pixel.color = [px[0], px[1], px[2]];
                            ed.pixel.tool = PixelTool::Pencil;
                        }
                        ed.pixel.last_cell = None;
                    } else {
                        active_tool = Some((t, t == PixelTool::Eraser));
                    }
                }
            }
        }
    }

    if let Some((tool, erase)) = active_tool {
        if let Some(p) = pointer {
            let cx = ((p.x - rect.left()) / cell).floor() as i32;
            let cz = ((p.y - rect.top()) / cell).floor() as i32;
            apply_pointer(&mut ed.pixel, tool, erase, (cx, cz));
        }
    } else if ed.pixel.last_cell.is_some() {
        ed.pixel.last_cell = None;
    }

    // Footer info line: size and current average colour.
    let avg = average_color(&ed.pixel.pixels);
    ui.horizontal(|ui| {
        ui.label(RichText::new("16 x 16 RGBA").small().color(crate::MUTED));
        let (r, _) = ui.allocate_exact_size(Vec2::new(14.0, 14.0), Sense::hover());
        ui.painter()
            .rect_filled(r, 0.0, Color32::from_rgb(avg[0], avg[1], avg[2]));
        ui.label(
            RichText::new(format!("avg #{:02x}{:02x}{:02x}", avg[0], avg[1], avg[2]))
                .small()
                .color(crate::MUTED),
        );
    });
    if ed.pixel.tool == PixelTool::Fill || ed.pixel.tool == PixelTool::Picker {
        ctx.request_repaint_after(Duration::from_millis(40));
    }
}

/// Apply one pointer event at cell `(cx, cz)`, connecting from the previous cell of the stroke.
fn apply_pointer(pe: &mut PixelEditor, tool: PixelTool, erase: bool, cell: (i32, i32)) {
    let in_bounds = |c: (i32, i32)| {
        (0..TEXTURE_SIZE as i32).contains(&c.0) && (0..TEXTURE_SIZE as i32).contains(&c.1)
    };
    if !in_bounds(cell) {
        return;
    }
    let rgba = if erase {
        [0, 0, 0, 0]
    } else {
        [pe.color[0], pe.color[1], pe.color[2], 255]
    };
    if pe.last_cell.is_none() {
        // New stroke: snapshot for undo.
        push_undo(pe);
        if tool == PixelTool::Fill {
            flood_fill(pe, cell, rgba);
            pe.last_cell = Some(cell);
            pe.texture_dirty = true;
            return;
        }
    }
    let from = pe.last_cell.unwrap_or(cell);
    let steps = (cell.0 - from.0).abs().max((cell.1 - from.1).abs()).max(1);
    for s in 1..=steps.max(1) {
        // When from == cell, steps is 1 and this paints the single cell.
        let denom = if from == cell { 1 } else { steps };
        let x = from.0 + (cell.0 - from.0) * s / denom;
        let z = from.1 + (cell.1 - from.1) * s / denom;
        set_pixel(pe, x, z, rgba);
    }
    if from == cell {
        set_pixel(pe, cell.0, cell.1, rgba);
    }
    pe.last_cell = Some(cell);
    pe.texture_dirty = true;
}

fn pixel_at(pixels: &[u8], x: i32, z: i32) -> [u8; 4] {
    let i = ((z as usize * TEXTURE_SIZE + x as usize) * 4) as usize;
    if i + 4 <= pixels.len() {
        [pixels[i], pixels[i + 1], pixels[i + 2], pixels[i + 3]]
    } else {
        [0, 0, 0, 0]
    }
}

fn set_pixel(pe: &mut PixelEditor, x: i32, z: i32, rgba: [u8; 4]) {
    if !(0..TEXTURE_SIZE as i32).contains(&x) || !(0..TEXTURE_SIZE as i32).contains(&z) {
        return;
    }
    let i = ((z as usize * TEXTURE_SIZE + x as usize) * 4) as usize;
    if i + 4 <= pe.pixels.len() {
        pe.pixels[i..i + 4].copy_from_slice(&rgba);
        pe.texture_dirty = true;
    }
}

/// Flood-fill the connected region whose pixels match the start cell.
fn flood_fill(pe: &mut PixelEditor, start: (i32, i32), rgba: [u8; 4]) {
    let target = pixel_at(&pe.pixels, start.0, start.1);
    if target == rgba {
        return;
    }
    let mut stack = vec![start];
    let mut seen = [false; TEXTURE_SIZE * TEXTURE_SIZE];
    while let Some((x, z)) = stack.pop() {
        if !(0..TEXTURE_SIZE as i32).contains(&x) || !(0..TEXTURE_SIZE as i32).contains(&z) {
            continue;
        }
        let si = z as usize * TEXTURE_SIZE + x as usize;
        if seen[si] || pixel_at(&pe.pixels, x, z) != target {
            continue;
        }
        seen[si] = true;
        set_pixel(pe, x, z, rgba);
        stack.push((x + 1, z));
        stack.push((x - 1, z));
        stack.push((x, z + 1));
        stack.push((x, z - 1));
    }
}

fn push_undo(pe: &mut PixelEditor) {
    if pe.undo.len() >= 32 {
        pe.undo.remove(0);
    }
    pe.undo.push(pe.pixels.clone());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saving_adds_and_updates_a_custom_block() {
        let mut ed = Editor::from_world(
            crate::world::WorldMap::new_flat("t", "", 32, 32, 64, 0, 0),
            None,
        );
        open_new(&mut ed);
        ed.pixel.name = "Mossy Rock".into();
        ed.pixel.color = [10, 20, 30];
        set_pixel(&mut ed.pixel, 0, 0, [10, 20, 30, 255]);
        assert!(save(&mut ed));
        assert_eq!(ed.world.textures.len(), 1);
        assert_eq!(ed.world.textures[0].def.name, "mossy_rock");
        assert_eq!(ed.world.textures[0].def.color, [10, 20, 30]);
        assert_eq!(ed.pixel.editing, Some(0));

        // Editing the same texture updates it in place instead of adding another.
        set_pixel(&mut ed.pixel, 1, 1, [200, 100, 50, 255]);
        assert!(save(&mut ed));
        assert_eq!(ed.world.textures.len(), 1);
        assert_eq!(ed.world.textures[0].def.color, [105, 60, 40]);
    }

    #[test]
    fn duplicate_names_are_rejected() {
        let mut ed = Editor::from_world(
            crate::world::WorldMap::new_flat("t", "", 32, 32, 64, 0, 0),
            None,
        );
        open_new(&mut ed);
        ed.pixel.name = "rock".into();
        assert!(save(&mut ed));
        open_new(&mut ed);
        ed.pixel.name = "rock".into();
        assert!(!save(&mut ed));
        assert!(ed.pixel.message.as_ref().unwrap().1);
        assert_eq!(ed.world.textures.len(), 1);
    }

    #[test]
    fn flood_fill_replaces_a_connected_region_only() {
        let mut pe = PixelEditor::default();
        pe.pixels = vec![0u8; TEXTURE_SIZE * TEXTURE_SIZE * 4];
        // A full opaque column splits the 16x16 transparent field in two.
        for z in 0..TEXTURE_SIZE as i32 {
            set_pixel(&mut pe, 8, z, [255, 255, 255, 255]);
        }
        flood_fill(&mut pe, (0, 0), [1, 2, 3, 255]);
        assert_eq!(pixel_at(&pe.pixels, 0, 0), [1, 2, 3, 255]);
        assert_eq!(pixel_at(&pe.pixels, 8, 5), [255, 255, 255, 255]);
        assert_eq!(pixel_at(&pe.pixels, 7, 15), [1, 2, 3, 255]);
        assert_eq!(pixel_at(&pe.pixels, 9, 0), [0, 0, 0, 0]);
    }
}
