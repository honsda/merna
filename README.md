<p align="center">
  <img src="docs/mernaicontext.png" alt="merna" width="320">
</p>

# merna

A from-scratch, streaming **raster maps → Minecraft Java (Anvil) exporter** written in Rust. Feed it
four equal-sized 8-bit PNG maps (height, water, materials, biomes) plus a small scene descriptor and it
writes a playable Minecraft Java Edition world (`level.dat` + `region/r.x.z.mca`) directly — no JVM, no
WorldPainter `.world` files.

Three ways to get there, all on the same engine:

* **From data** — `merna build` turns a `scene.toml` (GeoTIFF rasters, GeoPackage/GeoJSON/Shapefile
  vectors, material and biome rules) into the four maps, so a new dataset is a configuration file
  instead of a one-off script.
* **From a script** — a `.rhai` pipeline (`merna script run`) paints heights, noise, filters,
  materials, biomes, trees and structures from nothing, deterministically, then saves and exports.
* **From the editor** — `merna-gui` is a small WorldPainter-style world editor over the same engine.

It works for **any map shape**: square or rectangular, aligned or unaligned to chunks and regions,
single-region or hundreds of regions. Memory is bounded by the map *width* (one band of rows at a
time), never by the map area or height.

> **Status.** `merna-core` (library), `merna-build` (data → maps), `merna-script` (pipelines and the
> WorldPainter emitter), `merna-cli` (`build`, `export`, `verify`, `script`, `bench`, `info`, `serve`,
> `gui`, `completions`), the HTTP API and the desktop GUI (`merna-gui`) all work. Exports are verified
> block-for-block against the input maps on synthetic arbitrary-size scenes and against WorldPainter
> reference worlds. See [Verification](#verification) and [Performance](#performance).

Docs:

- [`docs/scripting.md`](docs/scripting.md) — the scripting pipeline: Rhai API, canonical TOML, the
  WorldPainter (`wpscript`) mapping and what does not translate.
- [`docs/scene-building.md`](docs/scene-building.md) — building a scene from data: descriptor
  reference for rasters, vectors, hydrology, rules, palette and biomes.
- [`docs/worldpainter-analysis.md`](docs/worldpainter-analysis.md) — what WorldPainter does, why it is
  slow, what merna does instead, the mesa/noise port notes and fold calculations.

## Start it

Requirements: a stable Rust toolchain (edition 2021; developed with rustc 1.101.0). From the repository root:

```powershell
cargo build --release
```

That produces the executables in `target\release\` (on Linux/macOS without `.exe`):

- `merna.exe` — the command line tool and HTTP API;
- `merna-gui.exe` — the desktop GUI.

Install both onto your `PATH` (so `merna` and `merna-gui` work from any folder) with:

```powershell
cargo install --path crates\merna-cli --force
cargo install --path crates\merna-gui --force
```

The examples use Windows and PowerShell. The commands are the same on Linux and macOS: binaries
are `target/release/merna` (no `.exe`), paths use forward slashes, and the saves folder is
`~/.minecraft/saves` instead of `%APPDATA%\.minecraft\saves`. Completion scripts exist per
shell (`merna completions bash`, `zsh`, `fish`, `powershell`, `elvish`).

From here there are five ways to run it.

**1. The command line, end to end**

```powershell
# 1. build the four maps from data (or skip this and point the next step at any maps folder)
merna build examples\synthetic\scene.toml --out maps\synthetic
# 2. export them as a playable world, checking it block for block
merna export --maps maps\synthetic --out worlds\synthetic --verify
# 3. or re-check an existing world without exporting
merna verify --maps maps\synthetic --world worlds\synthetic
```

`--maps` is a directory with `height.png`, `water.png`, `materials.png`, `biomes.png` (optionally
`trees.png`) and `meta.js` (or `meta.json`). `--out` is created if needed and receives `level.dat`
and `region\r.x.z.mca`. To play the result, copy the output directory into your Minecraft saves
folder (e.g. `%APPDATA%\.minecraft\saves\<name>`) and open it in Minecraft Java Edition 1.18.2+.

The same flow in bash/zsh on Linux or macOS:

```sh
merna build examples/synthetic/scene.toml --out maps/synthetic
merna export --maps maps/synthetic --out worlds/synthetic --verify
merna verify --maps maps/synthetic --world worlds/synthetic
```

**2. A script**

A `.rhai` script builds the same maps from nothing, then saves and exports them in one pass:

```powershell
merna script run   examples/coast.rhai   # build, save, export and verify a 512x512 coastline
merna script check examples/coast.rhai   # list the steps, write nothing
merna script show  examples/coast.rhai   # the same pipeline as canonical TOML
merna script emit  examples/coast.rhai   # translate it to a WorldPainter (wpscript) script
```

Scripts are deterministic and sandboxed; see [Scripting](#scripting) and
[`docs/scripting.md`](docs/scripting.md).

**3. As a library**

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
maps) and `merna-script` (pipelines and the WorldPainter emitter). See [Library](#library).

**4. The HTTP API server**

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

**5. The desktop app (`merna-gui`)**

```powershell
merna                # no arguments: opens the desktop app (help text if merna-gui is not installed)
merna-gui
# or open a scene in the editor with the output prefilled:
merna-gui --maps C:\path\to\scene --out C:\path\to\world
# the same via the CLI (finds merna-gui next to merna.exe or on PATH):
merna gui --maps C:\path\to\scene --out C:\path\to\world
```

`merna gui` (and the bare `merna` launcher) returns immediately and detaches the window, so it never
hangs a script or a terminal. If `merna.exe` is double-clicked from Explorer and the GUI cannot start
(or when it prints its help), the console waits for Enter instead of flashing and closing.

See [GUI editor](#gui-editor) for the editor tour.

## CLI

Built with `clap`; every subcommand has `--help` (examples: `merna export --help`,
`merna verify --help`). `merna` with no arguments opens the desktop app when `merna-gui` is installed
and otherwise prints the command overview.

```text
merna build        scene.toml [--out DIR]              Build the four maps from data (rasters, vectors, rules)
merna export       --maps DIR --out DIR [options]      Export a scene into a playable world
merna verify       --maps DIR --world DIR [--ref DIR]  Check an exported world
merna script       run|check|show|emit FILE.rhai       Apply, inspect or translate a scene script
merna bench        --maps DIR [--levels 1,3,6,9]       Benchmark compression levels
merna info         --maps DIR                          Show scene metadata and map dimensions
merna schem        FILE [--json]                       Inspect a .schem / .nbt / .schematic / .litematic model
merna serve        [--addr 127.0.0.1:7878]             Run the HTTP API server
merna gui          [--maps DIR] [--out DIR]            Open the desktop GUI
merna completions  <shell>                             Print shell completions (bash, zsh, fish, powershell, elvish)
merna help | version
```

`export` options (`--help` shows the same list):

| flag | meaning |
|---|---|
| `-m, --maps DIR` | maps directory (`height.png`, `water.png`, `materials.png`, `biomes.png`, optional `trees.png`, `meta.js`/`meta.json`) |
| `-o, --out DIR` | output world directory (`region/*.mca` + `level.dat`) |
| `-j, --threads N` | worker threads (default: all logical CPUs) |
| `-c, --compression 1..12` | libdeflate zlib level (default 6) |
| `--region X,Z` | export only this region (repeatable) |
| `--range X1,Z1,X2,Z2` | export only regions in this inclusive range |
| `-f, --force` | re-export regions whose `.mca` already exists (otherwise they are skipped, so a rerun resumes) |
| `--seed N` | world seed for `level.dat` (default: FNV-1a of the scene id) |
| `--name NAME` | `LevelName` (default: the scene title, else the scene id) |
| `--spawn X,Z` | spawn point (default: `meta.spawn`, else a dry column on the middle row) |
| `--mc-version VERSION` / `--mcv` | target release (`1.18.2` … `1.21.8`, `latest`) or a raw `DataVersion`; tags `level.dat`. Default `1.18.2` (oldest supported format) |
| `--trees KIND[:PERCENT]` | deterministic tree scatter above the terrain: `none`, `oak`, `birch`, `spruce`, `mixed`, optionally a density (`oak:8`); default 4 % of suitable columns |
| `--level-template FILE` | custom `level.dat` template (gzip NBT); without `--mc-version` its own version is kept |
| `--no-level` | do not write `level.dat` |
| `--verify` / `--reference DIR` | verify after export, optionally against a WorldPainter reference world |
| `--dry-run` | validate the inputs and print the export plan without writing anything |
| `--json` | machine-readable output (progress suppressed) |
| `-q, --quiet` | suppress the progress bar |

`build` options: `--out DIR` (default `<descriptor dir>/<scene id>`), `--force`, `--world DIR` (also
export the built maps), `--verify` (with `--world`), `--mc-version`, `--trees`, `--quiet`, `--json`.

`script` subcommands: `run FILE [--dry-run] [--json]`, `check FILE`, `show FILE`,
`emit FILE [--target wpscript] [-o DIR]`. `run` applies the pipeline, `check` only parses, `show`
prints the canonical TOML and `emit` writes the WorldPainter translation (see
[Scripting](#scripting)).

### Minecraft versions

Two version numbers are involved and merna sets them separately:

| where | value | why |
|---|---|---|
| every chunk (`DataVersion` in the chunk NBT) | **2860 (1.18)** | the chunk layout (palette sections, −64..320 height) has not changed since 1.18, so one encoder covers every release |
| `level.dat` (`DataVersion` and `Version.Name`/`Id`) | the **target**, default **1.18.2 (2975)** | decides which game accepts the world; an older tag is upgraded by the game's data fixer on first load |

A world tagged at or below the running game opens and is upgraded in place on first load; that is the
normal path for every world written at the default. A world tagged *newer* than the running game is
refused, so raise the target only when you need a specific tag:

```sh
merna export --maps maps/my_scene --out out/my_scene --mc-version 1.21.5
merna build scene.toml --world out/my_scene --mcv 1.20.6
```

Known releases and the `level.dat` tag each produces:

| `--mc-version` | `level.dat` DataVersion |
|---|---|
| 1.18.2 (default) | 2975 |
| 1.19.4 | 3337 |
| 1.20.1 | 3465 |
| 1.20.4 | 3700 |
| 1.20.6 | 3839 |
| 1.21.1 | 3955 |
| 1.21.4 | 4189 |
| 1.21.5 | 4325 |
| 1.21.8 / `latest` | 4440 |

A family alias (`1.20`) picks the newest listed patch and a raw number is taken as a `DataVersion`
(e.g. `3700`); anything older than 1.18.2 is rejected because merna writes the 1.18 world height
(−64..320). The export report and `--json` include the resulting `mc_version`.

**The bundled `level.dat` template** is a WorldPainter export of a **1.20.5** world
(`crates/merna-core/assets/level.dat`, DataVersion 3837, `MapHeight` 320, `Version.Name`
`"WorldPainter"`). merna keeps its structure — `WorldGenSettings` with the three dimensions, border,
game rules — and rewrites `DataVersion`, `Version`, `LevelName`, seed, spawn and `LastPlayed` to the
target. A default export is therefore a 1.20.5-era `level.dat` relabelled as 1.18.2: fields the older
game does not know are ignored, but this template/tag mismatch is the least-exercised part of the
pipeline. `--level-template FILE` with no `--mc-version` keeps the template's own tag.

**What is actually tested:** every row above is exported and verified block-for-block by
`every_listed_version_tags_the_world_and_verifies` in `crates/merna-core/tests/generic.rs`, which also
asserts the `level.dat` tag; chunks are checked at DataVersion 2860 in every case. Opening each export
in the matching Minecraft release is **not** exercised here — there is no Minecraft install in the
test environment. A report per release is the most useful contribution to this table.

### Trees

Trees can be painted or scattered. A painted `trees.png` (8-bit grey, 1 px per block: 0 no tree,
1 oak, 2 birch, 3 spruce, 4 mixed) is written by the GUI's **Trees** brush and can also be made by
hand; the exporter plants one tree on every nonzero column, on any material, regardless of the
terrain rules below.

The brush does the spacing, not the exporter. Painted trees are placed exactly where the raster says,
so a stroke that marked every column would produce a solid carpet — the **Spacing** control (one tree
per N × N cell, default 4) and **Density** (share of cells that get a tree) keep gaps between trunks
while you paint. A spaced stroke replaces the trees it covers, so raising the spacing or lowering the
density thins an existing clump as you repaint; Spacing `off` paints exactly per column and the
eraser always clears. A hand-written or scripted `trees.png` is taken literally: if you fill a
rectangle with `1`, you get a tree on every block.

Unpainted columns can be filled by a deterministic scatter: with `--trees oak` (or `birch`, `spruce`,
`mixed`) the exporter derives trees from the world seed over dry, flat grass/podzol columns, so the
same scene and seed always give the same forest and no extra raster is needed. A density such as
`--trees oak:8` raises the share of suitable columns that carry a tree (default 4 %). Painted trees
win on columns they cover and the scatter fills the rest; the export report names the mode (`painted`,
`oak:8`, or `oak:8 + painted`). Trunks and canopies are written into the chunk sections above the
terrain and water surface; heightmaps stay terrain-only, and `--verify` accepts tree blocks above
the surface.

- On a terminal, `export` shows a progress bar (regions, chunks, MB, elapsed) and `verify` a spinner;
  when piped or redirected the bar is omitted automatically. `--json` gives a single JSON document
  on stdout (export report, with a `verify` object when requested).
- `merna --maps DIR --out DIR ...` is still accepted as shorthand for `merna export ...`.
- `merna verify` exits non-zero when verification fails; `export --verify` does the same.
- `merna completions powershell` (or `bash`, `zsh`, `fish`, `elvish`) prints a completion script.
- `merna bench` prints `logical CPUs`, `threads` and a table (level, core ms, chunks/s, MB, payload,
  pad %, chunks, verify).
- `export` reports both the region-file size (`bytes_written`) and the compressed chunk payload
  (`payload_bytes`), and prints e.g. `payload: 141.32 MB compressed (23.3% of the region files; the
  rest is chunk headers and 4 KiB sector padding)` — Anvil stores every chunk in whole 4 KiB sectors,
  so the file can be several times the payload. `verify` streams one region at a time (memory does
  not grow with the world).
- Output directories are partitioned by region (512 × 512 blocks): only regions that intersect the
  map are written, so a non-square or non-aligned map produces only the regions/chunks it needs.

## Library

Three crates, usable on their own:

| Crate | What it does |
|---|---|
| `merna-core` | streaming maps → world exporter and the block-for-block verifier |
| `merna-build` | `scene.toml` → maps (rasters, vectors, rules, palette, biomes) |
| `merna-script` | script pipeline, Rhai frontend and the WorldPainter emitter |

```rust
use merna_core::{export, verify, ExportOptions, VerifyOptions};

let report = export(&ExportOptions::new("maps/my_scene", "out/my_scene"), None, None)?;
println!("{} chunks in {:.1} s", report.chunks, report.elapsed_ms / 1000.0);

let check = verify(&VerifyOptions {
    maps: "maps/my_scene".into(),
    world: "out/my_scene".into(),
    reference: None, // or Some("reference/saves/my_scene".into())
})?;
assert!(check.ok);
# Ok::<(), merna_core::MernaError>(())
```

Public API of `merna-core`: `export`, `verify`, `ExportOptions`, `ExportReport`, `Progress`,
`CancelToken`, `VerifyOptions`, `VerifyReport`, `SceneMeta`, `Palette`, `PaletteDef`,
`MernaError`, plus the building blocks `schem` (Sponge v2/v3, structure NBT, MCEdit parsing and
writing), `png` (streaming row reader/writer), `region`, `nbt` and `tree`.

`ExportOptions` is a plain struct, so a caller can set only what it needs:

```rust
let mut o = ExportOptions::new("maps/alps", "worlds/alps");
o.threads = Some(8);
o.compression = 9;
o.regions = vec![(0, 0), (1, 0)];   // or o.region_range = Some(((0, 0), (3, 3)))
o.seed = Some(42);
o.mc_version = Some("1.21.4".into());
o.trees = Some("mixed:6".into());
let report = export(&o, None, None)?;
# Ok::<(), merna_core::MernaError>(())
```

Cancellation is cooperative: pass a `CancelToken` (or a `Progress` sink) as the second/third
argument and the export stops after the current region, leaving the regions it already wrote (rerun
without `force` to resume). Errors are one `MernaError` string with the file or field that failed,
so embedding code can surface it verbatim.

Scripting lives in `merna-script` too — `run_file`, `Pipeline::run`, `Pipeline::simulate`,
`Pipeline::to_toml`, `emit` — see [`docs/scripting.md`](docs/scripting.md#from-rust).

## Scripting

A script is a pipeline of typed steps (heights, noise, filters, materials, biomes, trees,
structures, save, export). The same list is printed as TOML, executed by the CLI and translated to
WorldPainter, so the three never disagree.

```rhai
let s = scene_new(#{ id: "coast", width: 512, height: 512, hoff: 64, base: 72 });
s.noise(#{ rect: [0, 0, 512, 512], amplitude: 12, scale: 180.0, seed: 2024, octaves: 4 });
s.filter(#{ below: 62, set_terrain: "sand" });
s.save("out/coast");
s.export_world(#{ out: "out/coast-world", verify: true });
```

Rhai runs in-process with operation and call-depth limits, so a script cannot hang an export, and
seeded noise makes a build byte-for-byte reproducible. `merna script emit` writes a WorldPainter
`wpscript` for the part of a pipeline that maps onto it (heights as a heightmap image, filters as
`createFilter`, save and export) and lists what it had to leave behind.

Full reference: [`docs/scripting.md`](docs/scripting.md).

## HTTP API

`merna serve --addr 127.0.0.1:7878` starts a small threaded HTTP/1.1 server:

| request | response |
|---|---|
| `GET /health` | `200 {"ok":true,"service":"merna","version":"0.1.0","endpoints":[...]}` |
| `POST /export` with a JSON `ExportOptions` body | `202 {"id":1,"state":"running","status_url":"/status?id=1"}` |
| `GET /status` or `GET /status?id=N` | job object(s): `id`, `state` (`running` / `done` / `failed` / `cancelled`), `scene`, `maps`, `out`, `progress`, `report`, `error` |
| `POST /cancel?id=N` | requests cancellation (`{"id":N,"state":...,"cancel_requested":true}`) |

`ExportOptions` fields (snake_case, same as the CLI): `maps`, `out`, `threads`, `compression`,
`force`, `regions` (`[[x,z],...]`), `region_range` (`[[x1,z1],[x2,z2]]`), `seed`, `level_name`,
`level_template`, `no_level`, `spawn`. Each job runs on its own thread; jobs are kept in memory for
the lifetime of the process. Errors are JSON `{"error": "..."}` with 400 (bad options/maps directory)
or 404 (unknown job).

## Building a scene from data

`merna build` turns a data description into the four maps, so a new dataset is a TOML file instead of
a script. It reads GeoTIFF rasters, GeoPackage/GeoJSON/Shapefile vectors, and declarative
material/biome rules, and writes `height.png`, `water.png`, `materials.png`, `biomes.png`,
`meta.json` and `meta.js`:

```powershell
merna build scene.toml --out out\my_scene
merna export --maps out\my_scene --out saves\my_scene --verify
```

A complete, self-contained example is in `examples\synthetic\`: a generated DEM, three river reaches
and a lake, built and exported with
`merna build examples\synthetic\scene.toml --out out\synthetic --world saves\synthetic --verify`.

A minimal descriptor — a DEM plus one rule, no vectors:

```toml
version = 1

[scene]
id      = "island"
title   = "Island test"
crs     = "EPSG:3857"
bounds  = [-20000.0, -15000.0, 20000.0, 15000.0]   # xmin, ymin, xmax, ymax
block_m = 30.0
vert_m  = 20.0
datum_y = 10                    # world Y for datum_m (0 m here)
sea_m   = 0.0
blanket_biome    = "plains"
blanket_material = "GRASS"

[[layer]]
map      = "height"
source   = "dem.tif"
resample = "bilinear"
nodata   = "sea"                # nodata cells are 0 m; the sea stage grades them

[[rule]]
when     = "elev < 5 and slope < 0.05"
material = "SAND"
biome    = "beach"
```

What the descriptor controls:

| area | knobs |
|---|---|
| scene | CRS (WGS84/NAD83, Web Mercator, UTM), bounds, block size (horizontal/vertical), datum, sea level, `hoff`, band height (`tile_rows`) and `halo`, spawn point, title, noise field (Perlin or value noise) |
| rasters | any number of GeoTIFF layers (tiled/striped, any dtype, predictors, overviews): nearest/bilinear/average, `scale`/`offset`, `min`/`max`, nodata policy (`skip`, `nearest`, `sea`, `zero`, `fixed:<m>`, `mask:<layer>`), value → name tables |
| vectors | GeoPackage, GeoJSON, Shapefile; attribute filters; native reprojection; channels (hydraulic width/depth model, fixed width, whole-block snapping), pools (flat water surface), masks, boundaries; material/biome overrides; priorities |
| hydrology | cumulative-minimum water surface downstream, bank shelves, pool flood guard, sea shelf and shore ring, terraced bed shapes |
| rules | two-pass material then biome, first-match-wins with `continue`, expressions over position, elevation, slope, relief, water distance, masks, noise, material and biome; `in`, `between`, `is null`, and `abs`/`sqrt`/`floor`/`round`/`clamp`/`if`/`coalesce`/… |
| palette | override the top/sub blocks and depth profile of the ten built-in materials, or append new materials (up to 63 blocks) |
| biomes | add or rename biome entries (key, numeric id, display name) |

The full reference — every key, expression variable and worked example — is in
[`docs/scene-building.md`](docs/scene-building.md). Every stage is tiled: memory is bounded by the
map width, not the area.

## Input contract

Any scene directory with these five files:

| file | per-block value |
|---|---|
| `height.png` | 8-bit grey; stored height `= worldY + hoff` (world Y = terrain top block) |
| `water.png` | 8-bit grey; stored water level `= worldY + hoff` on water columns, `0` on dry land |
| `materials.png` | 8-bit grey; material index `0..9` → block palette below |
| `biomes.png` | 8-bit grey; index into `meta.biomes` (Minecraft numeric biome id), 1 px per block |
| `trees.png` | optional 8-bit grey; painted trees, 1 px per block: 0 none, 1 oak, 2 birch, 3 spruce, 4 mixed |
| `meta.js` / `meta.json` | JSON object (in `meta.js` it may be wrapped in JS); used fields: `id`, `hoff`, `biomes[{key,id,name}]`; optional `title`, `size`, `terrain[]`, `palette[]`, `spawn`, `georef` |

- Size comes from the PNGs themselves; `meta` may also state it as `"size": 256` (square),
  `"size": [width, height]`, or explicit `"width"`/`"height"` keys.

- All four PNGs must have the same width and height (any size ≥ 1; 8-bit greyscale is the fast path,
  RGB/RGBA and 16-bit are accepted and reduced to the first channel).
- `hoff` is an offset that keeps the 8-bit map values positive (`worldY = png - hoff`). If a
  height/water value maps below the world floor it is clamped by the normal block rules.
- Material palette (indices as written by the scene builder, overridable via `meta.palette`):

  | index | material | terrain |
  |---|---|---|
  | 0 | grass | `grass_block` top + `dirt` layer |
  | 1 | podzol | `podzol` top + `dirt` layer |
  | 2 | stone | bare `stone` (no top layer) |
  | 3 | sand | `sand` |
  | 4 | deep snow | `snow_block` |
  | 5 | gravel | `gravel` |
  | 6 | mud | `mud` |
  | 7 | desert | `sand` |
  | 8 | mesa | layered terracotta strata (WorldPainter `Terrain.MESA`) |
  | 9 | red sand | `red_sand` |

- `meta.palette` can replace any material's top/sub block ids and depth profile (`grass`, `stone`,
  `sand`, `snow`, `gravel`, `mud`, `mesa`), and `meta.terrain` can append new material names past
  index 9. `merna export` resolves both, so a scene is not limited to the ten built-in materials.
- Water columns: `water` fills from terrain top + 1 up to the water level when the water level is
  above the terrain; dry columns (`water.png` = 0) get no water. Where the bank is cut to the water
  level the terrain is flush with the top water block, so players can climb out.
- Biomes are written as Minecraft numeric ids from `meta.biomes`; 1.18+ stores biomes per 4×4×4 cell.
  The majority biome of a 4×4 cell is computed like WorldPainter's `getMostPrevalentBiome`: scan the
  16 pixels row-major (`z` outer, `x` inner); the first biome to reach 8 pixels wins immediately;
  otherwise the most prevalent wins, ties to the lowest numeric id. Missing/unknown biome ids fall
  back to the last entry.
- Partial edge chunks (when width/height are not multiples of 16) pad by replicating the edge column
  and row, including their computed depth/mesa strata, so every block in the chunk is consistent.

## What gets written

Per chunk (16 × 16 columns, 24 sections Y = −4..19), 1.18 layout (chunk `DataVersion` 2860):

- `block_states` with a palette and non-straddling packed longs (minimum 4 bits; no `data` array for
  single-entry palettes); `biomes` palette per section (4×4×4 cells, sorted numeric ids, `data` only
  when the palette has more than one entry);
- `Heightmaps` with proper 9-bit `MOTION_BLOCKING`, `OCEAN_FLOOR` and `WORLD_SURFACE` (37 longs each);
- `Status: "full"`, `block_entities: []`, no `fluid_ticks`, `isLightOn: 0` (singleplayer relights on
  load; WorldPainter writes light arrays and pays for the lighting computation);
- `level.dat` from a bundled template — a WorldPainter export of a 1.20.5 world
  (`crates/merna-core/assets/level.dat`, DataVersion 3837) — patched with the target
  `DataVersion`/`Version`, `LevelName` (the scene title, else the id), seed, spawn (a dry column on
  the centre row, or `meta.spawn` / `--spawn X,Z`) and `LastPlayed`.

Terrain profile (a clean deterministic version of WorldPainter's, not a copy of its object model):

- `bedrock` at Y = −64, `deepslate` −63..−1, `stone` 0..;
- per material top block + sub-layer as in the palette above;
- layer depth from WorldPainter's own 3D Perlin `Dimension.getTopLayerDepth` (seed 0 + 180728193,
  `3 + round((noise + 0.5) * 4)`), so the depth histogram matches WorldPainter's (mostly 4–6 blocks);
- water from `terrain top + 1` to the water level;
- mesa strata: a bit-exact port of WorldPainter's `Terrain.MESA` (64-entry layer table from
  `java.util.Random(0)`, 4-octave `FastPerlin` noise with seed offset 110335839, float-height top
  block), unit-tested against a Java oracle built from the WorldPainter jars.

Deliberately **not** reimplemented: the `.world` format and its object model, resource packs/painting
tools beyond the four rasters, layers, custom object layers (`.bo2/.bo3`), caves, tunnels, ores,
biome schemes, pre-1.18 platforms, plugins/scripts, lighting. Imported `.schem`/`.nbt`/`.schematic`/
`.litematic` models are supported as painted trees and stamped structures. See
[`docs/worldpainter-analysis.md`](docs/worldpainter-analysis.md) for the full feature comparison.

## Verification

`merna verify` reads the exported world back and checks:

1. **world vs maps**: every block in every column, all three heightmaps, and every 4×4 biome cell in
   every section;
2. **world vs WorldPainter reference** (optional, `--ref DIR`): terrain top height, top block, water
   top and biome cells of the reference chunks. Mesa columns where both worlds have a valid mesa
   strata material can be counted as `mesa_strata_skipped` (WorldPainter's import seed is random and
   not stored in the exported world).

Verification streams one region at a time: regions run in parallel (results merged in chunk order),
each chunk is decompressed, compared and dropped before the next one, so RSS depends on the thread
count and one chunk rather than on the world size. A 155,150-chunk world verifies in 20–28 s instead
of 110 s serially and peaks at 200–230 MB RSS (it used to keep every decompressed chunk, 3.06 GB).
`MERNA_VERIFY_TIMING=1` prints the per-phase split (`load maps`, `scan world`) to stderr.

Tests (`cargo test --release`):

- `crates/merna-core/tests/generic.rs` — synthetic scenes of arbitrary size: a 37 × 21 unaligned
  non-square scene (all ten materials, water, three biomes) and a 530 × 520 scene spanning 2 × 2
  regions with a partial last band (1,122 chunks); exports, verifies, checks resume and a
  single-region filter, and that `meta.title` / `meta.spawn` are honoured;
- `crates/merna-core/tests/worldpainter.rs` — mesa strata / column / top-layer-depth oracle tests
  against the WorldPainter jars;
- `crates/merna-build` unit tests — TIFF predictors, CRS transforms, expression parser, rules,
  terrain noise, shoreline and channel-width logic;
- doctest in `crates/merna-core/src/lib.rs`.

## Performance

### Memory

This is the part that holds up under scrutiny. The exporter streams: it holds one 512-row band of the
four raster maps, per-thread scratch and one region's compressed chunks. Nothing grows with map
*height*, and width costs 4 bytes × 512 rows × width (8 MB of bands at 4096 wide, ~112 MB at 56,000
wide).

| scene | peak RSS (measured) |
|---|---|
| 256 × 256 | a few MB |
| 4096 × 4096 (65,536 chunks) | 26–29 MB |
| 11,596 × 3,420 (155,150 chunks, 161 regions) | 42–47 MB |

That is what makes a 38,000 × 56,000 map (8.31 M chunks) a batch job instead of a load: ~150 MB of
bands and scratch, against the tens of GB of world and tile objects a comparable WorldPainter scene
needs. The speed numbers below are one machine's measurements; the memory bound is the design.

### Speed

Reference machine: 8-core / 16-thread x86-64 desktop (16 logical CPUs), 16+ GB RAM, Windows, SSD,
release build. "Core" = the export report's own elapsed time; "wall" = wall clock around the process
including process start. These are measurements on one machine for representative workload shapes,
not a hardware guarantee — see [How the numbers vary by machine](#how-the-numbers-vary-by-machine).

| workload | threads | level | core time | wall | throughput | output | peak RSS |
|---|---|---|---|---|---|---|---|
| 256 × 256 (256 chunks, 1 region) | 16 | 1 | 8.3–9.7 ms | 17–18 ms | 26–31 k chunks/s | 1.01 MB | — |
| 256 × 256 | 16 | 3 | 8.1–9.1 ms | — | 28–32 k chunks/s | 1.01 MB | — |
| 256 × 256 | 16 | 6 | 8.2–9.3 ms | 17–18 ms | 28–31 k chunks/s | 1.01 MB | — |
| 256 × 256 | 16 | 9 | 8.8–11.5 ms | — | 22–29 k chunks/s | 1.01 MB | — |
| 256 × 256 | 1 | 6 | 22.2–29.4 ms | — | 8.7–11.5 k chunks/s | 1.01 MB | — |
| 4096 × 4096 (65,536 chunks, 64 regions) | 16 | 1 | — | 1.10 s | 59.6 k chunks/s | 257 MB | 29 MB |
| 4096 × 4096 | 16 | 6 | — | 1.40 s | 46.7 k chunks/s | 257 MB | 29 MB |
| 4096 × 4096 | 16 | 9 | — | 2.23 s | 29.4 k chunks/s | 257 MB | 28 MB |
| 4096 × 4096 | 1 | 6 | — | 6.70 s | 9.8 k chunks/s | 257 MB | 26 MB |
| 11,596 × 3,420 (155,150 chunks, 161 regions) | 16 | 6 | 3.28 s | 3.3 s | 47.3 k chunks/s | 637 MB | 47 MB |
| 11,596 × 3,420 | 16 | 1 | 2.35 s | — | 65.9 k chunks/s | 637 MB | — |
| 11,596 × 3,420 | 4 | 6 | 5.31 s | — | 29.2 k chunks/s | 637 MB | 44 MB |
| 11,596 × 3,420 | 1 | 6 | 20.29 s | — | 7.6 k chunks/s | 637 MB | 42 MB |

The 637 MB figure is the region-file size, and most of it is padding. Anvil allocates every chunk in
whole 4 KiB sectors, and these chunks compress to roughly 1 KiB, so 76–78 % of each file is unused
sector: that is the format, not something merna can pack away. The compressed payload is 147.6 MiB at
level 1, 141.3 MiB at level 6 (mean 955 B per chunk, 23.3 % of the file) and 136.0 MiB at level 12, so
compression level barely moves the file size at this scale. Quote `payload_bytes` (`export`, `bench`,
`--json`, the GUI) when on-disk size matters.

**What the world looks like after Minecraft saves it.** Opening the world and letting the game save
chunks rewrites them in that release's format and rewrites whole region files: the payload usually
grows (the data fixer adds fields, sometimes sections), the padding share falls, and `region/` can
gain `entities/` and `poi/` folders beside it. The ~32 GB figure for the full 8.31 M-chunk map
(~8 GB of it payload) is merna's untouched output; a played-in world has the game's own file sizes,
not these.

### Against WorldPainter

Read this as **for equivalent output, without lighting** — not as byte-identical worlds. merna writes
terrain, water, biomes and trees and leaves lighting out (`isLightOn = 0`; singleplayer relights on
load). It has no layers, annotations, custom-object sets or brush history, and WorldPainter's
per-chunk cost includes all of that plus its tile and object model. On small scenes WorldPainter's
wall clock is dominated by fixed JVM/Swing startup (2.48 s for a no-op on the reference machine),
which merna does not pay. The folds say how much cheaper a terrain-only pipeline is, not which engine
is better.

| dimension | WorldPainter | merna | fold | basis |
|---|---|---|---|---|
| CPU per chunk | ~17 ms | ~21 µs (16 threads, L6) / ~85–87 µs (1 thread) | ~800× / ~195× | measured on the same machine; WorldPainter includes lighting and layers |
| 256 × 256 scene, wall incl. startup | 6.36–7.70 s | 17–18 ms | ~350–450× | measured; mostly JVM startup on the WorldPainter side |
| 256 × 256 scene, export work only | 3.9–5.2 s (1 thread) | 8–10 ms (16 threads) / 22–29 ms (1 thread) | ~430× / ~180× | measured |
| 4096 × 4096 (65,536 chunks) | ~70 s on 16 cores | 1.40 s wall | ~50× | **extrapolated** on the WorldPainter side from its CPU per chunk |
| 8.31 M chunks (38k × 56k, ~32 GB output) | ~2.5 h on 16 cores, **and cannot load** (~20–40 GB+ for tiles and objects) | ~3.0 min on 16 threads | feasible vs infeasible | **both extrapolated**; WorldPainter cannot run this scene on a normal machine |
| RAM, 4096² scene | ≥250 MB per export thread + world/tile objects | **29 MB** measured peak RSS | ~10–30× less | WorldPainter figure is documented, not measured here |

In one sentence: for terrain-only output merna needs roughly 200× less CPU per chunk on one thread
(800× on 16), its small-scene wall-clock advantage is mostly WorldPainter's fixed startup, and the
large-map folds are extrapolations. What needs no extrapolation is memory: tens of megabytes against
gigabytes, which is why the full map exports at all.

### How the numbers vary by machine

- **Cores.** `--threads` defaults to all logical CPUs (`std::thread::available_parallelism`). Scaling is
  near-linear until memory bandwidth, libdeflate or disk saturates: on the reference machine the 4096²
  level-6 export went from 6.70 s on 1 thread to 1.40 s on 16 (4.8×, not 16×), the rest being PNG
  decode/band reading, region assembly and I/O. More physical cores help; SMT helps less.
- **Single-thread speed.** A chunk costs ~85 µs of CPU at level 6 on the reference machine (block fill,
  direct NBT, libdeflate). Faster or slower cores scale that roughly linearly, so CPU-time-per-chunk
  folds are the most portable metric — both sides run on the same CPU — but they still compare
  terrain-only output against WorldPainter's terrain plus lighting plus layers.
- **Disk.** Output is ~3.9 KB/chunk on disk (257 MB for 65,536 chunks), of which only ~0.9 KB is
  payload: Anvil rounds every chunk up to a 4 KiB sector. The full 8.31 M-chunk map is ~32 GB on
  disk (~8 GB of payload), and the figures change once the game resaves the world (above). The
  1.40 s 4096² run implies ~185 MB/s sustained writes; slower disks, network shares or on-access
  virus scanners will cap large exports. Region files are written sequentially, so an SSD/NVMe is
  recommended.
- **RAM.** Covered under [Memory](#memory): bands cost width × 2 KiB, so RSS stays at tens of MB at
  4096² and ~150 MB at 56,000 wide, regardless of map height.
- **Compression level.** Level 1 is fastest and slightly larger, 6 is the default balance, 9–12 are
  smaller but slower (table above); on large maps level 1 was ~20% faster than level 6.
- **WorldPainter comparison.** Every fold compares terrain-only output against its full
  terrain + lighting + layers work, and the 4096² and 8.31 M-chunk rows are extrapolations on the
  WorldPainter side (marked in the table). Its 256² wall time is dominated by JVM/Swing startup and a
  single-threaded region; its lighting pass is serial per region, while merna parallelizes per chunk.
  The "cannot load" limit for 38k × 56k is memory (~250 MB per export thread plus world/tile objects)
  and applies to any normal PC.
- **Measure your own machine:** `merna bench --maps DIR --threads N --levels 1,3,6,9 --json` reports
  `logical_cpus`, `threads`, and per-level timings, throughput and output bytes; time `merna export`
  for wall clock and compare against WorldPainter on the same machine.

## GUI editor

`merna-gui` wraps the same engine as a small WorldPainter-style world editor. It has three tabs:
**World editor**, **Model review** and **Export a maps folder**. Controls use 16x16 pixel-art icons.

**World editor** — build a world from scratch, or open an existing scene folder (`--maps DIR`, **Open…**,
or drop a folder containing `height.png` on the window) and paint it:

- **New world…** — name, optional title, size (16–4096 blocks per side, 256/512/1024/2048 presets),
  ground level (1–250 Y), surface material (grass, podzol, stone, sand, snow, gravel, mud, desert
  sand, mesa, red sand) and biome (16 common biomes).
- **Height** tool — Raise, Lower, Flatten (to a target height) or Smooth; brush radius 1–128 blocks,
  strength 5–100 %, blocks per dab. Hold the button to keep building under the brush.
- **Water** tool — Fill columns to a chosen water level, or Dry them. Lower terrain with the Height
  tool to flood it, raise it to make islands.
- **Material** and **Biome** tools — paint any of the 10 surface materials or any biome in the
  scene's biome table. Selecting the Biome tool also opens a biome editor for the chosen biome:
  grass, foliage, water, water-fog, fog and sky colours; plants/flowers/small-tree/tree densities
  (percent); and a weighted ground composition — **Smooth clumps** of value noise or a **Rough mix**
  per block — with **Apply ground mix** to repaint the biome's surface and **Scatter trees** to plant
  its tree density while keeping the brush's spacing. The colours and densities are saved in
  `meta.json` for the exporter / a datapack.
- **Trees** tool — paint trees (oak, birch, spruce or the eraser) straight onto the terrain with the
  brush; the painted layer is saved as `trees.png` next to the other rasters. **Spacing** (blocks
  between trunks) and **Density** (%) scatter the brush instead of filling every column, so a forest
  keeps gaps; imported `.schem`/`.nbt`/`.litematic` models can be painted as trees too. Painted trees
  are planted on any material and take precedence over the exporter's `--trees` scatter.
- **Viewport** — left button paints, right/middle drag pans, wheel or pinch zooms around the cursor,
  **Fit view** resets. The live preview is shaded (hillshade, material colour, water depth, biome
  tint); the readout in the bottom-left shows zoom, x/z, height, water, material and biome under the
  cursor.
- **3D view** (History & view) — a read-only orbit preview of the painted terrain and water drawn as
  flat-shaded blocks: one top face per cell plus only the exposed side faces (hidden-face culling)
  that face the camera (backface culling), with painted trees shown as a trunk and canopy cube.
  Drag to rotate, wheel/pinch to zoom, double-click or `R` resets the camera (**Reset camera** does
  the same). Switching back to the 2D viewport resumes painting; edits show up in 3D immediately.
- **Undo / Redo** — buttons or Ctrl+Z, Ctrl+Shift+Z, Ctrl+Y (up to 32 steps, fewer on very large maps
  to keep memory bounded).
- **Save / Save as…** — write the scene back out as `height.png`, `water.png`, `materials.png`,
  `biomes.png` (plus `trees.png` when trees are painted) and `meta.json`. When saving into an existing scene folder, rasters that did not change
  are left untouched and `meta.js` is kept (the exporter reads `meta.json` first).
- **Export world** — stages the edited world in a scratch folder and runs the same streaming exporter
  as the CLI. The output folder defaults to `%APPDATA%\.minecraft\saves\<name>` when Minecraft is
  installed (**Minecraft saves** resets it), **Verify after export** checks the written world
  block-for-block, **Verify only** re-checks the last export, and **Open folder** opens the output in
  Explorer.

![the merna world editor](docs/gui-editor.png)

![the New world dialog](docs/gui-new-world.png)

**Model review** — a separate tab with a rotatable, textured 3D view of an imported structure or tree
(`.schem`, `.nbt`, `.schematic` or `.litematic`; use **Open model...** or drop the file on the tab).
It uses the viewer's looser size limits, so a build far larger than the 256-block stamping cap can be
inspected (very large models are drawn at reduced detail, shown in the overlay). It uses your installed
vanilla Minecraft textures automatically (**Use vanilla** reloads them, or **Pack zip...** /
**Pack folder...** for a resource pack): block faces are textured from
`assets/minecraft/textures/block`, with `_top` textures for logs and a material fallback for
stairs/slabs/walls. **Textures** switches between the pack and averaged colours, and blocks the pack
does not cover keep the editor's flat colours. Faces are hidden-face culled when the model loads,
backface culled while drawing, and off-screen quads are culled each frame (the overlay shows how many
faces survive). Drag to orbit, wheel or pinch to zoom, double-click or `R` resets the camera.

**Export a maps folder** — the classic front end for an existing scene: pick a maps folder (type it,
**Browse…**, or drop it on the window) and the scene summary and shaded preview load immediately.
Choose the output world folder, set threads, compression, seed, level name and an optional
WorldPainter reference world, then press **Export world**. The bottom bar shows live progress
(`regions 18/64 · 18432 chunks · 72.1 MB`) with **Cancel** (stops after the current region), then the
export report and — when **Verify after export** is ticked or a reference is set — the verification
result. **Verify only** checks an existing world.

![merna-gui after an export and reference verification](docs/gui.png)

![merna-gui during a 4096x4096 export](docs/gui-progress.png)

## Repository

<p align="left">
  <img src="docs/mernaiconnotext.png" alt="merna icon" width="72">
</p>

- Remote: <https://github.com/honsda/merna>
- Workspace:
  - `crates/merna-core` — the streaming exporter library (PNG maps + metadata → Anvil world);
  - `crates/merna-build` — data → maps: GeoTIFF/vector ingestion, hydrology, rules, tiled builder;
  - `crates/merna-script` — scene pipelines: Rhai frontend, canonical TOML and the WorldPainter
    (`wpscript`) emitter;
  - `crates/merna-cli` — command line tool and HTTP API;
  - `crates/merna-gui` — egui/eframe desktop world editor and exporter.
- Icons: `docs/mernaicontext.png` (wordmark) and `docs/mernaiconnotext.png` (mark).
- Reference implementation for comparison: <https://github.com/Captain-Chaos/WorldPainter> (GPL-3.0;
  analyzed at commit `8e3329a`, version 2.27.2-SNAPSHOT — analysis only, no code copied; mesa/Perlin
  arithmetic was ported from the published algorithm and verified against the installed jars as an
  oracle).
- License: MIT.
