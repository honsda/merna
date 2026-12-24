# merna

A from-scratch, streaming **map → Minecraft (Anvil) exporter** written in Rust: a fast, headless
replacement for the WorldPainter step of the NHDPlus HR / 3DEP voxel pipeline. Feed it the four raster
maps the scene builder already produces and it writes a playable Minecraft Java Edition world
(`level.dat` + `region/r.x.z.mca`) directly — no JVM, no GUI required, no WorldPainter `.world` files.

> **Status: analysis done, implementation not started.** This repo currently contains the
> WorldPainter code-level analysis and a compiling Cargo skeleton. Nothing is exported yet.

See [`docs/worldpainter-analysis.md`](docs/worldpainter-analysis.md) for what WorldPainter does wrong
performance-wise, what merna does instead, and the fold estimates.

## Why a rewrite

WorldPainter is an interactive map generator with a large feature set (33 layer types, trees, caves,
tunnels, biome schemes, every Minecraft version, GUI painting). Our pipeline needs exactly one thing:
turn four per-block maps into chunks. WorldPainter's whole-world-in-memory object model cannot hold a
38,000 × 56,000 block map (8.3 M chunks) on a normal machine, and its export spends most of its time on
per-block object churn, undo/synchronization bookkeeping and a lighting pass that singleplayer Minecraft
redoes on load anyway.

Measured on this machine: WorldPainter's script host takes **2.5 s** to start a no-op script and
**7.7 s** wall to apply + export one 256 × 256 scene (256 chunks). The Rust target is a native binary
that starts in milliseconds, streams the map, skips lighting and saturates all cores.

## Input contract (already produced by `build_scenes.py`)

| file | per-block value |
|---|---|
| `height.png` | 8-bit grey; `viewer h − 1 + hoff` → WorldPainter terrain height = viewer h − 1 |
| `water.png` | 8-bit grey; `WSE − 1 + hoff` on water, `0` on dry land → water level = viewer WSE − 1 |
| `materials.png` | 8-bit grey; material index `0..9` → block palette (`WP_TERRAIN_BY_MAT`) |
| `biomes.png` | 8-bit grey; biome index into `meta.biomes` (Minecraft numeric biome id), 1 px per block |
| `meta.js` / `meta.json` | `id`, `size`, `hoff`, `terrain[]`, `mats[]`, `biomes[{key,id,name}]`, `waterCells` |

Rules that carry over from `worldpainter/apply_scene.js` (all verified against the exported worlds):

- WorldPainter/Minecraft world Y = viewer block Y − 1; `hoff` keeps 8-bit map values positive.
- Water columns: `waterLevel = WSE − 1`; dry columns: `waterLevel = terrain height` (no water).
- The walkable bank shelf is already cut to viewer `h = WSE`, so its terrain (`WSE − 1`) is flush with
  the top water block — players can climb out.
- Biomes are written as Minecraft numeric biome ids; 1.18+ stores biomes per 4×4×4 cell, so the
  quarter-resolution view of `biomes.png` is the native input (the full-res map is sampled 4×).
- `level.dat` is patched from the verified 1.18 template (DataVersion 2860) produced by the current
  WorldPainter export; region files are written directly.

## Planned layout

```
crates/
  merna-core/   streaming bands → packed sections → NBT → deflate → region files (rayon, cancel/progress hooks)
  merna-cli/    binary `merna`: headless exporter
  merna-gui/    (planned) thin egui front-end: downsampled preview, thread count, region range, progress, cancel
docs/
  worldpainter-analysis.md
```

`merna-gui` is planned but not scaffolded yet. The core stays GUI-agnostic: the GUI only opens maps,
shows a downsampled preview and job status, and calls the same core job the CLI runs.

## Design rules (what we do differently)

- **Stream, never load the world.** Process the maps in 512-row bands (one row of regions); write the
  band's regions and free the buffer. Memory stays flat (< 1 GB) for any map size.
- **Packed data, no per-block objects.** Sections are `u16` block-state ids into a small per-section
  palette; block placement is a fill loop, not `setMaterial` on a `PackedArrayCube<Material>`.
- **No lighting pass.** Write `isLightOn = 0`; singleplayer Minecraft relights chunks on load. No
  leaf-distance, no block-light, no sky-light propagation.
- **Direct NBT bytes + zlib-ng**, deflate per chunk, rayon work-stealing across chunks/regions, full
  core count (WorldPainter caps export threads at 250 MB of RAM each).
- **Resumable and targeted**: existing region files are skipped unless `--force`; `--region x,z` or a
  region range re-exports only what changed.
- **Deterministic and verifiable**: output diffed chunk-by-chunk against the WorldPainter-exported
  reference worlds (heights, water levels, materials, biomes, heightmaps).
- **No `.world` format.** `.world` is WorldPainter's internal Java-serialized object graph; merna
  writes Minecraft Anvil directly. Opening a `.world` in the WorldPainter app stays possible via the
  existing `apply_scene.js` path, which is left untouched.

## Quick start

```powershell
cargo build --release
cargo run -p merna-cli -- --help
```

Toolchain: Rust 1.63.0 is installed on this machine (edition 2021). Crates needed later (zlib-ng,
png, rayon, eframe) will require `rustup update` when implementation starts.

## Repository

- Remote: <https://github.com/honsda/merna>
- Reference implementation: <https://github.com/Captain-Chaos/WorldPainter> (GPL-3.0; analyzed at
  commit `8e3329a`, version 2.27.2-SNAPSHOT — analysis only, no code copied)
