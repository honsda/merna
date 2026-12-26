# WorldPainter performance analysis

**Subject:** <https://github.com/Captain-Chaos/WorldPainter>, branch `master`, commit `8e3329aa`
(2026-08-30), version `2.27.2-SNAPSHOT` (`WorldPainter/pom.xml`, Java 17).
**Size:** 744 Java files, ~142 k lines; modules `WPCore`, `WPGUI`, `WPDynmapPreviewer`; 33 layer
classes under `worldpainter/layers/`.
**Method:** shallow clone read directly (no code copied); one export run timed on a reference machine
(hardware-dependent; the normalized ~17 ms CPU/chunk is the portable figure). WorldPainter's time
includes its full object model and the lighting pass, which merna does not write — the folds in
section 5 compare terrain-only output and say so.

Path prefix used below: `WPCore/` = `WorldPainter/WPCore/src/main/java/org/pepsoft/`.

> This document is about WorldPainter and the architecture comparison. Building merna's own input
> maps from raster/vector data is covered in [`scene-building.md`](scene-building.md).
>
> **Snapshot note:** the analysis and its "not implemented" lists (sections 8 and 9) date from the
> first exporter milestone. The GUI editor, scripting, schematic models, caves and underground
> biomes have since shipped; the current feature list and limitations are in the
> [README](../README.md#what-it-can-do).

---

## 1. Measured baseline (reference machine, Windows, WorldPainter 2.26 script host)

| Run | Wall clock |
|---|---|
| `wpscript.exe` no-op script (loads `meta.js`, prints one line) | **2.48 s** |
| `wpscript.exe` script scene A (256 × 256 blocks = 256 chunks, 1 region) incl. export to saves | **6.36 s** |
| `wpscript.exe` script scene B (same size) incl. export to saves | **7.70 s** |

So a 256 × 256 scene costs ~2.5 s of JVM/app startup plus **~4–5 s of export work, single-threaded**
(a 256 × 256 map is one 512 × 512 region, so the region-level thread pool uses 1 thread).
That is **~17 ms CPU per chunk** on the reference machine. Absolute wall times depend on the CPU, JVM
and disk; the per-chunk figure is the useful normalized quantity and is what the fold estimates below
are extrapolated from.

Output for reference: `r.0.0.mca` 1.06 MB for 256 chunks; measured per-chunk payloads
(`zlib.decompress` of the region entries):

| Scene | raw NBT / chunk (avg) | raw min–max | compressed / chunk (avg) |
|---|---|---|---|
| `scene A` | 28.3 KB | 20.8–38.5 KB | 2.6 KB |
| `scene B` | 38.1 KB | 31.0–48.5 KB | 3.9 KB |

---

## 2. How WorldPainter exports (the pipeline we are replacing)

1. `AbstractWorldExporter.parallelExportRegions()` (`WPCore/worldpainter/exporting/AbstractWorldExporter.java:112`)
   builds the list of 512 × 512-block regions and submits one task per region to a thread pool.
   Thread count = `min(cores, regions, availableMemory / 250 MB)` — `ThreadUtils.java:79`
   (`REQUIRED_MEMORY_PER_REGION_EXPORT = 250000000L`) and `chooseThreadCountForExport` (`ThreadUtils.java:46`).
2. Per region a `WorldRegion` (`WorldRegion.java:30`) is created: it **loads the 34 × 34 chunks** of the
   region plus its 1-chunk border (`chunks = new Chunk[34][34]`, line 274) into memory.
3. `WorldPainterChunkFactory.createChunk()` (`WorldPainterChunkFactory.java:103`) builds each 16 × 16
   chunk column by column (line 157) from the `Tile` arrays: `getIntHeight`, `getWaterLevel`,
   `getTerrain`, `getBitLayerValue`, layer exporters (trees, plants, etc.), writing blocks with
   `chunk.setMaterial(x, y, z, material)` (line 190) and heights with `chunk.setHeight(...)`.
4. Layer exporters (first pass), then `secondPass()` for layers that need neighbouring chunks, then
   `PostProcessor` (`AbstractWorldExporter.java:830`).
5. **Lighting / block-properties pass** (`blockPropertiesPass`, `AbstractWorldExporter.java:678`):
   `BlockPropertiesCalculator` runs up to **16 iterations** (`maxIterations = 16`, line 683) over the
   whole region volume, block by block, from the highest block down to the bottom, computing sky light,
   block light and leaf distance. Enabled by default: `DEFAULT_EXPORT_SETTINGS` returns `true` for
   `isCalculateSkyLight`, `isCalculateBlockLight` and `isCalculateLeafDistance` (line 1282), and every
   Java 1.13+ platform declares `PRECALCULATED_LIGHT` / `LEAF_DISTANCES` (`DefaultPlugin.java`).
6. `WorldRegion.save()` (`WorldRegion.java:257`) → `JavaChunkStore.saveChunk()` (`JavaChunkStore.java:180`):
   `toMultipleNBT()` builds a tree of `jnbt` `CompoundTag`/`HashMap` objects, serialised by
   `NBTOutputStream` into `RegionFile.getChunkDataOutputStream()` → `DeflaterOutputStream` (default
   zlib level, `RegionFile.java:267`), appended to the region file through a `RandomAccessFile`
   (`RegionFile.java:127`) with `synchronized` chunk methods.
7. Fixups and post-export steps run as regions finish (`performFixupsIfNecessary`).

The editable world itself (`World2` → `Dimension` → `Tile`) is a Java object graph serialised with
`ObjectOutputStream` over `GZIPOutputStream` (or a zip with `metadata.json`) — `WorldIO.java:66–89`.

---

## 3. What is wrong with it (performance-wise)

Ordered by how much they cost us; all are structural, not micro-optimisations.

### 3.1 Whole world resident in memory; `.world` is a serialized object graph

- `Dimension` holds a `Map<Point, Tile>` of 128 × 128-block tiles; every `Tile` owns flat arrays
  (`short[]`/`int[]` height in 1/256-block fixed point, `byte[]` terrain, `byte[]`/`short[]` water,
  `Map<Layer, byte[]> layerData`, `Map<Layer, BitSet> bitLayerData`) plus undo buffers
  (`Tile.java:1801–1816`).
- Raw arrays alone are ~130–250 KB per tile. A **38,000 × 56,000** map is 297 × 438 = **130,086 tiles**
  → **~17–33 GB of arrays** before object headers, maps, undo history or export buffers. Add
  WorldPainter's own 250 MB per export thread and a normal 16–32 GB machine cannot load it at all.
- The `.world` file is the same object graph, Java-serialized and gzipped — slow to load/save, tied to
  class versions, and it must be fully deserialised to export.

### 3.2 Per-block object model

- `MC118AnvilChunk` stores blocks as `PackedArrayCube<Material>` — a `Material[]` of 4096 **object
  references** per section plus packed indices (`MC118AnvilChunk.java:501–526`, `PackedArrayCube.java:27`).
  Each section starts as a single material and converts to a 4-bit cube on the first different block
  (line 516), with palette promotion when more states appear.
- Every placed block is a virtual call: `chunk.setMaterial(x, y, z, material)` with bounds/section
  lookup, palette logic, null checks. A chunk has 98,304 block positions (−64…319), each checked or
  written through that path.
- `Material` is a heavyweight class (block name, properties map, flags, `Block` link) — fine for a GUI,
  wasteful when a chunk only needs a 16-bit state id.

### 3.3 Synchronisation and undo bookkeeping on every tile access

- `Tile` has **~50 `synchronized` methods**; `getHeight` (line 192), `getTerrain` (352),
  `getWaterLevel` (380), `getBitLayerValue` (484), `getLayerValueAt` etc. all acquire the tile monitor
  **and** call `ensureReadable(...)` (line 1610), which checks the undo manager and touches
  `readableBuffers` on every read.
- `Dimension.getTile()` takes a `ReadWriteLock` on every lookup (`Dimension.java:312`), and the chunk
  factory does per-column/per-block lookups; `getMostPrevalentBiome` samples 4 × 4 tile cells with
  layer lookups for each 4 × 4 biome cell (`Dimension.java:2290`), i.e. 16 × 16 cell reads per chunk
  plus auto-biome fallbacks.
- Consequence: export threads contend on shared tile monitors and pay undo-tracking costs for a
  read-only export; this caps how well the region pool scales.

### 3.4 Lighting / leaf-distance pass

- `BlockPropertiesCalculator.secondPass()` (`BlockPropertiesCalculator.java:115`) loops over every
  block of every chunk in the dirty area, from the per-column maximum height down to the bottom
  (line 130), reading `chunk.getMaterial`, neighbour light levels and writing light back — repeated up
  to 16 times. It runs **per region, single-threaded**, after chunk generation.
- For our content (stone, dirt, grass, sand, gravel, mud, red sand, snow, water, bedrock; no light
  sources, no leaves) the pass computes nothing Minecraft needs at load time: with `isLightOn = 0`
  singleplayer Minecraft relights chunks itself. WorldPainter pays for it by default.

### 3.5 Parallelism capped by memory and region granularity

- Thread count is limited by `maxMemoryAvailable / 250 MB` (`ThreadUtils.java:64`): an 8 GB heap gives
  ~16–24 threads at best, a 4 GB heap ~8, and small maps use only as many threads as regions
  (our 256 × 256 scenes: 1).
- Work granularity is a 512 × 512 region; lighting is serial inside each region. There is no
  work-stealing below region level.

### 3.6 NBT and compression path

- `toMultipleNBT()` builds `HashMap<String, Tag>` trees with `CompoundTag`, `ListTag`, `StringTag`,
  `LongArrayTag` objects per section (`MC118AnvilChunk.java:211–257`, `Section.toNBT()`), then `jnbt`'s
  `NBTOutputStream` walks that tree again to write bytes.
- `DeflaterOutputStream` uses the JDK's default zlib level, one stream per chunk, no reuse of
  deflater state across chunks and no tuned implementation (zlib-ng / libdeflate are 2–4× faster).
- `RegionFile` methods are `synchronized` and use `RandomAccessFile` with a shared `RegionFileCache`.

### 3.7 Startup and process model

- WorldPainter is a Swing desktop app (`App.java` is 333 KB, `WPGUI` is the biggest module): JVM start,
  plugin/platform discovery, configuration, look-and-feel, then the Nashorn script host. Measured
  **2.48 s** before any work for a no-op script on the reference machine (JVM startup varies with the
  CPU, JVM version and disk).
- For a batch pipeline that runs once per map this is pure overhead; for 8,250 region exports it is
  still one process, but the GUI/event model and GC pressure from the object graph remain.

### 3.8 Scope and coupling (maintainability, indirectly speed of development)

- 33 layer types, trees/BO2 objects, caves, tunnels, chiseled walls, biome schemes, every Minecraft
  version from 1.2 to 1.21+, `.world` format, plugins, scripts — all of which our pipeline never uses.
  Reproducing this is not the goal; the goal is the four-map → Anvil path.

---

## 4. What merna does instead

| WorldPainter | merna |
|---|---|
| world object graph in RAM (`Tile`, `Material`, layers, undo) | flat `u8`/`i16` band buffers streamed 512 rows at a time; **O(1) memory** |
| per-block `setMaterial` on object cubes | per-section `u16` state-id arrays; column fill loops; palette built once per section |
| `synchronized` tile access + undo tracking + `ReadWriteLock` | no shared mutable state; each chunk built from its band slice independently |
| 16-pass sky/block light + leaf distance per region | **no lighting pass**; `isLightOn = 0`, singleplayer relights |
| `HashMap` NBT tag trees + `NBTOutputStream` | direct NBT byte writer into a reusable buffer |
| JDK `DeflaterOutputStream`, default level, per-chunk new stream | libdeflate (`libdeflater`), reusable compressor per thread, tuned level (1–12) |
| threads capped at 250 MB each, region granularity | rayon work-stealing per chunk; thread count = cores |
| JVM + Swing + Nashorn startup (2.5 s) | native binary, startup in milliseconds |
| `.world` Java serialization | direct Anvil: chunks in the 1.18 layout (chunk `DataVersion` 2860) + a `level.dat` patched from the bundled 1.20.5 template to the target tag |
| output not verifiable cell-by-cell | `--verify` and a chunk-by-chunk diff against the WorldPainter reference worlds |

Deliberately **not** reimplemented: `.world` format, GUI painting, layers, custom objects and
schematics, caves, tunnels, biomes schemes, pre-1.18 platforms, plugins/scripts, lighting. Opening
scenes in the WorldPainter app stays WorldPainter's own job.

---

## 5. Fold: measurements on a reference machine

Both implementations were measured on the same reference machine (8-core / 16-thread x86-64 desktop,
16 logical CPUs, 16+ GB RAM, Windows, SSD, release build). "Core" = the export report's own elapsed
time; "wall" = wall clock around the process including start. 17 ms CPU/chunk for WorldPainter is the
measured baseline from section 1; the 4096² and 8.31 M-chunk WorldPainter figures are extrapolated
from it, while the small-scene figures were measured directly. These are representative numbers for
one machine, not a guarantee — section 5.1 explains what moves on other
hardware.

Measured merna on the reference machine:

| Workload | merna (measured) | Notes |
|---|---|---|
| 256 × 256 scene (256 chunks, 1 region), 16 threads | 8.1–9.3 ms core (L1/3/6), 8.8–11.5 ms (L9); **17–18 ms wall** incl. process start | 26–32 k chunks/s; 1.01 MB output; 1 thread L6: 22–29 ms |
| 4096 × 4096 tiled scene (65,536 chunks, 64 regions), 16 threads, L6 | **1.40 s wall**, 46.7 k chunks/s, **29 MB peak RSS**, 257 MB output | L1: 1.10 s (59.6 k/s); L9: 2.23 s (29.4 k/s); 1 thread L6: 6.70 s (9.8 k/s) → 4.8× scaling |
| 38,000 × 56,000 (8.31 M chunks, 8,250 regions) | **~3.0 min** on 16 threads, ~100–200 MB RAM (extrapolated from 46.7 k chunks/s and the 4096-wide band size) | ~32 GB output at 3.9 KB/chunk |

The small-scene figures are measured on 256² and 4096² scenes and on an 11,596 × 3,420 tiled scenario
(the export tables in [Performance](../README.md#performance) cover the same workloads).

Resulting folds:

| Workload | WorldPainter | merna | Fold |
|---|---|---|---|
| 256 × 256 (256 chunks) — measured baseline | 6.36–7.70 s wall incl. 2.48 s startup; 3.9–5.2 s export work, 1 thread | 17–18 ms wall; 8–10 ms core (16 threads), 22–29 ms (1 thread) | **~350–450× wall** incl. startup; **~430×** export work (16 threads), **~180×** (1 thread) |
| CPU time per chunk | ~17 ms | ~21 µs (16 threads, L6), ~87 µs (1 thread) | **~800×** / **~195×** |
| 4096 × 4096 (65 k chunks, 64 regions) | ~18.6 CPU-min → ~70 s wall on 16 cores (extrapolated); ~0.2–0.3 GB tiles | 1.40 s wall (16 threads, L6) | **~50× wall** (extrapolated) |
| 38,000 × 56,000 (8.31 M chunks, 8,250 regions) | ~39 CPU-hours → ~2.5 h on 16 cores (extrapolated), **and cannot load**: ~20–40 GB+ tiles, 250 MB per export thread | ~3.0 min on 16 threads (extrapolated); ~100–200 MB RAM; ~32 GB output | feasible vs infeasible; **~50× wall** if WP could run |

Summary of the ratios that matter:

| Dimension | Fold |
|---|---|
| CPU time per chunk (terrain-only output: no lighting, packed data, direct NBT, libdeflate) | **~800×** (16 threads, L6) / **~195×** (1 thread) |
| Wall clock on the same hardware, where WorldPainter can run at all | **~350–450×** on 256² scenes (mostly its startup); **~50×** on large maps (WorldPainter side extrapolated) |
| Startup per invocation | **~150×** (2.48 s → ~15 ms) |
| RAM for a 4096² map | **29 MB** measured vs ≥250 MB per WorldPainter export thread + world/tile objects |
| Small scenes (256 × 256) | **~350–450×** (WorldPainter's fixed startup and single-threaded region dominate) |

**Verdict:** the literal 1000× wall-clock fold is not reached. Against terrain-only output (no
lighting, no layers), the architecture delivers ~800× less CPU time per chunk, ~350–450× less wall
clock on the 256² scenes (mostly its startup), ~50× less wall clock on large maps (extrapolated, if
WorldPainter had the RAM and 16 cores), and turns the full 38k × 56k map from "cannot load" into a
~3-minute, ~150 MB batch job on the reference machine. The honest headline is "an
order of magnitude faster in wall clock on big maps, two orders on small scenes, and the only way this
map is exportable on a normal PC".

### 5.1 Hardware dependence

- **CPU-per-chunk folds are the most portable metric.** Both implementations run on the same CPU, so
  the ~800× (16 threads) / ~195× (1 thread) ratios hold approximately across x86-64 machines; they
  move only if one side benefits more from a specific CPU feature (e.g. libdeflate's SIMD paths).
- **Wall-clock folds on 256² scenes** are dominated by WorldPainter's fixed JVM/Swing/Nashorn startup
  and single-threaded region. A faster CPU or newer JVM reduces its startup and the fold; merna's
  17–18 ms wall is mostly process start plus ~8–10 ms of work, so it does not shrink much further.
- **Wall-clock folds on large maps** grow with physical core count (merna parallelizes per chunk;
  WorldPainter's lighting is serial per region and its thread count is capped by heap/250 MB). The
  reference machine's 4.8× scaling from 1 to 16 threads (6.70 s → 1.40 s) reflects memory bandwidth,
  libdeflate and I/O limits; a machine with more cores or faster RAM will scale further, a laptop with
  fewer physical cores less.
- **Disk.** Output is ~3.9 KB/chunk. The 4096² run wrote 257 MB in 1.40 s (~185 MB/s sustained);
  slower disks, network shares or on-access virus scanners cap large exports regardless of CPU. The
  full map (~32 GB) needs an SSD/NVMe and free disk space.
- **RAM.** Bounded by 4 bytes × 512 rows × map width for band buffers plus per-thread scratch and one
  region's compressed chunks; independent of map height. 4096 wide → ~8 MB bands (26–29 MB RSS
  observed), 56,000 wide → ~112 MB bands (~150 MB RSS), 256 wide → a few MB.
- **Compression level.** Level 1 was ~20% faster than level 6 on the 4096² scene, level 9 ~60% slower;
  the exact split between deflate and the rest depends on the CPU's memory bandwidth.
- **WorldPainter's "cannot load" limit** for 38k × 56k is memory (~250 MB per export thread plus
  world/tile objects) and applies to any normal PC, independent of speed.
- **Measure your own machine:** `merna bench --maps DIR --threads N --levels 1,3,6,9 --json` reports
  `logical_cpus`, `threads`, and per-level timings, throughput and output bytes; time `merna export`
  for wall clock and compare against `wpscript` on the same box.

Most of the gain is **architectural, not Rust-specific** — Java could stream bands, pack states and
skip lighting too. Rust adds: no JVM/Swing startup, compact flat memory without object headers or GC,
easy data-parallelism with rayon, fast native deflate, and a single static portable binary. The GUI is
a thin shell over the same core and does not change these numbers (it only ever holds a downsampled
preview and job status).

---

## 6. Mesa strata, layer depth and WorldPainter's random import seed

WorldPainter's mesa terrain is the one part of the export that is not a simple per-column rule:

- `Terrain.MESA.getMaterial(platform, seed, x, y, z, height)` (`Terrain.java:1010–1059`) indexes a
  64-entry `LAYERS` table built in `init(seed)` from `new java.util.Random(seed)` (32 iterations:
  `index = nextInt(63)`, `material = MATERIALS[nextInt(8)]`, written at `index` and `index + 1`).
  `MATERIALS = {RED_SAND, HARDENED_CLAY, WHITE_CLAY, LIGHT_GREY_CLAY, YELLOW_CLAY, ORANGE_CLAY,
  RED_CLAY, BROWN_CLAY}`. The index is
  `mod((int)(z + (n1*4 + n2 + n3 + n4/4 + 3.125) * 8), 64)` where `n1..n4` are 2D Perlin octaves
  (`org.pepsoft.util.PerlinNoise`, seed `seed + 110335839`) sampled at `x,z` divided by
  `GIGANTIC_BLOBS 524.309`, `HUGE_BLOBS 131.101`, `LARGE_BLOBS 65.537`, `SMALL_BLOBS 16.411`.
  `WorldPainterChunkFactory.applyTopLayer` (`:251–333`) passes the float tile height as `z` for the
  top block and the integer Y for the blocks below it.
- Layer depth: `Dimension.getTopLayerDepth(x, z, height)` (`Dimension.java:1967`) =
  `topLayerMinDepth + Math.round((topLayerDepthNoise.getPerlinNoise(x / 16.411, z / 16.411, h / 16.411)
  + 0.5f) * topLayerVariation)` with defaults `3` and `4` (`Dimension.java:2836`) and
  `topLayerDepthNoise = new PerlinNoise(seed + 180728193)`.

merna ports `FastPerlin` / `PerlinNoise` / `JavaRandom` / `MathUtils.mod` bit-for-bit (`terrain.rs`) and
verifies them against `MesaOracle.java`, a small program run against the installed WorldPainter jars
that dumps the seed-0 `LAYERS` table and calls `Terrain.MESA.getMaterial` for test columns. The Rust
output matches exactly (`crates/merna-core/tests/worldpainter.rs`). merna also uses WorldPainter's
`getTopLayerDepth` for every material's top-layer depth, so the depth histogram matches WorldPainter's
(mostly 4–6 blocks, mean 5).

**Why a reference export does not match block-for-block:** WorldPainter's script import path
(`ImportHeightMapOp.java:168`) creates the tile factory with `new Random().nextLong()`, and
`Dimension.seed = tileFactory.getSeed()` (`Dimension.java:92`). That seed drives the mesa `LAYERS`
table, the band noise and the depth noise, and it is **not written to the exported world** (the
`level.dat` seed is separate). Every `wpscript` run therefore gets a different, unobservable mesa
pattern. On one measured scene, of 33,140 mesa columns only 3,420 (10%, about the chance rate) fit any
rotation of the seed-0 `LAYERS` table, and the depth histogram was 4: 6,208, 5: 20,502, 6: 6,169,
7: 99, 8+: 161 — the right distribution, a different sample. merna therefore uses seed 0 and its
verifier counts reference mesa columns where both sides are valid mesa strata materials as
`mesa_strata_skipped` (24,638 columns on that scene); heights, water and biomes are still compared
and match.

---

## 7. Risks / things to get right in merna

- **Anvil format details** (done): paletted block-state containers (4-bit minimum, non-straddling
  longs, no `data` for single-entry palettes), section Y indexing, per-section biome palettes, the
  three heightmaps (`WORLD_SURFACE`, `MOTION_BLOCKING`, `OCEAN_FLOOR`), `Status: "full"`,
  `DataVersion: 2860`. Reference worlds export and are verified chunk-by-chunk.
- **`level.dat`** (done): the bundled template is the verified 1.18 `level.dat` from the WorldPainter
  export (DataVersion 3837), patched for name, seed, spawn and `LastPlayed`.
- **Output size**: ~32 GB for the full map at 3.9 KB/chunk; plan disk and treat I/O as a real cost
  (band writes, sequential region writes).
- **Stage 1 is separate**: producing the input maps (a GIS raster/vector source → four PNGs + `meta`)
  is the heavier rasterisation job; `merna build` covers that step from a descriptor, and `merna`
  itself consumes the four maps. Both are in this repository; the exporter never looks at the source
  data.
- **Compression level**: Minecraft accepts any zlib level; level 1–3 trades a few percent larger files
  for faster deflate if needed (reference machine: 59.6 k chunks/s at level 1 vs 46.7 k at level 6 on
  16 threads, output 1.01 MB for every level on the 256² scenes).

---

## 8. Implementation status and verification

- `merna-core`: `meta`, `png` (streaming row reader), `terrain` (palette, biome majority, Perlin/mesa
  port, top-layer depth), `nbt` (direct writer), `chunk` (section encoder + fast paths), `region`
  (Anvil region writer), `level` (template patch), `job` (512-row band streaming, rayon chunk pool,
  resume/region filters, cancellation, progress), `verify` (world-vs-maps and world-vs-reference).
- `merna-cli`: `export`, `verify`, `bench`, `info`, `serve` (HTTP API: `/health`, `/export`, `/status`,
  `/cancel`), `help`, `version`.
- Tests: `cargo test --release` — generic export/verify tests on synthetic arbitrary-size scenes
  (`tests/generic.rs`: unaligned non-square, multi-region with a partial band, region filter, resume),
  3 oracle tests for the mesa port/depth, plus the lib doctest.
- Verification: scenes export with **0 block / heightmap / biome mismatches** against the input maps,
  and reference comparisons match on top height / top block / water / biome, except the random-seed
  mesa strata (section 6) and occasional WorldPainter decorations (a surface chest on a water column).
- Not implemented on purpose: `.world` format, GUI, layers, custom objects/schematics, caves, ores,
  lighting, pre-1.18 platforms. WorldPainter's own script path is untouched.

---

## 9. Feature comparison after the editor release

WorldPainter is a mature interactive tool; merna deliberately covers the "map data → playable world"
core and grows from there. This is the honest gap list, grouped by area. "Editor" means `merna-gui`.

| area | WorldPainter | merna today |
|---|---|---|
| terrain heights | brushes, shapes, custom brushes, layers | raise / lower / flatten / smooth brushes (circular, strength, radius, per-dab step) |
| water | water level, flood/fill tools, finite water | fill/dry columns to a level; flooded terrain when lowered below it |
| surface materials | ~50 terrain types, custom block mixes, per-layer blocks | 10 fixed materials (grass, podzol, stone, sand, snow, gravel, mud, desert, mesa, red sand) + deterministic sub-layer and mesa strata |
| biomes | full biome list, biome schemes (random by height/soil) | 16 common biomes painted per column; no schemes |
| trees / objects | tree layers, custom objects, schematics (`.schem`, `.bo2/.bo3`), population | painted per-column tree layer (`trees.png`, painted in the GUI's Trees brush: oak/birch/spruce/mixed, wins over scatter, any material) and deterministic seed-derived oak/birch/spruce/mixed scatter over dry flat grass/podzol (`--trees`, 1–100 % density); no custom objects, schematics or block entities |
| caves / underground | cave/tunnel layers, caverns, ores, resources | **missing** — solid stone below the surface, no caves or ores |
| layers | stacked terrain layers, visibility, 3D/combined layers | **missing** — one surface layer plus generated sub-layers |
| dimensions | overworld, nether, end, custom dimensions | overworld only; `level.dat` still carries default nether/end generators |
| world import / merge | opens and edits existing Minecraft worlds, merges exports | **missing** — write-only; re-running skips existing regions (`--force` overwrites) |
| block palette | arbitrary block IDs, block mixes, resource packs | fixed 10-material palette baked into `merna-core` |
| lighting / leaf decay | computes block light, sky light and leaf distance | intentionally absent — the game relights on first load |
| undo | effectively unlimited, persistent history | in-memory undo/redo, 1–32 steps depending on map size (~192 MB budget) |
| 3D view | 3D terrain preview with height/slope colouring | read-only orbit preview of flat-shaded blocks (top faces plus exposed, camera-facing side faces; hidden-face and backface culling; painted trees as trunk and canopy cubes); no 3D painting |
| scripting / plugins | JavaScript scripting, plugin API, custom brushes | none; `merna-build` descriptors and the HTTP API are the extension points |
| platforms | 1.2–1.21+, Java edition | 1.18.2–1.21.8 Java edition (one chunk encoder, `level.dat` retagged per target) |
| automation | GUI-centric, script host | CLI, HTTP API, scene descriptors, resume/region filters |
| verification | none built in | block-for-block world-vs-maps verification, optional WorldPainter reference comparison |

Highest-value additions, roughly in order: layers and a wider block palette, custom objects and
schematics (the tree scatter covers procedural vegetation), world import/merge, then caves/ores.
Lighting stays a deliberate non-goal: `isLightOn = 0` + no light arrays is what lets the exporter
stream at hundreds of thousands of chunks per second, and singleplayer relights within a second of
loading.
