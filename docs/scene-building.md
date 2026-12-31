# Building a scene from data: `merna build`

`merna export` turns four 8-bit maps into a world. `merna build` is the stage before it: it reads a
data description (`scene.toml`) and writes the four maps plus `meta.json` / `meta.js`. Nothing about
the data source is compiled in — rasters, vectors, hydrology, rules and the block palette are all
descriptor fields.

The worked example is [`examples/synthetic`](../examples/synthetic): a small generated DEM, three river
reaches and a lake, built into a 240 × 180 scene entirely from the descriptor. Nothing about the data
source is compiled in — any GeoTIFF/GeoPackage/GeoJSON/Shapefile can be dropped in.

## 1. Quick start

```bash
merna build examples/synthetic/scene.toml --out out/synthetic     # four PNGs + meta.json
merna export --maps out/synthetic --out saves/synthetic           # the world
# or both, with verification:
merna build examples/synthetic/scene.toml --out out/synthetic --world saves/synthetic --verify
```

`build` writes `height.png`, `water.png`, `materials.png`, `biomes.png`, `meta.json` and `meta.js`
into `--out` (default: the descriptor's directory plus the scene id). `--force` rebuilds over an
existing folder; `--json` prints the report as JSON; `--quiet` drops the progress lines. A scene
may also carry an optional `trees.png` (0 none, 1 oak, 2 birch, 3 spruce, 4 mixed per block,
`5 + i` = the `i`-th entry in `meta.schematics`), written by the GUI's Trees brush; `export`
plants those trees on any material and lets `--trees` scatter fill the unpainted columns.

The export step targets the oldest supported Minecraft format (1.18.2) by default, so the world
opens in every 1.18.2+ release. Pass `--mc-version` (`--mcv`) to `export` or `build` to tag
`level.dat` for a particular release instead, e.g. `--mcv 1.21.5`; the value can be a release, a
family alias (`1.20`), `latest`, or a raw `DataVersion`. See the README for the full list.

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
| `halo` | `24` | extra rows materialised around a band for neighbourhood work (raised automatically to cover `bank_ramp`) |
| `bank_ramp` | `12` | width in cells of the graded transition from each river's bank shelf up to the surrounding terrain; `0` disables it |
| `bank_slope` | `1.0` | base gradient of that ramp in blocks per cell; steeper valley sides are spread smoothly over the full ramp width |
| `blanket_material` | `GRASS` | material for cells no rule matches |
| `blanket_biome` | `plains` | biome for cells no rule matches |
| `root` | descriptor dir | where relative `source` paths resolve |
| `size` | from bounds | explicit `[width, height]` override (rare) |
| `spawn` | centre | `[x, z]` in map cells; the exporter picks the surface height there |

`[scene.noise]` selects the 0..1 field that rules read as `noise`:

| key | default | meaning |
|---|---|---|
| `style` | perlin | `value` = two-octave hashed lattice value noise (stable across versions); anything else = merna's Perlin |
| `seed` | id hash | `value` defaults to `sum(id bytes) × 7919 mod 100000` |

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
| `q_field`, `q_scale` | —, `1` | discharge attribute and multiplier (m³/s after scaling); without `q_field` the discharge is 0 |
| `stream_q_max` | `30` | channels with a `q_field` whose discharge (mean annual flow) is `<= stream_q_max` m³/s are small streams — the rule is by discharge, not Strahler order: carved as a dry bed one block below the water surface, with one water source block at the upstream head of each branch so the game fills the stream itself; `0` fills every channel with water |
| `elev_field` | — | pool elevation (m); without it the DEM median inside the polygon is used |
| `width_coeff`, `depth_coeff`, `depth_exp` | `8`, `0.4`, `0.4` | hydraulic geometry: `w = c·√Q`, `d = c·Q^e` |
| `width_m` | — | fixed width instead of the hydraulic model |
| `min_width_m`, `max_width_m`, `max_depth_m` | `60`, —, — | clamps on the hydraulic model |
| `round_width`, `min_width_blocks` | `false`, — | snap the width to whole blocks (`round(w / block_m)`) and floor it; every channel is at least **2 blocks** wide either way |
| `water` | `terrain` | `sea` pins a pool to the sea level |
| `mask` | layer name | mask variable for `kind = "mask"` |
| `buffer_m` | — | mask buffer |
| `material`, `biome` | — | override applied to the feature footprint |
| `all_touched`, `priority` | `false`, `0` | rasterisation and overlap order |

Vector work happens **once, globally** (`hydro::prepare`) before the tiled build: every feature is
read, filtered, reprojected and turned into stations/pools/masks, so bands only rasterise what
overlaps them. Every channel is at least 2 blocks wide. Channels are carved with a parabolic bed,
a cumulative-minimum water surface downstream, a cap at the surrounding bank terrain, and a dry
bank shelf (`bw = clip(floor(half × 0.35 + 1.5), 1, 4)` cells) whose biome is `river`. Outside the
shelf the valley side is graded up to the DEM over `bank_ramp` cells at `bank_slope` blocks per
cell, with any taller cliff spread smoothly over the ramp, so a river through steep terrain (a
canyon, a mountain gorge) gets a walkable ramp instead of a vertical cut. Pools set a flat WSE and
a bowl; a pool that would flood more than a quarter of its own area is lowered one block at a time
(the flood guard).

A channel whose `q_field` discharge is `<= stream_q_max` is a **small stream**: its whole footprint
is carved as a dry bed one block below the water surface and only the upstream head of each branch
gets a water source block (dry stream beds still get the `bank` variable and the `river` biome).
The exporter schedules a water fluid tick (trigger tick 2) on the surface block of every water
column — rivers, lakes, sea and stream heads — so all generated water starts flowing as soon as the
chunk is loaded; in particular each stream-head source starts running down its carved dry bed. Set
`stream_q_max = 0` to keep every channel filled.

#### River conversion in the editor

**Global ops → River conversion…** runs the same hydrology engine (`merna_build::rivers`, shared
with the builder) directly on the open map. The **Dataset used** dropdown selects a profile whose
field mappings and wiring defaults fill the mapping boxes; **Auto-detect** inspects the loaded files
and applies the matching profile once, then leaves every box editable.

| Dataset | Flowlines (discharge → unit, order, filter) | Streams / width | Lakes |
|---|---|---|---|
| NHDPlus HR | `QBMA` cfs, `StreamOrde`, `FCode NOT IN (46003, 46007)` | discharge rule (`stream_q_max` 30 m³/s) | `FType IN (390, 436)`, elevation field `Elevation`; flooded areas `FType = 460`; tables `flowlines` / `waterbodies` / `areas` in a multi-table GeoPackage |
| HydroSHEDS / HydroRIVERS | `DIS_AV_CMS` m³/s, `ORD_STRA`, order ≥ 4 | discharge rule | no default filter; optional lakes file, elevation field `Elevation` |
| OpenStreetMap | no discharge field; canals excluded (`waterway IS NULL OR waterway NOT IN ('canal')`); streams by `waterway IN ('stream', 'brook', 'ditch', 'drain')`; line width from the `width` tag (fallback 6 m) | attribute rule, order 0 | water polygons, `natural = 'water'` |
| MERIT Hydro / Basins | `UPLAND_SKM` upstream km² (discharge = runoff 0.03 m/day × area), `ORD_STRA`, order ≥ 4 | discharge rule | — |
| DEM only (derive) | derived from the terrain: D8 steepest descent, flow accumulation threshold 5 km², discharge from runoff | discharge rule | — |
| Custom | empty; every slot and field is whatever you type | — | — |

A flowline, lakes and flooded-areas file accepts GeoPackage (`.gpkg`, with a `:table` hint added
automatically when it holds several feature tables), GeoJSON and Shapefile; a field that the file
does not have simply disables the setting that needs it (greyed out with a reason, never hidden) —
more data unlocks more controls. **Streams by attribute** marks channels as dry-bed small streams
without a discharge field; **Width field (m)** overrides the hydraulic width per feature; filters
are SQL-like attribute expressions. Presets (Default, Mountain streams, Canyon, Lowland, Dry
washes) change only the channel shape and classification settings, never files or mappings.
Settings, presets and classification follow the same rules as `[[vector]]` above (two-block minimum
width, streams as a dry bed one block below the water surface with one head source block, graded
bank ramps, optional bed/bank materials and river biome).

The georeference (CRS, block size, vertical scale, X min, Y max, elevation at Y=0) is prefilled
from the scene's `meta.json` / `meta.js` (datum, sea level, block size, vertical scale and bounds)
and validated before use. The live preview stamps the whole map downsampled to at most 640 cells
per side (approximate — full widths, ramps and stream cells are exact only in Apply); **Apply**
runs at full resolution on the map (the base map under visible layers, like the other global
operations). Every Apply in one dialog session is a single undo step: later Applies restore the
cells earlier Applies touched before stamping again, so the undo snapshot taken before the first
Apply always returns to the pre-session map. The configuration is saved as `rivers.json` next to
the scene when the dialog closes and restored next time.

### 2.5 `[[rule]]` — materials and biomes

Rules run in two passes over every cell:

1. **material / water** — `material`, `material` and `water` fields;
2. **biome** — evaluated against the final `material`, so a rule can test it.

Within a pass the first matching rule wins (`continue = true` keeps evaluating), so rules are written
most-specific first.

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

Slope and relief are measured on the rounded surface, so a 20 m step is `slope == 1.0`; to test whole
block steps, put the threshold at the midpoint between them (`slope > 0.25` is "2 steps or more",
`slope > 0.08` is "1 step or more").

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

A biome may also carry an optional `style` object (written by the GUI's biome editor and preserved
through `meta.json`): `grass`, `foliage`, `water`, `water_fog`, `fog` and `sky` are `[r, g, b]`
bytes; `plants`, `flowers`, `small_trees` and `trees` are percentages; and `ground` is
`{ mode = "smooth" | "rough", scale = <blocks>, blocks = [{ name = "GRASS", weight = 70 }, ...] }`,
where the block names are terrain material keys. Scenes without `style` get sensible defaults from
the biome key.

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
(falling back to a dry column on the middle row), and `--spawn X,Z` overrides both. A scene can also
carry `trees` (for example `"mixed:6"`): `merna export` then scatters vanilla trees by default, and
`--trees KIND[:PERCENT]` or `--trees none` overrides it.

## 4. Tiled build

Bands of `tile_rows` rows are built in order with a `halo` of extra rows above and below, then
trimmed to their core rows. Memory is `O(width × tile_rows)` per temporary grid, independent of map
height: a 40 M-cell scene builds in 14 bands with well under 1 GB, and the same descriptor at 30 m
blocks covers 634 M cells (46,383 columns) with a few hundred MB per band and roughly an hour of wall
clock on 16 threads — instead of whole-map memory. Two stages are global by design: the vector prepass
(so a reach is never cut by a tile edge) and the DEM scan that derives `hoff`.

Neighbourhood operations inside a band are bounded by `halo`: the sea shelf saturates at 17 blocks,
the shore ring is one cell, the bank shelf is at most `half + 4` cells, the graded bank ramp reaches
`bank_ramp` cells beyond that shelf (`halo` is raised to at least `bank_ramp + 8` so the whole ramp
is visible in every band), and rules see slope (1), relief (3) and water distance (`wwi`, 24). A
`halo` smaller than the widest of those would show seams — `merna build` warns rather than silently
cutting.

## 5. Worked example: `examples/synthetic`

[`examples/synthetic`](../examples/synthetic) is a complete build that needs no external data:
`make_data.py` generates a 7.2 × 5.4 km DEM in EPSG:3857 (15 m samples), a main river with two
tributaries (GeoJSON, discharge in m³/s) and a lake; `scene.toml` turns them into 240 × 180 blocks at
30 m horizontal, 20 m vertical.

```bash
merna build examples/synthetic/scene.toml --out maps/synthetic --world saves/synthetic --verify
```

| result | value |
|---|---|
| bands / build time | 2 / < 0.5 s |
| height range | world Y 1–33 (`hoff` 16) |
| water cells | 5,204 (985 channel, 154 lake, 4,065 sea) |
| small streams | the Q=18 and Q=25 tributaries become dry carved beds with one source block each at the head |
| fluid ticks | one scheduled water fluid tick on the surface block of every water column, so all generated water flows as soon as its chunk loads |
| dry bank / shore ring | 1,737 / 240 cells |
| export / verification | 180 chunks, 0.71 MB, 0 mismatches over 17.7 M blocks and 69,120 biome cells |

The main stem (Q=200) is a normal 4-block-wide water-filled river; the two smaller tributaries are
below the default `stream_q_max = 30`, so each is carved as a dry bed one block below its water
surface with a single water source block at the branch head. `make_data.py` documents the discharge of
each reach.

It exercises the whole descriptor surface: one height raster, channel and pool vectors, an appended
`MOSS` material (index 10 in `materials.png`, resolved through `meta.terrain` / `meta.palette`), eight
material rules, six biome rules and a pinned `spawn`. It is small enough to read, diff and rerun in a
second, and `make_data.py` documents exactly what the input data contains.

## 6. Custom trees, structures and brush masks

WorldPainter-style objects are scene data, not compiled-in assets. Three optional `meta` blocks
extend a scene; the GUI writes them, and a hand-built scene can too.

```json
"tree_style": { "trunk": 6, "canopy": 3 },
"schematics": [
  { "key": "pine", "file": "schematics/pine.schem", "kind": "tree" },
  { "key": "hut",  "file": "schematics/hut.schem",  "kind": "structure" }
],
"structures": [
  { "key": "hut", "x": 128, "z": 96, "offset": 0 }
]
```

* `tree_style` overrides the built-in tree shape (`0` = automatic per kind; trunk `2..16`,
  canopy radius `1..3`). It applies to painted trees and to the `--trees` scatter.
* `schematics` lists models relative to the scene folder. Supported formats are Sponge `.schem`
  v2/v3 (WorldEdit, WorldPainter), Minecraft structure `.nbt` (structure block), MCEdit
  `.schematic` and Litematica `.litematic`; the GUI normalises imports to Sponge v3 when it saves,
  so a scene folder is self-contained. `.litematic` files are merged across regions, palette
  indices are unpacked from their bit array, and the model is trimmed to the bounding box. Block
  entities, entities and pending ticks are dropped; only block states are kept. `kind: "tree"`
  models are planted from `trees.png` (`5 + i`, where `i` is the index in this array); any other
  kind is a structure.
* `structures` is a placement list, not a raster: each entry stamps its model with the bottom
  centre on the surface at `(x, z)`, plus `offset` blocks vertically. Stamping respects the
  chunk border, so a model can cross regions.

Both models are clipped to a 256-block side and 2,000,000 decoded blocks, and are written through
the same decoration overlay as built-in trees, so nothing hangs over the world border.

**Brush masks.** The GUI's pattern picker lists three built-in shapes plus every PNG/SVG file in a
`brushes/` folder (the scene's own folder, the working directory, and the folder next to the
executable). PNG alpha (or luminance) is the brush strength; SVG is rasterized with `resvg`.
Use PNG for smooth or photographic masks (splatter, noise, hand-painted strokes) and SVG for crisp
parametric shapes (stars, leaves, lettering) that stay sharp at any size. Two samples ship in
[`brushes/`](../brushes): `star.svg` and `splatter.png`.

## 7. What is still missing

* **Hydraulic detail at coarse blocks.** Widths are metres-in-blocks (`w/block_m`) with a two-block
  floor, so at very coarse blocks a creek and a large river can both be two blocks wide.
  `round_width = true` snaps to whole blocks (`round(w_m/block_m)`, at least 2); genuinely wide rivers
  at that scale need a real floodplain width model (or finer blocks). Small streams are carved as a
  dry bed with a single head source block, so their width is a bed width until the game fills them.
* **Reach-following leak loop.** Channel WSE is capped per band with a halo; a set of features whose
  water surface spans more than `halo` cells could in principle step at a band edge.
* **GUI import and rule editing.** The editor can paint and export a 40 M-cell scene and has the
  **Global ops → River conversion…** tool for hydrology data, but cannot yet import arbitrary
  rasters/vectors or edit the full rule stack; the descriptor is the data model it needs. River
  conversion over very large maps at full resolution clones the height map and holds a water grid,
  so Apply on a 40 M-cell band map needs a lot of memory.
* **GeoParquet** is refused with an `ogr2ogr` hint; GeoPackage/GeoJSON/Shapefile are read natively.
* **Graticule / go-to-coordinate** in the GUI, now that `meta.georef` exists.
