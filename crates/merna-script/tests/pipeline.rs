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

#[test]
fn features_textures_and_datapack_are_scriptable() {
    let dir = scratch("datapack");
    let src = r#"
        let s = scene_new(#{ id: "dp", title: "DP", width: 32, height: 32, hoff: 64, base: 70 });
        s.texture(#{ name: "mossy_rock", base: "minecraft:stone", color: [90, 140, 70] });
        s.feature(#{ id: "moss", kind: "patch", blocks: [#{ name: "custom:mossy_rock", weight: 1 }], density: 100, spacing: 1, surfaces: ["stone"] });
        s.feature(#{ id: "pines", kind: "tree", tree: "spruce", density: 50, spacing: 8, surfaces: ["grass"] });
        s.use_feature(#{ biome: "plains", feature: "moss" });
        s.use_feature(#{ biome: "plains", feature: "pines", density: 25 });
        s.save("maps");
        s.datapack(#{ dir: "pack" });
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    assert_eq!(run.pipelines[0].steps.len(), 7);
    // Canonical TOML keeps all new step kinds and roundtrips exactly.
    let text = run.pipelines[0].to_toml();
    assert!(text.contains("op = \"feature\""), "{text}");
    assert!(text.contains("op = \"use_feature\""), "{text}");
    assert!(text.contains("op = \"texture\""), "{text}");
    assert!(text.contains("op = \"datapack\""), "{text}");
    let back = Pipeline::from_toml(&text).unwrap();
    assert_eq!(back, run.pipelines[0]);

    let (scene, report) = run.pipelines[0].run(&dir).unwrap();
    let rep = report.datapack.as_ref().expect("datapack written");
    assert_eq!(rep.biomes, 1);
    assert!(rep.features >= 2, "{rep:?}");
    assert_eq!(rep.resource_pack, 1);
    assert_eq!(rep.fidelity_dimensions, 1);
    assert!(dir.join("pack/pack.mcmeta").is_file());
    assert!(dir.join("pack/data").is_dir());
    assert!(dir
        .join("pack/resourcepack/assets/minecraft/textures/block/stone.png")
        .is_file());

    // The solid-colour texture became a PNG inside the saved scene and the meta points to it.
    let tex = &scene.meta.textures[0];
    assert_eq!(tex.file, "textures/mossy_rock.png");
    let fired = &scene.meta.biomes[0].style.as_ref().unwrap().features;
    assert_eq!(fired.len(), 2);
    assert_eq!(fired[1].density, Some(25));
    let features = Scene::load(&dir.join("maps")).unwrap();
    assert_eq!(features.meta.features.len(), 2);
    assert_eq!(features.meta.textures.len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn texture_file_is_copied_into_the_scene() {
    let dir = scratch("texture-file");
    let art = dir.join("art");
    fs::create_dir_all(&art).unwrap();
    let mut px = vec![0u8; 16 * 16 * 4];
    for chunk in px.chunks_exact_mut(4) {
        chunk[0] = 20;
        chunk[1] = 180;
        chunk[2] = 60;
        chunk[3] = 255;
    }
    merna_core::png::write_rgba_png(&art.join("moss.png"), 16, 16, &px).unwrap();
    let src = r#"
        let s = scene_new(#{ id: "t", width: 8, height: 8 });
        s.texture(#{ name: "Mossy Rock", base: "minecraft:stone", color: [20, 180, 60], file: "art/moss.png" });
        s.save("maps");
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    let (scene, _) = run.pipelines[0].run(&dir).unwrap();
    assert_eq!(scene.meta.textures[0].file, "textures/mossy_rock.png");
    let copied = fs::read(dir.join("maps/textures/mossy_rock.png")).unwrap();
    assert_eq!(copied, fs::read(art.join("moss.png")).unwrap());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn relative_script_path_resolves_outputs_once_against_the_script_folder() {
    // `merna script run examples/coast.rhai` passes a relative script path. Paths inside the
    // script resolve against the script folder when the pipeline is built, and must not be joined
    // with that folder a second time when the pipeline is executed (`run_file`, then `run(base)`).
    // Keep the scratch folder on the same drive as the workspace: the test needs a relative path
    // from the current directory, and Windows CI checks out on D: while the temp dir is on C:.
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("relative-path");
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let script_dir = dir.join("scripts");
    fs::create_dir_all(&script_dir).unwrap();
    let script = script_dir.join("demo.rhai");
    fs::write(
        &script,
        r#"
            let s = scene_new(#{ id: "rel", width: 16, height: 16, hoff: 64, base: 66 });
            s.save("maps/rel");
            s.export_world(#{ out: "maps/rel-world" });
        "#,
    )
    .unwrap();

    let cwd = std::env::current_dir().unwrap();
    let rel_script = relative(&cwd, &script);
    assert!(rel_script.is_relative(), "{rel_script:?}");
    let base = rel_script.parent().unwrap();

    let run = merna_script::run_file(&rel_script).unwrap();
    match &run.pipelines[0].steps[0] {
        Step::Save { dir } => {
            assert!(
                dir.is_absolute(),
                "save path was not resolved against the script: {dir:?}"
            );
            assert!(dir.ends_with("scripts/maps/rel"), "{dir:?}");
        }
        other => panic!("unexpected first step: {other:?}"),
    }
    run.pipelines[0].run(base).unwrap();
    assert!(script_dir.join("maps/rel/meta.json").is_file());
    assert!(script_dir.join("maps/rel-world/level.dat").is_file());
    assert!(
        !script_dir.join("scripts").exists(),
        "outputs were nested one folder too deep"
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Path of `to` as seen from `from` (both absolute, same drive or root).
fn relative(from: &std::path::Path, to: &std::path::Path) -> PathBuf {
    use std::path::Component;
    let f: Vec<Component> = from.components().collect();
    let t: Vec<Component> = to.components().collect();
    let shared = f.iter().zip(&t).take_while(|(a, b)| a == b).count();
    let mut out = PathBuf::new();
    for _ in shared..f.len() {
        out.push("..");
    }
    for c in &t[shared..] {
        out.push(c.as_os_str());
    }
    out
}

#[test]
fn script_rejects_unknown_feature_and_datapack_without_save() {
    let dir = scratch("script-errors");
    let src = r#"
        let s = scene_new(#{ id: "t", width: 8, height: 8 });
        s.use_feature(#{ biome: "plains", feature: "nope" });
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    let err = run.pipelines[0].run(&dir).unwrap_err();
    assert!(err.contains("not in the catalog"), "{err}");

    let src = r#"
        let s = scene_new(#{ id: "t", width: 8, height: 8 });
        s.datapack("pack");
    "#;
    let run = run_source(src, &dir, "test").unwrap();
    let err = run.pipelines[0].run(&dir).unwrap_err();
    assert!(err.contains("save step first"), "{err}");
    let _ = fs::remove_dir_all(&dir);
}
