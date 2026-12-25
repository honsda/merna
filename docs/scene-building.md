# Building a scene from data: `merna build`

`merna export` turns four 8-bit maps into a world. `merna build` is the stage before it: it reads a
data description (`scene.toml`) and writes the four maps plus `meta.json` / `meta.js`. Nothing about
the data source is compiled in — rasters, vectors, hydrology, rules and the block palette are all
descriptor fields.

The reference use case is `examples/band_34_37/scene.toml`: a 3DEP DEM and the NHDPlus HR GeoPackage
in EPSG:3857, 11596 × 3420 blocks of 120 m, classified the way the original Python script
(`NHDPlusHR/voxel/build_band_map.py`) did. The Python script is untouched; the descriptor reproduces
its rules.

![the 34-37 N scene](band-34-37.png)

## 1. Quick start

```bash
merna build examples/band_34_37/scene.toml --out out/band      # four PNGs + meta.json
merna export --maps out/band --out saves/band                   # the world
# or both, with verification:
merna build examples/band_34_37/scene.toml --out out/band --world saves/band --verify
```

`build` writes `height.png`, `water.png`, `materials.png`, `biomes.png`, `meta.json` and `meta.js`
into `--out` (default: the descriptor's directory plus the scene id). `--force` rebuilds over an
existing folder; `--json` prints the report as JSON; `--quiet` drops the progress lines.

A minimal descriptor — a DEM plus two rules, no vectors:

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

## 2. Descriptor reference

### 2.1 `[scene]`

| key | default | meaning |
|---|---|---|
| `id` | required | scene id; also the default seed source (`FNV-1a`) and world name |
| `title` | `""` | human-readable name; becomes the `level.dat` `LevelName` when set |
| `crs` | `EPSG:3857` | CRS of `bounds` and of the grid. WGS84/NAD83 (`4326`, `4269`), Web Mercator (`3857`), UTM `326xx`/`327xx`, or a WKT naming Web Mercator / a UTM zone |
| `bounds` | required | `[xmin, ymin, xmax, ymax]` in `crs`; the grid is `ceil((xmax-xmin)/block_m)` blocks wide |
| `block_m` | `30.0` | metres per block, horizontal |
| `vert_m` | `20.0` | metres per block, vertical |
| `datum_m` | `0.0` | real elevation (m) that maps to `datum_y` |
| `datum_y` | `10` | world Y of `datum_m` |
| `sea_m` | `0.0` | sea level in metres; cells encoded below it become ocean |
| `hoff` | auto | PNG offset (`worldY = png - hoff`); auto = `max(16, 2 - hmin)` |
| `tile_rows` | `256` | rows per build band (memory is `O(width × tile_rows)`) |
| `halo` | `24` | extra rows materialised around a band for neighbourhood work |
| `blanket_material` | `GRASS` | material for cells no rule matches |
| `blanket_biome` | `plains` | biome for cells no rule matches |
| `root` | descriptor dir | where relative `source` paths resolve |
| `size` | from bounds | explicit `[width, height]` override (rare) |
| `spawn` | centre | `[x, z]` in map cells; the exporter picks the surface height there |

`[scene.noise]` selects the 0..1 field that rules read as `noise`:

| key | default | meaning |
|---|---|---|
| `style` | perlin | `value` = two-octave hashed lattice value noise (bit-identical to the Python builder); anything else = merna's Perlin |
| `seed` | id hash | `value` defaults to `sum(id bytes) × 7919 mod 100000`, the Python seed |

### 2.2 Height and water encoding

* `Y(elev) = round((elev - datum_m) / vert_m + datum_y)`. Heights are rounded to **integer block
  steps** when a layer is read, so 90 m at 20 m/block is Y 10, not 9.5 — a fractional grid would put
  every cell in `[90, 100)` m below a 100 m sea.
* `height.png = clamp(Y - 1 + hoff, 1, 255)`, `worldY = png - hoff`.
* `water.png = clamp(round(WSE) - 1 + hoff, 1, 255)` where WSE > 0; `0` means dry.
* The sea stage runs after vectors: every cell with `terrain < sea_y` becomes water at `sea_y`;
  cells at or below `encode_y(0)` are shelved 1–9 blocks deep by their distance to the nearest cell
  above 0 m; dry cells below the sea and dry cells touching the sea (one 4-neighbour dilation, the
  shore ring) are cut flush to sea level.

### 2.3 `[[layer]]` — rasters

| key | default | meaning |
|---|---|---|
| `map` | `height` | `height`, `water`, `materials`, `biomes`, `mask` |
| `source` | required | GeoTIFF (tiled or striped, any dtype, predictors 1/2/3, overviews) |
| `name` | file stem | identifier used by `mask:<name>` and by `[[vector]] mask` |
| `band` | `1` | raster band |
| `resample` | `nearest` | `nearest`, `bilinear`, `average` |
| `scale`, `offset` | `1.0`, `0` | `value × scale + offset` (metres for height/water) |
| `nodata` | `skip` | `skip`, `nearest`, `sea` (0 m, graded by the sea stage), `zero`, `fixed:<m>`, `mask:<layer>`, or a number |
| `table` / `default` | — | `value → name` for categorical maps (`[[layer.table]] value=11 to="STONE"`) |
| `min`, `max` | — | clamp the scaled value |
| `use_overviews` | `true` | read from overviews when the source has them |

Layers are applied in file order; the first valid value per cell wins for height/water/materials/
biomes, and masks are OR-ed. A raster's CRS must equal the scene CRS (reprojection is done with
`gdalwarp`/`ogr2ogr` if needed — merna refuses instead of guessing).

### 2.4 `[[vector]]` — GeoPackage, GeoJSON, Shapefile

| key | default | meaning |
|---|---|---|
| `kind` | required | `channel` (line, carved), `pool` (polygon, flat WSE), `mask` (sets a rule variable), `boundary` (clip mask) |
| `source` | required | `path.gpkg:table`, `path.geojson`, `path.shp` |
| `filter` | — | SQL-like filter on attributes (`StreamOrde >= 4 AND FCode NOT IN (46003, 46007)`) |
| `q_field`, `q_scale` | `QBMA`, `1` | discharge (m³/s after scaling) |
| `elev_field` | — | pool elevation (m); without it the DEM median inside the polygon is used |
| `width_coeff`, `depth_coeff`, `depth_exp` | `8`, `0.4`, `0.4` | hydraulic geometry: `w = c·√Q`, `d = c·Q^e` |
| `width_m` | — | fixed width instead of the hydraulic model |
| `min_width_m`, `max_width_m`, `max_depth_m` | `60`, —, — | clamps on the hydraulic model |
| `round_width`, `min_width_blocks` | `false`, — | snap the width to whole blocks (`max(1, round(w / block_m))`) and floor it — at coarse blocks a creek and a main stem are otherwise both 1 block wide |
| `water` | `terrain` | `sea` pins a pool to the sea level |
| `mask` | layer name | mask variable for `kind = "mask"` |
| `buffer_m` | — | mask buffer |
| `material`, `biome` | — | override applied to the feature footprint |
| `all_touched`, `priority` | `false`, `0` | rasterisation and overlap order |

Vector work happens **once, globally** (`hydro::prepare`) before the tiled build: every feature is
read, filtered, reprojected and turned into stations/pools/masks, so bands only rasterise what
overlaps them. Channels are carved with a parabolic bed, a cumulative-minimum water surface
downstream, a cap at the surrounding bank terrain, and a dry bank shelf (`bw = clip(floor(half ×
0.35 + 1.5), 1, 4)` cells) whose biome is `river`. Pools set a flat WSE and a bowl; a pool that
would flood more than a quarter of its own area is lowered one block at a time (the Python builder's
flood loop).

### 2.5 `[[rule]]` — materials and biomes

Rules run in two passes over every cell:

1. **material / water** — `material`, `material` and `water` fields;
2. **biome** — evaluated against the final `material`, so a rule can test it.

Within a pass the first matching rule wins (`continue = true` keeps evaluating). That is the natural
way to write "most specific first"; the Python reference assigns in the opposite order in a few
places, so its mask groups are written in reverse here (e.g. arid `SAND` before `GRAVEL`).

| key | meaning |
|---|---|
| `when` | expression; empty/absent = always |
| `material` | material name (`GRASS`, `MESA`, or a `[[palette]]` name) |
| `biome` | biome key (`plains`, `badlands`, …) |
| `water` | force water / no water (`true` / `false`) |
| `continue` | keep evaluating later rules |

Expression variables:

| group | names |
|---|---|
| position | `x`, `z` (block centres), `lon`, `lat` |
| height | `elev` / `elev_m` / `height_m` (surface, m), `y` / `height` (block Y), `terrain` / `terrain_m` (pre-carve DEM, m) |
| shape | `slope` (m per block), `relief` (m over 7×7), `dd` (distance to water in blocks), `wwi` (distance to water + depth) |
| water | `water`, `sea` / `ocean`, `river` / `channel`, `lake` / `pool`, `depth` (blocks) |
| land | `bank`, `shore` / `beach`, `nodata` |
| fields | `noise` (0..1), `material`, `biome`, plus any `[[layer]]`/`[[vector]]` mask name |

Material and biome names can be written bare: `material == MESA`, `biome == badlands`. Operators:
`+ - * / % ^`, `= == != < <= > >=`, `and`/`or`/`not`, `in`, `between`, `is null`. Functions: `abs`,
`sqrt`, `floor`, `ceil`, `round`, `log`, `exp`, `pow`, `min`, `max`, `clamp`, `if`, `isnull`,
`coalesce`.

Slope and relief are measured on the rounded surface, so a 20 m step is `slope == 1.0`; thresholds
that come from a reference that compares integer steps are written as the midpoint between them
(`slope > 0.25` is "2 steps or more", `slope > 0.08` is "1 step or more").

### 2.6 `[[palette]]` and `[[biome]]`

`materials.png` holds indices into a table: the ten built-ins (`GRASS`, `PODZOL`, `STONE`, `SAND`,
`DEEP_SNOW`, `GRAVEL`, `MUD`, `DESERT`, `MESA`, `RED_SAND`) followed by any extra `[[palette]]`
entry, to a maximum of 63 blocks.

```toml
[[palette]]
name    = "MOSS"                # a new material (rules: material = "MOSS")
top     = "minecraft:moss_block"
sub     = "minecraft:dirt"
profile = "grass"               # grass, stone/bare, sand, snow, gravel, mud, mesa/terracotta

[[palette]]
name    = "GRASS"               # rename an existing one: override its blocks
top     = "minecraft:grass_block"
sub     = "minecraft:coarse_dirt"

[[biome]]
key  = "cloud_forest"
id   = 28
name = "Cloud forest"
```

`meta.terrain` carries the names in index order and `meta.palette` the block overrides;
`merna export` resolves both (`merna_core::Palette`), so a scene can use any block set without
touching `terrain.rs`.

## 3. What `meta.json` carries

Beyond the exporter's own fields (`width`, `height`, `hoff`, `terrain`, `biomes`, `palette`):

* `bounds` — `{xmin, ymin, xmax, ymax, epsg}` in the scene CRS;
* `georef` — `{epsg: 4326, lonMin, latMin, lonMax, latMax}` when the CRS can be transformed;
* `spawn` — `{x, z}` from `[scene] spawn`; the exporter adds the surface `y`;
* `block_m`, `blockV_m`, `datum_m`, `datumBlock`, `seaLevelBlock`, `seaLevelM`, `waterCells`,
  `nodataCells`, `title`, `generator`.

`merna export` uses `title` for `LevelName` (falling back to `id`), `spawn` for the spawn point
(falling back to a dry column on the middle row), and `--spawn X,Z` overrides both.

## 4. Tiled build

Bands of `tile_rows` rows are built in order with a `halo` of extra rows above and below, then
trimmed to their core rows. Memory is `O(width × tile_rows)` per temporary grid, independent of map
height: the 39.7 M-cell band map builds in 14 bands with well under 1 GB, and the same descriptor
scales to a 634 M-cell (30 m) map without changing a line — that extent is 46,383 columns wide, so
expect a few hundred MB per band and roughly an hour of wall clock on 16 threads, against a machine
that could not hold the whole map at once. Two stages are global by design: the vector prepass (so a
reach is never cut by a tile edge) and the DEM scan that derives `hoff`.

Neighbourhood operations inside a band are bounded by `halo`: the sea shelf saturates at 17 blocks,
the shore ring is one cell, the bank shelf is at most `half + 4` cells, and rules see slope (1),
relief (3) and water distance (`wwi`, 24 in the reference). A `halo` smaller than the widest of
those would show seams — `merna build` warns rather than silently cutting.

## 5. Parity with the Python reference (`band_34_37`)

The example descriptor reproduces `build_band_map.py`: same palette, same masks, same thresholds.
Build time 292 s for 39.7 M cells (11596 × 3420, 14 bands, 32,902 vector features), 0 nodata cells.

| | merna | Python | delta |
|---|---|---|---|
| water cells | 10,051,459 | 10,071,430 | −0.2 % |
| GRASS | 3,962,198 | 4,109,914 | −3.6 % |
| PODZOL | 2,639,799 | 2,775,415 | −4.9 % |
| STONE | 5,420,535 | 5,001,760 | +8.4 % |
| SAND | 2,947,342 | 2,967,666 | −0.7 % |
| DESERT | 9,172,022 | 9,333,546 | −1.7 % |
| MESA | 5,701,915 | 5,621,122 | +1.4 % |
| RED_SAND | 154,275 | 138,064 | +11.7 % |
| ocean + deep | 9,769,171 | 9,768,583 | +0.01 % |
| beach biome | 48,873 | 47,639 | +2.6 % |
| desert biome | 12,052,511 | 12,082,414 | −0.25 % |

The residual is a DEM-reading difference, not a rule difference: the Python builder reads the DEM
window at half resolution (`BandDem(..., down=2)` → 88.9 m pixels) and interpolates that, while
`merna build` interpolates the 44.5 m source directly. About 16 % of land cells land on a different
integer height (±1), which flips `slope` on 13 % of cells and pushes `STONE` up (stone is the
`slope ≥ 2` material) and `GRASS`/`PODZOL` down. Reading the source at half resolution (`scale` and
a decimated window) is a descriptor change away if byte-parity ever matters more than detail.

Two smaller differences: the channel network is ~11 % thinner (142,569 channel cells against
160,071, stamped on a 48 m step, with a 231,876-cell dry bank shelf against 321,677), so the `river`
biome comes out at 514 k against 623 k — the missing bank cells are classified as the surrounding
biome instead; and beaches are one block wide (the shore ring is a single 4-neighbour dilation, like
the reference).

## 6. What is still missing

* **Hydraulic detail at coarse blocks.** Widths are metres-in-blocks (`w/block_m`), so at 120 m a
  27 m creek and a 200 m river are both ~1 block wide. `round_width = true` snaps to whole blocks
  (`max(1, round(w_m/block_m))`), like the reference, but it only adds ~0.5 % of channel cells on
  this map (143,309 against 142,569) because only the Colorado main stem clears 1.5 blocks; the
  remaining river-biome gap is the bank shelf, not the width. Genuinely wider rivers at this scale
  need a real floodplain width model (or 30 m blocks).
* **Reach-following leak loop.** Channel WSE is capped per band with a halo; a set of features whose
  water surface spans more than `halo` cells could in principle step at a band edge.
* **GUI import and rule editing.** The editor can paint and export a 39.7 M-cell scene but cannot
  yet import a raster/vector pair or edit a rule stack; the descriptor is the data model it needs.
* **GeoParquet** is refused with an `ogr2ogr` hint; GeoPackage/GeoJSON/Shapefile are read natively.
* **Graticule / go-to-coordinate** in the GUI, now that `meta.georef` exists.
