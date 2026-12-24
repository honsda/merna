# WorldPainter performance analysis

**Subject:** <https://github.com/Captain-Chaos/WorldPainter>, branch `master`, commit `8e3329aa`
(2026-08-30), version `2.27.2-SNAPSHOT` (`WorldPainter/pom.xml`, Java 17).
**Size:** 744 Java files, ~142 k lines; modules `WPCore`, `WPGUI`, `WPDynmapPreviewer`; 33 layer
classes under `worldpainter/layers/`.
**Method:** shallow clone read directly (no code copied); one export run timed on this machine.

Path prefix used below: `WPCore/` = `WorldPainter/WPCore/src/main/java/org/pepsoft/`.

---

## 1. Measured baseline (this machine, Windows, WorldPainter 2.26 script host)

| Run | Wall clock |
|---|---|
| `wpscript.exe` no-op script (loads `meta.js`, prints one line) | **2.48 s** |
| `apply_scene.js lake_wallula` (256 × 256 blocks = 256 chunks, 1 region) incl. export to saves | **6.36 s** |
| `apply_scene.js columbia_gorge` (same size) incl. export to saves | **7.70 s** |

So a 256 × 256 scene costs ~2.5 s of JVM/app startup plus **~4–5 s of export work, single-threaded**
(a 256 × 256 map is one 512 × 512 region, so the region-level thread pool uses 1 thread).
That is **~17 ms CPU per chunk**.

Output for reference: `r.0.0.mca` 1.06 MB for 256 chunks; measured per-chunk payloads
(`zlib.decompress` of the region entries):

| Scene | raw NBT / chunk (avg) | raw min–max | compressed / chunk (avg) |
|---|---|---|---|
| `columbia_gorge` | 28.3 KB | 20.8–38.5 KB | 2.6 KB |
| `grand_canyon` | 38.1 KB | 31.0–48.5 KB | 3.9 KB |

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
  **2.48 s** before any work for a no-op script.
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
| JDK `DeflaterOutputStream`, default level, per-chunk new stream | zlib-ng (or libdeflate), reusable compressors per thread, tuned level |
| threads capped at 250 MB each, region granularity | rayon work-stealing per chunk; thread count = cores |
| JVM + Swing + Nashorn startup (2.5 s) | native binary, startup in milliseconds |
| `.world` Java serialization | direct Anvil: `level.dat` (patched 1.18 template, DataVersion 2860) + `r.x.z.mca` |
| output not verifiable cell-by-cell | `--verify` and a chunk-by-chunk diff against the WorldPainter reference worlds |

Deliberately **not** reimplemented: `.world` format, GUI painting, layers, trees/objects, caves,
tunnels, biomes schemes, pre-1.18 platforms, plugins/scripts, lighting. `worldpainter/apply_scene.js`
stays as the path for opening scenes in the WorldPainter app.

---

## 5. Fold estimate

Assumptions (all labelled estimates, not measurements of code that does not exist yet):

- WorldPainter per-chunk CPU ≈ **17 ms** (measured: 4–5 s single-threaded for 256 chunks).
- merna per-chunk CPU ≈ **0.3–0.8 ms** single-core: ~33 KB raw NBT per chunk measured, direct encode
  ~0.05 ms, zlib-ng level ~6 at ~150 MB/s per core ≈ 0.2–0.3 ms, block/section fill ~0.05 ms, plus I/O.
- Raw NBT ≈ 33 KB/chunk, compressed ≈ 3.3 KB/chunk (measured averages, columbia/grand canyon).
- 38,000 × 56,000 = 2.128 G columns = 8.31 M chunks = 8,250 regions = 130 k tiles.

| Workload | WorldPainter | merna (estimate) | Fold |
|---|---|---|---|
| 256 × 256 (256 chunks, 1 region) — measured baseline | 7.7 s wall (2.5 s startup + ~5 s work, 1 thread) | ~0.05–0.15 s | **~50–150× wall**; ~30–90× on work alone |
| 1024 × 1024 (16 k chunks, 16 regions) | ~2.5 s + 16 k × 17 ms ≈ 4.7 CPU-min → ~20–25 s on 16 cores | ~1–2 s | **~10–20×** |
| 4096 × 4096 (65 k chunks, 64 regions) | ~2.5 s + 65 k × 17 ms ≈ 19 CPU-min → ~75–90 s on 16 cores; ~0.2–0.3 GB tiles | ~4–6 s | **~15–20×** |
| 38,000 × 56,000 (8.31 M chunks, 8,250 regions) | ~40 CPU-hours (≈ 2.5 h on 16 cores) **if** it loads; needs ~20–40 GB for tiles + 250 MB/thread → **infeasible on a normal machine** | ~0.7–1.8 CPU-hours → **~5–12 min on 16 cores**; ~27 GB output; < 1 GB RAM | feasible vs infeasible; **~10–20× wall** if WP had the RAM |

Summary of the ratios that matter:

| Dimension | Fold |
|---|---|
| CPU per chunk (same work, no lighting, packed data, direct NBT) | **~20–50×** |
| Wall clock on the same hardware, where WorldPainter can run at all | **~10–20×** |
| Startup per invocation | **~250×** (2.48 s → ~10 ms) |
| RAM for the full 38k × 56k map | **~30–100× less** (20–40 GB+ → < 1 GB, flat) |
| Small scenes (256 × 256) | **~50–150×** (WorldPainter's fixed startup dominates) |

**Verdict:** the earlier 3× target is beaten by a wide margin — a realistic general claim is
**~10–20× on the same machine and map**, rising to **30–100×** on small maps (startup) and on memory
(the 38k × 56k map goes from "cannot load" to a ~10-minute batch job). 100× on raw export throughput
for a big map is not a claim I would make; the honest headline is "an order of magnitude faster and
~50× less memory, and the only way this map is exportable on a normal PC".

Most of the gain is **architectural, not Rust-specific** — Java could stream bands, pack states and
skip lighting too. Rust adds: no JVM/Swing startup, compact flat memory without object headers or GC,
easy data-parallelism with rayon, fast native deflate, and a single static portable binary. The GUI is
a thin shell over the same core and does not change these numbers (it only ever holds a downsampled
preview and job status).

---

## 6. Risks / things to get right in merna

- **Anvil format details**: paletted block-state containers (4-bit direct for ≤16 states, ≥5-bit
  indirect otherwise, non-straddling longs), section Y indexing, per-section biome palettes, the three
  heightmaps (`WORLD_SURFACE`, `MOTION_BLOCKING`, `OCEAN_FLOOR`), `Status: "full"`, `DataVersion: 2860`.
  The verified WorldPainter-exported worlds are the reference for chunk-by-chunk diffs.
- **`level.dat`**: patch the verified 1.18 template (name, seed, spawn, world borders); never hand-build
  it from memory.
- **Output size**: ~27 GB for the full map; plan disk and treat I/O as a real cost (band writes,
  sequential region writes).
- **Stage 1 is separate**: producing the 38k × 56k maps (NHDPlus HR + 3DEP → four PNGs + `meta`) is the
  heavier rasterisation job and is not part of merna; merna consumes the maps as they are.
- **Compression level**: Minecraft accepts any zlib level; level 1–3 trades ~30–50 % larger files for
  roughly 2× faster deflate if needed.
