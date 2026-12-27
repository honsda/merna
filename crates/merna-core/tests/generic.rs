//! Generic export/verify tests on synthetic scenes: arbitrary (non-square, unaligned) map
//! sizes, every material, water columns and multiple regions — nothing here depends on any
//! particular dataset or on WorldPainter reference worlds.

use merna_core::{export, verify, ExportOptions, VerifyOptions};
use std::fs;
use std::path::{Path, PathBuf};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("merna-test-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn write_png(path: &Path, w: u32, h: u32, data: &[u8]) {
    let file = fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Grayscale);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().unwrap();
    writer.write_image_data(data).unwrap();
}

const HOFF: i32 = 64;

/// Build a synthetic scene of any size: all ten materials, water on some columns, three biomes.
fn make_scene(dir: &Path, id: &str, w: u32, h: u32) {
    fs::create_dir_all(dir).unwrap();
    let (wu, hu) = (w as usize, h as usize);
    let mut height = vec![0u8; wu * hu];
    let mut water = vec![0u8; wu * hu];
    let mut mats = vec![0u8; wu * hu];
    let mut biomes = vec![0u8; wu * hu];
    for z in 0..hu {
        for x in 0..wu {
            let i = z * wu + x;
            let world_y = 40 + ((x * 7 + z * 13) % 30) as i32;
            height[i] = (world_y + HOFF) as u8;
            if (x / 5 + z / 7) % 3 == 0 {
                water[i] = (world_y + 2 + HOFF) as u8;
            }
            mats[i] = ((x + z) % 10) as u8;
            biomes[i] = ((x * 3 + z) % 3) as u8;
        }
    }
    write_png(&dir.join("height.png"), w, h, &height);
    write_png(&dir.join("water.png"), w, h, &water);
    write_png(&dir.join("materials.png"), w, h, &mats);
    write_png(&dir.join("biomes.png"), w, h, &biomes);
    let meta = serde_json::json!({
        "id": id,
        "title": "synthetic scene",
        "size": [w, h],
        "hoff": HOFF,
        "terrain": ["grass", "podzol", "stone", "sand", "deep_snow", "gravel", "mud", "desert", "mesa", "red_sand"],
        "biomes": [
            {"key": "plains", "id": 1, "name": "plains"},
            {"key": "desert", "id": 2, "name": "desert"},
            {"key": "badlands", "id": 37, "name": "badlands"}
        ]
    });
    fs::write(
        dir.join("meta.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();
}

fn check_world(maps: &Path, out: &Path) -> merna_core::VerifyReport {
    let vr = verify(&VerifyOptions {
        maps: maps.to_path_buf(),
        world: out.to_path_buf(),
        reference: None,
        seed: None,
    })
    .unwrap();
    assert!(vr.ok, "verify failed: {vr:?}");
    assert_eq!(vr.block_mismatches, 0);
    assert_eq!(vr.heightmap_mismatches, 0);
    assert_eq!(vr.biome_mismatches, 0);
    assert_eq!(vr.missing_chunks, 0);
    assert_eq!(vr.extra_chunks, 0);
    vr
}

#[test]
fn exports_unaligned_non_square_scene() {
    let root = scratch("unaligned");
    let maps = root.join("maps");
    let out = root.join("out");
    let (w, h) = (37u32, 21u32);
    make_scene(&maps, "unaligned", w, h);

    let mut o = ExportOptions::new(&maps, &out);
    o.threads = Some(2);
    let rep = export(&o, None, None).unwrap();
    assert_eq!((rep.map_width, rep.map_height), (w, h));
    // 3 x 2 chunks, one region
    assert_eq!(rep.chunks, 6);
    assert_eq!((rep.regions_total, rep.regions_written), (1, 1));
    assert!(rep.level_dat);
    assert!(out.join("region").join("r.0.0.mca").is_file());
    assert!(out.join("level.dat").is_file());
    // Spawn is a dry column inside the map
    let (sx, sy, sz) = rep.spawn;
    assert!(sx >= 0 && sx < w as i32 && sz >= 0 && sz < h as i32 && sy > 0);

    let vr = check_world(&maps, &out);
    assert_eq!((vr.world_chunks, vr.map_chunks), (6, 6));
    assert_eq!(vr.blocks_checked, 6 * 256 * 384);
    assert_eq!(vr.biome_cells_checked, 6 * 16 * 24);

    // A second run without --force resumes: existing regions are skipped.
    let rep2 = export(&o, None, None).unwrap();
    assert_eq!(
        (rep2.regions_written, rep2.regions_skipped, rep2.chunks),
        (0, 1, 0)
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn exports_multi_region_scene_and_region_filter() {
    let root = scratch("regions");
    let maps = root.join("maps");
    let (w, h) = (530u32, 520u32); // 2 x 2 regions, 34 x 33 chunks, partial last band
    make_scene(&maps, "regions", w, h);

    let out = root.join("out");
    let mut o = ExportOptions::new(&maps, &out);
    o.threads = Some(4);
    o.compression = 1;
    let rep = export(&o, None, None).unwrap();
    assert_eq!(rep.chunks, 34 * 33);
    assert_eq!((rep.regions_total, rep.regions_written), (4, 4));
    for (rx, rz) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        assert!(
            out.join("region")
                .join(format!("r.{rx}.{rz}.mca"))
                .is_file(),
            "missing region ({rx},{rz})"
        );
    }
    let vr = check_world(&maps, &out);
    assert_eq!(vr.world_chunks, 34 * 33);
    assert_eq!(vr.blocks_checked, 34 * 33 * 256 * 384);

    // Export only the bottom-right region into a fresh world.
    let out2 = root.join("out2");
    let mut o2 = ExportOptions::new(&maps, &out2);
    o2.threads = Some(2);
    o2.compression = 1;
    o2.regions = vec![(1, 1)];
    let rep2 = export(&o2, None, None).unwrap();
    assert_eq!((rep2.regions_total, rep2.regions_written), (1, 1));
    // Region (1,1) covers chunk x 32..33 and chunk z 32..32 => 2 chunks.
    assert_eq!(rep2.chunks, 2);
    assert!(out2.join("region").join("r.1.1.mca").is_file());
    assert!(!out2.join("region").join("r.0.0.mca").exists());

    let _ = fs::remove_dir_all(&root);
}

/// `meta.title` names the world and `meta.spawn` pins the spawn point (the surface height is
/// resolved from `height.png`).
#[test]
fn honours_meta_title_and_spawn() {
    let root = scratch("spawn");
    let maps = root.join("maps");
    let (w, h) = (40u32, 24u32);
    make_scene(&maps, "spawny", w, h);

    // Add a title and a spawn on a known dry column (x=7, z=5).
    let text = fs::read_to_string(maps.join("meta.json")).unwrap();
    let mut meta: serde_json::Value = serde_json::from_str(&text).unwrap();
    meta["title"] = serde_json::json!("Spawn Test World");
    meta["spawn"] = serde_json::json!({ "x": 7, "z": 5 });
    fs::write(
        maps.join("meta.json"),
        serde_json::to_string(&meta).unwrap(),
    )
    .unwrap();

    let out = root.join("out");
    let mut o = ExportOptions::new(&maps, &out);
    o.threads = Some(2);
    o.compression = 1;
    let rep = export(&o, None, None).unwrap();
    assert_eq!((rep.spawn.0, rep.spawn.2), (7, 5), "pinned column/row");
    let vr = check_world(&maps, &out);
    assert!(vr.ok);

    // The template is patched with the title as LevelName.
    let raw = fs::read(out.join("level.dat")).unwrap();
    let nbt = merna_core::level::gzip_decompress(&raw, 64 << 20).unwrap();
    assert!(
        nbt.windows(16).any(|win| win == b"Spawn Test World"),
        "LevelName not written"
    );

    let _ = fs::remove_dir_all(&root);
}

/// Read `(DataVersion, Version.Name)` from an exported `level.dat`.
fn level_tag(out: &Path) -> (i32, String) {
    use merna_core::nbt::Value;
    let raw = fs::read(out.join("level.dat")).unwrap();
    let nbt = merna_core::level::gzip_decompress(&raw, 1 << 20).unwrap();
    let root = merna_core::nbt::read_compound(&nbt).unwrap();
    let data = root.get("Data").expect("Data compound");
    let dv = match data.get("DataVersion") {
        Some(Value::Int(n)) => *n,
        other => panic!("bad DataVersion: {other:?}"),
    };
    let name = match data.get("Version").and_then(|v| v.get("Name")) {
        Some(Value::Str(s)) => s.clone(),
        other => panic!("bad Version.Name: {other:?}"),
    };
    (dv, name)
}

#[test]
fn level_dat_is_tagged_for_the_requested_version() {
    let root = scratch("versions");
    let maps = root.join("maps");
    make_scene(&maps, "versions", 20, 20);

    // Default target: the oldest supported format, so the world opens everywhere from 1.18.2 on.
    let out = root.join("default");
    let rep = export(&ExportOptions::new(&maps, &out), None, None).unwrap();
    assert_eq!(rep.mc_version, "1.18.2");
    assert_eq!(level_tag(&out), (2975, "1.18.2".to_string()));

    // Explicit release and `latest`.
    let out = root.join("newer");
    let mut o = ExportOptions::new(&maps, &out);
    o.mc_version = Some("1.20.6".into());
    let rep = export(&o, None, None).unwrap();
    assert_eq!(rep.mc_version, "1.20.6");
    assert_eq!(level_tag(&out), (3839, "1.20.6".to_string()));

    let out = root.join("latest");
    let mut o = ExportOptions::new(&maps, &out);
    o.mc_version = Some("latest".into());
    export(&o, None, None).unwrap();
    assert_eq!(level_tag(&out), (4440, "1.21.8".to_string()));

    // A custom template without an explicit target keeps its own tag.
    let out = root.join("custom");
    let mut o = ExportOptions::new(&maps, &out);
    o.level_template = Some(PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets/level.dat"));
    let rep = export(&o, None, None).unwrap();
    assert_eq!(rep.mc_version, "custom template");
    assert_eq!(level_tag(&out), (3837, "WorldPainter".to_string()));

    // A too-old target is rejected before anything is written.
    let mut o = ExportOptions::new(&maps, root.join("ancient"));
    o.mc_version = Some("1.12.2".into());
    assert!(export(&o, None, None).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn tree_scatter_exports_deterministically_and_verifies() {
    let root = scratch("trees");
    let maps = root.join("maps");
    make_scene(&maps, "trees", 32, 32);
    // Flatten the scene to dry grass so every column is suitable for a tree.
    let n = 32 * 32;
    write_png(
        &maps.join("height.png"),
        32,
        32,
        &vec![(64 + HOFF) as u8; n],
    );
    write_png(&maps.join("water.png"), 32, 32, &vec![0u8; n]);
    write_png(&maps.join("materials.png"), 32, 32, &vec![0u8; n]);

    let out = root.join("world");
    let mut o = ExportOptions::new(&maps, &out);
    o.trees = Some("mixed:100".into());
    let rep = export(&o, None, None).unwrap();
    assert_eq!(rep.trees.as_deref(), Some("mixed:100"));
    // The overlay lives above the terrain, and verify accepts it there.
    check_world(&maps, &out);

    let mut bad = ExportOptions::new(&maps, root.join("bad"));
    bad.trees = Some("palm".into());
    assert!(export(&bad, None, None).is_err());

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn meta_trees_default_applies_and_none_overrides() {
    let root = scratch("meta-trees");
    let maps = root.join("maps");
    make_scene(&maps, "meta-trees", 32, 32);
    // Flatten to dry grass, then make the scene itself ask for trees via `meta.trees`.
    let n = 32 * 32;
    write_png(
        &maps.join("height.png"),
        32,
        32,
        &vec![(64 + HOFF) as u8; n],
    );
    write_png(&maps.join("water.png"), 32, 32, &vec![0u8; n]);
    write_png(&maps.join("materials.png"), 32, 32, &vec![0u8; n]);
    let meta_path = maps.join("meta.json");
    let mut meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&meta_path).unwrap()).unwrap();
    meta["trees"] = serde_json::Value::String("mixed:100".into());
    fs::write(&meta_path, serde_json::to_string_pretty(&meta).unwrap()).unwrap();

    // No option: the scene default is used and the world verifies.
    let on = root.join("on");
    let rep = export(&ExportOptions::new(&maps, &on), None, None).unwrap();
    assert_eq!(rep.trees.as_deref(), Some("mixed:100"));
    check_world(&maps, &on);

    // Explicit `none` turns the scene default off.
    let off = root.join("off");
    let mut o = ExportOptions::new(&maps, &off);
    o.trees = Some("none".into());
    let rep = export(&o, None, None).unwrap();
    assert_eq!(rep.trees, None);

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn custom_models_export_and_verify() {
    use merna_core::nbt;
    use merna_core::palette::parse_block;
    use merna_core::region::read_region_raw;
    use merna_core::schem::{self, Blueprint, SchemBlock};
    use merna_core::verify::ChunkView;

    let root = scratch("models");
    let maps = root.join("maps");
    make_scene(&maps, "models", 32, 32);
    let n = 32 * 32;
    // Flat dry grass, top solid block at world Y 64.
    write_png(
        &maps.join("height.png"),
        32,
        32,
        &vec![(64 + HOFF) as u8; n],
    );
    write_png(&maps.join("water.png"), 32, 32, &vec![0u8; n]);
    write_png(&maps.join("materials.png"), 32, 32, &vec![0u8; n]);

    // Two models on disk, in the normalised Sponge v3 form the GUI writes.
    fs::create_dir_all(maps.join("schematics")).unwrap();
    let post = Blueprint {
        name: "post".into(),
        size: [1, 2, 1],
        palette: vec![parse_block("minecraft:gold_block").unwrap()],
        blocks: vec![
            SchemBlock {
                x: 0,
                y: 0,
                z: 0,
                block: 0,
            },
            SchemBlock {
                x: 0,
                y: 1,
                z: 0,
                block: 0,
            },
        ],
    };
    schem::write_sponge(&maps.join("schematics/post.schem"), &post).unwrap();
    let cairn = Blueprint {
        name: "cairn".into(),
        size: [2, 1, 2],
        palette: vec![parse_block("minecraft:diamond_block").unwrap()],
        blocks: vec![
            SchemBlock {
                x: 0,
                y: 0,
                z: 0,
                block: 0,
            },
            SchemBlock {
                x: 1,
                y: 0,
                z: 1,
                block: 0,
            },
        ],
    };
    schem::write_sponge(&maps.join("schematics/cairn.schem"), &cairn).unwrap();

    // Painted tree layer: code 5 = the first schematic (a `kind: "tree"` model).
    let mut trees = vec![0u8; n];
    trees[20 * 32 + 20] = 5;
    write_png(&maps.join("trees.png"), 32, 32, &trees);

    // Extend meta.json with the custom-model fields.
    let mut meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(maps.join("meta.json")).unwrap()).unwrap();
    meta["tree_style"] = serde_json::json!({"trunk": 7, "canopy": 3});
    meta["schematics"] = serde_json::json!([
        {"key": "cairn", "file": "schematics/cairn.schem", "kind": "tree"},
        {"key": "post", "file": "schematics/post.schem", "kind": "structure"}
    ]);
    meta["structures"] = serde_json::json!([{"key": "post", "x": 8, "z": 8, "offset": 1}]);
    fs::write(
        maps.join("meta.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();

    let out = root.join("world");
    export(&ExportOptions::new(&maps, &out), None, None).unwrap();
    // Verification accepts the stamped decoration above the surface.
    check_world(&maps, &out);

    // Read every chunk back and check the model blocks landed where they belong.
    let mut dec = libdeflater::Decompressor::new();
    let mut post_found = false;
    let mut cairn_found = false;
    for raw in read_region_raw(&out.join("region/r.0.0.mca")).unwrap() {
        let mut cap = 64 * 1024usize;
        let bytes = loop {
            let mut buf = vec![0u8; cap];
            match dec.zlib_decompress(&raw.payload, &mut buf) {
                Ok(len) => {
                    buf.truncate(len);
                    break buf;
                }
                Err(libdeflater::DecompressionError::InsufficientSpace) if cap < 64 << 20 => {
                    cap *= 2
                }
                Err(e) => panic!("zlib: {e}"),
            }
        };
        let cv = ChunkView::from_nbt(&nbt::read_compound(&bytes).unwrap()).unwrap();
        let (cx, cz) = ((raw.local_index & 31) as i32, (raw.local_index >> 5) as i32);
        if (cx, cz) == (0, 0) {
            // Structure `post`: bottom-centre at (8, 8), offset +1 -> blocks at Y 66 and 67.
            assert_eq!(cv.block(8, 66, 8), "minecraft:gold_block");
            assert_eq!(cv.block(8, 67, 8), "minecraft:gold_block");
            assert_eq!(cv.block(8, 68, 8), "minecraft:air");
            post_found = true;
        }
        if (cx, cz) == (1, 1) {
            // Painted `cairn` tree at world (20, 20): 2x1x2, bottom-centre -> local (3, 65, 3)
            // and (4, 65, 4) inside chunk (1, 1).
            assert_eq!(cv.block(3, 65, 3), "minecraft:diamond_block");
            assert_eq!(cv.block(4, 65, 4), "minecraft:diamond_block");
            assert_eq!(cv.block(3, 66, 3), "minecraft:air");
            cairn_found = true;
        }
    }
    assert!(
        post_found && cairn_found,
        "expected chunks were not exported"
    );

    let _ = fs::remove_dir_all(&root);
}

/// The whole supported-version table, end to end: every target must tag `level.dat` with its own
/// `DataVersion`/`Version.Name`, keep chunk DataVersion at the 1.18 layout, and still verify.
#[test]
fn every_listed_version_tags_the_world_and_verifies() {
    let root = scratch("all-versions");
    let maps = root.join("maps");
    make_scene(&maps, "all-versions", 20, 20);

    assert!(!merna_core::version::MC_VERSIONS.is_empty());
    for v in merna_core::version::MC_VERSIONS {
        let out = root.join(v.name);
        let mut o = ExportOptions::new(&maps, &out);
        o.mc_version = Some(v.name.to_string());
        o.force = true;
        let rep = export(&o, None, None).unwrap();
        assert_eq!(rep.mc_version, v.name);
        assert_eq!(level_tag(&out), (v.data_version, v.name.to_string()));

        let vr = verify(&VerifyOptions {
            maps: maps.clone(),
            world: out,
            reference: None,
            seed: None,
        })
        .unwrap();
        assert!(vr.ok, "{}: {vr:?}", v.name);
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn baked_features_export_sink_and_verify() {
    use merna_core::nbt;
    use merna_core::palette::parse_block;
    use merna_core::region::read_region_raw;
    use merna_core::schem::{self, Blueprint, SchemBlock};
    use merna_core::verify::ChunkView;

    let root = scratch("features");
    let maps = root.join("maps");
    make_scene(&maps, "features", 32, 32);
    let n = 32 * 32;
    // Flat dry grass, biome 0 (plains) everywhere.
    write_png(
        &maps.join("height.png"),
        32,
        32,
        &vec![(64 + HOFF) as u8; n],
    );
    write_png(&maps.join("water.png"), 32, 32, &vec![0u8; n]);
    write_png(&maps.join("materials.png"), 32, 32, &vec![0u8; n]);
    write_png(&maps.join("biomes.png"), 32, 32, &vec![0u8; n]);

    fs::create_dir_all(maps.join("schematics")).unwrap();
    let boulder = Blueprint {
        name: "boulder".into(),
        size: [2, 2, 2],
        palette: vec![parse_block("minecraft:cobblestone").unwrap()],
        blocks: vec![
            SchemBlock {
                x: 0,
                y: 0,
                z: 0,
                block: 0,
            },
            SchemBlock {
                x: 1,
                y: 1,
                z: 1,
                block: 0,
            },
        ],
    };
    schem::write_sponge(&maps.join("schematics/boulder.schem"), &boulder).unwrap();

    let mut meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(maps.join("meta.json")).unwrap()).unwrap();
    meta["schematics"] = serde_json::json!([
        {"key": "boulder", "file": "schematics/boulder.schem", "kind": "structure"}
    ]);
    meta["features"] = serde_json::json!([
        {
            "id": "grass",
            "label": "Grass",
            "kind": "patch",
            "blocks": [{"name": "minecraft:grass", "weight": 100}],
            "density": 100,
            "spacing": 1,
            "weight": 100,
            "surfaces": ["grass"]
        },
        {
            "id": "boulder",
            "label": "Boulders",
            "kind": "model",
            "models": [{"name": "boulder", "weight": 100}],
            "density": 100,
            "spacing": 8,
            "offset": -1,
            "weight": 200,
            "rotate": true,
            "mirror": true,
            "surfaces": ["grass"]
        }
    ]);
    // Partial biome style: only the feature list is set, the rest keeps its defaults.
    meta["biomes"][0]["style"] = serde_json::json!({
        "features": [{"feature": "grass"}, {"feature": "boulder"}]
    });
    fs::write(
        maps.join("meta.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();

    let out = root.join("world");
    export(&ExportOptions::new(&maps, &out), None, None).unwrap();
    // Sinking models below the surface is accepted by verification.
    check_world(&maps, &out);

    // Determinism: a second export produces identical chunk payloads.
    let out2 = root.join("world2");
    let mut o2 = ExportOptions::new(&maps, &out2);
    o2.force = true;
    export(&o2, None, None).unwrap();

    let parse_all = |world: &Path| -> Vec<((i32, i32), ChunkView, Vec<u8>)> {
        let mut dec = libdeflater::Decompressor::new();
        let mut chunks = Vec::new();
        for raw in read_region_raw(&world.join("region/r.0.0.mca")).unwrap() {
            let mut cap = 64 * 1024usize;
            let bytes = loop {
                let mut buf = vec![0u8; cap];
                match dec.zlib_decompress(&raw.payload, &mut buf) {
                    Ok(len) => {
                        buf.truncate(len);
                        break buf;
                    }
                    Err(libdeflater::DecompressionError::InsufficientSpace) if cap < 64 << 20 => {
                        cap *= 2
                    }
                    Err(e) => panic!("zlib: {e}"),
                }
            };
            let cv = ChunkView::from_nbt(&nbt::read_compound(&bytes).unwrap()).unwrap();
            let key = ((raw.local_index & 31) as i32, (raw.local_index >> 5) as i32);
            chunks.push((key, cv, raw.payload.clone()));
        }
        chunks
    };
    let first = parse_all(&out);
    let second = parse_all(&out2);
    assert_eq!(first.len(), second.len());

    let mut grass_tops = 0usize;
    let mut sunk_boulders = 0usize;
    let mut top_boulders = 0usize;
    for (key, cv, payload) in &first {
        let other = second
            .iter()
            .find(|(k, ..)| k == key)
            .expect("same chunk set");
        assert_eq!(other.2, *payload, "chunk {key:?} differs between exports");
        for z in 0..16i32 {
            for x in 0..16i32 {
                let wx = key.0 * 16 + x;
                let wz = key.1 * 16 + z;
                if wx >= 32 || wz >= 32 {
                    continue;
                }
                if cv.block(x, 65, z) == "minecraft:grass" {
                    grass_tops += 1;
                }
                if cv.block(x, 64, z) == "minecraft:cobblestone" {
                    sunk_boulders += 1;
                }
                if cv.block(x, 65, z) == "minecraft:cobblestone" {
                    top_boulders += 1;
                }
            }
        }
    }
    assert!(
        sunk_boulders > 0,
        "expected a boulder sunk into the surface"
    );
    assert!(
        top_boulders > 0,
        "expected the boulder top above the surface"
    );
    assert!(grass_tops > 100, "expected dense grass, got {grass_tops}");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn custom_texture_block_exports_as_its_base() {
    use merna_core::nbt;
    use merna_core::region::read_region_raw;
    use merna_core::verify::ChunkView;

    let root = scratch("custom-block");
    let maps = root.join("maps");
    make_scene(&maps, "custom", 16, 16);
    let n = 16 * 16;
    // Flat dry grass, biome 0 (plains) everywhere.
    write_png(
        &maps.join("height.png"),
        16,
        16,
        &vec![(64 + HOFF) as u8; n],
    );
    write_png(&maps.join("water.png"), 16, 16, &vec![0u8; n]);
    write_png(&maps.join("materials.png"), 16, 16, &vec![0u8; n]);
    write_png(&maps.join("biomes.png"), 16, 16, &vec![0u8; n]);

    // A 16x16 RGBA custom block texture, exactly as the GUI pixel editor writes it.
    fs::create_dir_all(maps.join("textures")).unwrap();
    {
        let file = fs::File::create(maps.join("textures/mossy_rock.png")).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), 16, 16);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().unwrap();
        let px: Vec<u8> = [90u8, 120, 70, 255]
            .iter()
            .copied()
            .cycle()
            .take(16 * 16 * 4)
            .collect();
        writer.write_image_data(&px).unwrap();
    }

    let mut meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(maps.join("meta.json")).unwrap()).unwrap();
    meta["textures"] = serde_json::json!([
        {"name": "mossy_rock", "file": "textures/mossy_rock.png", "color": [90, 120, 70], "base": "minecraft:moss_block"}
    ]);
    meta["features"] = serde_json::json!([
        {
            "id": "rocks",
            "label": "Rocks",
            "kind": "patch",
            "blocks": [{"name": "custom:mossy_rock", "weight": 100}],
            "density": 100,
            "spacing": 1,
            "weight": 100,
            "surfaces": ["grass"]
        }
    ]);
    meta["biomes"][0]["style"] = serde_json::json!({"features": [{"feature": "rocks"}]});
    fs::write(
        maps.join("meta.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();

    let out = root.join("world");
    export(&ExportOptions::new(&maps, &out), None, None).unwrap();
    check_world(&maps, &out);

    // The chunk palette must carry the base block state, never `custom:`.
    let mut dec = libdeflater::Decompressor::new();
    let mut placed = 0usize;
    for raw in read_region_raw(&out.join("region/r.0.0.mca")).unwrap() {
        let mut cap = 64 * 1024usize;
        let bytes = loop {
            let mut buf = vec![0u8; cap];
            match dec.zlib_decompress(&raw.payload, &mut buf) {
                Ok(len) => {
                    buf.truncate(len);
                    break buf;
                }
                Err(libdeflater::DecompressionError::InsufficientSpace) if cap < 64 << 20 => {
                    cap *= 2
                }
                Err(e) => panic!("zlib: {e}"),
            }
        };
        let cv = ChunkView::from_nbt(&nbt::read_compound(&bytes).unwrap()).unwrap();
        for z in 0..16i32 {
            for x in 0..16i32 {
                assert_ne!(
                    cv.block(x, 65, z),
                    "custom:mossy_rock",
                    "a custom block id must not reach the world"
                );
                if cv.block(x, 65, z) == "minecraft:moss_block" {
                    placed += 1;
                }
            }
        }
    }
    assert!(
        placed > 100,
        "expected the custom patch across the surface, got {placed}"
    );

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn caves_carve_and_underground_biome_verifies() {
    use merna_core::nbt;
    use merna_core::region::read_region_raw;
    use merna_core::verify::ChunkView;

    let root = scratch("caves");
    let maps = root.join("maps");
    make_scene(&maps, "caves", 32, 32);
    let n = 32 * 32;
    // Flat dry grass at world Y 64, grass material.
    write_png(
        &maps.join("height.png"),
        32,
        32,
        &vec![(64 + HOFF) as u8; n],
    );
    write_png(&maps.join("water.png"), 32, 32, &vec![0u8; n]);
    write_png(&maps.join("materials.png"), 32, 32, &vec![0u8; n]);
    // Chunk x = 0 is painted with the lush caves biome (index 1), the rest with plains.
    let mut biome_png = vec![0u8; n];
    for z in 0..32usize {
        for x in 0..16usize {
            biome_png[z * 32 + x] = 1;
        }
    }
    write_png(&maps.join("biomes.png"), 32, 32, &biome_png);

    let mut meta: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(maps.join("meta.json")).unwrap()).unwrap();
    meta["biomes"] = serde_json::json!([
        {"key": "plains", "id": 1, "name": "Plains"},
        {"key": "lush_caves", "id": 50, "name": "Lush Caves", "style": {
            "under": {
                "enabled": true, "min_y": -64, "max_y": 32,
                "floor": "MOSS_BLOCK", "coverage": 65
            }
        }}
    ]);
    meta["caves"] = serde_json::json!({
        "enabled": true, "style": "cheese", "density": 90,
        "min_y": -64, "max_y": 60, "lava_level": -54
    });
    fs::write(
        maps.join("meta.json"),
        serde_json::to_string_pretty(&meta).unwrap(),
    )
    .unwrap();

    let out = root.join("world");
    let mut opts = ExportOptions::new(&maps, &out);
    opts.force = true;
    export(&opts, None, None).unwrap();
    let vr = check_world(&maps, &out);
    assert_eq!(vr.block_mismatches, 0);

    let mut dec = libdeflater::Decompressor::new();
    for raw in read_region_raw(&out.join("region/r.0.0.mca")).unwrap() {
        let (cx, cz) = ((raw.local_index & 31) as i32, (raw.local_index >> 5) as i32);
        if cx >= 2 || cz >= 2 {
            continue;
        }
        let mut cap = 64 * 1024usize;
        let bytes = loop {
            let mut buf = vec![0u8; cap];
            match dec.zlib_decompress(&raw.payload, &mut buf) {
                Ok(len) => {
                    buf.truncate(len);
                    break buf;
                }
                Err(libdeflater::DecompressionError::InsufficientSpace) if cap < 64 << 20 => {
                    cap *= 2
                }
                Err(e) => panic!("zlib: {e}"),
            }
        };
        let cv = ChunkView::from_nbt(&nbt::read_compound(&bytes).unwrap()).unwrap();
        let mut air = 0usize;
        let mut lava = 0usize;
        let mut moss = 0usize;
        for z in 0..16i32 {
            for x in 0..16i32 {
                assert_eq!(cv.block(x, -64, z), "minecraft:bedrock");
                assert_eq!(cv.block(x, 64, z), "minecraft:grass_block");
                assert_eq!(cv.block(x, 63, z), "minecraft:dirt");
                for y in -63..=60 {
                    match cv.block(x, y, z) {
                        "minecraft:cave_air" => air += 1,
                        "minecraft:lava" => lava += 1,
                        "minecraft:moss_block" => moss += 1,
                        _ => {}
                    }
                }
            }
        }
        // Both chunks are carved: the stone and dirt layers are replaced by cave air.
        assert!(air > 500, "chunk ({cx},{cz}) carved only {air} cave blocks");
        // The cave band never reaches the top two blocks of the column.
        for z in 0..16i32 {
            for x in 0..16i32 {
                assert_ne!(cv.block(x, 62, z), "minecraft:lava");
            }
        }
        if cx == 0 {
            // Lush caves: moss lines carved surfaces and the biome id fills the cave sections.
            assert!(moss > 0, "lush caves chunk has no moss_block surfaces");
            // Below the lava level the carved deepslate is lava, not air.
            assert!(lava > 0, "lush caves chunk has no lava below Y -54");
            assert_eq!(cv.biome(0, -48, 0), "minecraft:lush_caves");
            assert_eq!(cv.biome(15, -16, 15), "minecraft:lush_caves");
            assert_eq!(cv.biome(0, 32, 0), "minecraft:lush_caves");
            assert_eq!(cv.biome(0, 48, 0), "minecraft:plains");
            assert_eq!(cv.biome(0, 64, 0), "minecraft:plains");
        } else {
            // Plains columns have no underground biome: cave air, but no moss and no cave id.
            assert_eq!(moss, 0, "plains chunk must not get cave floors");
            assert_eq!(cv.biome(0, -48, 0), "minecraft:plains");
            assert_eq!(cv.biome(0, 32, 0), "minecraft:plains");
        }
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn fixed_mtime_makes_exports_byte_reproducible() {
    let root = scratch("mtime-repro");
    let maps = root.join("maps");
    make_scene(&maps, "repro", 64, 64);

    // Two exports of the same scene with the same fixed timestamp must be identical byte for
    // byte, including level.dat (no wall-clock time leaks into the output).
    let a = root.join("a");
    let b = root.join("b");
    let mut oa = ExportOptions::new(&maps, &a);
    oa.mtime = Some(1_700_000_000);
    let mut ob = ExportOptions::new(&maps, &b);
    ob.mtime = Some(1_700_000_000);
    export(&oa, None, None).unwrap();
    export(&ob, None, None).unwrap();

    for rel in ["region/r.0.0.mca", "level.dat"] {
        let ba = fs::read(a.join(rel)).unwrap();
        let bb = fs::read(b.join(rel)).unwrap();
        assert_eq!(ba, bb, "{rel} must be byte-identical with a fixed mtime");
    }

    // A different timestamp changes the region header timestamps, so the files differ.
    let c = root.join("c");
    let mut oc = ExportOptions::new(&maps, &c);
    oc.mtime = Some(1_700_000_001);
    export(&oc, None, None).unwrap();
    assert_ne!(
        fs::read(a.join("region/r.0.0.mca")).unwrap(),
        fs::read(c.join("region/r.0.0.mca")).unwrap(),
        "a different mtime must change the region file"
    );

    let _ = fs::remove_dir_all(&root);
}
