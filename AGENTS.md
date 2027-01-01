# merna workspace notes

Offline Windows Rust workspace for the merna world generator/editor.

## Rules

- Always use `cargo --offline`. Only `glow 0.16.0` is available offline for GPU code.
- Run `cargo test --workspace --offline` after changes. For GUI work also build release:
  `cargo build --release --offline -p merna-gui`, then refresh both:
  - `target\release\merna-gui.exe`
  - `%LOCALAPPDATA%\Programs\merna\merna-gui.exe`
  If the exe is locked by a running app, build with
  `--target-dir "$env:TEMP\opencode\merna-alt-target"` or rename the locked exe first.
- Format changed files individually with `rustfmt --edition 2021 <file>`; never `cargo fmt --all`.
- Code comments: minimal. No `//!`/`///` doc blocks or multi-line rationale; only a short
  single-line `//` where the reason is non-obvious. Keep new files small and focused
  (target under ~700 lines); split into submodules instead of growing one file.
- Do not commit `HANDOFF.md` (gitignored) or `.tmp/`. Do not refresh `dist/` unless asked.
  Do not export the `band_34_37` scene. Do not push unless asked.
- No GUI automation; the user tests the GUI manually.
- Do not commit build artifacts or bundled `.exe` files.

## Layout

- `crates/merna-core`: scene metadata/schema, block palette, PNG/NBT/region writers, feature
  resolution, export job pipeline (`job/`), tree presets, verification.
- `crates/merna-build`: scene builder (`builder/`), terrain/vector/TIFF/hydro/river processing
  (`rivers/`, `tiff/`, `vector/`), scripting/rules/expressions.
- `crates/merna-script`: Rhai/WP script engines and scene loading.
- `crates/merna-cli`: CLI front-end (`main.rs`, `args.rs`, `report.rs`, `cmd_export.rs`,
  `cmd_info.rs`, `cmd_script.rs`, `serve.rs`, `install.rs`).
- `crates/merna-gui`: eframe/egui editor binary:
  - `main.rs` + app modules: `app.rs` (MernaApp state/update), `app_jobs.rs`, `app_ui.rs`,
    `app_dialogs.rs`, `app_widgets.rs`, `startup.rs`, `win.rs` (win32 helpers).
  - `editor.rs` + `editor/`: world editor state, painting, ops, dialogs, biome/feature UI,
    side panels, viewport preview (`editor/state.rs`, `paint.rs`, `edit_ops.rs`, `app.rs`,
    `viewport.rs`, `new_world.rs`, `dialogs.rs`, `dialog_*.rs`, `side.rs`, `tools_ui.rs`,
    `biome*.rs`, `structures.rs`, `features.rs`, `widgets.rs`, `top_bar.rs`, `tests.rs`).
  - `ops.rs` + `ops/`: map resize/scale/cut/smooth/global/layer operations.
  - `view3d.rs` + `view3d/`: 3D preview (true 1:1:1 blocks, cached mesh `View3dCache`,
    camera/math/quad building/rendering).
  - `river.rs` + `river/`: hydrology dataset dialog/preview/apply.
  - `world.rs` + `world/`: `WorldMap`, scene IO, preview raster, biome helpers.
  - `textures.rs`, `modelview.rs`, `gpu.rs`, `features3d.rs`, `biomepreview.rs`,
    `brush.rs`, `chunkgrid.rs`, `pixel.rs`, `scene.rs`, `recovery.rs`, `icons.rs`.

## GUI conventions

- Dialogs/panels are real OS windows via `editor::dialog_viewport(ctx, id, title, size,
  min_size, body)` (immediate eframe viewport, created hidden and shown on first frame).
  Do not use `egui::Window::new`; draw dialogs before the central panel/side panel.
- Layer panel buttons use icon buttons with alt/hover text.
- 3D blocks are always true 1:1:1 (no height scale setting).
- GPU preview only on discrete GPUs with GL >= 4.3; CPU fallback is always kept.
  Force with `MERNA_PREVIEW=cpu` or `MERNA_PREVIEW=gpu`.
- Windows corners are squared via DWM (`DWMWA_WINDOW_CORNER_PREFERENCE`) in the win32 helper.
- `w.tree` values 1..=4 are painted tree-preset areas expanded only at export; schematic
  trees use codes `5 + index` and are drawn in 3D.

## Checks before finishing

- `cargo check --workspace --offline` (and `--tests` for warnings)
- `cargo test --workspace --offline`
- `rustfmt --edition 2021` on each changed file
- release build + copy exe for GUI changes
