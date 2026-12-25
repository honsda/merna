# Building a scene: what works today, where the time goes, what is missing

Stage 1 of the pipeline — datasets → four 8-bit maps + `meta.js` — is *not* part of merna. It is a
Python script (`NHDPlusHR\voxel\build_scenes.py` for the 256 × 256 scenes,
`build_band_map.py` for the 34–37 °N regional map) wired to two specific sources: a 3DEP GeoTIFF and
the NHDPlus HR GeoPackage, with the column names, FTypes, filters and palette hard-coded. This page
records what that process does, what it costs, and what a generic builder inside merna would need so a
map can be made from *any* dataset with real control.

![the 34-37 N scene](band-34-37.png)

## 1. What stage 1 does today

| step | input | output |
|---|---|---|
| DEM read | `merged_dem_us_only.tif`, one window, bilinear | elevation per block; nodata (`-9999`) and NaN flagged into a cached mask, stored as 0 m until the sea stage |
| vertical encode | `Y = round((elev + 100) / 20)`, clip 1…250 | terrain height grid |
| flowlines | GeoPackage `flowlines`, `StreamOrde >= 4`, no dry washes | centre grid + width, WSE, depth per station |
| water surface | DEM transect ±1 block, cumulative min downstream, bank ring cap | `wse`, parabolic bed |
| wide rivers | `NHDArea` FType 460, draped over the flowline | channel cells, shared WSE |
| lakes | `NHDWaterbody` FType 390/436 | flat pool, bowl depth, shore ring cut |
| cleanup | fill enclosed slivers / concave notches | continuous water mask |
| sea shelf | 0 m sea cells (terrain ≤ 5, incl. all DEM nodata) | graded bed 1…9 blocks deep from the distance to the nearest cell above 0 m |
| raised sea | every cell below sea datum | ocean, shore ring, drowned overlays |
| materials + biomes | elevation, slope, distance-to-water, noise | `materials.png`, `biomes.png` |
| previews + export | — | 4 PNGs + `meta.js` + `stats.json` |

Everything downstream of the four PNGs is already generic: merna does not know what NHDPlus HR is, and
sizes, aspect ratio and chunk alignment are free.

## 2. Where the time went (39.7 M cells, 16 threads)

Measured on `band_34_37` before any change:

| | time | share |
|---|---|---|
| per-polygon work on the **full 39.7 M-cell grid** (287 features) | 1,437 s | 77 % |
| water-mask cleanup on the full grid (8 passes) | 403 s | 22 % |
| flowlines → stamped centres (1.28 M stations, pure Python) | 18 s | 1 % |
| everything else (DEM, rivers, sea, cover, previews, PNGs) | ~27 s | 1 % |

The lesson is not "Python is slow", it is **work per feature on the whole map instead of around the
feature**:

* `rasterize` was called with `out_shape=(H, W)` for every lake and every wide-river polygon, and
  every dilation / EDT / flood fill / `oid == i` scan was full-grid too. A 0.4 km² reservoir paid for
  39.7 M cells. Cropping each feature to `bbox + pad` made the polygon stage 170× faster
  (1,437 s → 8.5 s) and the cleanup 38× faster (403 s → 11 s), with bit-identical output.
* The pad matters and is feature-specific: lakes need only enough for the 24-step flood fill
  (`POLY_PAD = 40` blocks); `NHDArea` polygons need a long crop (`FLOW_PAD = 400`) because their leak
  loop follows the whole reach — with 40 blocks, 4 of 39.7 M cells ended up 1 block shallower.
* The 2-cell sediment apron was built with a flood fill over the full grid; a
  `distance_transform_edt` + threshold gives the same mask in one pass.
* The noise field in `preview_materials` is a per-cell Python double loop; ported to row-blocked
  numpy (`terrain_noise_grid` in `build_scenes.py`) it is ~11 s at 39.7 M cells and bit-identical to
  the scalar version (worth doing because it scales with area, unlike everything else in the cover
  stage).

Rules of thumb that generalise: **crop every per-feature operation, vectorise every per-cell loop,
replace iterative neighbourhood fills with a distance transform, and measure the pad each algorithm
needs** (flood fills and leak loops have different horizons).

## 3. What is still expensive

| cost | why | fix |
|---|---|---|
| 3.42 GB peak RSS cold (2.69 GB with caches) | full-grid build: the water stage holds several 39.7 M-cell arrays; it was ~6 GB before int16/uint16 grids, releasing the padded EDT copies, preallocating the leak-loop buffers, freeing elevation/nodata after the water stage and shading previews in place | tile the build (see §4.6); still a single-process, whole-grid design |
| 674 MB `water.npz` cache write, included in the 40.5 s water stage | full-resolution arrays saved between stages (`h`, `wse`, `kind`, `rid`, `oid`, `bank`, `shore`, `depth`; int16 where the range allows) | tile the cache, or keep going in one process |
| `DemSampler` reads one window into RAM | 15,663 × 4,646 at 1/2 res here, no overviews in the DEM | windowed/tiled reads, build overviews, read per output tile |
| flowline stage: 18.6 s | GeoPackage geometry reads + pyproj reprojection dominate; stamping itself is vectorised (lexsort per cell, same `crid`/`cdmax`/`n_stamped` as the per-station loop) | read geometries once / per tile, drop the Python round trip |
| sea shelf: 3.1 s, +320 MB transient | full-grid `distance_transform_edt(terrain <= 5)` plus the shelf grid | EDT per tile with a halo; memory is already bounded after the fix |
| rivers all look alike at 120 m | width quantises to 1 block for everything below Q ≈ 506 m³/s, depth floors at 2 blocks (`clip(round(1 + 0.8·√w), 2, 12)`) | depth / sub-block width model, or 30 m detail scenes (see §4.4) |

Fixed since the first regional run: verify streams one region at a time (3.06 GB → 200–230 MB RSS,
20–28 s), `ExportReport`/`Progress`/`bench` report compressed payload bytes next to the region-file
size (141.32 MiB = 23.3 % at level 6), flowline stamping is vectorised, and the noise field is ~11 s
instead of a per-cell double loop.

The exporter itself is not the bottleneck: 155 k chunks in 3.2 s on a quiet machine (48 k chunks/s at
level 6, 47 MB RSS; 6.1–6.7 s when other apps loaded the 16 logical CPUs). A 38,000 × 56,000 world is
~55× this scene and would still export in about three minutes.

## 4. What is missing for full control over arbitrary datasets

Ordered by how much they unlock. None of it is required for the four-map contract; all of it is
required to stop writing a bespoke script per dataset.

### 4.1 A scene descriptor (the keystone)

`meta.js` describes the *output* (size, offset, palette, biome table). There is no description of the
*input*: which rasters, which bands, which vectors, which filters, which rules. A `merna build`
command reading a versioned descriptor would turn stage 1 into data, not code:

```toml
[scene]
id      = "band_34_37"
crs     = "EPSG:3857"
bounds  = [-13747957, 4028707, -12356437, 4439107]   # or a GeoJSON polygon
block_m = 120.0
vert_m  = 20.0
sea_m   = 0.0
datum_y = 10
blanket_biome = "plains"

[[layer]]                       # anything raster -> one of the four maps
map     = "height"
source  = "DEM/merged_dem_us_only.tif"
resample = "bilinear"
scale   = 1.0                   # m per unit
offset  = 100.0
nodata  = { mode = "fixed", value = 0.0 }   # or "nearest", "mask:<layer>", "skip"

[[layer]]                       # materials from a categorical raster
map     = "materials"
source  = "nlcd.tif"
[[layer.table]]                 # value -> palette index
11 = "STONE"; 31 = "STONE"; 41 = "PODZOL"; 42 = "PODZOL"; 52 = "DESERT"; 71 = "GRASS"

[[vector]]
source  = "hydro.gpkg:flowlines"
filter  = "StreamOrde >= 4 AND FCode NOT IN (46003, 46007)"
width   = "max(max(1, round(2 * 30 / block_m)), round(8 * sqrt(QBMA * 0.0283168) / block_m))"
q_field = "QBMA"

[[rule]]                        # biome / material rules, in priority order
when  = "elev < 1800 and east_of_crest"
biome = "desert"
material = "DESERT"
```

That schema is the missing product: once it exists, adding a dataset is editing a file, and the
builder (Rust or Python) can be shared instead of forked.

### 4.2 Raster ingestion in the exporter's language

* windowed reads with overviews (GeoTIFF via the `tiff` crate, or GDAL/`gdal` bindings if the
  dependency is acceptable), any band count, any dtype, any CRS;
* resampling policy per layer (nearest for categorical, bilinear/average for continuous) and an
  explicit **nodata policy**: the band builder has one hard-coded (dataset nodata → 0 m, then a
  distance-graded shelf at the sea stage, which is what turned the old rectangular Pacific edge into
  a coastline); a descriptor needs it as data — `fixed(value)` / `nearest` / `mask:<layer>` /
  `skip` / a shelf rule — and the same for any other nodata raster;
* vertical datum and unit handling (`scale`/`offset` above), so "metres above EGM96" is a field, not
  a constant in the script;
* multi-source compositing (e.g. lidar DEM over a coarse DEM, hydro-flattened WSE over the DEM).

### 4.3 Vector ingestion

* read GeoPackage (SQLite + rtree — the case already does this with plain `sqlite3`), Shapefile,
  GeoJSON, GeoParquet;
* attribute filters as expressions, not hard-coded FType/FCode lists;
* CRS reprojection (currently `pyproj` in Python; in Rust `proj`/`proj4rs`);
* geometry → grid rasterisation with per-feature bbox cropping (the optimisation above), holes
  handled, `all_touched` exposed;
* per-feature semantics: "this polygon is a flat pool", "this line is a channel with Q from field X",
  "this is a boundary mask" — today these are three hard-coded branches in `process_polygons`.

### 4.4 A real hydrology model

The current model is good enough for looks but has two limits:

* **scale**. Width and depth were tuned for 30 m blocks. Width is now scale-aware
  (`max(max(1, round(2·30/BLOCK)), round(8·√Q/BLOCK))` in `build_scenes.py`), so at 120 m the
  network is 1 block wide and only rivers above Q ≈ 506 m³/s (here the Colorado) reach 2 — the
  ordering is visible, but barely. Depth is still `clip(round(1 + 0.8·√w), 2, 12)`, which floors at
  2 blocks (40 m) for every channel at 120 m. A full hydraulic-geometry model
  (`w = a·Q^b`, `d = c·Q^f` in metres, then quantised, with sub-block depth or 30 m detail scenes)
  would keep both visible at any block size;
* **surface**. WSE comes from a DEM transect and a monotone-min sweep. A hydro-flattened WSE layer
  (NHDPlus already carries one for many reaches), a flow-accumulation/hand raster, or a
  lake/reservoir pool level from the vector attributes would be both more accurate and simpler.

### 4.5 A declarative biome / material rule engine (incl. ecology maps)

Today the biome logic is a hand-written branch per preset (`temperate|arid|alpine`) plus a hand-written
`classify_band` for this map. There is no way to say "use this land-cover raster, map class → biome,
override with elevation bands, keep rivers". What it needs:

* ordered rules over named layers (`elev`, `slope`, `dist_water`, `lon`, `lat`, `noise`, any imported
  raster, any vector mask) with `when` expressions, `first-match` or `priority` semantics;
* categorical table import (NLCD / ESA WorldCover / custom) — exactly the "I don't have an ecology map"
  gap: with a `[[layer]] map = "biomes" source = "worldcover.tif"` + a value→biome table the whole
  climate proxy is unnecessary;
* derived layers first-class: slope, aspect, relief, distance-to-water, watershed id, rain shadow
  (needs precipitation or a crest line), so rules can be written in map terms;
* per-biome palette entries with a stable numeric id (this map needed `savanna = 35`, added through
  `meta.biomes`; the exporter already handles any table).

### 4.6 Tiled / streaming build

The band map is 39.7 M cells and the builder still holds every grid at once (3.42 GB peak cold,
2.69 GB with caches; the water stage alone ~3.1 GB). The 30 m version of the same band is 634 M
cells, and the target world 2.13 G — neither fits. A tiled builder (build 2048 × 2048 tiles with a
halo, stitch, then export) is the difference between "regional test maps" and "the whole western
US". Every algorithm above is already local except the reach-following leak loop, which needs a halo
as wide as the longest reach or a two-pass (global WSE field, then local carve), and the sea shelf
distance transform (a halo as wide as its 17-block saturation distance).

### 4.7 Palette and block-set extensibility

The material table is 10 entries (`GRASS … RED_SAND`) and the exporter's block profile table is
written for exactly those. Scenes with e.g. deepslate, mud bricks, moss, calcite or custom block ids
need the profile/palette to come from `meta` (a `blocks` table with top/sub/bed per material) instead
of `terrain.rs`. `meta.terrain` already carries the names; the *behaviour* is still compiled in.

### 4.8 Georeferencing round-trip

`meta.js` for this scene carries `bounds`, `block_m` and `epsg` — merna ignores them. Using them would
give: a spawn point chosen in lat/lon, a `level.dat` name that says where the map is, and GUI support
for "go to 36.1 °N, 114.5 °W" or overlaying a lat/lon graticule. Cheap and very useful for iterating
on a real region.

### 4.9 GUI: import and rules

The editor can paint heights, water, materials and biomes on a 39.7 M-cell map (508 MB RSS) and
export it — but it can only open an existing scene. Importing a raster/vector and editing a rule stack
in the GUI is the natural next step once §4.1–4.5 exist as data.

## 5. Suggested order

| priority | item | size | why |
|---|---|---|---|
| 1 | scene descriptor + `merna build` for raster-only layers (height/water/material/biome from GeoTIFFs, nodata policy, tiling) | medium | makes the common case ("I have maps, not vectors") fully declarative |
| 2 | categorical import (land cover → materials/biomes via a table) | small | closes the "no ecology map" gap without any rule engine |
| 3 | rule engine for derived layers + ordered rules | medium | replaces `classify_band`/`compute_biomes` presets |
| 4 | vector ingestion (GeoPackage + filter + CRS + cropped rasterise) | large | removes the last hard-coded dataset |
| 5 | hydraulic geometry: depth (and sub-block width) at 60/120 m — widths are scale-aware now | small | at 120 m everything but the Colorado is 1 block wide and every channel 2 blocks deep |
| 6 | tiled build | medium | 30 m regional and full-world builds |
| 7 | palette from `meta`, georeferenced spawn/graticule | small | polish |

## 6. What this map already proves

* The four-map contract scales: 161 regions, 155,150 chunks, 636.8 MB world (141.3 MiB = 23.3 %
  compressed payload, the rest Anvil sector padding) from one scene folder.
* `merna export` + `merna verify` are ready for real regions: 3.2 s export (6.1–6.7 s under load),
  20.7–27.8 s full streaming verification (15.25 G blocks, 59.6 M biome cells, 0 mismatches), 47 MB
  export RSS, 200–230 MB verify RSS.
* The builder fits in one process at 120 m: 101.8 s cold (was ~32 min), 36.7 s with caches, 3.42 GB /
  2.69 GB peak RSS (was ~6 GB in the water stage), with byte-identical output across rebuilds.
* The nodata policy works: the 4.73 M nodata blocks offshore become a graded shelf, so `ocean` /
  `deep_ocean` follow the coastline instead of the DEM rectangle.
* The GUI opens the result as an editable world.
* Rivers are complete (33 k NHDPlus HR features, 19,000 km, 1.28 M stamped stations; scale-aware
  widths: 28,410 features 1 block and the Colorado 2 blocks wide at 120 m) and the water polygons,
  banks and shores survive cleanup and export.
* The only things that were actually *hard-coded to this dataset* are the input wiring and the biome
  rules — i.e. §4.1–4.5.
