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
| DEM read | `merged_dem_us_only.tif`, one window, bilinear | elevation per block, nodata → 0 m |
| vertical encode | `Y = round((elev + 100) / 20)`, clip 1…250 | terrain height grid |
| flowlines | GeoPackage `flowlines`, `StreamOrde >= 4`, no dry washes | centre grid + width, WSE, depth per station |
| water surface | DEM transect ±1 block, cumulative min downstream, bank ring cap | `wse`, parabolic bed |
| wide rivers | `NHDArea` FType 460, draped over the flowline | channel cells, shared WSE |
| lakes | `NHDWaterbody` FType 390/436 | flat pool, bowl depth, shore ring cut |
| cleanup | fill enclosed slivers / concave notches | continuous water mask |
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
* The noise field in `preview_materials` is a per-cell Python double loop; ported to numpy it is
  12.7 s at 39.7 M cells and bit-identical to the scalar version (worth doing because it scales with
  area, unlike everything else in the cover stage).

Rules of thumb that generalise: **crop every per-feature operation, vectorise every per-cell loop,
replace iterative neighbourhood fills with a distance transform, and measure the pad each algorithm
needs** (flood fills and leak loops have different horizons).

## 3. What is still expensive

| cost | why | fix |
|---|---|---|
| ~6 GB peak RSS in the water stage | several full-grid int32/int64 arrays (`wse`, `h`, `kind`, `rid`, `oid`, indices from EDT, `ring_cap` of 160 MB per area) | tile the build (see §4.6), use int16/int8 where possible |
| 833 MB `water.npz` cache write (~20 s) | full-resolution arrays saved between stages | tile cache, or keep going in one process |
| `DemSampler` reads one window into RAM | 15,663 × 4,646 at 1/2 res here, 6.9 s at full res, no overviews in the DEM | windowed/tiled reads, build overviews, read per output tile |
| flowline stamping: 1.28 M stations in Python loops | per-station `transect_stations` + `for s in ok` | vectorise over stations (numpy `map_coordinates` on the whole station array) |
| verify: 3.06 GB RSS, 20 s | every chunk decompressed and kept for the block-by-block comparison | stream one region at a time, compare bands |
| export `bytes_written` = file size | Anvil pads to 4 KiB sectors (75–78 % of the file here) | report payload bytes too (already computable from the region table) |

The exporter itself is not the bottleneck: 155 k chunks in 3.3 s (47 k chunks/s at level 6, 47 MB RSS).
A 38,000 × 56,000 world is ~55× this scene and would still export in about three minutes.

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
width   = "max(2, round(8 * sqrt(QBMA * 0.0283168) / block_m))"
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
  explicit **nodata policy**: today nodata becomes 0 m and the raised sea turns the Pacific margin
  into a rectangle — the single most visible artifact of the band map;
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

* **scale**. Width and depth are tuned for 30 m blocks. At 120 m every channel is 2 blocks wide, so
  the Colorado and a creek look the same. A scale-aware model (`width ∝ Q^0.5` in *metres*, then
  quantised to at least 1 block, plus a depth from hydraulic geometry `w = a·Q^b`, `d = c·Q^f`) would
  keep the ordering visible at any block size;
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

The band map is 39.7 M cells and the water stage already holds ~6 GB. The 30 m version of the same
band is 634 M cells, and the target world 2.13 G — neither fits. A tiled builder (build 2048 × 2048
tiles with a halo, stitch, then export) is the difference between "regional test maps" and "the whole
western US". Every algorithm above is already local except the reach-following leak loop, which needs
a halo as wide as the longest reach or a two-pass (global WSE field, then local carve).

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
| 5 | scale-aware hydraulic geometry for widths/depths | small | fixes river fidelity at 60/120 m blocks |
| 6 | tiled build | medium | 30 m regional and full-world builds |
| 7 | palette from `meta`, georeferenced spawn/graticule, payload-bytes in `bench` | small | polish |

## 6. What this map already proves

* The four-map contract scales: 161 regions, 155,150 chunks, 636.8 MB world from one scene folder.
* `merna export` + `merna verify` are ready for real regions: 3.3 s export, 19.6 s full verification
  (15.25 G blocks, 59.6 M biome cells, 0 mismatches), 47 MB export RSS.
* The GUI opens the result as an editable world.
* Rivers are complete (33 k NHDPlus HR features, 19,000 km, 1.28 M stamped stations) and the water
  polygons, banks and shores survive cleanup and export.
* The only things that were actually *hard-coded to this dataset* are the input wiring and the biome
  rules — i.e. §4.1–4.5.
