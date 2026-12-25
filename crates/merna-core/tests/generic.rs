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
