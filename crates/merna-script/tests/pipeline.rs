use merna_script::{emit, run_source, Pipeline, Rect, Scene, SceneSource, Step};
use std::fs;
use std::path::PathBuf;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("merna_script_{}_{}", std::process::id(), name));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn steps(p: &Pipeline) -> &[Step] {
    &p.steps
}

#[test]
fn rhai_script_builds_the_same_steps_as_the_rust_builder() {
    let src = r#"
        let s = scene_new(#{ id: "demo", title: "Demo", width: 32, height: 16, hoff: 64, base: 70 });
        s.height_add(#{ rect: [0, 0, 32, 16], delta: -3 });
        s.noise(#{ rect: [0, 0, 32, 16], amplitude: 4, scale: 16.0, seed: 9, octaves: 2 });
        s.terrain(#{ rect: [4, 4, 8, 8], material: "sand" });
        s.water(#{ rect: [0, 0, 32, 16], level: 62 });
        s.filter(#{ above: 64, only_on: "sand", set_terrain: "gravel" });
        s.tree(#{ rect: [1, 1, 2, 2], kind: 1 });
        s.save("maps");
        s.export_world(#{ out: "world", verify: true });
    "#;
    let run = run_source(src, std::path::Path::new("."), "test").unwrap();
    assert_eq!(run.pipelines.len(), 1);
    let got = steps(&run.pipelines[0]);
    assert_eq!(got.len(), 8, "{got:#?}");
    assert!(matches!(got[6], Step::Save { .. }));
    assert!(matches!(got[7], Step::Export { verify: true, .. }));

    let mut want = Pipeline::new(SceneSource::New {
        id: "demo".into(),
        title: "Demo".into(),
        width: 32,
        height: 16,
        hoff: 64,
        base: 70,
    });
    let full = Rect::full(32, 16);
    want.push(Step::HeightAdd {
        rect: full,
        delta: -3,
    });
    want.push(Step::Noise {
        rect: full,
        seed: 9,
        amplitude: 4,
        scale: 16.0,
        octaves: 2,
    });
    want.push(Step::Terrain {
        rect: Rect::new(4, 4, 8, 8),
        material: "sand".into(),
    });
    want.push(Step::Water {
        rect: full,
        level: Some(62),
    });
    want.push(Step::Filter {
        above: Some(64),
        below: None,
        only_on: Some("sand".into()),
        set_terrain: Some("gravel".into()),
        add_height: None,
    });
    want.push(Step::Tree {
        rect: Rect::new(1, 1, 2, 2),
        kind: 1,
        spacing: 1,
        density: 100,
    });
    assert_eq!(&got[..6], steps(&want));
}

#[test]
fn pipeline_survives_a_toml_roundtrip() {
    let src = r#"
        let s = scene_new(#{ id: "t", width: 8, height: 8 });
        s.height_set(#{ rect: [0, 0, 8, 8], height: 80 });
        s.stamp(#{ key: "hut", x: 4, z: 4, offset: 1 });
        s.save("maps");
    "#;
    let run = run_source(src, std::path::Path::new("."), "test").unwrap();
    let toml = run.pipelines[0].to_toml();
    let back = Pipeline::from_toml(&toml).unwrap();
    assert_eq!(back, run.pipelines[0]);
    assert!(toml.contains("[[step]]"), "{toml}");
}

#[test]
fn run_applies_steps_and_saves_the_scene() {
    let dir = scratch("run");
    let src = r#"
        let s = scene_new(#{ id: "t", width: 16, height: 8, hoff: 64, base: 70 });
        s.height_add(#{ rect: [0, 0, 16, 8], delta: -4 });
        s.terrain(#{ rect: [0, 0, 8, 8], material: "sand" });
        s.water(#{ rect: [8, 0, 16, 8], level: 62 });
        s.biome(#{ rect: [0, 0, 16, 8], biome: "plains" });
        s.save("maps");
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    let (_, report) = run.pipelines[0].run(&dir).unwrap();
    assert!(report.lines.iter().any(|l| l.starts_with("save ->")));
    assert!(report.export.is_none());

    let scene = Scene::load(&dir.join("maps")).unwrap();
    assert_eq!(scene.meta.id, "t");
    assert_eq!(scene.world_height(3, 3), 66);
    assert_eq!(scene.world_height(12, 3), 66);
    assert_eq!(
        scene.materials[scene.index(3, 3)],
        scene.material_index("sand").unwrap()
    );
    assert_eq!(
        scene.materials[scene.index(12, 3)],
        scene.material_index("grass").unwrap()
    );
    assert_eq!(scene.water[scene.index(12, 3)], 62 + 64);
    assert_eq!(scene.water[scene.index(3, 3)], 0);
    assert_eq!(scene.meta.hmin, 66);
    assert_eq!(scene.meta.hmax, 66);

    // The saved folder is a scene the exporter understands.
    let again = Scene::load(&dir.join("maps")).unwrap();
    assert_eq!(again.height, scene.height);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn filters_pick_columns_by_height_and_material() {
    let dir = scratch("filter");
    let src = r#"
        let s = scene_new(#{ id: "t", width: 10, height: 10, hoff: 64, base: 70 });
        s.height_set(#{ rect: [0, 0, 5, 10], height: 100 });
        s.terrain(#{ rect: [0, 0, 10, 10], material: "stone" });
        s.filter(#{ above: 90, only_on: "stone", set_terrain: "snow" });
        s.save("maps");
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    run.pipelines[0].run(&dir).unwrap();
    let scene = Scene::load(&dir.join("maps")).unwrap();
    let snow = scene.material_index("deep_snow").unwrap();
    let stone = scene.material_index("stone").unwrap();
    assert_eq!(scene.materials[scene.index(1, 1)], snow);
    assert_eq!(scene.materials[scene.index(8, 8)], stone);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_same_script_produces_the_same_bytes_twice() {
    let src = r#"
        let s = scene_new(#{ id: "t", width: 32, height: 32, base: 64 });
        s.noise(#{ rect: [0, 0, 32, 32], amplitude: 6, scale: 12.0, seed: 12345, octaves: 3 });
        s.save("maps");
    "#;
    let a = scratch("determinism_a");
    let b = scratch("determinism_b");
    for dir in [&a, &b] {
        let run = run_source(src, dir, "test").unwrap();
        run.pipelines[0].run(dir).unwrap();
    }
    let ha = fs::read(a.join("maps/height.png")).unwrap();
    let hb = fs::read(b.join("maps/height.png")).unwrap();
    assert_eq!(ha, hb);
    let _ = fs::remove_dir_all(&a);
    let _ = fs::remove_dir_all(&b);
}

#[test]
fn runaway_scripts_stop_instead_of_hanging() {
    let src = r#"
        let s = scene_new(#{ id: "t", width: 4, height: 4 });
        let i = 0;
        while true { i += 1; }
    "#;
    let err = run_source(src, std::path::Path::new("."), "loop").unwrap_err();
    assert!(err.contains("loop"), "{err}");
}

#[test]
fn unknown_materials_name_the_known_ones() {
    let dir = scratch("bad_material");
    let src = r#"
        let s = scene_new(#{ id: "t", width: 4, height: 4 });
        s.terrain(#{ rect: [0, 0, 4, 4], material: "unobtainium" });
        s.save("maps");
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    let err = run.pipelines[0].run(&dir).unwrap_err();
    assert!(
        err.contains("unobtainium") && err.contains("GRASS"),
        "{err}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn wpscript_emitter_bakes_heights_and_prints_filters() {
    let dir = scratch("emit");
    let src = r#"
        let s = scene_new(#{ id: "t", width: 16, height: 16, hoff: 64, base: 64 });
        s.height_add(#{ rect: [0, 0, 16, 16], delta: 4 });
        s.water(#{ rect: [0, 0, 16, 16], level: 60 });
        s.terrain(#{ rect: [0, 0, 16, 16], material: "stone" });
        s.filter(#{ above: 66, only_on: "stone", set_terrain: "sand" });
        s.save("maps");
        s.export_world(#{ out: "world" });
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    let rep = emit(&run.pipelines[0], &dir, &dir.join("wp"), "test.rhai").unwrap();
    assert!(rep.heights.is_file());
    let js = fs::read_to_string(&rep.script).unwrap();
    assert!(js.contains("wp.getHeightMap().fromFile("), "{js}");
    assert!(js.contains("merna_heights.png\").go();"), "{js}");
    assert!(js.contains(".toLevels(-64, 191)"), "{js}");
    assert!(js.contains(".withWaterLevel(60)"), "{js}");
    assert!(js.contains("wp.createFilter().aboveLevel(66)"), "{js}");
    assert!(
        js.contains("wp.applyTerrain(terrainIndex(\"sand\"))"),
        "{js}"
    );
    assert!(js.contains("wp.saveWorld(world).toFile("), "{js}");
    assert!(js.contains("wp.exportWorld(world).toDirectory("), "{js}");
    // The rectangle fill has no filter equivalent and must be reported, not silently dropped.
    assert!(
        rep.skipped.iter().any(|s| s.contains("terrain fill")),
        "{rep:?}"
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_script_exports_and_verifies_a_world() {
    let dir = scratch("export");
    let src = r#"
        let s = scene_new(#{ id: "t", title: "T", width: 32, height: 32, hoff: 64, base: 66 });
        s.noise(#{ rect: [0, 0, 32, 32], amplitude: 3, scale: 10.0, seed: 7, octaves: 2 });
        s.terrain(#{ rect: [0, 0, 16, 32], material: "sand" });
        s.save("maps");
        s.export_world(#{ out: "world", verify: true });
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    let (_, report) = run.pipelines[0].run(&dir).unwrap();
    let export = report.export.expect("export report");
    assert!(export.chunks > 0);
    let verify = report.verify.expect("verify report");
    assert!(verify.ok, "{verify:?}");
    assert_eq!(verify.block_mismatches, 0);
    assert!(dir.join("world/region/r.0.0.mca").is_file());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn tree_spacing_scatters_instead_of_filling_every_column() {
    let dir = scratch("tree-spacing");
    let src = r#"
        let s = scene_new(#{ id: "t", width: 64, height: 64 });
        s.tree(#{ rect: [0, 0, 64, 64], kind: 1, spacing: 4, density: 100 });
        s.save("maps");
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    assert_eq!(
        run.pipelines[0].steps[0],
        Step::Tree {
            rect: Rect::new(0, 0, 64, 64),
            kind: 1,
            spacing: 4,
            density: 100,
        }
    );
    run.pipelines[0].run(&dir).unwrap();
    let scene = Scene::load(&dir.join("maps")).unwrap();
    let trees: Vec<(i32, i32)> = (0..64i32)
        .flat_map(|z| (0..64i32).map(move |x| (x, z)))
        .filter(|&(x, z)| scene.trees[scene.index(x, z)] != 0)
        .collect();
    assert!(trees.len() > 100, "only {} trees", trees.len());
    for (i, a) in trees.iter().enumerate() {
        for b in &trees[i + 1..] {
            let d = (a.0 - b.0).abs().max((a.1 - b.1).abs());
            assert!(d >= 2, "trunks at {a:?} and {b:?} are adjacent");
        }
    }

    // The default (spacing 1, density 100) still paints exactly, column by column.
    let src = r#"
        let s = scene_new(#{ id: "t", width: 16, height: 16 });
        s.tree(#{ rect: [0, 0, 16, 16], kind: 2 });
        s.save("flat");
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    run.pipelines[0].run(&dir).unwrap();
    let scene = Scene::load(&dir.join("flat")).unwrap();
    assert!(scene.trees.iter().all(|&t| t == 2));
    let _ = fs::remove_dir_all(&dir);
}
