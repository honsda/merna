//! Data-driven world decoration ("features"): scattered patches (grass, flowers), schematic
//! models (boulders, ruins, custom trees) and built-in trees, driven by a scene-level catalog and
//! a per-biome list of uses.
//!
//! Everything here is deterministic: a feature's candidate cells depend only on the scene seed,
//! the feature salt and the cell coordinates, so neighbouring chunks agree on every placement and
//! re-exporting the same scene always produces the same world.

use serde::{Deserialize, Serialize};

/// What a feature stamps into the world.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FeatureKind {
    /// A schematic model from `meta.schematics` (boulder, ruin, custom tree, ...).
    Model,
    /// A weighted list of single blocks placed on the surface (grass, flowers, snow, ...).
    #[default]
    Patch,
    /// A built-in tree (`oak`, `birch`, `spruce` or `mixed`).
    Tree,
}

/// How water affects a placement.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WaterRule {
    /// Dry ground only (no water above the terrain top).
    #[default]
    Dry,
    /// Any column, including shallow water.
    Any,
    /// Only columns covered by water.
    Submerged,
}

fn one_u16() -> u16 {
    1
}

/// One weighted choice: a block state string (patch) or a schematic key (model).
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq)]
#[serde(default)]
pub struct FeatureBlock {
    pub name: String,
    #[serde(default = "one_u16")]
    pub weight: u16,
}

/// A reusable feature definition: what to stamp and how it is scattered. Biomes reference it by
/// `id` through [`FeatureUse`] and may override its density, spacing, weight and vertical offset.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct FeatureDef {
    /// Stable id referenced by per-biome feature lists.
    pub id: String,
    /// Display label (falls back to `id`).
    pub label: String,
    /// What kind of thing the feature stamps.
    pub kind: FeatureKind,
    /// `model` kind: weighted schematic variants (schematic key or label).
    pub models: Vec<FeatureBlock>,
    /// `patch` kind: weighted block states placed on the surface.
    pub blocks: Vec<FeatureBlock>,
    /// `tree` kind: `oak`, `birch`, `spruce` or `mixed`.
    pub tree: String,
    /// `tree` kind: trunk height override (0 = automatic / scene style).
    pub trunk: u8,
    /// `tree` kind: canopy radius override (0 = automatic / scene style).
    pub canopy: u8,
    /// Percent chance that an eligible candidate is placed.
    pub density: u8,
    /// Spacing grid in blocks (1 = every column is a candidate).
    pub spacing: u8,
    /// Vertical offset in blocks; negative sinks models into the ground.
    pub offset: i32,
    /// Priority weight when features compete for the same spot (higher wins).
    pub weight: u16,
    /// `model` kind: randomly rotate in 90-degree steps.
    pub rotate: bool,
    /// `model` kind: randomly mirror.
    pub mirror: bool,
    /// Allowed surface materials by name or profile (`GRASS`, `grass`, `stone`, ...);
    /// empty or `any` = every surface.
    pub surfaces: Vec<String>,
    /// Maximum height difference to the four neighbours (0 = no limit).
    pub max_slope: u8,
    /// Optional world-Y range for the root column (terrain top).
    pub y_min: Option<i32>,
    pub y_max: Option<i32>,
    /// Water rule for the root column.
    pub water: WaterRule,
    /// Noise gate (0 = off): cluster cell size in blocks.
    pub cluster_scale: u8,
    /// Cluster threshold percent (only used when `cluster_scale > 0`).
    pub cluster_threshold: u8,
    /// Extra hash salt so two features with the same settings still decorrelate.
    pub salt: u32,
}

impl Default for FeatureDef {
    fn default() -> Self {
        FeatureDef {
            id: String::new(),
            label: String::new(),
            kind: FeatureKind::Patch,
            models: Vec::new(),
            blocks: Vec::new(),
            tree: "oak".into(),
            trunk: 0,
            canopy: 0,
            density: 10,
            spacing: 1,
            offset: 0,
            weight: 100,
            rotate: false,
            mirror: false,
            surfaces: Vec::new(),
            max_slope: 0,
            y_min: None,
            y_max: None,
            water: WaterRule::Dry,
            cluster_scale: 0,
            cluster_threshold: 0,
            salt: 0,
        }
    }
}

impl FeatureDef {
    /// Display label, falling back to the id.
    pub fn label(&self) -> String {
        if self.label.trim().is_empty() {
            self.id.clone()
        } else {
            self.label.clone()
        }
    }

    pub fn density_for(&self, u: &FeatureUse) -> u8 {
        u.density.unwrap_or(self.density).min(100)
    }

    pub fn spacing_for(&self, u: &FeatureUse) -> u8 {
        u.spacing.unwrap_or(self.spacing).max(1)
    }

    pub fn weight_for(&self, u: &FeatureUse) -> u16 {
        u.weight.unwrap_or(self.weight)
    }

    pub fn offset_for(&self, u: &FeatureUse) -> i32 {
        u.offset.unwrap_or(self.offset)
    }
}

/// One biome's use of a catalog feature, with optional per-biome overrides.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct FeatureUse {
    /// `FeatureDef::id` (or label) to place in this biome.
    pub feature: String,
    /// Override the catalog density (percent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub density: Option<u8>,
    /// Override the spacing grid (blocks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spacing: Option<u8>,
    /// Override the priority weight.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weight: Option<u16>,
    /// Override the vertical offset (blocks, negative sinks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub offset: Option<i32>,
}

// ---------------------------------------------------------------------------
// Deterministic helpers
// ---------------------------------------------------------------------------

/// SplitMix64 finalizer: a fast, well-distributed 64-bit mix.
pub fn mix64(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9E37_79B9_7F4A_7C15);
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

/// Stable hash of a candidate coordinate for one feature salt.
pub fn cell_hash(seed: u64, salt: u32, x: i32, z: i32) -> u64 {
    let mut h = seed
        ^ (salt as u64).wrapping_mul(0xD6E8_FEB8_6659_FD93)
        ^ (x as u32 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (z as u32 as u64).rotate_left(32);
    h ^= (x as u32 as u64).rotate_left(17);
    h ^= (z as u32 as u64).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    mix64(h)
}

/// Derive an independent decision value from a candidate hash.
pub fn hash_bits(h: u64, k: u32) -> u64 {
    mix64(h ^ (k as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15))
}

/// Call `f(x, z, hash)` for every candidate position of a `spacing`-block grid inside the
/// inclusive rectangle `(x0..=x1, z0..=z1)`.
///
/// `spacing = 1` makes every column a candidate. Larger spacings use one jittered candidate per
/// grid cell (the same scheme as the painted-tree brush), so roots do not line up in rows.
#[allow(clippy::too_many_arguments)]
pub fn each_candidate(
    seed: u64,
    salt: u32,
    spacing: u8,
    x0: i32,
    z0: i32,
    x1: i32,
    z1: i32,
    mut f: impl FnMut(i32, i32, u64),
) {
    each_candidate_while(seed, salt, spacing, x0, z0, x1, z1, |x, z, h| {
        f(x, z, h);
        true
    });
}

/// [`each_candidate`] with early exit: `f` returns `false` to stop iterating.
///
/// The stop is checked between candidates, so a caller that tracks a work budget can return
/// `false` once the budget is spent even on very large maps.
#[allow(clippy::too_many_arguments)]
pub fn each_candidate_while(
    seed: u64,
    salt: u32,
    spacing: u8,
    x0: i32,
    z0: i32,
    x1: i32,
    z1: i32,
    mut f: impl FnMut(i32, i32, u64) -> bool,
) {
    let step = spacing.max(1) as i32;
    if step == 1 {
        for z in z0..=z1 {
            for x in x0..=x1 {
                if !f(x, z, cell_hash(seed, salt, x, z)) {
                    return;
                }
            }
        }
        return;
    }
    let jitter = (step / 3).max(1);
    let span = (2 * jitter + 1) as u64;
    let gx0 = (x0 - step).div_euclid(step);
    let gx1 = (x1 + step).div_euclid(step);
    let gz0 = (z0 - step).div_euclid(step);
    let gz1 = (z1 + step).div_euclid(step);
    for gz in gz0..=gz1 {
        for gx in gx0..=gx1 {
            let h = cell_hash(seed, salt, gx, gz);
            let x = gx * step + step / 2 + (h % span) as i32 - jitter;
            let z = gz * step + step / 2 + ((h >> 9) % span) as i32 - jitter;
            if x < x0 || x > x1 || z < z0 || z > z1 {
                continue;
            }
            if !f(x, z, h) {
                return;
            }
        }
    }
}

/// True when a candidate hash passes a percent density (`0..=100`).
pub fn accepted(h: u64, density: u8) -> bool {
    if density >= 100 {
        return true;
    }
    if density == 0 {
        return false;
    }
    let v = ((h >> 16) & 0xff) as u32;
    v * 100 < density as u32 * 256
}

/// Smooth 2D value noise in `0..=1`, used for `cluster_scale` gates.
pub fn value_noise(x: i32, z: i32, scale: i32, seed: u64) -> f32 {
    let s = scale.max(1) as f32;
    let fx = x as f32 / s;
    let fz = z as f32 / s;
    let x0 = fx.floor() as i32;
    let z0 = fz.floor() as i32;
    let tx = fx - x0 as f32;
    let tz = fz - z0 as f32;
    let sx = tx * tx * (3.0 - 2.0 * tx);
    let sz = tz * tz * (3.0 - 2.0 * tz);
    let corner = |cx: i32, cz: i32| -> f32 {
        let h = mix64(
            seed ^ (cx as u32 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
                ^ (cz as u32 as u64).rotate_left(32),
        );
        ((h >> 40) & 0xffff) as f32 / 65535.0
    };
    let a = corner(x0, z0);
    let b = corner(x0 + 1, z0);
    let c = corner(x0, z0 + 1);
    let d = corner(x0 + 1, z0 + 1);
    let ab = a + (b - a) * sx;
    let cd = c + (d - c) * sx;
    ab + (cd - ab) * sz
}

/// Pick a weighted item from `items` using hash `h`; `None` for an empty or all-zero list.
pub fn pick_weighted<T>(items: &[T], weight: impl Fn(&T) -> u32, h: u64) -> Option<&T> {
    let total: u32 = items.iter().map(&weight).sum();
    if total == 0 {
        return None;
    }
    let mut roll = (h % total as u64) as u32;
    for it in items {
        let w = weight(it);
        if roll < w {
            return Some(it);
        }
        roll -= w;
    }
    None
}

/// Does a terrain material satisfy a feature's `surfaces` filter? Empty or `any` accepts every
/// surface; otherwise the material name or profile hint (plus a few friendly aliases) is matched.
pub fn surface_matches(
    surfaces: &[String],
    mat_name: &str,
    profile: &str,
    bare: bool,
    mesa: bool,
) -> bool {
    if surfaces.is_empty()
        || surfaces
            .iter()
            .any(|s| s.trim().eq_ignore_ascii_case("any"))
    {
        return true;
    }
    let name = mat_name.to_ascii_lowercase();
    let profile = profile.to_ascii_lowercase();
    surfaces.iter().any(|raw| {
        let s = raw.trim().to_ascii_lowercase();
        if s.is_empty() {
            return false;
        }
        match s.as_str() {
            "any" => true,
            "stone" | "rock" => {
                bare || profile == "bare" || profile == "stone" || name.contains("stone")
            }
            "grass" | "soil" => {
                profile == "grass" || profile == "podzol" || name == "grass" || name == "podzol"
            }
            "sand" => profile == "sand" || name.contains("sand"),
            "snow" => profile == "snow" || name.contains("snow"),
            "gravel" => profile == "gravel" || name.contains("gravel"),
            "mud" => profile == "mud" || name.contains("mud"),
            "mesa" | "badlands" => mesa || profile == "mesa" || name.contains("mesa"),
            _ => name == s || profile == s,
        }
    })
}

/// Scatter salt derived from the feature id, so two features with the default `salt = 0` still
/// decorrelate instead of sharing candidate columns.
pub fn feature_salt(def: &FeatureDef) -> u32 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in def.id.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let base = (mix64(h) >> 32) as u32 | 1;
    if def.salt == 0 {
        base
    } else {
        base ^ def.salt
    }
}

/// Built-in catalog presets used by the biome window's "Add from densities" action. Block ids
/// target the chunk format's base version (1.18.2); newer games upgrade them on load.
pub fn builtin_features() -> Vec<FeatureDef> {
    vec![
        FeatureDef {
            id: "grass".into(),
            label: "Grass".into(),
            kind: FeatureKind::Patch,
            blocks: vec![
                FeatureBlock {
                    name: "minecraft:grass".into(),
                    weight: 80,
                },
                FeatureBlock {
                    name: "minecraft:fern".into(),
                    weight: 20,
                },
            ],
            density: 22,
            spacing: 1,
            surfaces: vec!["grass".into(), "podzol".into()],
            ..Default::default()
        },
        FeatureDef {
            id: "flowers".into(),
            label: "Wildflowers".into(),
            kind: FeatureKind::Patch,
            blocks: vec![
                FeatureBlock {
                    name: "minecraft:dandelion".into(),
                    weight: 30,
                },
                FeatureBlock {
                    name: "minecraft:poppy".into(),
                    weight: 25,
                },
                FeatureBlock {
                    name: "minecraft:cornflower".into(),
                    weight: 15,
                },
                FeatureBlock {
                    name: "minecraft:oxeye_daisy".into(),
                    weight: 15,
                },
                FeatureBlock {
                    name: "minecraft:azure_bluet".into(),
                    weight: 15,
                },
            ],
            density: 8,
            spacing: 1,
            surfaces: vec!["grass".into(), "podzol".into()],
            ..Default::default()
        },
        FeatureDef {
            id: "small_trees".into(),
            label: "Small trees".into(),
            kind: FeatureKind::Tree,
            tree: "oak".into(),
            trunk: 3,
            canopy: 1,
            density: 4,
            spacing: 5,
            max_slope: 3,
            surfaces: vec!["grass".into(), "podzol".into()],
            ..Default::default()
        },
        FeatureDef {
            id: "trees".into(),
            label: "Trees".into(),
            kind: FeatureKind::Tree,
            tree: "mixed".into(),
            density: 14,
            spacing: 5,
            max_slope: 3,
            surfaces: vec!["grass".into(), "podzol".into()],
            ..Default::default()
        },
    ]
}

/// Make sure `catalog` contains the built-in preset `id`, returning its index.
pub fn ensure_builtin(catalog: &mut Vec<FeatureDef>, id: &str) -> usize {
    if let Some(i) = catalog.iter().position(|f| f.id == id) {
        return i;
    }
    let preset = builtin_features()
        .into_iter()
        .find(|f| f.id == id)
        .unwrap_or_else(|| FeatureDef {
            id: id.to_string(),
            label: id.to_string(),
            ..Default::default()
        });
    catalog.push(preset);
    catalog.len() - 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn density_one_and_hundred_are_consistent() {
        for x in 0..64 {
            let h = cell_hash(1, 2, x, -3);
            assert!(!accepted(h, 0));
            assert!(accepted(h, 100));
        }
    }

    #[test]
    fn spacing_grid_places_one_candidate_per_cell() {
        let mut seen = std::collections::HashSet::new();
        each_candidate(7, 3, 8, 0, 0, 31, 31, |x, z, _| {
            assert!(seen.insert((x / 8, z / 8)), "two candidates in one cell");
            assert!((0..=31).contains(&x) && (0..=31).contains(&z));
        });
        assert!(!seen.is_empty());
        assert!(seen.len() <= 16);
    }

    #[test]
    fn surface_filter_matches_names_profiles_and_aliases() {
        assert!(surface_matches(&[], "GRASS", "grass", false, false));
        assert!(surface_matches(
            &["any".into()],
            "STONE",
            "bare",
            true,
            false
        ));
        assert!(surface_matches(
            &["grass".into()],
            "GRASS",
            "grass",
            false,
            false
        ));
        assert!(surface_matches(
            &["stone".into()],
            "STONE",
            "bare",
            true,
            false
        ));
        assert!(!surface_matches(
            &["sand".into()],
            "GRASS",
            "grass",
            false,
            false
        ));
    }

    #[test]
    fn value_noise_is_deterministic_and_bounded() {
        for x in -20..20 {
            for z in -20..20 {
                let a = value_noise(x, z, 32, 99);
                let b = value_noise(x, z, 32, 99);
                assert_eq!(a, b);
                assert!((0.0..=1.0).contains(&a));
            }
        }
    }
}
