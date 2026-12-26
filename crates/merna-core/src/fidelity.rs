//! Painted-scene summary used to make generated datapack dimensions resemble the map.
//!
//! A merna scene is painted column by column, while a vanilla noise dimension is generated from
//! noise settings and surface rules. We cannot reproduce the exact painted heightmap with a
//! datapack, but we can approximate three things from the painted rasters:
//!
//! * the water/sea level (most common painted water surface);
//! * the dominant surface materials of each biome (and their painted shares);
//! * the ground blend: secondary materials are placed by `noise_threshold` surface-rule
//!   conditions, using the painted shares as thresholds.
//!
//! The summary is computed either from a scene folder (`height.png`, `water.png`,
//! `materials.png`, `biomes.png`) or directly from the editor's in-memory rasters, so both the
//! CLI/script and the GUI can feed the datapack emitter.

use crate::meta::SceneMeta;
use crate::palette::{BlockDef, Palette};
use crate::png::RowReader;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::Path;

/// One column sampled from the painted map (world coordinates, not PNG offsets).
#[derive(Debug, Clone, Copy)]
pub struct ColumnSample {
    /// Index into the material table (`materials.png`).
    pub mat: u8,
    /// Index into `meta.biomes` (`biomes.png`).
    pub biome: u8,
    /// Surface world Y.
    pub height: i32,
    /// Water surface world Y, or `None` when the column is dry.
    pub water: Option<i32>,
}

/// Surface composition of one biome.
#[derive(Debug, Clone, Default)]
pub struct BiomeFidelity {
    /// Top surface block states (e.g. `minecraft:grass_block`) with their sampled shares,
    /// dominant first. At most four entries.
    pub materials: Vec<(String, f32)>,
    /// Filler block placed below the top layer and on submerged ground.
    pub subsurface: String,
}

/// Painted-scene summary for the whole map.
#[derive(Debug, Clone, Default)]
pub struct Fidelity {
    /// Estimated sea/water level in world Y.
    pub sea_level: i32,
    /// Per biome key (`meta.biomes[i].key`) surface summary.
    pub biomes: HashMap<String, BiomeFidelity>,
}

impl Fidelity {
    /// True when at least one biome was sampled.
    pub fn has_data(&self) -> bool {
        !self.biomes.is_empty()
    }

    /// Summary for one biome key, if sampled.
    pub fn biome(&self, key: &str) -> Option<&BiomeFidelity> {
        self.biomes.get(key)
    }
}

/// Block state text (`minecraft:name[prop=value,...]`) for a resolved palette block.
fn block_state_text(def: &BlockDef) -> String {
    if def.props.is_empty() {
        def.name.clone()
    } else {
        let props: Vec<String> = def.props.iter().map(|(k, v)| format!("{k}={v}")).collect();
        format!("{}[{}]", def.name, props.join(","))
    }
}

/// Sample a painted map through `column` and summarize it. `column(x, z)` is called on a sparse
/// grid (at most about 64 x 64 samples) in row-major order.
pub fn sample_fidelity<F>(
    meta: &SceneMeta,
    palette: &Palette,
    width: u32,
    height: u32,
    mut column: F,
) -> Fidelity
where
    F: FnMut(u32, u32) -> ColumnSample,
{
    let mut out = Fidelity {
        sea_level: 63,
        biomes: HashMap::new(),
    };
    if width == 0 || height == 0 || meta.biomes.is_empty() {
        return out;
    }
    let step = (width.max(height).div_ceil(64)).max(1);
    let mut water_hist: HashMap<i32, usize> = HashMap::new();
    // per biome sample index -> material state -> count
    let mut counts: Vec<HashMap<String, usize>> = vec![HashMap::new(); meta.biomes.len()];
    let mut totals = vec![0usize; meta.biomes.len()];

    let mut z = 0;
    while z < height {
        let mut x = 0;
        while x < width {
            let s = column(x, z);
            if let Some(w) = s.water {
                *water_hist.entry(w).or_insert(0) += 1;
            }
            let bi = s.biome as usize;
            if bi < meta.biomes.len() {
                if let Some(m) = palette.material(s.mat) {
                    let top = block_state_text(palette.block(m.top));
                    *counts[bi].entry(top).or_insert(0) += 1;
                    totals[bi] += 1;
                }
            }
            x += step;
        }
        z += step;
    }

    if let Some((level, _)) = water_hist.into_iter().max_by_key(|&(lvl, n)| (n, lvl)) {
        out.sea_level = level.clamp(-60, 300);
    }

    for (bi, biome) in meta.biomes.iter().enumerate() {
        let total = totals[bi];
        if total == 0 {
            continue;
        }
        let mut mats: Vec<(String, usize)> =
            counts[bi].iter().map(|(k, &v)| (k.clone(), v)).collect();
        mats.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let dominant = mats.first().map(|m| m.0.clone()).unwrap_or_default();
        // The filler block of the dominant material (its sub block from the palette).
        let mut sub_counts: HashMap<String, usize> = HashMap::new();
        for m in palette.materials.iter() {
            let top = block_state_text(palette.block(m.top));
            if top == dominant {
                let sub = block_state_text(palette.block(m.sub));
                *sub_counts.entry(sub).or_insert(0) += 1;
            }
        }
        let subsurface = sub_counts
            .into_iter()
            .max_by_key(|(_, n)| *n)
            .map(|(s, _)| s)
            .unwrap_or_else(|| dominant.clone());
        let materials: Vec<(String, f32)> = mats
            .into_iter()
            .take(4)
            .map(|(name, n)| (name, n as f32 / total as f32))
            .collect();
        out.biomes.insert(
            biome.key.clone(),
            BiomeFidelity {
                materials,
                subsurface,
            },
        );
    }
    out
}

/// Sample a scene folder's PNG rasters into a [`Fidelity`] summary.
pub fn fidelity_from_scene(
    dir: &Path,
    meta: &SceneMeta,
    palette: &Palette,
) -> Result<Fidelity, String> {
    let (w, h) = (meta.width, meta.height);
    if w == 0 || h == 0 {
        return Ok(Fidelity::default());
    }
    let mut height = RowReader::open(&dir.join("height.png"))?;
    let mut water = RowReader::open(&dir.join("water.png"))?;
    let mut materials = RowReader::open(&dir.join("materials.png"))?;
    let mut biomes = RowReader::open(&dir.join("biomes.png"))?;
    for (name, rw) in [
        ("height.png", &height),
        ("water.png", &water),
        ("materials.png", &materials),
        ("biomes.png", &biomes),
    ] {
        if rw.width() != w || rw.height() != h {
            return Err(format!(
                "fidelity: {name} is {}x{} but meta says {w}x{h}",
                rw.width(),
                rw.height()
            ));
        }
    }
    let mut bh = vec![0u8; w as usize];
    let mut bw = vec![0u8; w as usize];
    let mut bm = vec![0u8; w as usize];
    let mut bb = vec![0u8; w as usize];
    let mut row = 0u32;
    let hoff = meta.hoff;
    let fid = sample_fidelity(meta, palette, w, h, |x, z| {
        while row < z {
            row += 1;
            let _ = height.read_row_into(&mut bh);
            let _ = water.read_row_into(&mut bw);
            let _ = materials.read_row_into(&mut bm);
            let _ = biomes.read_row_into(&mut bb);
        }
        let xi = x as usize;
        let wv = bw[xi];
        ColumnSample {
            mat: bm[xi],
            biome: bb[xi],
            height: bh[xi] as i32 - hoff,
            water: if wv > 0 && (wv as i32 - hoff) > (bh[xi] as i32 - hoff) {
                Some(wv as i32 - hoff)
            } else {
                None
            },
        }
    });
    Ok(fid)
}

/// JSON block state (`{"Name": ..., "Properties": ...}`) from a vanilla block state string.
pub fn block_state_json(raw: &str) -> Value {
    match crate::palette::parse_block(raw) {
        Ok(def) => {
            let mut state = serde_json::Map::new();
            state.insert("Name".into(), Value::String(def.name));
            if !def.props.is_empty() {
                let mut props = serde_json::Map::new();
                for (k, v) in def.props {
                    props.insert(k, Value::String(v));
                }
                state.insert("Properties".into(), Value::Object(props));
            }
            Value::Object(state)
        }
        Err(_) => json!({ "Name": "minecraft:stone" }),
    }
}

fn block_rule(raw: &str) -> Value {
    json!({
        "type": "minecraft:block",
        "result_state": block_state_json(raw),
    })
}

fn water_cond() -> Value {
    json!({
        "type": "minecraft:water",
        "offset": 0,
        "surface_depth_multiplier": 0,
        "add_stone_depth": false,
    })
}

fn stone_depth(offset: i32, add_surface_depth: bool) -> Value {
    json!({
        "type": "minecraft:stone_depth",
        "offset": offset,
        "add_surface_depth": add_surface_depth,
        "secondary_depth_range": 0,
        "surface_type": "floor",
    })
}

/// Noise threshold for a secondary material covering roughly `share` of the biome floor.
fn blend_threshold(share: f32) -> f64 {
    // The `minecraft:surface` noise is roughly centred on zero; this linear guess is tuned so a
    // 30% share blends fairly often and a 5% share is rare.
    let t = (0.5 - share.clamp(0.0, 1.0)) as f64;
    (t * 1.05).clamp(-0.54, 0.54)
}

/// 1.18.2 surface rule that places the painted top materials (blended by noise) and the filler
/// block, keeping the vanilla bedrock floor and stone fallback.
pub fn surface_rule(fid: &BiomeFidelity) -> Value {
    let mats = &fid.materials;
    let dominant = mats
        .first()
        .map(|m| m.0.clone())
        .unwrap_or_else(|| "minecraft:grass_block".to_string());
    let subsurface = if fid.subsurface.trim().is_empty() {
        "minecraft:dirt".to_string()
    } else {
        fid.subsurface.clone()
    };

    let mut top: Vec<Value> = Vec::new();
    for (name, share) in mats.iter().skip(1) {
        top.push(json!({
            "type": "minecraft:condition",
            "if_true": {
                "type": "minecraft:noise_threshold",
                "noise": "minecraft:surface",
                "min_threshold": blend_threshold(*share),
                "max_threshold": 1.7976931348623157e+308,
            },
            "then_run": block_rule(name),
        }));
    }
    // Dry ground gets the dominant painted material; submerged ground falls back to the filler.
    top.push(json!({
        "type": "minecraft:condition",
        "if_true": water_cond(),
        "then_run": block_rule(&dominant),
    }));
    top.push(block_rule(&subsurface));

    json!({
        "type": "minecraft:sequence",
        "sequence": [
            {
                "type": "minecraft:condition",
                "if_true": {
                    "type": "minecraft:vertical_gradient",
                    "random_name": "minecraft:bedrock_floor",
                    "true_at_and_below": { "above_bottom": 0 },
                    "false_at_and_above": { "above_bottom": 5 },
                },
                "then_run": block_rule("minecraft:bedrock"),
            },
            {
                "type": "minecraft:condition",
                "if_true": { "type": "minecraft:above_preliminary_surface" },
                "then_run": {
                    "type": "minecraft:sequence",
                    "sequence": [
                        {
                            "type": "minecraft:condition",
                            "if_true": stone_depth(0, false),
                            "then_run": {
                                "type": "minecraft:sequence",
                                "sequence": top,
                            },
                        },
                        {
                            "type": "minecraft:condition",
                            "if_true": stone_depth(0, true),
                            "then_run": block_rule(&subsurface),
                        },
                    ],
                },
            },
            block_rule("minecraft:stone"),
        ],
    })
}

/// Base 1.18.2 overworld noise settings (verified against `misode/mcmeta` `1.18.2-data`) with the
/// router and terrain noise kept from vanilla.
const OVERWORLD_NOISE: &str = include_str!("data/overworld_118.json");

/// Build a 1.18.2 `noise_settings` JSON document: vanilla overworld terrain noise and router,
/// with the painted sea level and surface rule in place.
pub fn noise_settings(sea_level: i32, rule: Value) -> Result<Value, String> {
    let mut value: Value = serde_json::from_str(OVERWORLD_NOISE)
        .map_err(|e| format!("fidelity: bad built-in overworld noise settings: {e}"))?;
    if let Some(obj) = value.as_object_mut() {
        obj.insert("sea_level".into(), json!(sea_level.clamp(-60, 300)));
        obj.insert("surface_rule".into(), rule);
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::png::write_gray_png;

    fn meta() -> SceneMeta {
        SceneMeta::parse(
            r#"{"id":"fid","width":16,"height":16,"hoff":64,
                "biomes":[
                  {"key":"meadow","id":1,"name":"Meadow"},
                  {"key":"mypack:shore","id":2,"name":"Shore"}
                ]}"#,
        )
        .unwrap()
    }

    #[test]
    fn samples_water_level_and_material_shares() {
        let dir = std::env::temp_dir().join(format!("merna-fidelity-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let n = 16 * 16;
        // Height 64 everywhere (PNG value 128 with hoff 64); water surface at Y 70 on a third.
        let height = vec![128u8; n];
        let mut water = vec![0u8; n];
        for z in 0..16usize {
            for x in 0..16usize {
                let i = z * 16 + x;
                if z >= 5 && z < 11 {
                    water[i] = 70 + 64; // world Y 70
                }
            }
        }
        // GRASS (0) in the first biome with some SAND (3); second biome all SAND.
        let mut materials = vec![0u8; n];
        let mut biomes = vec![0u8; n];
        for z in 0..16usize {
            for x in 0..16usize {
                let i = z * 16 + x;
                if z >= 8 {
                    biomes[i] = 1;
                    materials[i] = 3;
                } else if x < 3 {
                    materials[i] = 3;
                }
            }
        }
        write_gray_png(&dir.join("height.png"), 16, 16, &height).unwrap();
        write_gray_png(&dir.join("water.png"), 16, 16, &water).unwrap();
        write_gray_png(&dir.join("materials.png"), 16, 16, &materials).unwrap();
        write_gray_png(&dir.join("biomes.png"), 16, 16, &biomes).unwrap();
        let m = meta();
        let pal = Palette::from_meta(&m).unwrap();
        let fid = fidelity_from_scene(&dir, &m, &pal).unwrap();
        assert_eq!(fid.sea_level, 70);
        let grass = fid.biome("meadow").unwrap();
        assert_eq!(grass.materials[0].0, "minecraft:grass_block[snowy=false]");
        assert_eq!(grass.materials.len(), 2);
        assert_eq!(grass.materials[1].0, "minecraft:sand");
        assert!(grass.materials[1].1 > 0.1 && grass.materials[1].1 < 0.6);
        assert_eq!(grass.subsurface, "minecraft:dirt");
        let shore = fid.biome("mypack:shore").unwrap();
        assert_eq!(shore.materials.len(), 1);
        assert_eq!(shore.materials[0].0, "minecraft:sand");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn surface_rule_uses_valid_1_18_2_condition_types() {
        let fid = BiomeFidelity {
            materials: vec![
                ("minecraft:grass_block".into(), 0.7),
                ("minecraft:podzol".into(), 0.2),
                ("minecraft:sand".into(), 0.1),
            ],
            subsurface: "minecraft:dirt".into(),
        };
        let rule = surface_rule(&fid);
        assert_eq!(rule["type"], "minecraft:sequence");
        let text = serde_json::to_string(&rule).unwrap();
        assert!(text.contains("minecraft:noise_threshold"));
        assert!(text.contains("minecraft:stone_depth"));
        assert!(text.contains("minecraft:above_preliminary_surface"));
        assert!(text.contains("minecraft:water"));
        assert!(text.contains("minecraft:bedrock"));
        let settings = noise_settings(70, rule).unwrap();
        assert_eq!(settings["sea_level"], 70);
        assert_eq!(settings["surface_rule"]["type"], "minecraft:sequence");
        assert!(settings["noise_router"]["final_density"].is_object());
        assert!(settings["noise"]["terrain_shaper"].is_object());
    }

    #[test]
    fn sea_level_defaults_to_63_without_water() {
        let m = meta();
        let pal = Palette::from_meta(&m).unwrap();
        let fid = sample_fidelity(&m, &pal, 16, 16, |_, _| ColumnSample {
            mat: 0,
            biome: 0,
            height: 64,
            water: None,
        });
        assert_eq!(fid.sea_level, 63);
        let b = fid.biome("meadow").unwrap();
        assert_eq!(b.materials[0].0, "minecraft:grass_block[snowy=false]");
        assert_eq!(b.materials[0].1, 1.0);
    }
}
