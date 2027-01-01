<p align="center">
  <img src="docs/mernaicontext.png" alt="merna" width="320">
</p>

# merna

**A fast, low-memory, WorldPainter-style Minecraft world generator and editor, written in Rust.**

Paint or script terrain, biomes, rivers, caves and structures, then stream-export massive maps
directly to Minecraft Java (Anvil) worlds without the JVM heap blowup.

[![License: AGPL-3.0-only](https://img.shields.io/badge/license-AGPL--3.0--only-blue.svg)](LICENSE)
[![Rust 2021](https://img.shields.io/badge/rust-2021%20edition-orange.svg)](#install-and-build-from-source)
[![CI](https://github.com/honsda/merna/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/honsda/merna/actions/workflows/ci.yml)

![the merna world editor](docs/gui-editor.png)

> **Status:** actively developed. The core paths — build, export, verify, script, datapack and the
> editors — work and are covered by the test suite. See [Status & scope](#status--scope).

## Contents

- [Why merna?](#why-merna)
- [Quick start](#quick-start)
- [What it can do](#what-it-can-do)
- [Feature previews](#feature-previews)
- [How to use it](#how-to-use-it)
- [Benchmarks](#benchmarks)
- [Verification](#verification)
- [Status & scope](#status--scope)
- [Install and build from source](#install-and-build-from-source)
- [Documentation](#documentation)
- [Contributing](#contributing)
- [License](#license)

---

## Why merna?

merna is a WorldPainter-style workflow for large or scripted maps: paint in the editor, describe
terrain in a Rhai script or a `scene.toml`, then export an Anvil world or a generating 1.18.2
datapack. It is a low-memory Minecraft world generator: the exporter streams one 512-row band of
the maps at a time, so memory is set by map width rather than area, and a huge map is a batch job
instead of a load. The same scene drives the GUI, the CLI, the library and the HTTP API, so a map
you paint by hand and a map you script share one data model.

| | WorldPainter | merna |
|---|---|---|
| Runtime | JVM | Native Rust |
| Memory on large maps | Scales with project size and JVM heap; documented at ~250 MB per export thread plus world and tile objects | Bounded by map width (streaming bands). Measured peak RSS: 29 MB at 4,096 x 4,096; 47 MB at 11,596 x 3,420 (155,150 chunks) |
| Small-scene export (256 x 256) | 6.36-7.70 s wall including ~2.5 s JVM startup (measured) | 17-18 ms wall including process start (measured) |
| 4,096 x 4,096 export (65,536 chunks) | ~70 s on 16 cores (extrapolated) | 1.40 s wall on 16 threads (measured) |
| 38,000 x 56,000 map (8.31 M chunks) | ~2.5 h on 16 cores and cannot load in practice (extrapolated) | ~3.0 min on 16 threads, ~150 MB peak RSS (extrapolated) |
| Export and verification | GUI-centric | CLI, library, GUI and HTTP API, plus a `merna verify` block-for-block check against the input maps |
| Scripting | WorldPainter's own scripting | Rhai script pipelines; also emits WorldPainter (`wpscript`) scripts |
| Ecosystem maturity | Years of community, plugins and tutorials | Active development in Rust; CLI, library, GUI and HTTP API from one codebase |

WorldPainter figures are documented or extrapolated, not re-measured for this table; merna's are
measured on one 8-core / 16-thread Windows machine with a release build (December 2026). See
[Benchmarks](#benchmarks) for the full tables and caveats.

---

## Quick start

Build once from the repository root (Rust 2021 edition; developed with rustc 1.101.0; see
[Install and build from source](#install-and-build-from-source) for requirements and platform
notes):

```powershell
cargo build --release
```

That writes `target\release\merna.exe` (CLI and HTTP API) and `target\release\merna-gui.exe`
(desktop editor). The examples below use PowerShell on Windows; on Linux and macOS drop `.exe` and
use forward slashes.

**Open the editor**

```powershell
.\target\release\merna-gui.exe
```

`merna gui` (or `merna-gui` directly) opens the same window. Pass `--maps DIR --out DIR` to
open a scene with the output prefilled. In a terminal, `merna` with no arguments prints the
command list — the desktop app always opens explicitly via `merna gui`.

The 2D map preview is shaded by a compute shader when the window runs on a discrete GPU with
OpenGL 4.3+ (the editor requests the high-performance GPU on hybrid laptops and shows
`2D preview: GPU (…)` at the bottom of the side panel). Integrated GPUs, older drivers and
software renderers keep the CPU preview (`2D preview: CPU (…)`). Set `MERNA_PREVIEW=cpu` to
force the CPU path, or `MERNA_PREVIEW=gpu` to try the GPU path on any GL 4.3+ device.

**From data (GeoTIFF, GeoJSON, Shapefile to world)**

```powershell
.\target\release\merna.exe build examples\synthetic\scene.toml --out out\synthetic
.\target\release\merna.exe export --maps out\synthetic --out saves\synthetic --verify
```

Copy `saves\synthetic` into your Minecraft saves folder (`%APPDATA%\.minecraft\saves\`) and open
it in Minecraft Java Edition 1.18.2 or newer.

**From a script**

```powershell
.\target\release\merna.exe script run examples\coast.rhai
```

Builds a 512 x 512 coastline from nothing, saves the maps, exports and verifies the world. Relative
paths in a script resolve against the script's folder, so the example writes `examples\out\coast`
and `examples\out\coast-world`. `merna script check examples\coast.rhai` lists the steps without
writing anything.

**Verify or write a datapack**

```powershell
.\target\release\merna.exe verify --maps out\synthetic --world saves\synthetic
.\target\release\merna.exe datapack --maps out\synthetic --out out\synthetic-pack
```

These commands were checked against the current tree. `merna --help` lists every subcommand, and
each one has `--help`.

---

## What it can do

**Surface**

- Height (raise, lower, flatten, smooth), water (fill, dry), ten surface materials, biomes, trees
  (oak, birch, spruce, mixed or imported models) and stamped structures on a zoomable 2D map with a
  live 3D orbit view.
- Brushes, an eraser, undo/redo, and a pixel-aligned 2D viewport that stays crisp when zoomed in.
- Global operations on a top bar: resize the canvas, cut/crop on a per-chunk grid (click or drag
  to select, invert, close the gap, fill flat or crop), smooth, sharpen, terrace, noise, erode,
  resample, and non-destructive layers (hide, opacity, reorder, merge) like an image editor's layer
  stack.
- Imported models: `.schem`, `.nbt`, `.schematic` and `.litematic` files painted as trees, stamped
  as structures, or wired into biomes as baked features (patches, models, trees).

**Underground**

- Deterministic 3D cave carving: cheese chambers, spaghetti tunnels, thin noodles or a mix, with a
  density, a bottom/top Y range and an optional lava level. Carving never removes the top two
  blocks of a column, so heightmaps, trees and structures stay valid.
- Cave biomes written only into the chunk sections between two Y levels, with the surface biome
  above them and a cave floor block (moss, dripstone, sculk, deepslate, stone, gravel, sand or
  nothing) at a chosen coverage.
- Presets in the biome editor: Lush caves (id 50), Dripstone caves (id 49), Deep dark (deepslate
  range, 1.18.2-safe floor) and Blank.
- Caves and underground biomes are off by default, so an untouched scene exports exactly the same
  bytes as before.

**Biome editor**

- Standalone view in the main window (no world needed): all 61 vanilla 1.18.2 biomes reproduced
  1:1, with colours, plant densities, a weighted ground mix, baked features, structures, the
  Underground tab and custom 16 x 16 blocks.
- Live seeded 3D generation preview of the biome's ground mix, features and models, with a seed
  loop.
- Save the result as a paintable map scene or as a generating Minecraft Java 1.18.2 datapack with
  an optional resource pack.

**Data input**

- `merna build` reads a `scene.toml`: GeoTIFF rasters, GeoPackage/GeoJSON/Shapefile vectors, CRS
  handling (WGS84, Web Mercator, UTM), hydrology, two-pass material and biome rules, and custom
  palettes. GeoTIFF to Minecraft terrain from a heightmap, driven by a descriptor instead of a
  one-off script.
- River flowline rules: every channel is at least two blocks wide; small streams (channels with a
  `q_field` at or below `stream_q_max`, default 30 m³/s of mean annual flow — classified by
  discharge, not by Strahler order) are carved as a dry bed one block deep with a single water source
  block at the upstream head of each branch, so the game fills the stream on load; and a graded bank
  ramp (`bank_ramp` cells at `bank_slope` blocks per cell) blends the river surface up into steep
  valley sides and canyon walls instead of leaving a vertical cut. The exporter schedules a water
  fluid tick on the surface block of every water column, so all generated water starts flowing as
  soon as its chunk is loaded.
- **River conversion…** (top bar, **Global ops**) turns real hydrology data — or the terrain itself —
  into rivers, streams and lakes across the whole map, with a live whole-map preview and one undo
  step per dialog session. A **Dataset used** dropdown picks the profile: NHDPlus HR, HydroSHEDS /
  HydroRIVERS, OpenStreetMap, MERIT Hydro / Basins, DEM only (derive), Custom, or Auto-detect, which
  inspects the loaded files and fills in that profile's field mappings and defaults. Every field
  mapping (flowlines, discharge and its unit ×cfs / m³/s / upstream km², order, filters, stream
  attribute filter, width, lakes and flooded areas) and every setting stays editable, and settings
  that need data the current dataset does not have are greyed out with a reason instead of hidden.
  The georeference is prefilled from the scene's `meta.json` / `meta.js`; presets (Mountain streams,
  Canyon, Lowland, Dry washes) change only the channel shape and classification; the configuration
  is saved as `rivers.json` next to the scene. Preview and Apply share the same engine as
  `merna build` (see `docs/scene-building.md`).
- `examples/synthetic` is a complete self-contained example (generated DEM, three river reaches and
  a lake; the main stem is water, the two small tributaries become head-sourced streams).

**Scripting**

- Deterministic, sandboxed Rhai pipelines (`merna script run`): heights, noise, filters, materials,
  biomes, trees, structures, features, custom block textures, saves, datapacks and exports.
- `merna script show` prints the canonical TOML; `merna script emit` writes a WorldPainter
  (`wpscript`) script and a heightmap PNG.

**Output**

- Playable Minecraft Java worlds (`level.dat` + `region/r.x.z.mca`) in the 1.18 Anvil chunk format
  (`DataVersion` 2860), tagged for any target from 1.18.2 to 1.21.8.
- A Minecraft world generation datapack 1.18.2 (`pack_format` 9) from the same scene: per-biome
  JSON, configured/placed features, one custom dimension per biome with painted sea level and
  surface rules, plus `resourcepack/` for custom block textures.
- Block-for-block verification with `merna verify` (blocks, heightmaps, biome cells) and optional
  comparison against a reference world.

**Interfaces**

- CLI (`merna`), desktop editor (`merna-gui`), HTTP API (`merna serve`), Rust library
  (`merna-core`, `merna-build`, `merna-script`), and the same engine behind all of them.

---

## Feature previews

### The world editor

![the merna world editor](docs/gui-editor.png)

The merna world editor over the same engine. The side menu is a collapsible strip with four
entries — **World editor**, **Model review**, **Export a maps folder** and **Biome editor**;
**<<** hides it to a compact logo plus **>>** toggle (it also collapses by itself when you open the
World or Biome editor) and the logo or **>>** brings it back:

* **World editor** — create a flat world or load a scene folder, then paint with brushes on a
  zoomable, pannable 2D viewport with undo/redo and a live shaded preview. Tools: **Height**
  (raise/lower/flatten/smooth), **Water** (fill/dry), **Material** and **Biome** (paint any of the
  ten surface materials or any biome in the scene), **Trees** (paint oak/birch/spruce/mixed, or
  imported models), **Structures** (stamp an imported `.schem`/`.litematic`) and an eraser. The 2D
  view is pixel-aligned so zoomed-in blocks stay crisp. **Split view (2D + 3D)** puts the painting
  map on the left and a read-only 3D orbit view on the right (drag the divider; half the width by
  default). The 3D side draws the painted terrain and water with your installed Minecraft textures
  if available (or a loaded resource pack), tinted per biome, plus the biome's baked features
  (surface patches, trees and schematic models) placed by the same scatter rules the exporter
  uses; drag to orbit, right-drag to pan, wheel to zoom. By default the height axis is scaled
  automatically (up to 8×) so wide, low maps read as terrain instead of flat slabs; **View
  settings** has **Auto height scale**, a manual **Height scale** slider (1.0 is true 1:1:1),
  **Minecraft textures** and **Lighting**, and the overlay shows the scale in use. Both viewports
  address the whole map at any size, including multi-thousand-block band maps: the 2D viewport
  renders only the block rectangle currently on screen (one texel per block when zoomed in), and
  the 3D viewport cuts the map into tiles, culls every tile outside the camera frustum so blocks
  out of view are never turned into geometry, and picks a per-tile level of detail that reaches
  block resolution as you zoom in. The **Caves** collapsible in the side panel carves
  deterministic 3D caves into the exported world: cheese chambers, spaghetti tunnels, thin noodles
  or a mix, with a density slider, a bottom/top Y range and an optional lava level. Carving keeps
  the top two blocks of every column solid, so heightmaps, trees and structures stay valid, and it
  is off by default, so an untouched scene still exports exactly the same bytes as before.
  A **top bar** above the viewport collects the global operations: **Resize…** (grow or shrink the
  canvas, with the old map placed at an offset and the new area stretched, tiled or filled with a
  chosen height, material and biome, plus an optional per-chunk cut applied before the resize),
  **Cut / Crop…** (pick whole 16 × 16 chunks on a grid — click or drag to select, with Select all,
  Clear and Invert selection — then close the gap, fill the selected chunks flat, or crop the map
  down to their bounding box; unselected chunks inside a crop box are flattened), **Smooth…** and
  **Global ops** menu (resize, cut/crop on a chunk grid, smooth, sharpen, terrace, noise, erode,
  **River conversion…** and **Resample map…** to scale the whole map up or down — bilinear
  heights, nearest materials), and
  the **Layers** toggle with a **Layer actions** menu. Every operation is a single undo step and
  moves painted layers along.
  **Layers** work like an image editor's: brush strokes for height, water, material and biome go
  into the active layer instead of the map, layers composite live in both viewports, and each can
  be renamed, hidden, faded with an opacity slider, reordered, duplicated, cleared, merged down or
  merged into the map — all without touching the base terrain. Saving or exporting bakes the
  layers into the scene, so the scene on disk (and a plain `merna` export of it) is always
  self-contained.
* **Model review** — a rotatable, textured 3D view of an imported structure or tree, using your
  installed vanilla Minecraft textures automatically or a resource pack you load. Non-cube blocks
  (lanterns, chains, plants, carpets, slabs, stairs, walls, trapdoors, azalea, leaves) render as
  their real shapes with the correct face textures.
* **Export a maps folder** — the direct export front end: pick a maps folder, tune threads, compression,
  seed and level name, then export (optionally verifying block-for-block), with live progress.

### The biome editor

![the merna biome editor](docs/gui-biome.png)

The **Biome editor** opens as a view in the main window (not a separate window) and works without
loading a world: pick it in the side menu (or **Open biome editor** on the welcome screen) and merna
creates a scratch 128 × 128 *Biome workshop* map. Choosing **World editor** in the side menu returns
to the viewport on that same scene, so you can paint with the biomes you just designed. The pixel
editor for custom blocks still opens as its own small floating window on top.

The view is split into two halves (drag the divider to resize): the **top half** is itself split
into a top-down map of the generated plot on the left and the live seeded 3D preview on the right
(drag that divider too), and the **bottom half** holds the tools in Blender-style tabs, with the biome
picker (new, add underground..., duplicate, delete) and the save buttons pinned above them:

* **Identity** — name, namespace/key, numeric id and the vanilla biome preset (all 61 vanilla
  1.18.2 biomes, listed as `id name (category)`). Picking one sets its exact vanilla colours and
  registry id. Vanilla biomes lock their namespace and key; custom biomes are free to use
  `minecraft:` or their own namespace.
* **Colours** — grass, foliage and water under **Surface**, water fog, fog and sky under
  **Ambience**.
* **Features** — the plant/flower/tree densities, the biome's baked features (with density, spacing,
  priority and offset overrides) and **Add from densities**.
* **Structures** — the scene's imported structures, with **Import files...** and **Import folder...**
  (`.schem`, `.schematic`, `.litematic`, `.nbt`; copied into the scene's `schematics/` folder). The
  selected structure fills the top viewport, and **Add to this biome** wires it into the current
  biome as a dedicated Model feature with per-biome density, spacing, priority and offset overrides
  plus rotation, mirror, surface, slope and water-rule settings.
* **Ground** — the weighted ground mix (smooth clumps or rough speckle), **Apply ground mix** and
  **Scatter trees**.
* **Underground** — turns the biome into a cave biome: the exporter writes its id only into the
  chunk sections between **bottom Y** and **top Y**, and the chosen surface biome above them, so
  one column can be a normal surface biome at the top and a cave biome below. **Cave surface** picks
  the block that lines carved caves (moss, dripstone, sculk, deepslate, stone, gravel, sand or
  nothing) and **surface coverage %** how much of it gets that block. The **Preset** row fills the
  biome in place with **Lush caves** (id 50, moss floor, Y -64..32), **Dripstone caves** (id 49,
  dripstone floor, Y -64..40), **Deep dark** (dark colours, deepslate range, 1.18.2-safe floor) or
  **Blank** (keep the look, only go underground); **Add underground...** in the picker header adds
  the same presets as new biomes.
* **Blocks** — your custom 16 × 16 blocks and the button that opens the pixel editor.
* **Catalog** — the shared feature catalog (patches of weighted block states, schematic models,
  built-in trees), which lists your custom blocks as `custom:<name>`.
* **Seeded 3D generation preview** — a 64 × 64 plot generated from the biome's ground mix, terrain
  noise, patches, trees and schematic models with the same deterministic scatter helpers the
  exporter uses. **New seed** rerolls it, **Loop seeds** cycles a fresh seed every 1.5 seconds;
  left-drag orbits, right-drag pans and the wheel zooms. The preview fills the top half, stays
  visible while you edit any tab, is cached and rebuilds only when the style, seed, feature catalog
  or custom textures change. On the **Structures** tab it swaps to a preview of the selected
  structure on a flat pad.
* **Custom blocks (16 × 16 pixel editor)** — a dedicated window with Pencil, Eraser, Flood fill and
  Picker tools, a 24-colour palette, custom colour picker, hover outline, undo, clear and right-drag
  erase. Saving stores the RGBA PNG as `textures/<name>.png` plus a `meta.textures` entry (name,
  file, average colour, base block) and registers `custom:<name>`. Reference it from any patch
  feature; previews tint it with the painted average colour. On export the block uses its chosen
  vanilla **base** block state, so the scene always exports cleanly; **Save datapack** writes a
  `resourcepack/` beside the datapack so the painted texture can be enabled in game.
* **Save map scene** — writes the usual paintable scene folder (`height.png`, `water.png`,
  `materials.png`, `biomes.png`, `meta.json`, `textures/`, `schematics/`), which the editor and
  `merna export` turn into a Minecraft world as usual.
* **Save datapack** — writes a Minecraft Java **1.18.2** datapack (`pack_format` 9) that
  *generates* from the editor definitions: `data/<namespace>/worldgen/biome/<path>.json` with
  colours, climate, category and feature list. A vanilla-namespace biome whose colours still match
  its preset is written as the **exact vanilla 1.18.2 biome JSON** (effects, mood/music, spawners,
  spawn costs, carvers and all feature steps); merna's own placed features are appended to the
  vegetation step, and edited colours override only the effect colours. Custom biomes get the
  generated 11-step definition. Also writes `data/merna/worldgen/configured_feature/*.json` and
  `placed_feature/*.json` for patches and trees (the built-in `merna:` tree configs), one custom
  dimension per biome under `data/merna/dimension/` using the pack's own
  `merna:overworld_like` dimension type (vanilla overworld noise settings, biome fixed), and a
  `README.txt` with usage and limitations. When the scene is saved, the dimension also carries the
  painted **sea level** and per-biome **surface rule** sampled from the map (top layers, subsurface
  filler, bedrock floor). Custom block textures are written to `resourcepack/` automatically.

### Creating and opening worlds

![the New world dialog](docs/gui-new-world.png)

A new world is a flat map of a chosen size, base height, material and biome; an existing scene folder
can be loaded instead, or a maps folder dropped on the window.

### Export and verification

![merna-gui after exporting the coast example with Verify after export ticked](docs/gui.png)

The export report shows regions, chunks, output size, compressed payload and elapsed time, and the
verification result when **Verify after export** is ticked or a reference world is set.

![merna-gui during a 4096x4096 export](docs/gui-progress.png)

Live progress during a 4096 × 4096 export from the world editor, with **Cancel** (stops after the
current region).

---

## How to use it

### 1. The command line, end to end

```powershell
# 1. build the four maps from data (or point the next step at any maps folder)
merna build examples\synthetic\scene.toml --out maps\synthetic
# 2. export them as a playable world, checking it block for block
merna export --maps maps\synthetic --out worlds\synthetic --verify
# 3. or re-check an existing world without exporting
merna verify --maps maps\synthetic --world worlds\synthetic
# 4. or write a generating 1.18.2 datapack (plus resourcepack/) from the same scene
merna datapack --maps maps\synthetic --out out\synthetic-pack
```

`--maps` is a directory with `height.png`, `water.png`, `materials.png`, `biomes.png` (optionally
`trees.png`) and `meta.js`/`meta.json`. `--out` is created if needed and receives `level.dat` and
`region\r.x.z.mca`. To play the result, copy the output directory into your Minecraft saves folder
(e.g. `%APPDATA%\.minecraft\saves\<name>`) and open it in Minecraft Java Edition 1.18.2+.

Subcommands (every one has `--help`):

```text
merna build        scene.toml [--out DIR]              Build the four maps from data
merna export       --maps DIR --out DIR [options]      Export a scene into a playable world
merna verify       --maps DIR --world DIR [--ref DIR]  Check an exported world
merna datapack     --maps DIR --out DIR [--json]       Write a 1.18.2 worldgen datapack (+ resourcepack/)
merna script       run|check|show|emit FILE.rhai       Apply, inspect or translate a scene script
merna bench        --maps DIR [--levels 1,3,6,9]       Benchmark compression levels
merna info         --maps DIR                          Show scene metadata and map dimensions
merna schem        FILE [--json]                       Inspect a .schem / .nbt / .schematic / .litematic model
merna serve        [--addr 127.0.0.1:7878]             Run the HTTP API server
merna gui          [--maps DIR] [--out DIR]            Open the desktop GUI
merna completions  <shell>                             Print shell completions
merna help | version
```

Common `export` flags: `--threads N`, `--compression 1..12` (default 6), `--region X,Z` /
`--range X1,Z1,X2,Z2` (partial export), `--force` (re-export; otherwise existing regions are
skipped so a rerun resumes), `--seed`, `--name`, `--spawn`, `--mc-version` (1.18.2 … 1.21.8 or
`latest`), `--trees KIND[:PERCENT]` (`none`/`oak`/`birch`/`spruce`/`mixed`, default 4 %, or the
scene's `meta.trees` when set; `--trees none` turns trees off), `--mtime` (fixed Unix-seconds
timestamp), `--verify`, `--dry-run`, `--json`, `--quiet`. Run `merna export --help` for the full list.

Exports are deterministic: the same maps and options always produce the same blocks, and the world
seed defaults to the scene id, so no `--seed` is needed to reproduce one. Adding `--mtime 0` also
pins the region chunk timestamps and `level.dat` `LastPlayed`, so two machines produce
byte-for-byte identical files.

### 2. A script

A `.rhai` script builds the maps from nothing, then saves and exports them in one pass:

```powershell
merna script run   examples\coast.rhai   # build, save, export and verify a 512x512 coastline
merna script check examples\coast.rhai   # list the steps, write nothing
merna script show  examples\coast.rhai   # the same pipeline as canonical TOML
merna script emit  examples\coast.rhai   # emit it as a WorldPainter (wpscript) script
```

`script run` resolves relative paths against the script's folder, so the example writes
`examples\out\coast` (maps) and `examples\out\coast-world` (world).

Scripts are deterministic and sandboxed; see [`docs/scripting.md`](docs/scripting.md). The same
pipeline can declare the feature catalog, biome feature uses, custom block textures and a generating
datapack:

```rhai
let s = scene_new(#{ id: "biome", width: 128, height: 128, hoff: 64, base: 70 });
s.texture(#{ name: "mossy_rock", base: "minecraft:stone", color: [90, 140, 70] });
s.feature(#{ id: "moss", kind: "patch", density: 80, spacing: 1,
             blocks: [#{ name: "custom:mossy_rock", weight: 1 }], surfaces: ["stone"] });
s.feature(#{ id: "pines", kind: "tree", tree: "spruce", density: 50, spacing: 8 });
s.use_feature(#{ biome: "plains", feature: "moss" });
s.use_feature(#{ biome: "plains", feature: "pines", density: 25 });
s.save("out/biome");
s.datapack("out/biome-pack");   // data/ plus resourcepack/ for the custom block
```

### 3. Building a scene from data

`merna build` reads a descriptor and writes `height.png`, `water.png`, `materials.png`, `biomes.png`,
`meta.json` and `meta.js`:

```powershell
merna build scene.toml --out out\my_scene
merna export --maps out\my_scene --out saves\my_scene --verify
```

A complete, self-contained example is in `examples\synthetic\` (a generated DEM, a main river, two
small tributaries that become head-sourced streams and a lake). The full descriptor reference is in
[`docs/scene-building.md`](docs/scene-building.md).

### 4. As a library

```rust
use merna_core::{export, verify, ExportOptions, VerifyOptions};

fn main() -> Result<(), merna_core::MernaError> {
    let _report = export(&ExportOptions::new("maps/synthetic", "worlds/synthetic"), None, None)?;
    let check = verify(&VerifyOptions {
        maps: "maps/synthetic".into(),
        world: "worlds/synthetic".into(),
        reference: None, // or Some("reference/world".into())
        seed: None,      // the exporter's default seed
    })?;
    assert!(check.ok);
    Ok(())
}
```

The workspace has five crates: `merna-core` (streaming exporter, verifier, datapack writer and
model readers), `merna-build` (data to maps), `merna-script` (pipelines and an optional
WorldPainter `wpscript` emitter), `merna-cli` (command line + HTTP API) and `merna-gui` (desktop
editor).

The datapack writer is a library call too:

```rust
use merna_core::{write_datapack_with, DatapackOptions, SceneMeta};

fn write_pack() -> Result<(), String> {
    let meta = SceneMeta::load("maps/synthetic".as_ref())?;
    let report = write_datapack_with(
        "out/synthetic-pack".as_ref(),
        &meta,
        &DatapackOptions {
            scene_dir: Some("maps/synthetic".as_ref()), // fidelity + texture PNGs
            ..Default::default()
        },
    )?;
    assert!(report.biomes > 0);
    Ok(())
}
```

### 5. The HTTP API server

```powershell
merna serve --addr 127.0.0.1:7878
```

Then from another terminal:

```powershell
Invoke-RestMethod http://127.0.0.1:7878/health
Invoke-RestMethod -Method Post -Uri http://127.0.0.1:7878/export -ContentType application/json `
  -Body '{"maps":"C:\\path\\to\\scene","out":"C:\\path\\to\\world","force":true,"compression":6}'
Invoke-RestMethod "http://127.0.0.1:7878/status?id=1"
```

Each job runs on its own thread; jobs are kept in memory for the lifetime of the process, and errors
are JSON `{"error": "..."}` with 400 (bad options) or 404 (unknown job).

### 6. The desktop app

```powershell
merna-gui                                             # open the editor
merna-gui --maps C:\path\to\scene --out C:\path\to\world   # open a scene with the output prefilled
merna gui [--maps DIR] [--out DIR]                    # same, launched from the CLI
```

`merna` with no arguments prints the CLI command list; it never opens the GUI by itself. `merna gui`
returns immediately and detaches the window, so it never hangs a script or a terminal. The **Biome editor** entry in the side menu works without loading a
world. See [Feature previews](#feature-previews) for the editor tour.

### Minecraft versions and saves

A world tagged at or below your running game opens and is upgraded in place on first load; that is
the normal path at the default target (**1.18.2**). A world tagged *newer* than the running game is
refused, so raise the target only when you need a specific tag:

```powershell
merna export --maps maps\my_scene --out out\my_scene --mc-version 1.21.5
```

Every listed release (1.18.2 → 1.21.8) is exported and verified block-for-block in the test suite;
opening each export in the matching Minecraft release is not exercised automatically.

---

## Benchmarks

The numbers below are one reference machine's measurements for representative workload shapes, not a
hardware guarantee. The **memory bound is the design**; the speed numbers scale with the machine.

### Requirements

| | minimum | recommended |
|---|---|---|
| **OS** | 64-bit Windows 10/11, Linux or macOS | any of these |
| **CPU** | 2 cores | 4+ physical cores (8+ logical); threads scale near-linearly to memory bandwidth |
| **RAM** | 4 GB (small scenes) | 8–16 GB |
| **Disk** | any; ~4 KB per chunk on disk (≈0.9 KB payload) | SSD/NVMe (region files are written sequentially) |

**Reference machine:** 8-core / 16-thread x86-64 desktop (16 logical CPUs), 16+ GB RAM, Windows,
SSD, release build; measured December 2026. All numbers are self-reported by the maintainer.

### Scenarios — what kind of world, and what it costs

Times are wall clock at compression level 6 on the reference machine (16 threads); output is the
region-file size on disk, RAM is peak RSS. The last two rows are extrapolated from the measured
throughput.

| scenario (what you're building) | map (blocks) | chunks | regions | time | output | RAM |
|---|---|---|---|---|---|---|
| Spawn / brush test | 256 × 256 | 256 | 1 | ~17 ms | ~1 MB | a few MB |
| Single-region survival map | 1,024 × 1,024 | 4,096 | 4 | ~0.1 s | ~16 MB | ~5 MB |
| Island / city | 2,048 × 2,048 | 16,384 | 16 | ~0.4 s | ~64 MB | ~10 MB |
| Large build / adventure map | 4,096 × 4,096 | 65,536 | 64 | 1.4 s | 257 MB | 29 MB |
| Continent-scale terrain | 11,596 × 3,420 | 155,150 | 161 | 3.3 s | 637 MB | 47 MB |
| Mega map | 38,000 × 56,000 | 8.31 M | ~9,000 | ~3 min | ~32 GB | ~150 MB |

### Measured detail (reference machine)

| workload | threads | level | core time | wall | throughput | output | peak RSS |
|---|---|---|---|---|---|---|---|
| 256 × 256 | 16 | 1 | 8.3–9.7 ms | 17–18 ms | 26–31 k chunks/s | 1.01 MB | — |
| 256 × 256 | 16 | 6 | 8.2–9.3 ms | 17–18 ms | 28–31 k chunks/s | 1.01 MB | — |
| 256 × 256 | 16 | 9 | 8.8–11.5 ms | — | 22–29 k chunks/s | 1.01 MB | — |
| 256 × 256 | 1 | 6 | 22.2–29.4 ms | — | 8.7–11.5 k chunks/s | 1.01 MB | — |
| 4,096 × 4,096 | 16 | 1 | — | 1.10 s | 59.6 k chunks/s | 257 MB | 29 MB |
| 4,096 × 4,096 | 16 | 6 | — | 1.40 s | 46.7 k chunks/s | 257 MB | 29 MB |
| 4,096 × 4,096 | 16 | 9 | — | 2.23 s | 29.4 k chunks/s | 257 MB | 28 MB |
| 4,096 × 4,096 | 1 | 6 | — | 6.70 s | 9.8 k chunks/s | 257 MB | 26 MB |
| 11,596 × 3,420 | 16 | 1 | 2.35 s | — | 65.9 k chunks/s | 637 MB | — |
| 11,596 × 3,420 | 16 | 6 | 3.28 s | 3.3 s | 47.3 k chunks/s | 637 MB | 47 MB |
| 11,596 × 3,420 | 4 | 6 | 5.31 s | — | 29.2 k chunks/s | 637 MB | 44 MB |
| 11,596 × 3,420 | 1 | 6 | 20.29 s | — | 7.6 k chunks/s | 637 MB | 42 MB |

### Memory

Memory is the part that holds up under scrutiny. The exporter holds one 512-row band of the four
rasters, per-thread scratch and one region's compressed chunks. Nothing grows with map *height*, and
width costs 4 bytes × 512 rows × width (8 MB of bands at 4,096 wide, ~112 MB at 56,000 wide).

| scene | peak RSS (measured) |
|---|---|
| 256 × 256 | a few MB |
| 4,096 × 4,096 (65,536 chunks) | 26–29 MB |
| 11,596 × 3,420 (155,150 chunks) | 42–47 MB |

A 38,000 × 56,000 map needs only ~150 MB of bands and scratch — against the tens of GB of world and
tile objects a comparable WorldPainter scene needs, which is why the full map exports at all.

### Disk and payload

Output is ~3.9 KB/chunk on disk, but Anvil rounds every chunk up to a 4 KiB sector, so most of the
file is unused padding (76–78 % on the large scene): that is the format, not something merna can
pack away. The compressed payload for the 11,596 × 3,420 scene is 147.6 MiB at level 1, 141.3 MiB at
level 6 and 136.0 MiB at level 12 — compression level barely moves the file size at this scale.
Quote `payload_bytes` (in `export`, `bench`, `--json` and the GUI) when on-disk size matters. Region
files are written sequentially, so an SSD/NVMe is recommended; a slower disk, a network share or an
on-access virus scanner will cap large exports.

### How the numbers vary by machine

* **Cores.** `--threads` defaults to all logical CPUs. Scaling is near-linear until memory bandwidth,
  libdeflate or disk saturates: the 4,096² level-6 export went from 6.70 s on 1 thread to 1.40 s on
  16 (4.8×, not 16×). More physical cores help; SMT helps less.
* **Single-thread speed.** A chunk costs ~85 µs of CPU at level 6 (block fill, direct NBT,
  libdeflate). Faster or slower cores scale that roughly linearly, so CPU-time-per-chunk is the most
  portable metric.
* **RAM.** Bands cost width × 2 KiB, so RSS stays at tens of MB at 4,096² and ~150 MB at 56,000 wide,
  regardless of map height.
* **What the world looks like after Minecraft saves it.** Opening the world and letting the game save
  rewrites chunks in that release's format and whole region files: the payload usually grows, the
  padding share falls, and `region/` can gain `entities/` and `poi/` folders beside it.

### Versus WorldPainter

These are measured throughput numbers, not byte-identical worlds. WorldPainter's per-chunk cost
reflects its full editor model, and on small scenes its wall clock is dominated by fixed JVM/Swing
startup (2.48 s for a no-op on the reference machine), which merna does not pay.

| dimension | WorldPainter | merna | fold | basis |
|---|---|---|---|---|
| CPU per chunk | ~17 ms | ~21 µs (16 threads, L6) / ~85 µs (1 thread) | ~800× / ~195× | measured on the same machine |
| 256 × 256 scene, wall incl. startup | 6.36–7.70 s | 17–18 ms | ~350–450× | measured; mostly JVM startup on the WorldPainter side |
| 4,096 × 4,096 (65,536 chunks) | ~70 s on 16 cores | 1.40 s wall | ~50× | WorldPainter side extrapolated |
| 8.31 M chunks (38k × 56k, ~32 GB output) | ~2.5 h on 16 cores, **and cannot load** | ~3.0 min on 16 threads | feasible vs infeasible | both extrapolated |
| RAM, 4,096² scene | ≥250 MB per export thread + world/tile objects | **29 MB** measured peak RSS | ~10–30× less | WorldPainter figure is documented, not measured here |

merna needs roughly 200× less CPU per chunk on one thread (800× on 16); its small-scene wall-clock
advantage is mostly WorldPainter's fixed startup, and the large-map folds are extrapolations. What
needs no extrapolation is memory: tens of megabytes against gigabytes.

---

## Verification

`merna verify` reads an exported world back and checks it against the input maps:

- every block in every chunk column (against the maps, the palette and the scene metadata);
- every heightmap stored in the chunk;
- every biome cell;
- optionally a reference world (`--reference DIR`) on top height, top block, water and biomes, with
  mesa strata skipped where WorldPainter's per-import random seed cannot be reproduced.

`merna export --verify` runs the same check right after exporting, and `merna verify --json`
prints the report as JSON. A run on the synthetic example prints:

```text
verify: OK  (180 world chunks / 180 map chunks, 0 missing, 0 extra)
  blocks checked: 17694720  mismatches: 0
  heightmap mismatches: 0   biome cells checked: 69120  mismatches: 0
  elapsed: 170 ms
```

The test suite exports and verifies synthetic arbitrary-size scenes (unaligned, non-square,
multi-region, partial bands) and checks the target tag of every listed release from 1.18.2 to
1.21.8. Cave carving and underground biomes are verified too: the verifier re-carves with the world
seed and accepts any cave or floor block inside the carved band.

---

## Status & scope

**Working and tested**

- Streaming exporter: 1.18 Anvil chunks (`DataVersion` 2860) for every target tag from 1.18.2 to
  1.21.8, arbitrary map sizes, resume/skip of existing regions, region and range filters, cancel,
  progress and JSON reports.
- Verifier: world-vs-maps and world-vs-reference-world.
- Data builder (`merna build`): GeoTIFF rasters, GeoPackage/GeoJSON/Shapefile vectors, hydrology,
  material and biome rules, palettes.
- Rhai scripting (`merna script run|check|show|emit`), including datapack and export steps.
- Datapack writer (`merna datapack`, the editor's **Save datapack**): biome JSON, features,
  dimensions with painted fidelity, and a resource pack for custom block textures.
- World editor, biome editor, cave carving and underground biomes, model review, the 16 x 16 pixel
  editor and the HTTP API (`merna serve`).
- Windows installer/uninstaller (`install.cmd`, `merna install` / `merna uninstall`): per-user copy
  into `%LOCALAPPDATA%\Programs\merna`, user `PATH`, Start Menu shortcut and Apps entry.
- Large-map viewports: the 2D preview and 3D view address the full map at full detail (e.g. an
  11,596 x 3,420-block band map), with screen-space per-tile level of detail and frustum culling in
  3D so blocks outside the view are never meshed.
- `cargo test --workspace` covers the core, builder, script, CLI and editor paths.

Bug reports and benchmark reproductions are welcome (see [Contributing](#contributing)).

---

## Install and build from source

Requirements: a stable Rust toolchain (edition 2021; developed with rustc 1.101.0). From the
repository root:

```powershell
cargo build --release
```

That produces `target\release\merna.exe` (CLI + HTTP API) and `target\release\merna-gui.exe`
(GUI), without `.exe` on Linux/macOS. Install both onto your `PATH`:

```powershell
cargo install --path crates\merna-cli --force
cargo install --path crates\merna-gui --force
```

Prebuilt Windows x64 binaries are attached to the
[latest release](https://github.com/honsda/merna/releases/latest)
(`merna-A0.1-windows-x64.zip`, with `SHA256SUMS.txt`); you can also build from source with the
commands above. Keep the repository's `brushes\` folder next to `merna-gui.exe` when packaging the
editor so the example brushes are found (the editor also loads `brushes\` from the working
directory and the scene folder).

### Windows installer

Unzip `merna-A0.1-windows-x64.zip`, then double-click `install.cmd` (or run `merna.exe install`).
It is a per-user install and needs no administrator rights:

- copies `merna.exe`, `merna-gui.exe`, `brushes\`, `examples\`, `LICENSE` and `NOTICE` into
  `%LOCALAPPDATA%\Programs\merna`;
- puts that folder first on your user `PATH` (written to `HKCU\Environment`, keeping the existing
  value's type and entries, and broadcasting the change to open programs);
- adds a **merna** shortcut to the Start Menu that opens the editor;
- registers a **merna A0.1** entry under Settings > Apps (Uninstall);

Open a new terminal after installing so it picks up the new `PATH`, then run `merna --version`
from any folder (`merna A0.1`). From that terminal `merna` is the CLI and `merna gui` (or
`merna-gui`) opens the editor.

```powershell
merna install --dir D:\Tools\merna   # install somewhere else
merna install --no-path              # do not touch PATH
merna install --no-shortcut          # no Start Menu shortcut
merna uninstall                      # remove files, PATH entry, shortcut and Apps entry
merna uninstall --keep-path          # keep the PATH entry
```

`MERNA_NO_PAUSE=1` makes `install.cmd` exit without waiting for a key press (for scripted
installs). `merna uninstall` deletes its own executable at exit and reports which items it removed.
Running the installer again replaces an existing install in place.

The examples use Windows/PowerShell. On Linux and macOS the binaries are `target/release/merna`
(no `.exe`), paths use forward slashes, and the saves folder is `~/.minecraft/saves` instead of
`%APPDATA%\.minecraft\saves`. Shell completions exist per shell:
`merna completions bash|zsh|fish|powershell|elvish`.

Windows builds and tests run in CI ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)). Linux
and macOS are supported by the code but are not exercised automatically.

The Windows executables embed the app icon (`assets/merna.ico`), a version resource and an
application manifest (`asInvoker`, long-path aware, UTF-8 console code page for the CLI, per-monitor
DPI for the GUI). To sign a build with your own Authenticode code-signing certificate (an OV/EV
certificate or an Azure Trusted Signing profile), run:

```powershell
.\scripts\sign-windows.ps1 -Pfx certs\merna.pfx -Files dist\merna-<release>\merna.exe, dist\merna-<release>\merna-gui.exe
```

`-Thumbprint <sha1>` signs with a certificate already installed in `CurrentUser\My`; the script adds
an RFC 3161 timestamp and runs `signtool verify /pa`. On macOS, distribute a Developer ID signed and
notarized app bundle (Apple does not accept Authenticode); Linux binaries need no signing.

---

## Documentation

- [`docs/scripting.md`](docs/scripting.md) — the Rhai pipeline API, canonical TOML and the
  WorldPainter (`wpscript`) mapping.
- [`docs/scene-building.md`](docs/scene-building.md) — `scene.toml` reference: rasters, vectors,
  hydrology, rules, palette and biomes.
- [`docs/worldpainter-analysis.md`](docs/worldpainter-analysis.md) — what WorldPainter does, why it
  is slow, what merna does instead, and the mesa/noise port notes.
- CLI reference: `merna <command> --help` for every subcommand (`export`, `build`, `verify`,
  `datapack`, `script`, `bench`, `info`, `schem`, `serve`, `gui`, `completions`, `install`,
  `uninstall`).
- Library reference: `cargo doc --workspace --no-deps --open`, plus the library examples in
  [How to use it](#how-to-use-it).

---

## Contributing

- **Bug reports:** open an issue with the command you ran, the `--json` report (or the verify
  output), and what you expected. Scene sizes and the Minecraft target version help.
- **Benchmark reproductions:** run `merna bench --maps DIR --json` or the scenarios in
  [Benchmarks](#benchmarks), and share the machine, map size, wall time, peak RSS and date.
- **Pull requests:** keep `cargo test --workspace` green and add a test for behaviour changes.
  Small, focused changes are easiest to review.
- **License of contributions:** by contributing you agree your changes are released under
  AGPL-3.0-only (see [License](#license)).

GitHub issues are the place to ask questions and share results.

---

## License

merna is free software under the **GNU Affero General Public License, version 3 only**
(`AGPL-3.0-only`). [`LICENSE`](LICENSE) holds the verbatim AGPL v3 text and [`NOTICE`](NOTICE) holds
the copyright and notice lines. Every crate in the workspace (`merna-core`, `merna-build`,
`merna-script`, `merna-cli`, `merna-gui`) declares `license = "AGPL-3.0-only"`.

What that means in practice:

* **Free to use, modify and share** for any purpose, including commercial projects and selling
  copies. The software is provided "as is", without warranty of any kind.
* **Forks stay open.** If you distribute a modified version, you must publish its source under the
  same license.
* **Network services too.** If you let other people use a modified version over a network, for
  example a hosted `merna serve`, they must be able to get its source under the same license.
* **Keep the notices.** Distributed copies and forks keep the copyright and license notices.
* **Forks should rebrand.** The merna name and logo identify the original project; modified
  versions should use their own name.
* Copies distributed before this license took effect were released under the MIT License; that
  grant is not revoked for those copies.

**Third-party attribution.** WorldPainter (<https://github.com/Captain-Chaos/WorldPainter>, GPL-3.0)
was used as a **reference implementation for comparison only** — analyzed at commit `8e3329a`,
version 2.27.2-SNAPSHOT. **No WorldPainter code was copied** (its GPL license does not apply here).
The mesa strata and Perlin arithmetic were ported from the published algorithm and verified against
the installed WorldPainter jars as an oracle. merna's own bundled `level.dat` template is a
WorldPainter export of a 1.20.5 world (`crates/merna-core/assets/level.dat`); it carries no
WorldPainter code and is patched at export time.
