use super::apply::apply_not_possible;
use super::georef::{pick_hydro_file, prefill_georef};
use super::panels::{banks_ui, channels_ui, lakes_ui};
use super::preview::preview_ui;
use super::state::{BusyKind, RiverDialog, RiverView};
use super::worker::poll_worker;
use crate::{GREEN, MUTED, RED};
use eframe::egui::{self, Color32, RichText};
use merna_build::rivers::{self, Dataset, QUnit, RiverDeltas};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
pub fn draw(
    ctx: &egui::Context,
    d: &mut RiverDialog,
    view: &RiverView,
    pending: &mut Option<RiverDeltas>,
) {
    poll_worker(ctx, d, pending);

    // Re-run auto-detection when the dataset or the loaded files change.
    let sig = format!(
        "{:?}|{}|{}|{}",
        d.cfg.dataset, d.cfg.flow_path, d.cfg.lakes_path, d.cfg.areas_path
    );
    if sig != d.detect_sig {
        d.detect_sig = sig;
        if d.cfg.dataset == Dataset::Auto {
            match rivers::detect_dataset(&d.cfg) {
                Some((det, why)) => {
                    d.cfg.apply_profile_defaults(det);
                    d.auto_note = format!(
                        "Detected {} ({why}) — its field mappings are filled in below; tweak \
                         them or pick the dataset in the dropdown to switch.",
                        det.label()
                    );
                }
                None => d.auto_note.clear(),
            }
        }
        d.resolved = d.cfg.resolved_dataset();
    }
    let resolved = d.resolved.0;

    // A new preview is needed when the parameters (or the map) changed.
    let key = d.param_key();
    if key != d.sent_key {
        if d.busy.is_none() {
            d.need_job = true;
        } else if matches!(d.busy, Some((BusyKind::Preview, _))) {
            // Cancel the in-flight preview; the new one is sent when it unwinds.
            d.cancel.store(true, Ordering::Relaxed);
        }
    }

    // Size the window to the screen so the footer and buttons stay visible even at
    // 125–150% display scaling; the settings column scrolls in what is left.
    let screen = ctx.screen_rect().size();
    let win_w = (screen.x - 48.0).clamp(460.0, 700.0);
    let win_h = (screen.y - 48.0).clamp(420.0, 720.0);
    let scroll_h = (win_h - 400.0).max(140.0);
    let closed = crate::editor::dialog_viewport(
        ctx,
        "merna_river_dialog",
        "River conversion",
        [win_w, win_h],
        [460.0, 420.0],
        |ui, _ctx| {
            ui.label(
                RichText::new(
                    "Convert real hydrology data (or the terrain itself) into rivers, streams \
                     and lakes across the whole map. The preview is the whole map downsampled; \
                     Apply runs at full resolution and is one undo step per dialog session.",
                )
                .color(MUTED)
                .small(),
            );
            ui.add_space(4.0);
            preview_ui(ui, d, resolved);
            ui.add_space(6.0);
            egui::ScrollArea::vertical()
                .id_salt("river_scroll")
                .max_height(scroll_h)
                .show(ui, |ui| {
                    dataset_ui(ui, d, resolved);
                    ui.add_space(6.0);
                    mapping_ui(ui, d, view, resolved);
                    ui.add_space(6.0);
                    georef_ui(ui, d, view);
                    ui.add_space(6.0);
                    channels_ui(ui, d, resolved);
                    ui.add_space(6.0);
                    banks_ui(ui, d, view);
                    ui.add_space(6.0);
                    lakes_ui(ui, d, resolved);
                });
            ui.add_space(4.0);
            footer_ui(ui, d);
            buttons_ui(ui, d, resolved);
        },
    );
    if closed {
        d.close_requested = true;
    }
}

fn dataset_ui(ui: &mut egui::Ui, d: &mut RiverDialog, resolved: Dataset) {
    egui::Grid::new("river_dataset")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            ui.label("Dataset used");
            let sel = if d.cfg.dataset == Dataset::Auto {
                format!("Auto-detect ({})", resolved.label())
            } else {
                d.cfg.dataset.label().to_string()
            };
            egui::ComboBox::from_id_salt("river_dataset")
                .width(230.0)
                .selected_text(sel)
                .show_ui(ui, |ui| {
                    for ds in Dataset::ALL {
                        ui.selectable_value(&mut d.cfg.dataset, ds, ds.label())
                            .on_hover_text(ds.summary());
                    }
                });
            ui.end_row();
        });
    if let Some(reason) = &d.resolved.1 {
        ui.label(RichText::new(reason.clone()).small().color(MUTED));
    }
    if d.cfg.dataset == Dataset::Auto && !d.auto_note.is_empty() {
        ui.label(RichText::new(d.auto_note.clone()).small().color(MUTED));
    }
    if d.cfg.dataset != Dataset::Auto {
        ui.label(
            RichText::new(d.cfg.dataset.summary().to_string())
                .small()
                .color(MUTED),
        );
    }
    if ui
        .button("Reset to profile defaults")
        .on_hover_text(
            "Re-apply the selected dataset's field mappings and settings defaults \
                        (files and georeference are kept)",
        )
        .clicked()
    {
        let ds = d.cfg.dataset;
        d.cfg.apply_profile_defaults(ds);
        d.detect_sig.clear(); // re-run detection for Auto
        d.resolved = d.cfg.resolved_dataset();
        d.note = Some(format!("{} defaults applied.", ds.label()));
    }
}

fn file_row(ui: &mut egui::Ui, pick_dir: &mut Option<PathBuf>, path: &mut String) {
    let name = Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "(none)".into());
    let short: String = name.chars().take(34).collect();
    ui.label(
        RichText::new(if path.is_empty() {
            "(none)".into()
        } else {
            short
        })
        .color(if path.is_empty() {
            MUTED
        } else {
            Color32::PLACEHOLDER
        }),
    )
    .on_hover_text(if path.is_empty() {
        "No file loaded".to_string()
    } else {
        path.clone()
    });
    if ui.button("Browse…").clicked() {
        if let Some(p) = pick_hydro_file(pick_dir) {
            *path = p.to_string_lossy().into_owned();
        }
    }
    if !path.is_empty() && ui.small_button("×").clicked() {
        path.clear();
    }
}

fn field_row(ui: &mut egui::Ui, label: &str, value: &mut String, enabled: bool, reason: &str) {
    ui.label(RichText::new(label).color(MUTED));
    ui.add_enabled(
        enabled,
        egui::TextEdit::singleline(value).desired_width(150.0),
    )
    .on_disabled_hover_text(reason);
    ui.end_row();
}

fn mapping_ui(ui: &mut egui::Ui, d: &mut RiverDialog, view: &RiverView, resolved: Dataset) {
    let derived = d.cfg.is_derived(resolved);
    let has_q = !derived && !d.cfg.q_field.trim().is_empty();
    let no_flow = "Streams are derived from the terrain; there is no flowline data.";
    egui::CollapsingHeader::new("Data and field mapping")
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new("river_mapping")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label("Flowlines file");
                    file_row(ui, &mut d.pick_dir, &mut d.cfg.flow_path);
                    ui.end_row();
                    field_row(ui, "Discharge field", &mut d.cfg.q_field, !derived, no_flow);
                    ui.label(RichText::new("Unit").color(MUTED));
                    let r = ui
                        .add_enabled_ui(has_q, |ui| {
                            egui::ComboBox::from_id_salt("river_q_unit")
                                .width(150.0)
                                .selected_text(d.cfg.q_unit.label())
                                .show_ui(ui, |ui| {
                                    for u in QUnit::ALL {
                                        ui.selectable_value(&mut d.cfg.q_unit, u, u.label());
                                    }
                                })
                                .response
                        })
                        .inner;
                    r.on_disabled_hover_text("Needs a discharge field.");
                    ui.end_row();
                    field_row(
                        ui,
                        "Strahler order field",
                        &mut d.cfg.order_field,
                        !derived,
                        no_flow,
                    );
                    field_row(
                        ui,
                        "Skip features (filter)",
                        &mut d.cfg.filter,
                        !derived,
                        no_flow,
                    );
                    field_row(
                        ui,
                        "Streams by attribute",
                        &mut d.cfg.stream_filter,
                        !derived,
                        no_flow,
                    );
                    field_row(
                        ui,
                        "Width field (m)",
                        &mut d.cfg.width_field,
                        !derived,
                        no_flow,
                    );
                    ui.label("Lakes file");
                    file_row(ui, &mut d.pick_dir, &mut d.cfg.lakes_path);
                    ui.end_row();
                    field_row(
                        ui,
                        "Lake filter",
                        &mut d.cfg.lakes_filter,
                        !derived,
                        no_flow,
                    );
                    field_row(
                        ui,
                        "Lake surface field",
                        &mut d.cfg.lake_elev_field,
                        !derived,
                        no_flow,
                    );
                    ui.label("Flooded areas file");
                    file_row(ui, &mut d.pick_dir, &mut d.cfg.areas_path);
                    ui.end_row();
                    field_row(
                        ui,
                        "Area filter",
                        &mut d.cfg.areas_filter,
                        !derived,
                        no_flow,
                    );
                    field_row(
                        ui,
                        "Area surface field",
                        &mut d.cfg.area_elev_field,
                        !derived,
                        no_flow,
                    );
                });
            ui.label(
                RichText::new(
                    "Supported: GeoPackage (.gpkg, table picked automatically), GeoJSON and \
                     Shapefile. A GeoPackage with several tables resolves its flowline/lake \
                     table by name.",
                )
                .small()
                .color(MUTED),
            );
            let _ = view;
        });
}

fn georef_ui(ui: &mut egui::Ui, d: &mut RiverDialog, view: &RiverView) {
    egui::CollapsingHeader::new("Map georeference")
        .default_open(false)
        .show(ui, |ui| {
            ui.label(
                RichText::new(
                    "Where the block grid sits in the real world: block (column, row) centres \
                     are at X = Xmin + (c + 0.5)·block, Z = Ymax − (r + 0.5)·block. Elevation at \
                     world Y is elevY0 + Y · vertical.",
                )
                .small()
                .color(MUTED),
            );
            {
                let g = &mut d.cfg.georef;
                egui::Grid::new("river_georef")
                    .num_columns(4)
                    .spacing([12.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("CRS");
                        ui.add(egui::TextEdit::singleline(&mut g.crs).desired_width(110.0));
                        ui.label("Block size (m)");
                        ui.add(
                            egui::DragValue::new(&mut g.block_m)
                                .speed(1.0)
                                .range(0.01..=100000.0),
                        );
                        ui.end_row();
                        ui.label("X min");
                        ui.add(egui::DragValue::new(&mut g.xmin).speed(1000.0));
                        ui.label("Y max");
                        ui.add(egui::DragValue::new(&mut g.ymax).speed(1000.0));
                        ui.label("Elev. at Y=0 (m)");
                        ui.add(egui::DragValue::new(&mut g.elev_y0).speed(10.0));
                        ui.end_row();
                        ui.label("Vertical (m/block)");
                        ui.add(
                            egui::DragValue::new(&mut g.vert_m)
                                .speed(0.5)
                                .range(0.01..=1000.0),
                        );
                        ui.end_row();
                    });
                if let Err(e) = g.validate() {
                    ui.label(RichText::new(e).small().color(RED));
                }
            }
            if ui
                .button("Prefill from scene metadata")
                .on_hover_text(
                    "Read block size, vertical scale, datum and extent from the \
                                scene's meta.json / meta.js",
                )
                .clicked()
            {
                d.cfg.georef = prefill_georef(view.saved_dir.as_deref());
                d.note = Some("Georeference prefilled from the scene metadata.".into());
            }
        });
}

fn footer_ui(ui: &mut egui::Ui, d: &mut RiverDialog) {
    if let Some((stats, warnings, ms)) = &d.apply_info {
        ui.label(
            RichText::new(format!(
                "Applied in {ms:.0} ms: {} water, {} dry stream bed, {} bank, {} ramp cells — \
                 one undo step for the whole session.",
                stats.water_cells, stats.stream_bed_cells, stats.bank_cells, stats.ramp_cells
            ))
            .small()
            .color(GREEN),
        );
        for w in warnings {
            ui.label(
                RichText::new(w.clone())
                    .small()
                    .color(Color32::from_rgb(230, 200, 120)),
            );
        }
    }
    if let Some(n) = &d.note {
        ui.label(RichText::new(n.clone()).small().color(MUTED));
    }
    if let Some(e) = &d.error {
        ui.label(RichText::new(e.clone()).small().color(RED));
    }
    if matches!(d.busy, Some((BusyKind::Apply, _))) {
        ui.label(
            RichText::new("Applying at full resolution… (big maps can take a while)").color(MUTED),
        );
    }
}

fn buttons_ui(ui: &mut egui::Ui, d: &mut RiverDialog, resolved: Dataset) {
    ui.separator();
    ui.horizontal(|ui| {
        let geo_ok = d.cfg.georef.validate().is_ok();
        let applying = matches!(d.busy, Some((BusyKind::Apply, _)));
        let ready = geo_ok && !applying && !apply_not_possible(&d.cfg, resolved);
        let label = if applying {
            "Applying…"
        } else {
            "Apply to map"
        };
        if ui
            .add_enabled(ready, egui::Button::new(label))
            .on_disabled_hover_text(if !geo_ok {
                "Fix the georeference first."
            } else if applying {
                "Already applying."
            } else {
                "Nothing to apply."
            })
            .clicked()
        {
            d.apply_requested = true;
            // A preview in flight is cancelled; Apply runs next on the worker.
            if matches!(d.busy, Some((BusyKind::Preview, _))) {
                d.cancel.store(true, Ordering::Relaxed);
            }
        }
        if ui.button("Close").clicked() {
            d.close_requested = true;
        }
        ui.label(
            RichText::new(if d.applied.is_some() {
                "An Apply was made this session: one undo step."
            } else {
                ""
            })
            .small()
            .color(MUTED),
        );
    });
}
