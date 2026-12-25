# Case: NHDPlus HR / 3DEP voxel pipeline

This is the concrete pipeline `merna` was built for. The exporter itself is generic (any four-map
scene, any size); this page keeps the values, scenes and reference comparison specific to this case.

## Pipeline

- Stage 1 (not part of merna): NHDPlus HR + 3DEP rasters → four per-block PNG maps + `meta.js` via
  `build_scenes.py`. Each scene lives in `NHDPlusHR\voxel\worldpainter\exports\<scene>\`.
  `merna build` can produce the same four maps from a descriptor instead
  (`examples/band_34_37/scene.toml`; see [`scene-building.md`](scene-building.md)).
- Stage 2 (what merna replaces): map → playable Minecraft Java world. Previously done by the installed
  WorldPainter 2.26 script host running `NHDPlusHR\voxel\worldpainter\apply_scene.js` with
  `wpscript.exe`. That script and path are untouched; it stays the way to open a scene in the
  WorldPainter app.
- Target full map: **38,000 × 56,000 blocks** = 2.128 G columns = 8.31 M chunks = 8,250 regions
  (512 × 512 each) ≈ 130 k tiles, ~32 GB output at ~3.9 KB/chunk.

## Scenes

Seven sample scenes, each 256 × 256 blocks = 256 chunks = 1 region:

`columbia_gorge`, `hells_canyon`, `grand_canyon`, `salmon_river`, `pend_oreille`, `leavenworth`,
`lake_wallula`.

Each maps directory contains `height.png`, `water.png`, `materials.png`, `biomes.png`, `meta.js`.

One regional scene, `band_34_37` (lat 34–37 °N, 11,596 × 3,420 blocks = 155,150 chunks = 161 regions,
1 block = 120 m), built from the same sources at a size where the exporter's behaviour (regions,
banding, verification, memory) is exercised for real. Its inputs, rivers, biome rules, timings and
results are in [`band-34-37.md`](band-34-37.md).

## Input values for this case

| file | value |
|---|---|
| `height.png` | 8-bit grey; `viewer h − 1 + hoff` → WorldPainter terrain height = viewer h − 1 |
| `water.png` | 8-bit grey; `WSE − 1 + hoff` on water, `0` on dry land → water level = viewer WSE − 1 |
| `materials.png` | 8-bit grey; material index `0..9` → block palette (`WP_TERRAIN_BY_MAT`) |
| `biomes.png` | 8-bit grey; biome index into `meta.biomes` (Minecraft numeric biome id), 1 px per block |
| `meta.js` | `var WP_SCENE = {...}` with `id`, `title`, `size`, `hoff`, `terrain[]`, `mats[]`, `biomes[{key,id,name}]`, `waterCells` |

Rules carried over from `worldpainter/apply_scene.js` (verified against the exported worlds):

- WorldPainter/Minecraft world Y = viewer block Y − 1; `hoff` keeps 8-bit map values positive.
- Water columns: `waterLevel = WSE − 1`; dry columns: `waterLevel = terrain height` (no water).
- The walkable bank shelf is already cut to viewer `h = WSE`, so its terrain (`WSE − 1`) is flush with
  the top water block — players can climb out.
- Material indices: 0 grass, 1 podzol, 2 stone, 3 sand, 4 deep snow, 5 gravel, 6 mud, 7 desert,
  8 mesa, 9 red sand (see the palette table in the main README).
- Biomes are written as Minecraft numeric ids; 1.18+ stores biomes per 4×4×4 cell, majority computed
  exactly like WorldPainter's `getMostPrevalentBiome` (scan 16 pixels row-major, first to 8 wins,
  otherwise most prevalent, ties lowest numeric id).

## WorldPainter reference worlds

Reference worlds were produced with the installed `C:\Program Files\WorldPainter\wpscript.exe` from
`apply_scene.js`, saved under `wp_out\saves\<scene>\`.

- WorldPainter script host: 2.26 (JVM app startup 2.48 s for a no-op script).
- World/terrain seed: `0`; `minecraftSeed` in `level.dat`: `27594263` (`World2.DEFAULT_OCEAN_SEED`).
- Chunks: `DataVersion 2860` (1.18.2), `yPos −4`, 24 sections Y −4..19, `biomes` palette per section,
  `block_states` (minimum 4 bits, no `data` for single-entry palettes), 9-bit heightmaps,
  `block_entities []`, `isLightOn=1` with BlockLight/SkyLight, `fluid_ticks` present, sections with
  no terrain omitted, `Heightmaps` empty in the reference.
- merna deliberately differs in layout: `isLightOn=0` (no light arrays, singleplayer relights),
  no `fluid_ticks`, full 24 sections, populated `Heightmaps`, no `data` for single-entry palettes.
- `level.dat` for merna is patched from the verified 1.18 template exported by WorldPainter
  (`crates/merna-core/assets/level.dat`, DataVersion 3837) with `LevelName`, seed, spawn and
  `LastPlayed`; the case default seed is FNV-1a of the scene id, spawn is the first dry column on the
  centre row.

### Mesa strata and WorldPainter's random import seed

WorldPainter's mesa terrain is not a simple per-column rule:

- `Terrain.MESA.getMaterial(platform, seed, x, y, z, height)` indexes a 64-entry `LAYERS` table built
  from `new java.util.Random(seed)` (32 iterations: `index = nextInt(63)`, material from 8 terracotta/
  red-sand types, written at `index` and `index + 1`). The index is
  `mod((int)(z + (n1*4 + n2 + n3 + n4/4 + 3.125) * 8), 64)` where `n1..n4` are 2D Perlin octaves
  (`org.pepsoft.util.PerlinNoise`, seed `seed + 110335839`) sampled at `x,z` divided by
  `GIGANTIC_BLOBS 524.309`, `HUGE_BLOBS 131.101`, `LARGE_BLOBS 65.537`, `SMALL_BLOBS 16.411`.
  `WorldPainterChunkFactory.applyTopLayer` passes the float tile height for the top block and the
  integer Y below it.
- Layer depth: `Dimension.getTopLayerDepth(x, z, height)` =
  `topLayerMinDepth + round((Perlin(seed + 180728193 at x/16.411, z/16.411, h/16.411) + 0.5) *
  topLayerVariation)` with defaults 3 and 4.

merna ports `FastPerlin` / `PerlinNoise` / `JavaRandom` / `MathUtils.mod` bit-for-bit and checks them
against `MesaOracle.java` run against the installed WorldPainter jars
(`crates/merna-core/tests/worldpainter.rs`): the seed-0 `LAYERS` table and test columns match exactly.

**Why the reference `grand_canyon` is not block-identical:** WorldPainter's script import path
(`ImportHeightMapOp.java:168`) creates the tile factory with `new Random().nextLong()`, and
`Dimension.seed = tileFactory.getSeed()` (`Dimension.java:92`). That seed drives the mesa `LAYERS`
table, the band noise and the depth noise, and it is **not written to the exported world** (the
`level.dat` seed is the separate `minecraftSeed` 27594263). Every `wpscript` run therefore gets a
different, unobservable mesa pattern. On the reference `grand_canyon`, of 33,140 mesa columns only
3,420 (10%, about the chance rate) fit any rotation of the seed-0 `LAYERS` table, and the reference
depth histogram is 4: 6,208, 5: 20,502, 6: 6,169, 7: 99, 8+: 161 — the right distribution, a different
sample. merna uses seed 0; its own depth histogram on the same scene is 4: 1,474, 5: 5,394, 6: 1,436,
7: 2 vs the reference 4: 1,566, 5: 5,125, 6: 1,549, 7: 22, 8+: 45 (2-px sample). For reference
comparison, mesa columns where both sides are valid mesa strata materials are counted as
`mesa_strata_skipped` instead of mismatches; top height, water and biomes are still compared.

## Verification

`merna export --force --verify --ref <reference world>` on all seven scenes:

| scene | world-vs-maps | ref top height | ref top block | ref water top | ref biomes | result |
|---|---|---|---|---|---|---|
| columbia_gorge | 0 mismatches | 0 | 0 | 0 (1 decorated skipped) | 0 | **OK** |
| hells_canyon | 0 | 0 | 0 | 0 | 0 | **OK** |
| grand_canyon | 0 | 0 | 0 (24,638 mesa columns skipped) | 0 | 0 | **OK** |
| salmon_river | 0 | 0 | 0 | 0 | 0 | **OK** |
| pend_oreille | 0 | 0 | 0 | 0 | 0 | **OK** |
| leavenworth | 0 | 0 | 0 | 0 | 0 | **OK** |
| lake_wallula | 0 | 0 | 0 | 0 | 0 | **OK** |

World-vs-maps checks per scene: 25,165,824 blocks, all three heightmaps, 98,304 biome cells. The one
decorated column in `columbia_gorge` is a WorldPainter surface chest sitting on the top water block.
Reference biome cells compared: 8,192 per scene (sections 0 and 10 where the reference has them).

## Benchmarks

Reference machine: 8-core / 16-thread x86-64 desktop (16 logical CPUs), 16+ GB RAM, Windows, SSD,
release build. "Core" = export report elapsed; "wall" = around the process including start.

**Seven 256 × 256 scenes** (256 chunks / 1 region each), 16 threads, best of 3:

| scene | L1 core ms | L3 core ms | L6 core ms | L9 core ms | output |
|---|---|---|---|---|---|
| columbia_gorge | 8.6 | 8.5 | 8.5 | 9.5 | 1.01 MB |
| hells_canyon | 9.2 | 8.9 | 9.0 | 11.0 | 1.01 MB |
| grand_canyon | 9.7 | 8.7 | 9.2 | 11.5 | 1.01 MB |
| salmon_river | 8.7 | 8.1 | 8.2 | 10.4 | 1.01 MB |
| pend_oreille | 8.3 | 8.4 | 8.5 | 9.2 | 1.01 MB |
| leavenworth | 9.1 | 8.4 | 9.0 | 10.6 | 1.01 MB |
| lake_wallula | 8.9 | 8.5 | 8.2 | 8.8 | 1.01 MB |

Single thread, level 6: 22.2–29.4 ms (8.7–11.5 k chunks/s). End-to-end wall for one export including
process start, level 6: **17–18 ms** for every scene.

**4096 × 4096 tiled scene** (16 × 16 copies of grand_canyon → 65,536 chunks, 64 regions, 257 MB
output), RSS sampled:

| threads | level | wall | throughput | peak RSS |
|---|---|---|---|---|
| 16 | 1 | 1.10 s | 59.6 k chunks/s | 29 MB |
| 16 | 6 | 1.40 s | 46.7 k chunks/s | 29 MB |
| 16 | 9 | 2.23 s | 29.4 k chunks/s | 28 MB |
| 1 | 6 | 6.70 s | 9.8 k chunks/s | 26 MB |

**WorldPainter baseline on the same reference machine:** 2.48 s no-op startup; 6.36 s `lake_wallula`
and 7.70 s `columbia_gorge` for 256 chunks single-threaded (~17 ms CPU/chunk). Folds are in the main
README and in [`worldpainter-analysis.md`](worldpainter-analysis.md#5-fold-measurements-on-a-reference-machine).

## Reproduce

With `MERNA = C:\Users\asus\Desktop\na\merna\target\release\merna.exe`,
`EXPORTS = C:\Users\asus\Desktop\na\NHDPlusHR\voxel\worldpainter\exports`, `REF` = WorldPainter
reference saves directory, `OUT` = output root:

```powershell
# export + verify one scene against maps and the WorldPainter reference
& $MERNA export --maps "$EXPORTS\grand_canyon" --out "$OUT\grand_canyon" --force --verify --ref "$REF\grand_canyon"

# all scenes, JSON output
foreach ($s in 'columbia_gorge','hells_canyon','grand_canyon','salmon_river','pend_oreille','leavenworth','lake_wallula') {
  & $MERNA export --maps "$EXPORTS\$s" --out "$OUT\$s" --force --verify --ref "$REF\$s" --json
}
```
