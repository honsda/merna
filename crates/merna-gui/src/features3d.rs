//! Baked feature voxels for the main 3D viewport.
//!
//! The 3D preview of a painted map shows its terrain, painted trees and stamped structures. This
//! module adds the biome features (patches, trees and schematic models) that a datapack/export would
//! place, using the same deterministic scatter helpers and eligibility rules as the exporter, so
//! the map can be reviewed with its generated decoration before saving.
//!
//! The result is cached by the editor (building it is O(map area) per feature), and the voxel
//! count is capped so a dense catalog cannot stall the viewport.

use crate::world::{self, WorldMap};
use merna_core::feature::{self, FeatureDef, FeatureKind, FeatureUse, WaterRule};
use merna_core::palette::Palette;
use merna_core::tree::{self, TreeKind, TreeStyle};
use std::collections::HashMap;

/// Cap on feature voxels in the main 3D view (shared budget across all biomes).
pub const MAX_FEATURE_VOXELS: usize = 40_000;
/// Cap on visited scatter candidates per feature, so a huge map cannot stall the preview.
const MAX_CANDIDATES: usize = 2_000_000;

/// One block-sized feature cube: world block coordinate -> average colour.
pub type FeatureVoxels = HashMap<(i32, i32, i32), [f32; 3]>;

/// Build the feature voxels for every biome in `world`.
///
/// `seed` should be stable for the scene (the editor derives it from the scene id), and `pack` is
/// currently unused: feature blocks are coloured from their block names and custom textures, the
/// same way painted trees are, so they match the rest of the read-only preview.
pub fn build_feature_voxels(world: &WorldMap, seed: u64) -> FeatureVoxels {
    let mut vox = FeatureVoxels::new();
    let (width, height) = (world.width as i32, world.height as i32);
    if width == 0 || height == 0 || world.features.is_empty() || world.biomes.is_empty() {
        return vox;
    }
    let Ok(palette) = Palette::from_meta(&world.to_scene_meta()) else {
        return vox;
    };
    let width_u = world.width as usize;

    for (bi, biome) in world.biomes.iter().enumerate() {
        let style = &biome.style;
        let mut uses: Vec<(&FeatureUse, &FeatureDef)> = style
            .features
            .iter()
            .filter_map(|u| {
                world
                    .features
                    .iter()
                    .find(|d| d.id == u.feature || d.label() == u.feature)
                    .map(|d| (u, d))
            })
            .collect();
        // Lower priority stamps first; later ones win overlaps, matching the exporter.
        uses.sort_by_key(|(u, d)| d.weight_for(u));

        for (use_, def) in uses {
            if vox.len() >= MAX_FEATURE_VOXELS {
                return vox;
            }
            let density = def.density_for(use_);
            let spacing = def.spacing_for(use_);
            let offset = def.offset_for(use_);
            let salt = feature::feature_salt(def);
            let mut candidates = 0usize;

            feature::each_candidate_while(
                seed,
                salt,
                spacing,
                0,
                0,
                width - 1,
                height - 1,
                |x, z, h| {
                    candidates += 1;
                    if candidates > MAX_CANDIDATES || vox.len() >= MAX_FEATURE_VOXELS {
                        return false;
                    }
                    let i = z as usize * width_u + x as usize;
                    if (world.biome[i] as usize).min(world.biomes.len() - 1) != bi {
                        return true;
                    }
                    if !feature::accepted(feature::hash_bits(h, 1), density) {
                        return true;
                    }
                    if def.cluster_scale > 0 {
                        let gate = feature::value_noise(
                            x,
                            z,
                            def.cluster_scale as i32,
                            seed ^ salt as u64,
                        );
                        if gate * 100.0 < def.cluster_threshold as f32 {
                            return true;
                        }
                    }
                    let Some(mat_def) = palette.material(world.mat[i]) else {
                        return true;
                    };
                    if !feature::surface_matches(
                        &def.surfaces,
                        &mat_def.name,
                        &mat_def.profile,
                        mat_def.bare,
                        mat_def.mesa,
                    ) {
                        return true;
                    }
                    let col_h = world.heights[i].round() as i32;
                    let col_w = world.water[i].round() as i32;
                    let wet = world.water[i] > world.heights[i] + 0.5;
                    if def.max_slope > 0 {
                        let mut slope = 0i32;
                        let mut open = true;
                        for (nx, nz) in [(x - 1, z), (x + 1, z), (x, z - 1), (x, z + 1)] {
                            if nx < 0 || nz < 0 || nx >= width || nz >= height {
                                open = false;
                                break;
                            }
                            let nh =
                                world.heights[nz as usize * width_u + nx as usize].round() as i32;
                            slope = slope.max((nh - col_h).abs());
                        }
                        if !open || slope > def.max_slope as i32 {
                            return true;
                        }
                    }
                    if let Some(y0) = def.y_min {
                        if col_h < y0 {
                            return true;
                        }
                    }
                    if let Some(y1) = def.y_max {
                        if col_h > y1 {
                            return true;
                        }
                    }
                    match def.water {
                        WaterRule::Dry if wet => return true,
                        WaterRule::Submerged if !wet => return true,
                        _ => {}
                    }

                    match def.kind {
                        FeatureKind::Patch => {
                            let Some(b) = feature::pick_weighted(
                                &def.blocks,
                                |b| b.weight as u32,
                                feature::hash_bits(h, 2),
                            ) else {
                                return true;
                            };
                            if b.weight == 0 || b.name.trim().is_empty() {
                                return true;
                            }
                            let color = block_color(world, &b.name, col_h + 1);
                            vox.insert((x, col_h + 1, z), color);
                        }
                        FeatureKind::Tree => {
                            let st = TreeStyle {
                                trunk: if def.trunk > 0 {
                                    def.trunk
                                } else {
                                    world.tree_style.trunk
                                },
                                canopy: if def.canopy > 0 {
                                    def.canopy
                                } else {
                                    world.tree_style.canopy
                                },
                            };
                            let tree = tree::painted(tree_kind(&def.tree), seed, x, z, st);
                            tree.blocks(x, col_h, z, |bx, by, bz, id| {
                                if vox.len() >= MAX_FEATURE_VOXELS {
                                    return;
                                }
                                let name = merna_core::terrain::BLOCKS
                                    .get(id as usize)
                                    .map(|b| b.0)
                                    .unwrap_or("minecraft:oak_leaves");
                                let color = block_color(world, name, by);
                                vox.insert((bx, by, bz), color);
                            });
                        }
                        FeatureKind::Model => {
                            let Some(choice) = feature::pick_weighted(
                                &def.models,
                                |m| m.weight as u32,
                                feature::hash_bits(h, 2),
                            ) else {
                                return true;
                            };
                            let Some(entry) = world.schematics.iter().find(|s| {
                                s.def.key.eq_ignore_ascii_case(&choice.name)
                                    || s.def.label().eq_ignore_ascii_case(&choice.name)
                            }) else {
                                return true;
                            };
                            let base = col_h.max(col_w) + 1 + offset;
                            merna_core::schem::place(&entry.bp, x, base, z, |bx, by, bz, local| {
                                if vox.len() >= MAX_FEATURE_VOXELS {
                                    return;
                                }
                                let name = entry
                                    .bp
                                    .palette
                                    .get(local as usize)
                                    .map(|d| d.name.as_str())
                                    .unwrap_or("");
                                vox.insert((bx, by, bz), block_color(world, name, by));
                            });
                        }
                    }
                    true
                },
            );
        }
    }
    vox
}

/// Approximate colour of a feature block: custom textures first, then the scene's terrain ramp,
/// then the built-in block colour table.
fn block_color(world: &WorldMap, name: &str, y: i32) -> [f32; 3] {
    if let Some(c) = world.custom_color(name) {
        return c;
    }
    let bare = name
        .trim()
        .trim_start_matches("minecraft:")
        .to_ascii_uppercase();
    if let Some(i) = world
        .terrain
        .iter()
        .position(|t| t.eq_ignore_ascii_case(&bare))
    {
        return world::material_color(i.min(255) as u8, y);
    }
    world::block_color(name)
}

/// Feature `tree` name to a built-in tree kind (`jungle` falls back to oak, like the exporter).
fn tree_kind(raw: &str) -> TreeKind {
    match raw.trim().to_ascii_lowercase().as_str() {
        "birch" => TreeKind::Birch,
        "spruce" => TreeKind::Spruce,
        "mixed" => TreeKind::Mixed,
        _ => TreeKind::Oak,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use merna_core::feature::FeatureBlock;
    use merna_core::meta::{BiomeStyle, GroundBlock};

    fn world_with(feature: FeatureDef, style: &mut BiomeStyle) -> WorldMap {
        let mut w = WorldMap::new_flat("features3d", "Features", 32, 32, 64, 0, 0);
        // Replace the built-in catalog so a test id cannot be shadowed by a built-in feature.
        w.features = vec![feature];
        style.features.push(FeatureUse {
            feature: w.features[0].id.clone(),
            ..Default::default()
        });
        w.biomes = vec![crate::world::BiomeRow {
            key: "minecraft:plains".into(),
            id: 1,
            name: "Plains".into(),
            style: style.clone(),
        }];
        w
    }

    fn style() -> BiomeStyle {
        let mut s = BiomeStyle::default();
        s.ground.blocks = vec![GroundBlock {
            name: "GRASS".into(),
            weight: 1,
        }];
        s
    }

    #[test]
    fn patch_features_add_surface_voxels() {
        let mut s = style();
        let def = FeatureDef {
            id: "test_flowers".into(),
            kind: FeatureKind::Patch,
            density: 100,
            spacing: 1,
            blocks: vec![FeatureBlock {
                name: "minecraft:poppy".into(),
                weight: 1,
            }],
            ..Default::default()
        };
        let w = world_with(def, &mut s);
        let vox = build_feature_voxels(&w, 7);
        assert!(!vox.is_empty());
        // Every column is eligible, so one voxel sits on top of each column.
        assert_eq!(vox.len(), (w.width * w.height) as usize);
        assert!(vox.contains_key(&(0, 65, 0)));
    }

    #[test]
    fn tree_features_draw_a_trunk_and_canopy() {
        let mut s = style();
        let def = FeatureDef {
            id: "test_trees".into(),
            kind: FeatureKind::Tree,
            tree: "oak".into(),
            density: 100,
            spacing: 8,
            ..Default::default()
        };
        let w = world_with(def, &mut s);
        let vox = build_feature_voxels(&w, 7);
        assert!(!vox.is_empty());
        // A trunk column rises above the surface (world Y 64, top face 65) and leaves sit higher.
        assert!(vox.keys().any(|&(_, y, _)| y > 65));
    }

    #[test]
    fn biome_filter_keeps_features_inside_their_biome() {
        let mut s = style();
        let def = FeatureDef {
            id: "test_flowers".into(),
            kind: FeatureKind::Patch,
            density: 100,
            spacing: 1,
            blocks: vec![FeatureBlock {
                name: "minecraft:poppy".into(),
                weight: 1,
            }],
            ..Default::default()
        };
        let mut w = world_with(def, &mut s);
        // Only the left half belongs to the biome (the rest falls back to a second biome).
        w.biomes.push(crate::world::BiomeRow {
            key: "minecraft:desert".into(),
            id: 2,
            name: "Desert".into(),
            style: {
                let mut d = BiomeStyle::default();
                d.ground.blocks = vec![GroundBlock {
                    name: "DESERT".into(),
                    weight: 1,
                }];
                d
            },
        });
        for z in 0..w.height as usize {
            for x in 16..w.width as usize {
                w.biome[z * w.width as usize + x] = 1;
            }
        }
        let vox = build_feature_voxels(&w, 7);
        assert!(!vox.is_empty());
        assert!(vox.keys().all(|&(x, _, _)| x < 16));
    }
}
