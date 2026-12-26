//! Best-effort Minecraft Java 1.18.2 datapack emitter.
//!
//! A merna scene is a painted map; this module turns the same biome definitions into a datapack
//! that *generates* with them. For every biome it writes:
//!
//! * `data/<namespace>/worldgen/biome/<path>.json` - biome colours, climate and feature list;
//! * `data/merna/worldgen/configured_feature/*.json` and `placed_feature/*.json` for patches and
//!   trees (models/schematics are skipped, see `README.txt` in the pack);
//! * `data/merna/worldgen/noise_settings/*.json` - per-dimension 1.18.2 noise settings with the
//!   painted sea level and surface material rules (approximate, see [`crate::fidelity`]);
//! * `data/merna/dimension/*.json` - one custom dimension per biome, using the overworld-like
//!   dimension type with the biome fixed, so the biome can actually be visited and generated;
//! * `resourcepack/` - a 1.18.x resource pack (pack_format 8) overriding the base block textures
//!   of custom blocks painted in the editor (see [`crate::resourcepack`]).
//!
//! This is intentionally conservative: it only emits data a vanilla 1.18.2 client accepts, and
//! writes a `README.txt` describing what is not represented (schematic models, approximate
//! terrain/surface fidelity). It never overwrites arbitrary files outside `dir`.

use crate::feature::{FeatureDef, FeatureKind, FeatureUse};
use crate::fidelity::{self, Fidelity};
use crate::meta::{SceneMeta, TextureDef};
use crate::palette::{parse_block, Palette};
use crate::resourcepack;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// What [`write_datapack`] produced.
#[derive(Debug, Clone, Default)]
pub struct DatapackReport {
    /// Number of biome JSON files written (one per non-empty biome key).
    pub biomes: usize,
    /// Number of configured/placed feature pairs written.
    pub features: usize,
    /// Number of custom dimensions written.
    pub dimensions: usize,
    /// Dimensions that received custom noise settings with painted surface/water fidelity.
    pub fidelity_dimensions: usize,
    /// Custom block textures written into `resourcepack/`.
    pub resource_pack: usize,
    /// Things that could not be represented (shown in the pack README and the GUI).
    pub skipped: Vec<String>,
}

/// Extra inputs for [`write_datapack_with`].
#[derive(Debug, Clone, Default)]
pub struct DatapackOptions<'a> {
    /// Scene folder used to read custom texture PNGs (`meta.textures[].file`) and, when no
    /// precomputed fidelity is given, the painted rasters for surface/water fidelity.
    pub scene_dir: Option<&'a Path>,
    /// In-memory custom texture pixels (`name.to_ascii_lowercase()` -> RGBA bytes), preferred over
    /// files on disk (the editor keeps painted textures in memory until saved).
    pub pixels: Option<&'a HashMap<String, Vec<u8>>>,
    /// Precomputed painted-scene summary (e.g. from the editor's in-memory rasters). When absent
    /// and `scene_dir` is set, the rasters are sampled from disk.
    pub fidelity: Option<&'a Fidelity>,
}

/// Write a complete datapack for `meta` into `dir` (created if missing).
pub fn write_datapack(dir: &Path, meta: &SceneMeta) -> Result<DatapackReport, String> {
    write_datapack_with(dir, meta, &DatapackOptions::default())
}

/// [`write_datapack`] with scene-folder textures and painted-map fidelity.
pub fn write_datapack_with(
    dir: &Path,
    meta: &SceneMeta,
    opts: &DatapackOptions<'_>,
) -> Result<DatapackReport, String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("datapack: cannot create {}: {e}", dir.display()))?;
    let mut report = DatapackReport::default();
    let textures = texture_bases(&meta.textures);
    let catalog: HashMap<&str, &FeatureDef> =
        meta.features.iter().map(|d| (d.id.as_str(), d)).collect();

    // Painted-map summary for dimension fidelity: explicit input first, then scene rasters.
    let fidelity_owned: Option<Fidelity> = match opts.fidelity.filter(|f| f.has_data()) {
        Some(f) => Some(f.clone()),
        None => match opts.scene_dir {
            Some(scene_dir) => match Palette::from_meta(meta)
                .and_then(|pal| fidelity::fidelity_from_scene(scene_dir, meta, &pal))
            {
                Ok(f) if f.has_data() => Some(f),
                Ok(_) => None,
                Err(e) => {
                    report.skipped.push(format!("dimension fidelity: {e}"));
                    None
                }
            },
            None => None,
        },
    };
    let fidelity = fidelity_owned.as_ref();

    // Custom block texture resource pack alongside the datapack.
    if !meta.textures.is_empty() {
        match resourcepack::write_resource_pack(
            &dir.join("resourcepack"),
            meta,
            opts.scene_dir,
            opts.pixels,
        ) {
            Ok(rp) => {
                report.resource_pack = rp.textures;
                for s in rp.skipped {
                    report.skipped.push(format!("resource pack: {s}"));
                }
            }
            Err(e) => report.skipped.push(format!("resource pack: {e}")),
        }
    }

    write_json(
        &dir.join("pack.mcmeta"),
        &json!({
            "pack": {
                "pack_format": 9,
                "description": format!("merna biome generation pack ({})", meta.id),
            }
        }),
    )?;

    write_json(
        &dir.join("data/merna/dimension_type/overworld_like.json"),
        &json!({
            "ultrawarm": false,
            "natural": true,
            "coordinate_scale": 1.0,
            "has_skylight": true,
            "has_ceiling": false,
            "ambient_light": 0.0,
            "piglin_safe": false,
            "bed_works": true,
            "respawn_anchor_works": false,
            "has_raids": true,
            "logical_height": 384,
            "min_y": -64,
            "height": 384,
            "monster_spawn_block_light_limit": 0,
            "monster_spawn_light_level": {
                "type": "minecraft:uniform",
                "value": { "min_inclusive": 0, "max_inclusive": 7 },
            },
            "infiniburn": "#minecraft:infiniburn_overworld",
            "effects": "minecraft:overworld",
        }),
    )?;

    let mut used_dimensions = std::collections::HashSet::new();
    for (bi, biome) in meta.biomes.iter().enumerate() {
        let Some((namespace, path)) = biome_location(&biome.key) else {
            report
                .skipped
                .push(format!("biome #{} has no usable key", bi + 1));
            continue;
        };
        let style = biome.style.clone().unwrap_or_default();
        let mut placed = Vec::new();
        for use_ in &style.features {
            let Some(def) = catalog.get(use_.feature.as_str()).copied() else {
                report.skipped.push(format!(
                    "{}: feature {:?} is not in the catalog",
                    biome.key, use_.feature
                ));
                continue;
            };
            match def.kind {
                FeatureKind::Model => {
                    report.skipped.push(format!(
                        "{}: model feature {:?} (schematic placement is not emitted)",
                        biome.key, def.id
                    ));
                }
                FeatureKind::Patch | FeatureKind::Tree => {
                    match write_feature(dir, &namespace, &path, def, use_, &textures) {
                        Ok(id) => {
                            placed.push(id);
                            report.features += 1;
                        }
                        Err(e) => report.skipped.push(format!("{}: {e}", biome.key)),
                    }
                }
            }
        }

        // Vanilla 1.18.2 biomes carry their exact vanilla definition: climate, effects, spawners,
        // carvers and all 11 generation steps come straight from the vanilla biome JSON, and
        // merna's own placed features are appended to VEGETAL_DECORATION (step 9).
        let vanilla = if namespace == "minecraft" {
            crate::vanilla::vanilla_biome(&path)
        } else {
            None
        };
        let biome_json = match vanilla {
            Some(v) => {
                let mut doc: Value =
                    serde_json::from_str(v.json).map_err(|e| format!("vanilla biome: {e}"))?;
                let exact = style.sky == v.sky
                    && style.fog == v.fog
                    && style.water == v.water
                    && style.water_fog == v.water_fog
                    && style.grass == v.grass
                    && style.foliage == v.foliage;
                if !exact {
                    // Colour edits keep vanilla's mood/music and climate, but override the
                    // colours. Explicit grass/foliage colours win over a grass modifier in
                    // Minecraft, so edited swamp/dark forest biomes still honour the edit.
                    let obj = doc
                        .as_object_mut()
                        .ok_or_else(|| "vanilla biome JSON is not an object".to_string())?;
                    let fx = obj
                        .entry("effects")
                        .or_insert_with(|| json!({}))
                        .as_object_mut()
                        .ok_or_else(|| "vanilla biome effects are not an object".to_string())?;
                    fx.insert("sky_color".into(), json!(rgb_int(style.sky)));
                    fx.insert("fog_color".into(), json!(rgb_int(style.fog)));
                    fx.insert("water_color".into(), json!(rgb_int(style.water)));
                    fx.insert("water_fog_color".into(), json!(rgb_int(style.water_fog)));
                    fx.insert("grass_color".into(), json!(rgb_int(style.grass)));
                    fx.insert("foliage_color".into(), json!(rgb_int(style.foliage)));
                    // Explicit colours must be exact: drop vanilla's grass modifier (swamp,
                    // dark_forest), which would otherwise recolour the edited grass.
                    fx.remove("grass_color_modifier");
                }
                if !placed.is_empty() {
                    if let Some(steps) = doc.get_mut("features").and_then(|f| f.as_array_mut()) {
                        while steps.len() < 11 {
                            steps.push(json!([]));
                        }
                        if let Some(step) = steps[9].as_array_mut() {
                            step.extend(placed.into_iter().map(Value::String));
                        }
                    }
                }
                doc
            }
            None => {
                let mut features: Vec<Vec<String>> = (0..11).map(|_| Vec::new()).collect();
                // Index 9 is VEGETAL_DECORATION in 1.18.2, where vanilla scatters grass, flowers
                // and trees - the right stage for merna's patches and trees.
                features[9] = placed;
                // Underground biomes get vanilla's cave carvers so the fixed-biome dimension
                // still has caves and tunnel networks to explore.
                let carvers = if style.under.enabled {
                    json!({
                        "air": [
                            "minecraft:cave",
                            "minecraft:cave_extra_underground",
                            "minecraft:canyon"
                        ]
                    })
                } else {
                    json!({})
                };
                json!({
                    "temperature": climate(&biome.key).0,
                    "downfall": climate(&biome.key).1,
                    "precipitation": climate(&biome.key).2,
                    "category": if style.under.enabled {
                        "underground"
                    } else {
                        category(&biome.key)
                    },
                    "effects": {
                        "sky_color": rgb_int(style.sky),
                        "fog_color": rgb_int(style.fog),
                        "water_color": rgb_int(style.water),
                        "water_fog_color": rgb_int(style.water_fog),
                        "grass_color": rgb_int(style.grass),
                        "foliage_color": rgb_int(style.foliage),
                    },
                    "spawners": {},
                    "spawn_costs": {},
                    "carvers": carvers,
                    "features": features,
                })
            }
        };
        let biome_path = dir
            .join("data")
            .join(&namespace)
            .join("worldgen")
            .join("biome")
            .join(format!("{path}.json"));
        write_json(&biome_path, &biome_json)?;
        report.biomes += 1;

        // A custom dimension makes the biome reachable:
        // `/execute in merna:<id> run tp @s 0 100 0`.
        let dim = format!("{}_{}", slug(&namespace), path);
        let dim = unique(&mut used_dimensions, dim);
        let mut dim_settings = "minecraft:overworld".to_string();
        if let Some(fid) = fidelity {
            if let Some(bf) = fid.biome(&biome.key) {
                let settings = fidelity::noise_settings(fid.sea_level, fidelity::surface_rule(bf))?;
                write_json(
                    &dir.join("data/merna/worldgen/noise_settings")
                        .join(format!("{dim}.json")),
                    &settings,
                )?;
                dim_settings = format!("merna:{dim}");
                report.fidelity_dimensions += 1;
            }
        }
        write_json(
            &dir.join("data")
                .join("merna")
                .join("dimension")
                .join(format!("{dim}.json")),
            &json!({
                "type": "merna:overworld_like",
                "generator": {
                    "type": "minecraft:noise",
                    "settings": dim_settings,
                    "biome_source": {
                        "type": "minecraft:fixed",
                        "biome": format!("{namespace}:{path}"),
                    },
                },
            }),
        )?;
        report.dimensions += 1;
    }

    write_readme(dir, meta, &report)?;
    Ok(report)
}

/// Write one configured + placed feature pair and return the placed feature id
/// (`merna:<namespace>_<biome>_<feature>`).
fn write_feature(
    dir: &Path,
    biome_ns: &str,
    biome_path: &str,
    def: &FeatureDef,
    use_: &FeatureUse,
    textures: &HashMap<String, String>,
) -> Result<String, String> {
    let id = unique_name(format!(
        "{}_{}_{}",
        slug(biome_ns),
        slug(biome_path),
        slug(&def.id)
    ));
    let configured_id = format!("merna:{id}");
    let placed_id = format!("merna:{id}_placed");
    let density = use_.density.unwrap_or(def.density).min(100);
    let spacing = use_.spacing.unwrap_or(def.spacing).max(1);

    let (configured, count) = match def.kind {
        FeatureKind::Patch => {
            let mut entries: Vec<Value> = Vec::new();
            for b in &def.blocks {
                if b.name.trim().is_empty() || b.weight == 0 {
                    continue;
                }
                entries.push(json!({
                    "data": block_state(&b.name, textures)?,
                    "weight": b.weight,
                }));
            }
            if entries.is_empty() {
                return Err(format!("patch feature {:?} has no blocks", def.id));
            }
            let provider = if entries.len() == 1 {
                let data = entries.remove(0)["data"].clone();
                json!({ "type": "minecraft:simple_state_provider", "state": data })
            } else {
                json!({ "type": "minecraft:weighted_state_provider", "entries": entries })
            };
            (
                json!({
                    "type": "minecraft:simple_block",
                    "config": { "to_place": provider },
                }),
                (density as u32).clamp(1, 64),
            )
        }
        FeatureKind::Tree => (
            json!({
                "type": "minecraft:tree",
                "config": tree_config(
                    &def.tree,
                    def.trunk,
                    def.canopy,
                    textures,
                ),
            }),
            ((density as u32) / 10).clamp(1, 16),
        ),
        FeatureKind::Model => {
            return Err(format!("model feature {:?} is not emitted", def.id));
        }
    };

    write_json(
        &dir.join("data/merna/worldgen/configured_feature")
            .join(format!("{id}.json")),
        &configured,
    )?;

    // Vanilla 1.18 uses a `placement` modifier list. `count` may exceed 1; `in_square`
    // randomises within the chunk; `heightmap` snaps to the surface; `biome` restricts the
    // placement to the biome that lists this feature.
    let mut placement = vec![
        json!({ "type": "minecraft:count", "count": count }),
        json!({ "type": "minecraft:in_square" }),
        json!({ "type": "minecraft:heightmap", "heightmap": "MOTION_BLOCKING" }),
        json!({ "type": "minecraft:biome" }),
    ];
    if spacing > 1 {
        // Approximate a spacing grid by thinning the count.
        let divisor = (spacing as u32).saturating_mul(spacing as u32);
        if let Some(first) = placement.first_mut() {
            if let Some(c) = first.get_mut("count") {
                *c = json!(count.div_ceil(divisor).max(1));
            }
        }
    }
    let placed = json!({
        "feature": configured_id,
        "placement": placement,
    });
    write_json(
        &dir.join("data/merna/worldgen/placed_feature")
            .join(format!("{id}_placed.json")),
        &placed,
    )?;
    Ok(placed_id)
}

/// Minecraft `tree` configured-feature config for a built-in tree kind.
fn tree_config(kind: &str, trunk: u8, canopy: u8, textures: &HashMap<String, String>) -> Value {
    let k = kind.to_ascii_lowercase();
    let (log, leaves, base_h, rand_a) = if k.starts_with("birch") {
        ("minecraft:birch_log", "minecraft:birch_leaves", 5, 2)
    } else if k.starts_with("spruce") {
        ("minecraft:spruce_log", "minecraft:spruce_leaves", 6, 4)
    } else if k.starts_with("jungle") {
        ("minecraft:jungle_log", "minecraft:jungle_leaves", 4, 6)
    } else {
        ("minecraft:oak_log", "minecraft:oak_leaves", 4, 2)
    };
    let _ = textures;
    let height = if trunk > 0 { trunk as u32 } else { base_h };
    let spread = if trunk > 0 { 0 } else { rand_a };
    let radius = if canopy > 0 { canopy as u32 } else { 2 };
    json!({
        "ignore_vines": true,
        "force_dirt": false,
        "minimum_size": {
            "type": "minecraft:two_layers_feature_size",
            "min_clipped_height": 4,
            "limit": 1,
            "lower_size": 0,
            "upper_size": 1,
        },
        "dirt_provider": {
            "type": "minecraft:simple_state_provider",
            "state": { "Name": "minecraft:dirt" },
        },
        "trunk_provider": {
            "type": "minecraft:simple_state_provider",
            "state": { "Name": log, "Properties": { "axis": "y" } },
        },
        "foliage_provider": {
            "type": "minecraft:simple_state_provider",
            "state": {
                "Name": leaves,
                "Properties": {
                    "distance": "7",
                    "persistent": "false",
                    "waterlogged": "false",
                },
            },
        },
        "trunk_placer": {
            "type": "minecraft:straight_trunk_placer",
            "base_height": height,
            "height_rand_a": spread,
            "height_rand_b": 0,
        },
        "foliage_placer": {
            "type": "minecraft:blob_foliage_placer",
            "radius": radius,
            "offset": 0,
            "height": 3,
        },
        "decorators": [],
    })
}

/// Convert a feature block name (possibly `custom:<name>`) into a vanilla block state object.
fn block_state(raw: &str, textures: &HashMap<String, String>) -> Result<Value, String> {
    let raw = raw.trim();
    let mapped = raw
        .strip_prefix("custom:")
        .and_then(|name| textures.get(&name.to_ascii_lowercase()))
        .map(|s| s.as_str())
        .unwrap_or(raw);
    let def = parse_block(mapped)?;
    let mut state = Map::new();
    state.insert("Name".into(), Value::String(def.name));
    if !def.props.is_empty() {
        let mut props = Map::new();
        for (k, v) in def.props {
            props.insert(k, Value::String(v));
        }
        state.insert("Properties".into(), Value::Object(props));
    }
    Ok(Value::Object(state))
}

/// `custom:<name>` -> base block state string, from the scene's texture definitions.
fn texture_bases(textures: &[TextureDef]) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for t in textures {
        let name = t.name.trim();
        if name.is_empty() {
            continue;
        }
        let base = if t.base.trim().is_empty() {
            "minecraft:stone"
        } else {
            t.base.trim()
        };
        map.insert(name.to_ascii_lowercase(), base.to_string());
    }
    map
}

/// `namespace:path` for a biome key; bare keys are `minecraft:<key>`.
fn biome_location(key: &str) -> Option<(String, String)> {
    let key = key.trim();
    if key.is_empty() {
        return None;
    }
    let (ns, path) = match key.split_once(':') {
        Some((ns, path)) => (ns, path),
        None => ("minecraft", key),
    };
    let ns = slug(ns);
    let path = slug(path);
    if ns.is_empty() || path.is_empty() {
        return None;
    }
    Some((ns, path))
}

/// Make a string safe for a resource location / file name.
fn slug(s: &str) -> String {
    let mut out: String = s
        .trim()
        .chars()
        .map(|c| {
            let c = c.to_ascii_lowercase();
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.' {
                c
            } else {
                '_'
            }
        })
        .collect();
    while out.starts_with('_') {
        out.remove(0);
    }
    while out.ends_with('_') {
        out.pop();
    }
    if out.len() > 64 {
        out.truncate(64);
    }
    out
}

fn unique_name(base: String) -> String {
    let base = if base.trim_matches('_').is_empty() {
        "feature".to_string()
    } else {
        base
    };
    base
}

fn unique(used: &mut std::collections::HashSet<String>, base: String) -> String {
    let base = if base.trim_matches('_').is_empty() {
        "dimension".to_string()
    } else {
        base
    };
    if used.insert(base.clone()) {
        return base;
    }
    let mut n = 2;
    loop {
        let candidate = format!("{base}_{n}");
        if used.insert(candidate.clone()) {
            return candidate;
        }
        n += 1;
    }
}

fn rgb_int(rgb: [u8; 3]) -> u32 {
    ((rgb[0] as u32) << 16) | ((rgb[1] as u32) << 8) | rgb[2] as u32
}

/// `(temperature, downfall, precipitation)` for a biome key.
fn climate(key: &str) -> (f32, f32, &'static str) {
    let k = key.to_ascii_lowercase();
    if k.contains("snow") || k.contains("frozen") || k.contains("ice") {
        (0.0, 0.5, "snow")
    } else if k.contains("desert") || k.contains("badlands") {
        (2.0, 0.0, "none")
    } else if k.contains("jungle") {
        (0.95, 0.9, "rain")
    } else if k.contains("swamp") {
        (0.8, 0.9, "rain")
    } else if k.contains("savanna") {
        (1.2, 0.0, "none")
    } else if k.contains("ocean") || k.contains("river") {
        (0.5, 0.5, "rain")
    } else {
        (0.8, 0.4, "rain")
    }
}

fn category(key: &str) -> &'static str {
    let k = key.to_ascii_lowercase();
    if k.contains("snow") || k.contains("frozen") || k.contains("ice") {
        "taiga"
    } else if k.contains("desert") || k.contains("badlands") {
        "desert"
    } else if k.contains("jungle") {
        "jungle"
    } else if k.contains("swamp") {
        "swamp"
    } else if k.contains("ocean") || k.contains("river") {
        "ocean"
    } else if k.contains("savanna") {
        "savanna"
    } else if k.contains("forest") || k.contains("wood") {
        "forest"
    } else if k.contains("beach") {
        "beach"
    } else {
        "plains"
    }
}

fn write_json(path: &Path, value: &Value) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("datapack: cannot create {}: {e}", parent.display()))?;
    }
    let text = serde_json::to_string_pretty(value)
        .map_err(|e| format!("datapack: cannot encode {}: {e}", path.display()))?;
    std::fs::write(path, text)
        .map_err(|e| format!("datapack: cannot write {}: {e}", path.display()))
}

fn write_readme(dir: &Path, meta: &SceneMeta, report: &DatapackReport) -> Result<(), String> {
    let mut text = String::new();
    text.push_str("merna biome datapack (Minecraft Java 1.18.2, pack_format 9)\n");
    text.push_str("==============================================================\n\n");
    text.push_str(&format!("Scene: {} ({})\n\n", meta.id, meta.title));
    text.push_str(&format!(
        "Wrote {} biome(s), {} patch/tree feature(s) and {} custom dimension(s).\n",
        report.biomes, report.features, report.dimensions
    ));
    if report.resource_pack > 0 {
        text.push_str(&format!(
            "Also wrote resourcepack/ with {} painted custom block texture(s) (pack_format 8).\n",
            report.resource_pack
        ));
    }
    text.push_str("\nHow to use\n----------\n");
    text.push_str("1. Put this folder in <world>/datapacks/ (or the world's datapacks folder).\n");
    text.push_str("2. Run `/reload` in game.\n");
    text.push_str("3. Each biome has a custom dimension. Teleport with:\n");
    text.push_str("   /execute in merna:<biome> run tp @s 0 100 0\n");
    if report.resource_pack > 0 {
        text.push_str("4. Copy `resourcepack/` into <world>/resourcepacks/ (or into the\n");
        text.push_str("   resourcepacks folder of the instance) and enable it, so custom blocks\n");
        text.push_str("   show their painted textures on their base vanilla blocks.\n");
    }
    text.push_str("\nWhat is generated\n-----------------\n");
    text.push_str("- Biome colours, climate, category and spawn settings.\n");
    text.push_str("- Patch features: weighted block patches scattered on the surface.\n");
    text.push_str("- Tree features: vanilla tree shapes for oak, birch, spruce and jungle.\n");
    text.push_str("- Dimensions use the merna:overworld_like dimension type (built from the\n");
    text.push_str("  vanilla overworld values, so 1.18.2 loads it from the pack) with\n");
    text.push_str(
        "  minecraft:overworld noise generation and the biome fixed, so terrain, caves\n",
    );
    text.push_str("  and features come from vanilla's overworld generator.\n");
    if report.fidelity_dimensions > 0 {
        text.push_str(&format!(
            "- {} of {} dimension(s) use custom 1.18.2 noise settings (data/merna/\n",
            report.fidelity_dimensions, report.dimensions
        ));
        text.push_str("  worldgen/noise_settings/): the sea level follows the painted water\n");
        text.push_str("  surface, and each biome's painted surface materials are placed by a\n");
        text.push_str("  surface rule with noise-threshold blending between the sampled ground\n");
        text.push_str("  materials. Terrain height is still vanilla noise, not the painted map.\n");
    } else {
        text.push_str("- No painted rasters were available when writing, so dimensions use\n");
        text.push_str("  vanilla overworld noise settings and surface rules.\n");
    }
    text.push_str("\nLimitations\n-----------\n");
    text.push_str("- Schematic model features (boulders, ruins, custom trees) are not emitted:\n");
    text.push_str("  vanilla datapacks cannot place arbitrary .schem models.\n");
    text.push_str("- Custom block textures painted in merna are exported as their base vanilla\n");
    text.push_str("  block. When `resourcepack/` was written, copy it into resourcepacks/ to\n");
    text.push_str("  retexture that base block; complex multi-texture blocks may need extra\n");
    text.push_str("  asset mappings (see the merna README).\n");
    text.push_str("- Surface materials, water level and ground blending are approximate: the\n");
    text.push_str("  painted heightmap itself is not reproduced by the generated dimension.\n");
    text.push_str("- Use the map scene export for an exact 1:1 paintable world.\n");
    if !report.skipped.is_empty() {
        text.push_str("\nSkipped while writing\n---------------------\n");
        for s in &report.skipped {
            text.push_str("- ");
            text.push_str(s);
            text.push('\n');
        }
    }
    std::fs::write(dir.join("README.txt"), text)
        .map_err(|e| format!("datapack: cannot write README.txt: {e}"))
}

/// Files a datapack writes, for callers that want to log them.
pub fn datapack_paths(dir: &Path, meta: &SceneMeta) -> Vec<PathBuf> {
    let mut out = vec![
        dir.join("pack.mcmeta"),
        dir.join("README.txt"),
        dir.join("data/merna/dimension_type/overworld_like.json"),
    ];
    if !meta.textures.is_empty() {
        out.push(dir.join("resourcepack/pack.mcmeta"));
    }
    let mut used = std::collections::HashSet::new();
    for biome in &meta.biomes {
        if let Some((ns, path)) = biome_location(&biome.key) {
            out.push(
                dir.join("data")
                    .join(&ns)
                    .join("worldgen/biome")
                    .join(format!("{path}.json")),
            );
            let dim = unique(&mut used, format!("{}_{}", slug(&ns), path));
            out.push(dir.join("data/merna/dimension").join(format!("{dim}.json")));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta() -> SceneMeta {
        let json = r#"{
            "id":"pack_test","title":"Pack test","size":16,"hoff":0,
            "biomes":[
                {"key":"plains","id":1,"name":"Plains","style":{
                    "features":[{"feature":"grass"},{"feature":"oak"}]
                }},
                {"key":"mypack:meadow","id":2,"name":"Meadow","style":{
                    "features":[{"feature":"moss"},{"feature":"boulder"}]
                }}
            ],
            "features":[
                {"id":"grass","kind":"patch","density":22,"spacing":1,
                 "blocks":[{"name":"minecraft:grass","weight":80},{"name":"minecraft:fern","weight":20}]},
                {"id":"oak","kind":"tree","tree":"oak","density":10,"spacing":4},
                {"id":"moss","kind":"patch","density":30,"spacing":2,
                 "blocks":[{"name":"custom:mossy_rock","weight":100}]},
                {"id":"boulder","kind":"model","density":5,
                 "models":[{"name":"boulder","weight":100}]}
            ],
            "textures":[{"name":"mossy_rock","file":"textures/mossy_rock.png",
                         "color":[90,120,70],"base":"minecraft:moss_block"}]
        }"#;
        SceneMeta::parse(json).unwrap()
    }

    #[test]
    fn writes_biomes_features_dimensions_and_readme() {
        let dir = std::env::temp_dir().join(format!("merna-datapack-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let report = write_datapack(&dir, &meta()).expect("datapack writes");

        assert_eq!(report.biomes, 2);
        assert_eq!(report.dimensions, 2);
        // grass + oak + moss = 3; the model is skipped.
        assert_eq!(report.features, 3);
        assert!(report.skipped.iter().any(|s| s.contains("boulder")));

        let plains = dir.join("data/minecraft/worldgen/biome/plains.json");
        let meadow = dir.join("data/mypack/worldgen/biome/meadow.json");
        assert!(plains.is_file(), "vanilla-key biome path");
        assert!(meadow.is_file(), "custom namespace biome path");
        assert!(
            dir.join("data/merna/dimension/minecraft_plains.json")
                .is_file(),
            "a bare biome key still gets a dimension under merna:"
        );
        assert!(dir.join("pack.mcmeta").is_file());
        assert!(dir.join("README.txt").is_file());

        let biome: Value =
            serde_json::from_str(&std::fs::read_to_string(&meadow).unwrap()).unwrap();
        let steps = biome["features"].as_array().unwrap();
        assert_eq!(steps.len(), 11, "1.18.2 has 11 generation steps");
        let feats = biome["features"][9].as_array().unwrap();
        assert_eq!(feats.len(), 1, "moss patch only; the model is skipped");
        assert!(feats[0].as_str().unwrap().starts_with("merna:"));

        // A vanilla-namespace biome keeps its exact vanilla definition and appends merna's
        // placed features to VEGETAL_DECORATION, where vanilla scatters trees and grass.
        let vanilla: Value =
            serde_json::from_str(&std::fs::read_to_string(&plains).unwrap()).unwrap();
        let vanilla_steps = vanilla["features"].as_array().unwrap();
        assert_eq!(vanilla_steps.len(), 11);
        assert!(
            vanilla_steps[9]
                .as_array()
                .unwrap()
                .iter()
                .any(|f| f == "minecraft:trees_plains"),
            "vanilla plains features are kept"
        );
        assert!(
            vanilla["spawners"]
                .as_object()
                .is_some_and(|s| !s.is_empty()),
            "vanilla spawners are kept"
        );
        assert!(
            vanilla["carvers"]["air"].is_array(),
            "vanilla carvers are kept"
        );
        assert_eq!(
            vanilla["effects"]["mood_sound"]["sound"],
            "minecraft:ambient.cave"
        );
        assert!(vanilla["effects"].get("grass_color").is_none());
        assert_eq!(vanilla["temperature"], 0.8);
        let placed_at_end: Vec<&str> = vanilla_steps[9]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(
            placed_at_end.len(),
            vanilla_steps[9].as_array().unwrap().len(),
            "only string feature ids"
        );
        assert!(
            placed_at_end.iter().any(|f| f.starts_with("merna:")),
            "merna placed features are appended"
        );

        let placed: Value = serde_json::from_str(
            &std::fs::read_to_string(
                dir.join("data/merna/worldgen/placed_feature/mypack_meadow_moss_placed.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(placed["placement"][0]["type"], "minecraft:count");

        let configured: Value = serde_json::from_str(
            &std::fs::read_to_string(
                dir.join("data/merna/worldgen/configured_feature/mypack_meadow_moss.json"),
            )
            .unwrap(),
        )
        .unwrap();
        // The custom block is exported as its configured base block.
        assert_eq!(
            configured["config"]["to_place"]["state"]["Name"],
            "minecraft:moss_block"
        );

        let dim: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("data/merna/dimension/mypack_meadow.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(dim["generator"]["biome_source"]["biome"], "mypack:meadow");
        assert_eq!(dim["type"], "merna:overworld_like");
        let dim_type: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("data/merna/dimension_type/overworld_like.json"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(dim_type["min_y"], -64);
        assert_eq!(dim_type["height"], 384);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn overwriting_a_pack_rewrites_cleanly() {
        let dir = std::env::temp_dir().join(format!("merna-datapack-twice-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = meta();
        let a = write_datapack(&dir, &m).unwrap();
        let b = write_datapack(&dir, &m).unwrap();
        assert_eq!(a.features, b.features);
        // No duplicate placed feature files from the second run.
        let placed = std::fs::read_dir(dir.join("data/merna/worldgen/placed_feature"))
            .unwrap()
            .count();
        assert_eq!(placed, 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn skips_empty_biome_keys() {
        let mut m = meta();
        m.biomes.push(crate::meta::BiomeDef {
            key: String::new(),
            id: 9,
            name: "Blank".into(),
            style: None,
        });
        let dir = std::env::temp_dir().join(format!("merna-datapack-empty-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let report = write_datapack(&dir, &m).unwrap();
        assert_eq!(report.biomes, 2);
        assert!(report.skipped.iter().any(|s| s.contains("no usable key")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn datapack_paths_match_written_files() {
        let dir = std::env::temp_dir().join(format!("merna-datapack-paths-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let m = meta();
        write_datapack(&dir, &m).unwrap();
        for p in datapack_paths(&dir, &m) {
            assert!(p.is_file(), "listed but missing: {}", p.display());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn writes_resource_pack_and_fidelity_from_scene_dir() {
        use crate::png::write_gray_png;
        let root = std::env::temp_dir().join(format!("merna-datapack-fid-{}", std::process::id()));
        let scene = root.join("scene");
        let out = root.join("pack");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(scene.join("textures")).unwrap();
        let n = 16 * 16;
        // hoff 64: height PNG 128 -> world Y 64; water PNG 134 -> water surface Y 70.
        let mut m = meta();
        m.hoff = 64;
        let water = vec![134u8; n];
        let mut materials = vec![0u8; n]; // GRASS with some SAND
        for z in 0..16usize {
            for x in 0..3usize {
                materials[z * 16 + x] = 3;
            }
        }
        let mut biomes = vec![0u8; n];
        for i in 12 * 16..n {
            biomes[i] = 1;
        }
        let height = vec![128u8; n];
        write_gray_png(&scene.join("height.png"), 16, 16, &height).unwrap();
        write_gray_png(&scene.join("water.png"), 16, 16, &water).unwrap();
        write_gray_png(&scene.join("materials.png"), 16, 16, &materials).unwrap();
        write_gray_png(&scene.join("biomes.png"), 16, 16, &biomes).unwrap();
        crate::png::write_rgba_png(
            &scene.join("textures/mossy_rock.png"),
            16,
            16,
            &vec![99u8; n * 4],
        )
        .unwrap();
        let opts = DatapackOptions {
            scene_dir: Some(&scene),
            pixels: None,
            fidelity: None,
        };
        let report = write_datapack_with(&out, &m, &opts).unwrap();
        assert_eq!(report.resource_pack, 1);
        assert_eq!(report.fidelity_dimensions, 2);
        assert!(
            !report
                .skipped
                .iter()
                .any(|s| s.starts_with("resource pack")),
            "skipped: {:?}",
            report.skipped
        );
        // Resource pack (1.18.x format 8) overrides the base block texture.
        let rp: Value = serde_json::from_str(
            &std::fs::read_to_string(out.join("resourcepack/pack.mcmeta")).unwrap(),
        )
        .unwrap();
        assert_eq!(rp["pack"]["pack_format"], 8);
        assert!(out
            .join("resourcepack/assets/minecraft/textures/block/moss_block.png")
            .is_file());
        // Dimension points at the custom noise settings with painted sea level and surface rule.
        let dim: Value = serde_json::from_str(
            &std::fs::read_to_string(out.join("data/merna/dimension/mypack_meadow.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(dim["generator"]["settings"], "merna:mypack_meadow");
        let settings: Value = serde_json::from_str(
            &std::fs::read_to_string(
                out.join("data/merna/worldgen/noise_settings/mypack_meadow.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(settings["sea_level"], 70);
        let rule = serde_json::to_string(&settings["surface_rule"]).unwrap();
        assert!(rule.contains("minecraft:grass_block"));
        assert!(rule.contains("minecraft:dirt"));
        assert!(rule.contains("minecraft:noise_threshold"));
        assert!(settings["noise_router"]["final_density"].is_object());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn accepts_in_memory_fidelity_and_texture_pixels() {
        let root = std::env::temp_dir().join(format!("merna-datapack-mem-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let m = meta();
        let mut fid = Fidelity {
            sea_level: 55,
            biomes: HashMap::new(),
        };
        fid.biomes.insert(
            "mypack:meadow".to_string(),
            crate::fidelity::BiomeFidelity {
                materials: vec![("minecraft:grass_block".into(), 1.0)],
                subsurface: "minecraft:dirt".into(),
            },
        );
        let mut pixels = HashMap::new();
        pixels.insert("mossy_rock".to_string(), vec![128u8; 16 * 16 * 4]);
        let opts = DatapackOptions {
            scene_dir: None,
            pixels: Some(&pixels),
            fidelity: Some(&fid),
        };
        let report = write_datapack_with(&root, &m, &opts).unwrap();
        assert_eq!(report.resource_pack, 1);
        assert_eq!(report.fidelity_dimensions, 1);
        assert!(root
            .join("resourcepack/assets/minecraft/textures/block/moss_block.png")
            .is_file());
        let settings: Value = serde_json::from_str(
            &std::fs::read_to_string(
                root.join("data/merna/worldgen/noise_settings/mypack_meadow.json"),
            )
            .unwrap(),
        )
        .unwrap();
        assert_eq!(settings["sea_level"], 55);
        // The other biome had no fidelity entry and keeps vanilla overworld settings.
        let plains: Value = serde_json::from_str(
            &std::fs::read_to_string(root.join("data/merna/dimension/minecraft_plains.json"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(plains["generator"]["settings"], "minecraft:overworld");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn all_vanilla_biomes_are_written_one_to_one() {
        let dir =
            std::env::temp_dir().join(format!("merna-datapack-vanilla-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut m = meta();
        m.features = Vec::new();
        m.textures = Vec::new();
        m.biomes = crate::vanilla::vanilla_biomes()
            .iter()
            .map(|v| crate::meta::BiomeDef {
                key: v.key.to_string(),
                id: v.id,
                name: v.name.to_string(),
                style: Some(v.style()),
            })
            .collect();
        let report = write_datapack(&dir, &m).expect("vanilla datapack writes");
        assert_eq!(report.biomes, 61);
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
        for v in crate::vanilla::vanilla_biomes() {
            let out: Value = serde_json::from_str(
                &std::fs::read_to_string(
                    dir.join("data/minecraft/worldgen/biome")
                        .join(format!("{}.json", v.key)),
                )
                .unwrap(),
            )
            .unwrap();
            let raw: Value = serde_json::from_str(v.json).unwrap();
            assert_eq!(
                out, raw,
                "{} must match the vanilla 1.18.2 biome JSON",
                v.key
            );
        }
        // Generated dimensions point at the vanilla overworld generator settings.
        let dim: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("data/merna/dimension/minecraft_plains.json"))
                .unwrap(),
        )
        .unwrap();
        assert_eq!(dim["generator"]["settings"], "minecraft:overworld");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn edited_vanilla_colours_override_only_effects() {
        let dir = std::env::temp_dir().join(format!("merna-datapack-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut m = meta();
        let mut style = crate::meta::BiomeStyle::for_key("plains");
        style.grass = [1, 2, 3];
        style.features =
            serde_json::from_str(r#"[{"feature":"grass"},{"feature":"oak"}]"#).unwrap();
        m.biomes = vec![crate::meta::BiomeDef {
            key: "plains".into(),
            id: 1,
            name: "Plains".into(),
            style: Some(style),
        }];
        let report = write_datapack(&dir, &m).expect("edited vanilla datapack writes");
        assert_eq!(report.features, 2, "grass and oak are appended");
        let out: Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("data/minecraft/worldgen/biome/plains.json"))
                .unwrap(),
        )
        .unwrap();
        let raw: Value =
            serde_json::from_str(crate::vanilla::vanilla_biome("plains").unwrap().json).unwrap();
        // The edit lands in effects; the rest of the vanilla biome stays untouched.
        assert_eq!(out["effects"]["grass_color"], 0x01_02_03);
        assert_eq!(out["effects"]["sky_color"], raw["effects"]["sky_color"]);
        assert_eq!(out["effects"]["water_color"], raw["effects"]["water_color"]);
        assert_eq!(out["effects"]["mood_sound"], raw["effects"]["mood_sound"]);
        assert_eq!(out["temperature"], raw["temperature"]);
        assert_eq!(out["downfall"], raw["downfall"]);
        assert_eq!(out["category"], raw["category"]);
        assert_eq!(out["spawners"], raw["spawners"]);
        assert_eq!(out["carvers"], raw["carvers"]);
        let steps = out["features"].as_array().unwrap();
        assert_eq!(steps.len(), 11);
        for i in 0..9 {
            assert_eq!(steps[i], raw["features"][i], "step {i} unchanged");
        }
        let veg: Vec<&str> = steps[9]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(veg.contains(&"minecraft:trees_plains"));
        assert!(veg.iter().any(|f| f.starts_with("merna:")));
        assert_eq!(steps[10], raw["features"][10]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
