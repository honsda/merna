# merna

A from-scratch, streaming **map → Minecraft (Anvil) exporter** written in Rust: a fast, headless
replacement for the WorldPainter step of the NHDPlus HR / 3DEP voxel pipeline. Feed it the four raster
maps the scene builder already produces and it writes a playable Minecraft Java Edition world
(`level.dat` + `region/r.x.z.mca`) directly — no JVM, no GUI required, no WorldPainter `.world` files.

> **Status: implemented, verified, benchmarked.** `merna-core` (library), `merna-cli` (`export`,
> `verify`, `bench`, `info`, `serve`) and the HTTP API work and are checked against WorldPainter
> reference worlds for all seven scenes. See [Verification](#verification) and
> [Performance](#performance-measured-on-a-reference-machine) below.

See [`docs/worldpainter-analysis.md`](docs/worldpainter-analysis.md) for the code-level WorldPainter
analysis, what merna does instead, the mesa/noise port notes and the fold calculations.

## Why a rewrite

WorldPainter is an interactive map generator with a large feature set (33 layer types, trees, caves,
tunnels, biome schemes, every Minecraft version, GUI painting). Our pipeline needs exactly one thing:
turn four per-block maps into chunks. WorldPainter's whole-world-in-memory object model cannot hold a
38,000 × 56,000 block map (8.3 M chunks) on a normal machine, and its export spends most of its time on
per-block object churn, undo/synchronization bookkeeping and a lighting pass that singleplayer Minecraft
redoes on load anyway.

On a reference 8-core / 16-thread x86-64 desktop (16+ GB RAM, Windows, SSD): WorldPainter's script
host takes **2.48 s** to start a no-op script and **6.36–7.70 s** wall to apply + export one
256 × 256 scene (256 chunks, single-threaded, ~17 ms CPU/chunk). merna exports the same scene in
**~8–10 ms** of export work (**17–18 ms** wall including process start). Absolute times and folds
depend on the machine (CPU, core count, disk); see
[How the numbers vary by machine](#how-the-numbers-vary-by-machine).

## Build and test

```powershell
cargo build --release
cargo test --release
```

Toolchain: stable Rust, edition 2021 (developed with 1.101). Dependencies: `libdeflater` (libdeflate
zlib for chunks and gzip for `level.dat`), `rayon`, `png`, `serde`/`serde_json`. No `unsafe` code in
merna.

The binary is `target/release/merna.exe`.

## Quick start

```powershell
# export one scene -> playable world (region/r.0.0.mca + level.dat)
merna export --maps C:\...\worldpainter\exports\grand_canyon --out C:\worlds\grand_canyon --force

# export and verify against the input maps and a WorldPainter reference world
merna export --maps ...\grand_canyon --out C:\worlds\grand_canyon --force --verify --ref C:\wp_out\saves\grand_canyon

# verify an existing world
merna verify --maps ...\grand_canyon --world C:\worlds\grand_canyon --ref C:\wp_out\saves\grand_canyon

# benchmark compression levels 1/3/6/9
merna bench --maps ...\grand_canyon --threads 16 --levels 1,3,6,9

# scene summary
merna info --maps ...\grand_canyon
```

Run `merna help` for all flags. `export` options:

| flag | meaning |
|---|---|
| `--maps DIR` | maps directory (`height.png`, `water.png`, `materials.png`, `biomes.png`, `meta.js`) |
| `--out DIR` | output world directory (`region/*.mca` + `level.dat`) |
| `--threads N` | worker threads (default: all logical cores) |
| `--compression 1..12` | libdeflate zlib level (default 6) |
| `--region X,Z` | export only this region (repeatable) |
| `--range X1,Z1,X2,Z2` | export only regions in this inclusive range |
| `--force` | re-export regions whose `.mca` already exists (otherwise they are skipped, so a rerun resumes) |
| `--seed N` | world seed for `level.dat` (default: FNV-1a of the scene id) |
| `--name NAME` | `LevelName` (default: scene id) |
| `--level-template FILE` | custom `level.dat` template (gzip NBT) |
| `--no-level` | do not write `level.dat` |
| `--verify` / `--ref DIR` | verify after export, optionally against a WorldPainter reference world |
| `--json` | machine-readable output |

Bare flags (`merna --maps ... --out ...`) are accepted as shorthand for `export`.

## HTTP API

```powershell
merna serve --addr 127.0.0.1:7878
```

| request | response |
|---|---|
| `GET /health` | `200 {"ok":true,"service":"merna","version":"0.1.0","endpoints":[...]}` |
| `POST /export` with a JSON `ExportOptions` body | `202 {"id":1,"state":"running","status_url":"/status?id=1"}` |
| `GET /status` or `GET /status?id=N` | job object(s): `id`, `state` (`running` / `done` / `failed` / `cancelled`), `scene`, `maps`, `out`, `progress`, `report`, `error` |
| `POST /cancel?id=N` | requests cancellation (`{"id":N,"state":...,"cancel_requested":true}`) |

`ExportOptions` fields (snake_case, same as the CLI): `maps`, `out`, `threads`, `compression`,
`force`, `regions` (`[[x,z],...]`), `region_range` (`[[x1,z1],[x2,z2]]`), `seed`, `level_name`,
`level_template`, `no_level`. Each job runs on its own thread; jobs are kept in memory for the
lifetime of the process. Example:

```powershell
Invoke-RestMethod -Method Post -Uri http://127.0.0.1:7878/export -ContentType application/json `
  -Body '{"maps":"C:\\...\\grand_canyon","out":"C:\\worlds\\grand_canyon","force":true,"compression":6}'
Invoke-RestMethod http://127.0.0.1:7878/status?id=1
```

## Library

```rust
use merna_core::{export, verify, ExportOptions, VerifyOptions};

let report = export(&ExportOptions::new("maps/grand_canyon", "out/grand_canyon"), None, None)?;
let check = verify(&VerifyOptions {
    maps: "maps/grand_canyon".into(),
    world: "out/grand_canyon".into(),
    reference: Some("wp_out/saves/grand_canyon".into()),
})?;
assert!(check.ok);
```

Public API: `export`, `verify`, `ExportOptions`, `ExportReport`, `Progress`, `CancelToken`,
`VerifyOptions`, `VerifyReport`, `SceneMeta`, `MernaError`.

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
- Biomes are written as Minecraft numeric biome ids; 1.18+ stores biomes per 4×4×4 cell. The majority
  biome of a 4×4 cell is computed exactly like WorldPainter's `getMostPrevalentBiome`: scan the 16
  pixels row-major (`z` outer, `x` inner); the first biome to reach 8 pixels wins immediately;
  otherwise the most prevalent wins, ties to the lowest numeric id.

## What gets written

Per chunk (16 × 16 columns, 24 sections Y = −4..19), matching the 1.18.2 (`DataVersion 2860`) layout of
the WorldPainter reference chunks:

- `block_states` with a palette and non-straddling packed longs (minimum 4 bits; no `data` array for
  single-entry palettes); `biomes` palette per section (4×4×4 cells, sorted numeric ids, `data` only
  when the palette has more than one entry);
- `Heightmaps` with proper 9-bit `MOTION_BLOCKING`, `OCEAN_FLOOR` and `WORLD_SURFACE` (37 longs each);
- `Status: "full"`, `block_entities: []`, no `fluid_ticks`, `isLightOn: 0` (singleplayer relights on
  load; WorldPainter writes light arrays and pays for a 16-pass lighting computation);
- `level.dat` from a bundled, verified 1.18 template (`crates/merna-core/assets/level.dat`, DataVersion
  3837) patched with `LevelName`, seed, spawn (first dry column on the centre row) and `LastPlayed`.

Terrain profile (a clean deterministic version of WorldPainter's, not a copy of its object model):

- `bedrock` at Y = −64, `deepslate` −63..−1, `stone` 0..;
- per material top block + sub-layer: grass_block + dirt, podzol + dirt, sand, snow_block, gravel, mud,
  sand (desert), red_sand, layered mesa strata; bare `stone` for the stone material;
- layer depth from WorldPainter's own 3D Perlin `Dimension.getTopLayerDepth` (seed 0 + 180728193,
  `3 + round((noise + 0.5) * 4)`), so the depth histogram matches WorldPainter's (mostly 4–6 blocks);
- water from `terrain top + 1` to the water level;
- mesa strata: a bit-exact port of WorldPainter's `Terrain.MESA` (64-entry layer table from
  `java.util.Random(0)`, 4-octave `FastPerlin` noise with seed offset 110335839, float-height top
  block), unit-tested against a Java oracle built from the WorldPainter jars.

Deliberately **not** reimplemented: `.world` format, GUI painting, layers, trees/objects, caves,
tunnels, ores, biome schemes, pre-1.18 platforms, plugins/scripts, lighting. `worldpainter/apply_scene.js`
stays as the path for opening scenes in the WorldPainter app and is untouched.

## Verification

`merna verify` reads the exported world back and checks:

1. **world vs maps**: every block in every column (25.2 M blocks per scene), all three heightmaps, and
   every 4×4 biome cell (98,304 per scene);
2. **world vs WorldPainter reference**: terrain top height, top block, water top and biome cells of the
   reference chunks (sections 0 and 10).

Result for all seven scenes (`merna export --force --verify --ref`):

| scene | world-vs-maps | ref top height | ref top block | ref water top | ref biomes | result |
|---|---|---|---|---|---|---|
| columbia_gorge | 0 mismatches | 0 | 0 | 0 (1 decorated skipped) | 0 | **OK** |
| hells_canyon | 0 | 0 | 0 | 0 | 0 | **OK** |
| grand_canyon | 0 | 0 | 0 (24,638 mesa columns skipped*) | 0 | 0 | **OK** |
| salmon_river | 0 | 0 | 0 | 0 | 0 | **OK** |
| pend_oreille | 0 | 0 | 0 | 0 | 0 | **OK** |
| leavenworth | 0 | 0 | 0 | 0 | 0 | **OK** |
| lake_wallula | 0 | 0 | 0 | 0 | 0 | **OK** |

\* **Mesa strata and WorldPainter's random import seed.** WorldPainter's script `createWorld()`
(`ImportHeightMapOp`) gives the tile factory a fresh `new Random().nextLong()` seed for every world
import, and that seed is not stored in the exported Minecraft world (nor in `level.dat`). The mesa
strata table, the band noise and the top-layer-depth noise are all seeded from it, so a WorldPainter
reference export has a random, unobservable mesa pattern: only ~10% of its mesa columns even fit the
seed-0 strata table. merna uses seed 0 and reproduces WorldPainter's arithmetic bit-for-bit (checked
against a Java oracle calling `Terrain.MESA.getMaterial` / `PerlinNoise` from the WorldPainter jars:
layers table and test columns match exactly). For reference comparison, mesa columns where both worlds
have a valid mesa strata material are counted as `mesa_strata_skipped` instead of mismatches; top
height, water and biomes are still compared. The one `decorated` column in columbia_gorge is a
WorldPainter surface chest sitting on the top water block.

## Performance (measured on a reference machine)

Reference machine: 8-core / 16-thread x86-64 desktop (16 logical CPUs), 16+ GB RAM, Windows, SSD,
release build. "Core" = the export report's own elapsed time; "wall" = wall clock around the process
including process start. These are measurements on one machine, not a hardware guarantee — see
[How the numbers vary by machine](#how-the-numbers-vary-by-machine).

**Seven 256 × 256 scenes** (256 chunks / 1 region each), 16 threads, best of 3:

| compression | core time | throughput | output |
|---|---|---|---|
| 1 | 8.3–9.7 ms | 26.4–30.7 k chunks/s | 1.01 MB |
| 3 | 8.1–9.1 ms | 28.3–31.6 k chunks/s | 1.01 MB |
| 6 | 8.2–9.3 ms | 27.7–31.4 k chunks/s | 1.01 MB |
| 9 | 8.8–11.5 ms | 22.2–29.0 k chunks/s | 1.01 MB |

Single thread, level 6: 22.2–29.4 ms (8.7–11.5 k chunks/s). End-to-end wall for one export
(including process start), level 6: **17–18 ms** for every scene.

**4096 × 4096 tiled scene** (16 × 16 copies of grand_canyon → 65,536 chunks, 64 regions, 257 MB
output), measured with RSS sampling:

| threads | level | wall | throughput | peak RSS |
|---|---|---|---|---|
| 16 | 1 | 1.10 s | 59.6 k chunks/s | 29 MB |
| 16 | 6 | 1.40 s | 46.7 k chunks/s | 29 MB |
| 16 | 9 | 2.23 s | 29.4 k chunks/s | 28 MB |
| 1 | 6 | 6.70 s | 9.8 k chunks/s | 26 MB |

Memory is bounded by one 512-row band of the four maps plus per-thread scratch and one region's
compressed chunks — it does not grow with map height, and only linearly (4 bytes × 512 rows × width)
with width. The band buffers are 8 MB at 4096 wide (~112 MB at 56,000 wide); on the reference machine
peak RSS for the 4096² scene was 26–29 MB.

**Against WorldPainter** (baseline measured on the same reference machine: 2.48 s no-op startup;
6.36 s lake_wallula and 7.70 s columbia_gorge for 256 chunks, single-threaded, ~17 ms CPU/chunk):

| dimension | WorldPainter | merna | fold |
|---|---|---|---|
| 256 × 256 scene, wall incl. startup | 6.36–7.70 s | 17–18 ms | **~350–450×** |
| 256 × 256 scene, export work only | 3.9–5.2 s (1 thread) | 8–10 ms (16 threads) / 22–29 ms (1 thread) | **~430×** (16 threads), **~180×** (1 thread) |
| CPU time per chunk | ~17 ms | ~21 µs (16 threads, L6) / ~87 µs (1 thread) | **~800×** / **~195×** |
| 4096 × 4096 (65,536 chunks) | ~18.6 CPU-min → ~70 s wall on 16 cores (extrapolated from 17 ms/chunk) | 1.40 s wall (16 threads, L6) | **~50× wall** (extrapolated) |
| 38,000 × 56,000 (8.31 M chunks, 8,250 regions, ~32 GB output) | ~39 CPU-hours → ~2.5 h on 16 cores, **and cannot load** (needs ~20–40 GB+ for tiles and 250 MB per export thread) | ~3.0 min on 16 threads (extrapolated from 46.7 k chunks/s), ~100–200 MB RAM | feasible vs infeasible; **~50× wall** if WP could run |
| RAM for a 4096² map | ≥250 MB per export thread + world/tile objects | **29 MB** measured peak RSS | **~10–30× less** (more on the full map) |

**Honest verdict on "1000×":** the literal 1000× wall-clock fold is not reached. What the architecture
does deliver is ~800× less CPU time per chunk, ~350–450× less wall clock on the small scenes (where
WorldPainter's startup and single-threaded region dominate), ~50× less wall clock on large maps
(extrapolated, if WorldPainter had the RAM and 16 cores), and a memory footprint that turns the full
38k × 56k map from "cannot load" into a ~3-minute, ~150 MB batch job on the reference machine. On
other hardware the absolute numbers move; the folds below are order-of-magnitude and hardware-dependent.

### How the numbers vary by machine

- **Cores.** `--threads` defaults to all logical CPUs (`std::thread::available_parallelism`). Scaling is
  near-linear until memory bandwidth, libdeflate or disk saturates: on the reference machine the 4096²
  level-6 export went from 6.70 s on 1 thread to 1.40 s on 16 (4.8×, not 16×), the rest being PNG
  decode/band reading, region assembly and I/O. More physical cores help; SMT helps less.
- **Single-thread speed.** A chunk costs ~85 µs of CPU at level 6 on the reference machine (block fill,
  direct NBT, libdeflate). Faster or slower cores scale that roughly linearly, so CPU-time-per-chunk
  folds against WorldPainter are the most portable metric: both sides run on the same CPU.
- **Disk.** Output is ~3.9 KB/chunk (257 MB for 65,536 chunks; ~32 GB for the full map). The 1.40 s
  4096² run implies ~185 MB/s sustained writes; slower disks, network shares or on-access virus
  scanners will cap large exports. Region files are written sequentially, so an SSD/NVMe is recommended.
- **RAM.** Bounded by the 512-row band buffers (4 bytes × 512 rows × width), per-thread scratch and one
  region's compressed chunks; it does not grow with map height. 4096 wide → ~8 MB of bands (~26–29 MB
  RSS observed); 56,000 wide → ~112 MB of bands (~150 MB RSS); 256 wide → a few MB.
- **Compression level.** Level 1 is fastest and slightly larger, 6 is the default balance, 9–12 are
  smaller but slower (table above); on large maps level 1 was ~20% faster than level 6.
- **WorldPainter comparison.** Its 256² time is dominated by fixed JVM/Swing/Nashorn startup plus a
  single-threaded region, so a faster CPU or newer JVM shrinks both its startup and the small-scene
  wall fold. More cores increase the large-map fold (its lighting pass is serial per region, merna
  parallelizes per chunk). The "cannot load" limit for 38k × 56k is memory (~250 MB per export thread
  plus world/tile objects) and applies to any normal PC.
- **Measure your own machine:** `merna bench --maps DIR --threads N --levels 1,3,6,9 --json` reports
  `logical_cpus`, `threads`, and per-level timings, throughput and output bytes; time `merna export`
  for wall clock and compare against `wpscript` on the same box.

## Repository

- Remote: <https://github.com/honsda/merna>
- Reference implementation: <https://github.com/Captain-Chaos/WorldPainter> (GPL-3.0; analyzed at
  commit `8e3329a`, version 2.27.2-SNAPSHOT — analysis only, no code copied; mesa/Perlin arithmetic was
  ported from the published algorithm and verified against the installed jars as an oracle)
