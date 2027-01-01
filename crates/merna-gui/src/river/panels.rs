use super::state::{RiverDialog, RiverView};
use crate::MUTED;
use eframe::egui::{self, RichText};
use merna_build::rivers::{Dataset, Preset, QUnit};
pub(super) fn channels_ui(ui: &mut egui::Ui, d: &mut RiverDialog, resolved: Dataset) {
    let derived = d.cfg.is_derived(resolved);
    let has_q = !derived && !d.cfg.q_field.trim().is_empty();
    let has_order = !d.cfg.order_field.trim().is_empty();
    let upstream = !derived && d.cfg.q_unit == QUnit::UpstreamKm2;
    let runoff_used = derived || upstream;
    let s = &mut d.cfg.settings;
    egui::CollapsingHeader::new("Channels and classification")
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new("river_channels")
                .num_columns(4)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Preset look");
                    egui::ComboBox::from_id_salt("river_preset")
                        .width(150.0)
                        .selected_text("Choose…")
                        .show_ui(ui, |ui| {
                            for p in Preset::ALL {
                                if ui.button(p.label()).clicked() {
                                    p.apply(s);
                                    ui.close_menu();
                                }
                            }
                        });
                    ui.end_row();

                    ui.label(RichText::new("Width scale (√Q)").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.width_scale)
                            .speed(0.1)
                            .range(0.5..=40.0),
                    );
                    ui.label(RichText::new("w = k·√Q metres").small().color(MUTED));
                    ui.end_row();
                    ui.label(RichText::new("Depth scale").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.depth_scale)
                            .speed(0.01)
                            .range(0.05..=2.0),
                    );
                    ui.label(RichText::new("d = k·Q^exp metres").small().color(MUTED));
                    ui.end_row();
                    ui.label(RichText::new("Depth exponent").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.depth_exp)
                            .speed(0.01)
                            .range(0.1..=0.8),
                    );
                    ui.label("");
                    ui.end_row();
                    ui.label(RichText::new("Min width (blocks)").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.min_width_blocks)
                            .speed(0.1)
                            .range(2.0..=16.0),
                    );
                    ui.label(
                        RichText::new("rivers are always ≥ 2 blocks wide")
                            .small()
                            .color(MUTED),
                    );
                    ui.end_row();
                    ui.label(RichText::new("Max width (m, 0 = off)").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.max_width_m)
                            .speed(1.0)
                            .range(0.0..=5000.0),
                    );
                    ui.label(RichText::new("Max depth (m, 0 = off)").color(MUTED).small());
                    ui.add(
                        egui::DragValue::new(&mut s.max_depth_m)
                            .speed(0.5)
                            .range(0.0..=500.0),
                    );
                    ui.end_row();
                    ui.label(RichText::new("Round widths to blocks").color(MUTED));
                    ui.add(egui::Checkbox::new(&mut s.round_width, ""));
                    ui.label(RichText::new("Fixed width (m, 0 = from discharge)").color(MUTED));
                    ui.add_enabled_ui(!has_q && !derived, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.width_m)
                                .speed(0.5)
                                .range(0.0..=1000.0),
                        )
                    })
                    .inner
                    .on_disabled_hover_text(
                        "Width comes from discharge; a fixed width is used \
                                             when the dataset has none.",
                    );
                    ui.end_row();

                    ui.label(RichText::new("Stream cutoff Q (m³/s)").color(MUTED));
                    ui.add_enabled_ui(derived || has_q, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.stream_q_max)
                                .speed(0.5)
                                .range(0.0..=1000.0),
                        )
                    })
                    .inner
                    .on_disabled_hover_text(
                        "No discharge in this dataset — streams are marked \
                                             by the attribute filter instead; smaller channels \
                                             keep their water.",
                    );
                    ui.label(
                        RichText::new("at or below this discharge: dry bed + one source block")
                            .small()
                            .color(MUTED),
                    );
                    ui.end_row();
                    ui.label(RichText::new("Min Strahler order").color(MUTED));
                    ui.add_enabled_ui(has_order, |ui| {
                        ui.add(egui::Slider::new(&mut s.min_order, 0..=12))
                    })
                    .inner
                    .on_disabled_hover_text("Needs an order field (e.g. StreamOrde, ORD_STRA).");
                    ui.end_row();

                    ui.label(RichText::new("Runoff (m³/s per km²)").color(MUTED));
                    ui.add_enabled_ui(runoff_used, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.runoff)
                                .speed(0.005)
                                .range(0.0..=1.0),
                        )
                    })
                    .inner
                    .on_disabled_hover_text(
                        "Only used when discharge is estimated from \
                                             upstream area (or derived from the terrain).",
                    );
                    ui.label(RichText::new("Channel threshold (km²)").color(MUTED));
                    ui.add_enabled_ui(derived, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.derive_threshold_km2)
                                .speed(0.5)
                                .range(0.0..=10000.0),
                        )
                    })
                    .inner
                    .on_disabled_hover_text(
                        "Only used when channels are derived from the \
                                             terrain.",
                    );
                    ui.end_row();
                });
        });
}

pub(super) fn banks_ui(ui: &mut egui::Ui, d: &mut RiverDialog, view: &RiverView) {
    let s = &mut d.cfg.settings;
    egui::CollapsingHeader::new("Banks, bed material and biome")
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new("river_banks")
                .num_columns(4)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label(RichText::new("Bank ramp (blocks, 0 = off)").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.bank_ramp)
                            .speed(0.5)
                            .range(0..=64),
                    );
                    ui.label(RichText::new("Bank slope (blocks per block)").color(MUTED));
                    ui.add(
                        egui::DragValue::new(&mut s.bank_slope)
                            .speed(0.05)
                            .range(0.0..=6.0),
                    );
                    ui.end_row();
                    material_combo(
                        ui,
                        "river_bed_mat",
                        "Bed material",
                        view,
                        &mut s.bed_material,
                    );
                    material_combo(
                        ui,
                        "river_bank_mat",
                        "Bank material",
                        view,
                        &mut s.bank_material,
                    );
                    ui.end_row();
                    ui.label(RichText::new("River biome").color(MUTED));
                    let label = if s.river_biome.is_empty() {
                        "Unchanged".to_string()
                    } else {
                        s.river_biome.clone()
                    };
                    egui::ComboBox::from_id_salt("river_biome")
                        .width(170.0)
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut s.river_biome, String::new(), "Unchanged");
                            for name in &view.biome_names {
                                ui.selectable_value(&mut s.river_biome, name.clone(), name);
                            }
                        });
                    ui.end_row();
                });
            ui.label(
                RichText::new(
                    "The dry bank shelf is cut flush with the water surface so the \
                               shore is walkable; steep DEM-to-river transitions become graded \
                               ramps of the given length and slope.",
                )
                .small()
                .color(MUTED),
            );
        });
}

pub(super) fn material_combo(
    ui: &mut egui::Ui,
    id: &str,
    label: &str,
    view: &RiverView,
    value: &mut String,
) {
    ui.label(RichText::new(label).color(MUTED));
    let selected = if value.is_empty() {
        "Unchanged".to_string()
    } else {
        value.clone()
    };
    egui::ComboBox::from_id_salt(id)
        .width(170.0)
        .selected_text(selected)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), "Unchanged");
            for name in &view.terrain_labels {
                ui.selectable_value(value, name.clone(), name);
            }
        });
}

pub(super) fn lakes_ui(ui: &mut egui::Ui, d: &mut RiverDialog, resolved: Dataset) {
    let derived = d.cfg.is_derived(resolved);
    let has_slot = d.cfg.has_lakes_slot();
    let usable = has_slot && !derived;
    let s = &mut d.cfg.settings;
    egui::CollapsingHeader::new("Lakes and flooded areas")
        .default_open(false)
        .show(ui, |ui| {
            egui::Grid::new("river_lakes")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Stamp lakes");
                    ui.add_enabled_ui(usable, |ui| {
                        ui.add(egui::Checkbox::new(&mut s.lakes_enabled, ""))
                    })
                    .inner
                    .on_disabled_hover_text(if derived {
                        "Channels are derived from the terrain; there is no lake data."
                    } else {
                        "Load a waterbodies or flooded-areas file first."
                    });
                    ui.end_row();
                    ui.label(RichText::new("Lake max depth (m, 0 = auto)").color(MUTED));
                    ui.add_enabled_ui(usable, |ui| {
                        ui.add(
                            egui::DragValue::new(&mut s.lake_max_depth_m)
                                .speed(0.5)
                                .range(0.0..=200.0),
                        )
                    })
                    .inner
                    .on_disabled_hover_text("Load a waterbodies or flooded-areas file first.");
                    ui.end_row();
                });
        });
}
