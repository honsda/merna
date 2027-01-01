use super::*;
use merna_core::feature::FeatureDef;
use merna_core::meta::{BiomeStyle, GroundBlock, GroundMix, SchematicDef, StructureDef};
use merna_core::schem::{self, Blueprint};

#[test]
fn painted_trees_roundtrip_and_clear() {
    let dir = std::env::temp_dir().join(format!("merna_world_trees_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
    let i = w.index(2, 3);
    w.tree[i] = 2;
    w.save(&dir).unwrap();
    assert!(dir.join("trees.png").is_file());
    let back = WorldMap::load(&dir).unwrap();
    assert_eq!(back.tree[w.index(2, 3)], 2);
    assert_eq!(back.tree.iter().filter(|&&t| t != 0).count(), 1);

    // Erasing every tree leaves an all-zero layer (no stale trees on reload).
    let mut cleared = back;
    cleared.tree.iter_mut().for_each(|t| *t = 0);
    cleared.save(&dir).unwrap();
    let again = WorldMap::load(&dir).unwrap();
    assert!(again.tree.iter().all(|&t| t == 0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn schematics_structures_and_tree_style_roundtrip() {
    let dir = std::env::temp_dir().join(format!("merna_world_schem_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
    w.tree_style.trunk = 6;
    w.tree_style.canopy = 3;
    w.schematics.push(SchematicEntry {
        def: SchematicDef {
            key: "hut".into(),
            file: "schematics/hut.schem".into(),
            kind: "structure".into(),
        },
        bp: Blueprint {
            name: "hut".into(),
            size: [2, 2, 2],
            palette: vec![merna_core::palette::parse_block("minecraft:oak_planks").unwrap()],
            blocks: vec![schem::SchemBlock {
                x: 0,
                y: 0,
                z: 0,
                block: 0,
            }],
        },
    });
    w.structures.push(StructureDef {
        key: "hut".into(),
        x: 3,
        z: 4,
        offset: 1,
    });
    w.save(&dir).unwrap();
    assert!(dir.join("schematics").join("hut.schem").is_file());

    let back = WorldMap::load(&dir).unwrap();
    assert_eq!(back.tree_style.trunk, 6);
    assert_eq!(back.tree_style.canopy, 3);
    assert_eq!(back.schematics.len(), 1);
    assert_eq!(back.schematics[0].def.key, "hut");
    assert!(!back.schematics[0].is_tree());
    assert_eq!(back.schematics[0].bp.size, [2, 2, 2]);
    assert_eq!(back.schematics[0].bp.blocks.len(), 1);
    assert_eq!(back.structures.len(), 1);
    assert_eq!(back.structures[0].key, "hut");
    assert_eq!((back.structures[0].x, back.structures[0].z), (3, 4));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn biome_style_roundtrips_through_meta() {
    let dir = std::env::temp_dir().join(format!("merna_world_biome_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
    w.biomes[0].style.grass = [10, 200, 30];
    w.biomes[0].style.water = [1, 2, 3];
    w.biomes[0].style.trees = 42;
    w.biomes[0].style.ground.mode = merna_core::meta::GroundMode::Rough;
    w.biomes[0].style.ground.blocks = vec![GroundBlock {
        name: "STONE".into(),
        weight: 100,
    }];
    w.save(&dir).unwrap();
    let back = WorldMap::load(&dir).unwrap();
    assert_eq!(back.biomes[0].style.grass, [10, 200, 30]);
    assert_eq!(back.biomes[0].style.water, [1, 2, 3]);
    assert_eq!(back.biomes[0].style.trees, 42);
    assert_eq!(
        back.biomes[0].style.ground.mode,
        merna_core::meta::GroundMode::Rough
    );
    assert_eq!(back.biomes[0].style.ground.blocks[0].name, "STONE");
    assert_eq!(
        back.biomes[0].grass_rgb(),
        [10.0 / 255.0, 200.0 / 255.0, 30.0 / 255.0]
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn new_biome_roundtrips_through_meta() {
    let dir = std::env::temp_dir().join(format!("merna_world_newbiome_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
    let idx = w.biomes.len();
    let mut style = BiomeStyle::for_key("mypack:cherry_grove");
    style.grass = [200, 120, 170];
    style.water = [20, 40, 160];
    style.trees = 17;
    w.biomes.push(BiomeRow {
        key: "mypack:cherry_grove".into(),
        id: 500,
        name: "Cherry grove".into(),
        style,
    });
    for z in 0..4 {
        for x in 0..8 {
            w.biome[z * 8 + x] = idx as u8;
        }
    }
    w.save(&dir).unwrap();

    let back = WorldMap::load(&dir).unwrap();
    assert_eq!(back.biomes.len(), idx + 1);
    let b = &back.biomes[idx];
    assert_eq!(b.key, "mypack:cherry_grove");
    assert_eq!(b.id, 500);
    assert_eq!(b.name, "Cherry grove");
    assert_eq!(b.style.grass, [200, 120, 170]);
    assert_eq!(b.style.water, [20, 40, 160]);
    assert_eq!(b.style.trees, 17);
    for z in 0..4 {
        for x in 0..8 {
            assert_eq!(back.biome[z * 8 + x] as usize, idx, "({x}, {z})");
        }
    }
    assert!(back.biome[4 * 8..].iter().all(|&b| b == 0));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn baked_features_roundtrip_through_meta() {
    use merna_core::feature::{FeatureBlock, FeatureKind, FeatureUse};
    let dir = std::env::temp_dir().join(format!("merna_world_feat_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
    // New worlds start with the built-in catalog; biome 0 gets two uses with overrides.
    assert!(w.features.iter().any(|f| f.id == "grass"));
    for f in w.features.iter_mut() {
        if f.id == "grass" {
            f.density = 30;
        }
    }
    w.features.push(FeatureDef {
        id: "boulder".into(),
        label: "Boulders".into(),
        kind: FeatureKind::Model,
        models: vec![FeatureBlock {
            name: "rock".into(),
            weight: 100,
        }],
        spacing: 8,
        offset: -2,
        rotate: true,
        surfaces: vec!["grass".into()],
        ..Default::default()
    });
    w.biomes[0].style.features = vec![
        FeatureUse {
            feature: "grass".into(),
            density: Some(12),
            ..Default::default()
        },
        FeatureUse {
            feature: "boulder".into(),
            offset: Some(-1),
            weight: Some(250),
            ..Default::default()
        },
    ];
    w.save(&dir).unwrap();
    let back = WorldMap::load(&dir).unwrap();
    assert_eq!(back.features.len(), w.features.len());
    let grass = back.features.iter().find(|f| f.id == "grass").unwrap();
    assert_eq!(grass.density, 30);
    let boulder = back.features.iter().find(|f| f.id == "boulder").unwrap();
    assert_eq!(boulder.kind, FeatureKind::Model);
    assert_eq!(boulder.offset, -2);
    assert_eq!(boulder.spacing, 8);
    assert!(boulder.rotate);
    assert_eq!(boulder.models.len(), 1);
    assert_eq!(boulder.models[0].name, "rock");
    let uses = &back.biomes[0].style.features;
    assert_eq!(uses.len(), 2);
    assert_eq!(uses[0].feature, "grass");
    assert_eq!(uses[0].density, Some(12));
    assert_eq!(uses[1].feature, "boulder");
    assert_eq!(uses[1].offset, Some(-1));
    assert_eq!(uses[1].weight, Some(250));

    // A scene whose meta has no `features` key still loads with the built-in catalog.
    let meta_path = dir.join("meta.json");
    let mut meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&meta_path).unwrap()).unwrap();
    meta.as_object_mut().unwrap().remove("features");
    std::fs::write(&meta_path, serde_json::to_string_pretty(&meta).unwrap()).unwrap();
    let old = WorldMap::load(&dir).unwrap();
    assert!(old.features.iter().any(|f| f.id == "grass"));
    assert!(old.features.iter().any(|f| f.id == "trees"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn ground_mix_repaints_only_the_selected_biome() {
    let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
    for z in 0..8 {
        for x in 4..8 {
            let i = w.index(x, z);
            w.biome[i] = 1;
        }
    }
    let mut mix = GroundMix::default();
    mix.mode = merna_core::meta::GroundMode::Rough;
    mix.blocks = vec![GroundBlock {
        name: "STONE".into(),
        weight: 100,
    }];
    let n = w.apply_ground_mix(0, &mix);
    assert_eq!(n, 4 * 8);
    for z in 0..8 {
        for x in 0..4 {
            assert_eq!(w.mat[w.index(x, z)], 2, "left half should be stone");
        }
        for x in 4..8 {
            assert_eq!(w.mat[w.index(x, z)], 0, "right half keeps grass");
        }
    }
}

#[test]
fn biome_tree_scatter_stays_inside_its_biome() {
    let mut w = WorldMap::new_flat("t", "Test", 16, 16, 64, 0, 0);
    for z in 0..16 {
        for x in 8..16 {
            let i = w.index(x, z);
            w.biome[i] = 1;
        }
    }
    let placed = w.scatter_biome_trees(0, 100, 0, 2, 100);
    assert!(placed > 0);
    for z in 0..16 {
        for x in 0..16 {
            let i = w.index(x, z);
            if w.tree[i] != 0 {
                assert_eq!(w.biome[i], 0, "tree planted outside the biome at {x},{z}");
            }
        }
    }
}

#[test]
fn textures_roundtrip_through_scene_folder() {
    let dir = std::env::temp_dir().join(format!("merna_world_tex_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
    let mut entry = TextureEntry::blank("mossy_rock", [10, 20, 30]);
    // Paint a recognisable 2x2 corner and give the block a non-default base.
    for (x, z, rgba) in [
        (0u8, 0u8, [255u8, 0u8, 0u8, 255u8]),
        (1, 0, [0, 255, 0, 255]),
        (0, 1, [0, 0, 255, 255]),
        (1, 1, [255, 255, 255, 0]),
    ] {
        let i = ((z as usize * TEXTURE_SIZE + x as usize) * 4) as usize;
        entry.pixels[i..i + 4].copy_from_slice(&rgba);
    }
    entry.refresh_color();
    entry.def.base = "minecraft:moss_block".into();
    w.textures.push(entry);
    w.save(&dir).unwrap();

    // The PNG is stored under textures/ and referenced from meta.textures.
    let png = dir.join("textures/mossy_rock.png");
    assert!(png.is_file(), "texture PNG should be written");
    let meta: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("meta.json")).unwrap()).unwrap();
    assert_eq!(meta["textures"][0]["name"], "mossy_rock");
    assert_eq!(meta["textures"][0]["file"], "textures/mossy_rock.png");
    assert_eq!(meta["textures"][0]["base"], "minecraft:moss_block");

    let back = WorldMap::load(&dir).unwrap();
    assert_eq!(back.textures.len(), 1);
    let t = &back.textures[0];
    assert_eq!(t.def.name, "mossy_rock");
    assert_eq!(t.def.base, "minecraft:moss_block");
    assert_eq!(t.def.file, "textures/mossy_rock.png");
    assert_eq!(
        t.pixels, w.textures[0].pixels,
        "pixels must survive the roundtrip"
    );
    assert_eq!(t.def.color, w.textures[0].def.color);
    assert_eq!(back.custom_color("custom:mossy_rock"), Some(t.color_f32()));

    // Saving again into the same folder keeps the same PNG path (no duplicate files).
    back.save(&dir).unwrap();
    let again = WorldMap::load(&dir).unwrap();
    assert_eq!(again.textures.len(), 1);
    assert_eq!(again.textures[0].def.file, "textures/mossy_rock.png");
    let count = std::fs::read_dir(dir.join("textures")).unwrap().count();
    assert_eq!(count, 1, "re-saving must not leave stale or duplicate PNGs");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn scene_meta_carries_biomes_features_and_textures() {
    let mut w = WorldMap::new_flat("t", "Test", 8, 8, 64, 0, 0);
    w.biomes[0].key = "mypack:grove".into();
    w.textures.push(TextureEntry::blank("glow", [1, 2, 3]));
    let meta = w.to_scene_meta();
    assert_eq!(meta.biomes.len(), w.biomes.len());
    assert_eq!(meta.biomes[0].key, "mypack:grove");
    assert_eq!(meta.features.len(), w.features.len());
    assert_eq!(meta.textures.len(), 1);
    assert_eq!(meta.textures[0].name, "glow");
    assert_eq!(meta.width, 8);
}

fn varied_world() -> WorldMap {
    let mut w = WorldMap::new_flat("t", "Test", 12, 10, 64, 0, 0);
    for z in 0..10u32 {
        for x in 0..12u32 {
            let i = w.index(x, z);
            w.heights[i] = 60.0 + ((x * 3 + z * 5) % 9) as f32;
            w.mat[i] = ((x + z) % 4) as u8;
            w.biome[i] = ((x * 2 + z) % 2) as u8;
            if x >= 4 && x < 9 && z >= 3 && z < 7 {
                w.water[i] = 72.0;
            }
            if (x + z) % 7 == 0 {
                w.tree[i] = 1;
            }
        }
    }
    w
}

#[test]
fn preview_region_matches_the_same_blocks_of_the_full_preview() {
    let w = varied_world();
    let full = render_preview(&w, 64);
    assert_eq!((full.width, full.height), (12, 10));

    // stride 1: every texel is one block, sampled at its own coordinates.
    let (x0, z0, x1, z1) = (3u32, 2u32, 9u32, 8u32);
    let part = render_preview_region(&w, x0, z0, x1, z1, 1);
    assert_eq!((part.width, part.height), (6, 6));
    for pz in 0..part.height {
        for px in 0..part.width {
            let a = (pz * part.width + px) * 4;
            let b = ((pz + z0 as usize) * full.width + px + x0 as usize) * 4;
            assert_eq!(
                &part.pixels[a..a + 4],
                &full.pixels[b..b + 4],
                "region texel ({px},{pz}) must match the full preview block ({},{})",
                px + x0 as usize,
                pz + z0 as usize
            );
        }
    }
}

#[test]
fn preview_region_stride_samples_centres_and_clips_to_the_map() {
    let mut w = WorldMap::new_flat("t", "Test", 12, 10, 64, 0, 0);
    for z in 0..10u32 {
        for x in 0..12u32 {
            let i = w.index(x, z);
            w.mat[i] = ((x + z) % 4) as u8;
            w.biome[i] = ((x * 2 + z) % 2) as u8;
            if x >= 4 && x < 9 && z >= 3 && z < 7 {
                w.water[i] = 72.0;
            }
            if (x + z) % 7 == 0 {
                w.tree[i] = 1;
            }
        }
    }
    let part = render_preview_region(&w, 3, 2, 9, 8, 2);
    assert_eq!((part.width, part.height), (3, 3));
    for pz in 0..part.height {
        for px in 0..part.width {
            let wx = 3 + (px as u32) * 2 + 1; // centre of the stride-2 cell
            let wz = 2 + (pz as u32) * 2 + 1;
            let one = render_preview_region(&w, wx, wz, wx + 1, wz + 1, 1);
            let a = (pz * part.width + px) * 4;
            assert_eq!(
                &part.pixels[a..a + 4],
                &one.pixels[..4],
                "texel ({px},{pz}) must sample the centre block ({wx},{wz})"
            );
        }
    }

    let clipped = render_preview_region(&w, 10, 8, 100, 100, 1);
    assert_eq!((clipped.width, clipped.height), (2, 2));
    let empty = render_preview_region(&w, 50, 50, 60, 60, 1);
    assert_eq!((empty.width, empty.height), (0, 0));
    assert!(empty.pixels.is_empty());
    let inverted = render_preview_region(&w, 5, 5, 3, 3, 1);
    assert_eq!((inverted.width, inverted.height), (0, 0));
}
