<p align="center">
  <img src="docs/mernaicontext.png" alt="merna" width="320">
</p>

# merna

A from-scratch, streaming **Minecraft Java world builder** written in Rust: paint, script or derive
terrain from data, then export it as a playable Anvil world or as a generating 1.18.2 datapack.

---

## Overview

merna turns four equal-sized 8-bit PNG maps (height, water, materials, biomes) plus a small scene
descriptor into a playable Minecraft Java Edition world (`level.dat` + `region/r.x.z.mca`) directly —
no JVM, no external editor, no launcher. The same definitions also drive a Minecraft Java **1.18.2**
worldgen datapack, so a world can be played now and regenerated in game.

There are three ways to build the maps, all on the same engine:

* **From data** — `merna build` turns a `scene.toml` (GeoTIFF rasters, GeoPackage/GeoJSON/Shapefile
  vectors, material and biome rules) into the four maps, so a new dataset is a configuration file
  instead of a one-off script.
* **From a script** — a `.rhai` pipeline (`merna script run`) paints heights, noise, filters,
  materials, biomes, trees and structures from nothing, declares the feature catalog, per-biome
  feature uses and custom block textures, and can save, write a generating datapack and export,
  deterministically.
* **From the editor** — `merna-gui` is the full world workshop over the same engine: a split
  2D + 3D viewport (paint on the left, orbit the textured terrain, painted trees, stamped
  structures and baked biome features on the right), brush tools for height, water, material,
  biome, trees, structures and caves, a standalone **Biome editor** whose vanilla 1.18.2 biomes are
  reproduced 1:1 with a live seeded 3D generation preview, an **Underground** tab with cave biome
  presets, a textured 3D model reviewer and a 16 x 16 pixel editor for custom blocks.

What makes it different:

* **Any map shape.** Square or rectangular, aligned or unaligned to chunks and regions, a single
  region or hundreds.
* **Bounded memory.** The exporter streams one 512-row band of the four rasters at a time, so RSS is
  set by the map *width*, never by its area or height. A 38,000 × 56,000 map (8.31 M chunks, ~32 GB
  of world) is a batch job, not a load.
* **Verified output.** `merna verify` reads the world back and checks every block, every heightmap
  and every biome cell against the input maps, and optionally against a reference world.
* **No lighting pass.** Chunks are written in the 1.18 layout (`DataVersion` 2860) with proper
  paletted sections and heightmaps; singleplayer relights on load, so there is no lighting step to
  wait for.
* **Imported models.** `.schem`, `.nbt`, `.schematic` and `.litematic` files can be painted as trees
  or stamped as structures, and reviewed in a rotatable, textured 3D tab.
* **Caves and underground biomes.** Deterministic 3D carving (cheese chambers, spaghetti tunnels,
  noodles or a mix) with a density, Y range and optional lava level, plus cave biomes written only
  into the chunk sections between two Y levels with a cave floor block (moss, dripstone, sculk,
  deepslate, ...). Both are off by default, so an untouched scene still exports the same bytes.
* **Datapacks and resource packs.** `merna datapack` (and the biome editor's **Save datapack**)
  writes a Minecraft Java **1.18.2** worldgen datapack from a scene: per-biome JSON,
  configured/placed features for patches and trees, one dimension per biome with the painted sea
  level and sampled surface materials, plus a `resourcepack/` that retextures the base blocks of
  custom 16 x 16 blocks.
* **Version targets.** Minecraft Java **1.18.2 … 1.21.8** (`latest`); the `level.dat` is tagged for
  the chosen release while chunks stay in the one 1.18 format.

> **Status.** `merna-core` (library), `merna-build` (data → maps), `merna-script` (pipelines and an
> optional WorldPainter `wpscript` emitter), `merna-cli` (command line + HTTP API) and `merna-gui`
> (desktop world and biome editor) all work and are tested. Exports are verified block-for-block on
> synthetic arbitrary-size scenes and against reference worlds.

Docs:

- [`docs/scripting.md`](docs/scripting.md) — the scripting pipeline: Rhai API, canonical TOML, the
  WorldPainter (`wpscript`) mapping and what does not translate.
- [`docs/scene-building.md`](docs/scene-building.md) — building a scene from data: descriptor
  reference for rasters, vectors, hydrology, rules, palette and biomes.
- [`docs/worldpainter-analysis.md`](docs/worldpainter-analysis.md) — what WorldPainter does, why it is
  slow, what merna does instead, and the mesa/noise port notes.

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
  ten surface materials or any biome in the scene, plus the **Biome editor** view (listed in
  the side menu and usable without loading a world) that fills the main window and creates, duplicates and deletes biomes and edits the name, namespace and key,
  numeric id, colours, plant densities, a weighted ground mix and baked features — vanilla biomes
  keep their fixed namespace and key while custom biomes can use `minecraft:` or their own
  namespace; surface patches (grass,
  flowers), schematic models (boulders, ruins) and built-in trees, each with per-biome overrides and
  a scene-wide feature catalog; a negative offset sinks models into the ground), **Trees** (paint
  oak/birch/spruce/mixed, or imported models), **Structures** (stamp an imported
  `.schem`/`.litematic`), and an eraser. The 2D view is pixel-aligned so zoomed-in blocks stay
  crisp. **Split view (2D + 3D)** puts the painting map on the left and a read-only 3D orbit view
  on the right (drag the divider; half the width by default). The 3D side draws the painted
  terrain and water with your installed Minecraft textures if available (or a loaded resource
  pack), tinted per biome, plus the biome's baked features (surface patches, trees and schematic
  models) placed by the same scatter rules the exporter uses; drag to orbit, right-drag to pan,
  wheel to zoom. **View settings** toggles **Minecraft textures** and **Lighting** in both editors.
  The **Caves** collapsible in the side panel carves deterministic 3D caves into the exported world:
  cheese chambers, spaghetti tunnels, thin noodles or a mix, with a density slider, a bottom/top Y
  range and an optional lava level. Carving keeps the top two blocks of every column solid, so
  heightmaps, trees and structures stay valid, and it is off by default, so an untouched scene still
  exports exactly the same bytes as before.
* **Model review** — a rotatable, textured 3D view of an imported structure or tree, using your
  installed vanilla Minecraft textures automatically or a resource pack you load. Non-cube blocks
  (lanterns, chains, plants, carpets, slabs, stairs, walls, trapdoors, azalea, leaves) render as
  their real shapes with the correct face textures.
* **Export a maps folder** — the direct export front end: pick a maps folder, tune threads, compression,
  seed and level name, then export (optionally verifying block-for-block), with live progress.

### The biome editor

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
  Limitations: schematic model features are skipped and listed in the report; tree coverage is
  approximated by the pack's placed features, not the map's chunk-by-chunk decoration.

### Creating and opening worlds

![the New world dialog](docs/gui-new-world.png)

A new world is a flat map of a chosen size, base height, material and biome; an existing scene folder
can be loaded instead, or a maps folder dropped on the window.

### Export and verification

![merna-gui after an export and reference verification](docs/gui.png)

The export report shows regions, chunks, output size, compressed payload and elapsed time, and the
verification result when **Verify after export** is ticked or a reference world is set.

![merna-gui during a 4096x4096 export](docs/gui-progress.png)

Live progress during a 4096 × 4096 export, with **Cancel** (stops after the current region).

### Feature summary

| area | what you get |
|---|---|
| **CLI** | `build`, `export`, `verify`, `datapack`, `script`, `bench`, `info`, `schem`, `serve`, `gui`, `completions` |
| **Scripting** | deterministic, sandboxed `.rhai` pipelines (heights, noise, filters, materials, biomes, trees, structures, features, custom textures, datapacks); inspect, show as TOML or emit as a WorldPainter `wpscript` |
| **Data → maps** | GeoTIFF rasters + GeoPackage/GeoJSON/Shapefile vectors, CRS reprojection, hydrology, two-pass material/biome rules, custom palettes |
| **HTTP API** | `merna serve` exposes export/verify/status as JSON endpoints |
| **Editor** | brushes, biome editor with baked features (patches, models, trees), cave settings (cheese/spaghetti/noodle/mix, density, Y range, lava) and underground biomes, undo/redo, live 2D preview, 3D orbit view with baked features, model review with textures |
| **Biome workshop** | standalone biome editor (no world needed): live 3D generation preview on the top half with seed loop, Blender-style tabs below (Identity, Colours, Features, Structures, Ground, Underground, Blocks, Catalog), 16 x 16 custom block pixel editor, save as a paintable map scene or a generating 1.18.2 datapack with painted surface/water fidelity and a resource pack |
| **Verification** | world-vs-maps (blocks, heightmaps, biomes) and world-vs-reference-world |

---

## How to use it

### Build and install

Requirements: a stable Rust toolchain (edition 2021; developed with rustc 1.101.0). From the
repository root:

```powershell
cargo build --release
```

That produces `target\release\merna.exe` (CLI + HTTP API) and `target\release\merna-gui.exe` (GUI)
— without `.exe` on Linux/macOS. Install both onto your `PATH`:

```powershell
cargo install --path crates\merna-cli --force
cargo install --path crates\merna-gui --force
```

Prebuilt Windows x64 binaries are also shipped as `merna-v0.1.0-windows-x64.zip` on the releases
page (unzip and run; keep `brushes\` next to the executables).

The examples use Windows/PowerShell. On Linux and macOS the binaries are `target/release/merna`
(no `.exe`), paths use forward slashes, and the saves folder is `~/.minecraft/saves` instead of
`%APPDATA%\.minecraft\saves`. Shell completions exist per shell: `merna completions bash|zsh|fish|powershell|elvish`.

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
`latest`), `--trees KIND[:PERCENT]` (`none`/`oak`/`birch`/`spruce`/`mixed`, default 4 %), `--verify`,
`--dry-run`, `--json`, `--quiet`. Run `merna export --help` for the full list.

### 2. A script

A `.rhai` script builds the maps from nothing, then saves and exports them in one pass:

```powershell
merna script run   examples\coast.rhai   # build, save, export and verify a 512x512 coastline
merna script check examples\coast.rhai   # list the steps, write nothing
merna script show  examples\coast.rhai   # the same pipeline as canonical TOML
merna script emit  examples\coast.rhai   # emit it as a WorldPainter (wpscript) script
```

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

A complete, self-contained example is in `examples\synthetic\` (a generated DEM, three river reaches
and a lake). The full descriptor reference is in [`docs/scene-building.md`](docs/scene-building.md).

### 4. As a library

```rust
use merna_core::{export, verify, ExportOptions, VerifyOptions};

let report = export(&ExportOptions::new("maps/synthetic", "worlds/synthetic"), None, None)?;
let check = verify(&VerifyOptions {
    maps: "maps/synthetic".into(),
    world: "worlds/synthetic".into(),
    reference: None, // or Some("reference/world".into())
})?;
assert!(check.ok);
# Ok::<(), merna_core::MernaError>(())
```

Three crates do the work: `merna-core` (streaming exporter and verifier), `merna-build` (data to
maps) and `merna-script` (pipelines and an optional WorldPainter `wpscript` emitter).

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
    assert!(report.biomes > 0 && report.features > 0);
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
merna                                                 # no arguments: opens the GUI (help if not installed)
merna-gui --maps C:\path\to\scene --out C:\path\to\world   # open a scene with the output prefilled
```

`merna gui` (and the bare `merna` launcher) returns immediately and detaches the window, so it never
hangs a script or a terminal. The **Biome editor** entry in the side menu works without loading a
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

## Performance benchmarks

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
SSD, release build.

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

Read this as **for equivalent output, without lighting** — not as byte-identical worlds. merna writes
terrain, water, biomes and trees and leaves lighting out (`isLightOn = 0`); it has no layers,
annotations, custom-object sets or brush history, and WorldPainter's per-chunk cost includes all of
that plus its tile and object model. On small scenes WorldPainter's wall clock is dominated by fixed
JVM/Swing startup (2.48 s for a no-op on the reference machine), which merna does not pay.

| dimension | WorldPainter | merna | fold | basis |
|---|---|---|---|---|
| CPU per chunk | ~17 ms | ~21 µs (16 threads, L6) / ~85 µs (1 thread) | ~800× / ~195× | measured on the same machine; WorldPainter includes lighting and layers |
| 256 × 256 scene, wall incl. startup | 6.36–7.70 s | 17–18 ms | ~350–450× | measured; mostly JVM startup on the WorldPainter side |
| 4,096 × 4,096 (65,536 chunks) | ~70 s on 16 cores | 1.40 s wall | ~50× | WorldPainter side extrapolated |
| 8.31 M chunks (38k × 56k, ~32 GB output) | ~2.5 h on 16 cores, **and cannot load** | ~3.0 min on 16 threads | feasible vs infeasible | both extrapolated |
| RAM, 4,096² scene | ≥250 MB per export thread + world/tile objects | **29 MB** measured peak RSS | ~10–30× less | WorldPainter figure is documented, not measured here |

For terrain-only output merna needs roughly 200× less CPU per chunk on one thread (800× on 16); its
small-scene wall-clock advantage is mostly WorldPainter's fixed startup, and the large-map folds are
extrapolations. What needs no extrapolation is memory: tens of megabytes against gigabytes.

---

## Licensing

merna is **source-available** under the **GNU Affero General Public License, version 3 only**
(`AGPL-3.0-only`) plus the **Commons Clause License Condition v1.0**. See [`LICENSE`](LICENSE) for
the full text; every crate in the workspace (`merna-core`, `merna-build`, `merna-script`,
`merna-cli`, `merna-gui`) points at it with `license-file = "../../LICENSE"`.

What that means in practice:

* **Free to use, modify and share** for everything except selling merna — personal projects,
  modpacks, servers, schools and studios included. The software is provided "as is", without
  warranty of any kind.
* **No reselling.** You may not sell merna, a modified version, or a service whose value comes
  mostly from merna (such as paid hosting of `merna serve`).
* **Forks stay open.** If you distribute a modified version, or let other people use one over a
  network, you must publish its source under the same license.
* **Commercial licenses** for resale, paid hosting or embedding in a commercial product are
  available from the copyright holder on request.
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
