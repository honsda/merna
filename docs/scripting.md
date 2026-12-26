# Scene scripting

A script is a **pipeline**: a versioned list of typed steps. Three readers consume the same list, so
they can never drift apart:

| Reader | What it does |
|---|---|
| `merna script run` | evaluates a `.rhai` file, then applies the steps to a scene folder |
| `merna script show` | prints the canonical TOML (the same steps, in data form) |
| `merna script emit` | writes the WorldPainter (`wpscript`) equivalent |

Scripts never touch the filesystem, the clock or the network on their own. Every call appends a step
and the pipeline runs once at the end, which is what makes `--dry-run`, `show`, `emit` and
block-for-block verification possible.

## Quick start

```powershell
merna script check examples/coast.rhai    # list the steps, write nothing
merna script run   examples/coast.rhai    # build the maps, export and verify
merna script show  examples/coast.rhai    # canonical TOML, pasteable into a build
merna script emit  examples/coast.rhai    # WorldPainter script + heightmap PNG
```

A minimal script:

```rhai
let s = scene_new(#{ id: "demo", width: 256, height: 256, hoff: 64, base: 64 });

s.height_add(#{ rect: [0, 0, 256, 256], delta: -2 });
s.terrain(#{ rect: [0, 0, 128, 256], material: "sand" });
s.water(#{ rect: [0, 0, 128, 256], level: 62 });
s.filter(#{ below: 62, set_terrain: "gravel" });

s.save("out/demo");
s.export_world(#{ out: "out/demo-world", verify: true });
```

Relative paths resolve against the script's directory, so a script plus its sibling folders can be
copied anywhere.

## The Rhai API

`scene_new` and `scene_open` return a scene handle. Every method on it appends one step.

| Method | Options | Step |
|---|---|---|
| `scene_new` | `id`, `title`, `width`, `height`, `hoff`, `base` | new flat scene |
| `scene_open` | path | load an existing scene folder |
| `height_set` | `rect`, `height` | set an absolute world height |
| `height_add` | `rect`, `delta` | raise/lower by `delta` blocks |
| `noise` | `rect`, `amplitude`, `scale`, `seed`, `octaves` | seeded fractal value noise |
| `terrain` | `rect`, `material` | paint a material (name, or block name) |
| `water` | `rect`, `level` (omit to drain) | set the water level |
| `biome` | `rect`, `biome` | paint a biome key from `meta.biomes` |
| `filter` | `above`, `below`, `only_on`, `set_terrain`, `add_height` | select columns, then change them |
| `tree` | `rect`, `kind`, `spacing`, `density` | paint the tree layer: 1 oak, 2 birch, 3 spruce, 4 mixed, `5 + i` the `i`-th schematic. `spacing` (default 1 = every column) scatters one tree per `spacing` x `spacing` cell; `density` (default 100) thins the cells |
| `stamp` | `key`, `x`, `z`, `offset` | place a schematic from `meta.schematics` |
| `log` | message | a line in the run report |
| `feature` | `id`, `kind` (`patch`/`tree`/`model`), `blocks`, `models`, `tree`, `density`, `spacing`, `offset`, `weight`, `surfaces`, `max_slope`, `y_min`, `y_max`, `water`, `cluster_scale`, `cluster_threshold`, `salt`, plus `label`, `trunk`, `canopy`, `rotate`, `mirror` | add or replace a reusable catalog feature |
| `use_feature` | `biome`, `feature`, `density`, `spacing`, `weight`, `offset` | place a catalog feature in one biome, with overrides |
| `texture` | `name`, `base`, `color`, `file` | declare a custom block texture referenced as `custom:<name>` |
| `save` | path or `#{ dir: … }` | write the maps and `meta.json` |
| `datapack` | path or `#{ dir: … }` | write a Minecraft Java 1.18.2 worldgen datapack (needs a save) |
| `export_world` | `out`, `mc_version`, `seed`, `verify` | export a world (needs a save) |

`rect` is half-open: `[x0, z0, x1, z1]`. `filter` has no rectangle: like a WorldPainter filter it
looks at every column and changes the ones that match (`changed` in the report says how many).

Two conveniences make loops worth writing — values are ordinary Rhai, so arrays, `for` and
arithmetic work as expected:

```rhai
let huts = [[64, 64], [128, 96], [192, 160]];
for p in huts {
    s.stamp(#{ key: "hut", x: p[0], z: p[1], offset: 0 });
}
```

Custom features, textures and a generating datapack are pipeline steps too. A `texture` without a
usable `file` becomes a solid 16 x 16 PNG from its `color` inside the saved scene; a patch may then
use it as `custom:<name>`:

```rhai
s.texture(#{ name: "mossy_rock", base: "minecraft:stone", color: [90, 140, 70] });
s.feature(#{ id: "moss", kind: "patch", density: 80, spacing: 1,
             blocks: [#{ name: "custom:mossy_rock", weight: 1 }], surfaces: ["stone"] });
s.use_feature(#{ biome: "plains", feature: "moss", density: 50 });
s.save("out/biome");
s.datapack("out/biome-pack");   // data/ plus resourcepack/ for the custom block
```

`use_feature` needs the feature to be in the catalog first (a `feature` step or the scene's
`meta.features`), and `datapack` needs a prior `save` because it samples the saved maps for the
painted sea level, surface materials and texture PNGs.

Branches and loops are limited: a script may run 20 million operations and 32 nested calls, so a
`while true` stops with an error instead of hanging the build.

## Canonical form

`merna script show` prints the same pipeline as TOML. This file can be committed, diffed and edited
by hand; it is the interchange format between the CLI, the GUI and the HTTP API.

```toml
version = 1

[scene]
kind = "new"
id = "demo"
width = 256
height = 256
hoff = 64
base = 64

[[step]]
op = "height_add"
rect = "0,0,256,256"
delta = -2

[[step]]
op = "filter"
below = 62
set_terrain = "gravel"
```

## Determinism

* Every step is a pure function of the scene plus its own parameters.
* `noise` is seeded from the step, uses an integer hash and plain arithmetic, and never calls a
  transcendental function, so the same seed produces the same bytes on every platform.
* `export_world` writes the scene to disk first and then runs the ordinary exporter, so `--verify`
  checks exactly what the script produced.
* Two runs of the same script produce byte-identical `height.png` (there is a test for it).

## WorldPainter (`wpscript`) interop

WorldPainter's scripting is an operation pipeline too: `wp.getHeightMap()`, `wp.createWorld()`,
`wp.createFilter()`, `wp.applyTerrain()`, `wp.saveWorld()`, `wp.exportWorld()`, with a JavaScript
(Nashorn) and a PHP frontend. `merna script emit --target wpscript` therefore translates
mechanically where the semantics match.

**What is carried over**

| merna | wpscript |
|---|---|
| heights (`height_set`, `height_add`, `noise`) | baked into `merna_heights.png`, then `getHeightMap().fromFile(...)` + `createWorld().fromHeightMap(...)` |
| a single water level | `createWorld().withWaterLevel(y)` |
| `filter` with `set_terrain` | `createFilter().aboveLevel(...).belowLevel(...).onlyOnTerrain(...)` + `applyTerrain(...).applyToSurface().withFilter(...)` |
| `save` | `saveWorld(world).toFile("<dir>/merna.world")` |
| `export_world` | `exportWorld(world).toDirectory("<dir>")` |

**What is left behind** (listed in the generated file)

* rectangle terrain fills — WorldPainter filters have no rectangle predicate;
* biome painting, painted trees — they are layers, not script calls;
* stamped structures — WorldPainter's Custom Objects layers have no scripted operation;
* feature catalog and biome feature uses, custom block textures and datapack writing — these are
  datapack/resource-pack concepts, not world rasters;
* per-column water levels — wpscript sets one world water level.

Material names are not WorldPainter terrain indices, so the emitted script declares an explicit
`TERRAIN` table with `null` values:

```js
var TERRAIN = { "sand": null };
function terrainIndex(name) {
    var i = TERRAIN[name];
    if (i === null || i === undefined) throw new Error("merna: map a WorldPainter terrain index for " + name);
    return i;
}
```

Fill in the indices you use (`wp.getTerrain(i)` lists them in WorldPainter's scripting console); an
unmapped name fails loudly instead of silently painting the wrong terrain.

Two more things worth knowing:

* the generated file uses absolute paths, so it runs from any working directory;
* **do not link WorldPainter's jars into merna.** WorldPainter is GPLv3; the emitter reproduces the
  *call surface* from public documentation and source inspection only, so merna's own code stays
  independent of it. Copying their Java or shipping their jars would bring their code and license
  into the project.

## From Rust

```rust
use merna_script::{run_file, SceneSource, Step, Rect, Pipeline};

// Evaluate a script and read the steps it built.
let run = run_file(std::path::Path::new("examples/coast.rhai"))?;
for step in &run.pipelines[0].steps {
    println!("{step:?}");
}

// Or build the same pipeline in code and run it.
let mut p = Pipeline::new(SceneSource::New {
    id: "demo".into(),
    title: String::new(),
    width: 256,
    height: 256,
    hoff: 64,
    base: 64,
});
p.push(Step::HeightAdd { rect: Rect::full(256, 256), delta: -2 });
let (scene, report) = p.run(std::path::Path::new("."))?;
# Ok::<(), String>(())
```

`Pipeline::simulate` applies the raster steps without saving or exporting (that is what `emit` uses),
and `Pipeline::to_toml` / `from_toml` round-trip the canonical form.
