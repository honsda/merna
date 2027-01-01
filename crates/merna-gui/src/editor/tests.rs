use super::*;

fn editor(tool: Tool) -> Editor {
    let w = WorldMap::new_flat("t", "T", 64, 64, 70, 0, 0);
    let mut ed = Editor::from_world(w, None);
    ed.tool = tool;
    ed.radius = 12.0;
    ed.strength_pct = 100.0;
    ed.pattern = Pattern::Round;
    ed
}

#[test]
fn tree_brush_paints_preset_area_and_eraser_clears() {
    let mut ed = editor(Tool::Tree);
    ed.tree_kind = 2;
    ed.apply_dab(32.0, 32.0, 0.0);

    let painted = ed.world.tree.iter().filter(|&&t| t == 2).count();
    assert!(
        painted > 300,
        "expected continuous preset area, got {painted}"
    );

    ed.tree_kind = 0;
    ed.apply_dab(32.0, 32.0, 0.0);
    assert!(ed.world.tree.iter().all(|&t| t == 0));
}

#[test]
fn new_biome_is_added_and_paintable() {
    let mut ed = editor(Tool::Biome);
    let before = ed.world.biomes.len();
    let idx = add_biome(&mut ed).unwrap();
    assert_eq!(idx, before);
    assert_eq!(ed.world.biomes.len(), before + 1);
    assert_eq!(ed.biome, idx);
    // New biomes start as editable custom biomes, not locked vanilla ones.
    let row = &ed.world.biomes[idx];
    assert_eq!(row.key, "new_biome");
    assert_eq!(row.name, "New biome");
    assert!(!is_vanilla_biome(&row.key));
    assert!(ed.world.biomes[..before].iter().all(|b| b.id != row.id));

    // A second new biome gets a free key and id too.
    let idx2 = add_biome(&mut ed).unwrap();
    assert_ne!(ed.world.biomes[idx2].key, "new_biome");
    assert_ne!(ed.world.biomes[idx2].id, ed.world.biomes[idx].id);

    // Paint the new biome and check the map stores its index.
    ed.biome = idx2;
    ed.apply_dab(32.0, 32.0, 0.0);
    assert!(ed.world.biome.iter().any(|&b| b as usize == idx2));
}

#[test]
fn duplicate_biome_copies_the_style_under_an_editable_key() {
    let mut ed = editor(Tool::Biome);
    ed.world.biomes[0].style.trees = 42;
    ed.world.biomes[0].key = "plains".into();
    ed.biome = 0;
    let idx = duplicate_biome(&mut ed, 0).unwrap();
    assert_eq!(ed.biome, idx);
    assert_eq!(ed.world.biomes[idx].style.trees, 42);
    assert_eq!(ed.world.biomes[idx].name, "Plains copy");
    assert_eq!(ed.world.biomes[idx].key, "plains_copy");
    assert!(!is_vanilla_biome(&ed.world.biomes[idx].key));
}

#[test]
fn vanilla_keys_are_locked_and_custom_namespaces_are_not() {
    // Bare vanilla keys and full `minecraft:` names are fixed vanilla biomes.
    assert!(is_vanilla_biome("plains"));
    assert!(is_vanilla_biome("minecraft:plains"));
    assert!(is_vanilla_biome("windswept_hills"));
    // Custom keys and non-vanilla namespaces stay editable.
    assert!(!is_vanilla_biome("new_biome"));
    assert!(!is_vanilla_biome("mypack:meadow"));
    assert!(!is_vanilla_biome("mypack:plains"));

    assert_eq!(
        split_biome_key("plains"),
        ("minecraft".into(), "plains".into())
    );
    assert_eq!(
        split_biome_key("mypack:meadow"),
        ("mypack".into(), "meadow".into())
    );
    // `minecraft` is stored bare (the exporter adds it); other namespaces are kept.
    assert_eq!(join_biome_key("minecraft", "plains"), "plains");
    assert_eq!(join_biome_key(" mypack ", " meadow "), "mypack:meadow");
    assert_eq!(join_biome_key("", "plains"), "plains");
}

#[test]
fn vanilla_preset_sets_a_locked_key_and_a_free_id() {
    let mut ed = editor(Tool::Biome);
    let n = ed.world.biomes.len();
    // snowy_taiga (id 15) is not one of the default scene biomes.
    assert!(apply_vanilla_biome(
        &mut ed.world,
        0,
        "minecraft:snowy_taiga"
    ));
    assert_eq!(ed.world.biomes[0].key, "snowy_taiga");
    assert_eq!(ed.world.biomes[0].id, 15);
    assert!(is_vanilla_biome(&ed.world.biomes[0].key));
    // The preset uses the vanilla display name and exact vanilla colours.
    assert_eq!(ed.world.biomes[0].name, "Snowy Taiga");
    let snowy = vanilla_biome("snowy_taiga").unwrap();
    assert_eq!(ed.world.biomes[0].style.grass, snowy.grass);
    assert_eq!(ed.world.biomes[0].style.foliage, snowy.foliage);
    assert_eq!(ed.world.biomes[0].style.water, snowy.water);
    assert_eq!(ed.world.biomes[0].style.sky, snowy.sky);
    assert!(ed.world.biomes[0].style.features.is_empty());

    assert!(apply_vanilla_biome(&mut ed.world, 0, "minecraft:forest"));
    assert_eq!(ed.world.biomes[0].key, "forest");
    assert_eq!(ed.world.biomes[0].name, "Forest");
    assert_ne!(ed.world.biomes[0].id, 7);
    assert!(ed.world.biomes[1..]
        .iter()
        .all(|b| b.id != ed.world.biomes[0].id));
    // Every biome still has a distinct numeric id.
    let mut ids: Vec<u16> = ed.world.biomes.iter().map(|b| b.id).collect();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(ids.len(), ed.world.biomes.len());
    assert_eq!(ed.world.biomes.len(), n);
    // An unknown resource is ignored.
    assert!(!apply_vanilla_biome(&mut ed.world, 0, "mypack:meadow"));
}

#[test]
fn deleting_a_biome_remaps_painted_columns() {
    let mut ed = editor(Tool::Biome);
    let n = ed.world.biomes.len();
    let last = n - 1;
    // Every column uses the last biome: removing an earlier one shifts it down by one.
    ed.world.biome.iter_mut().for_each(|b| *b = last as u8);
    assert!(remove_biome(&mut ed, 0));
    assert_eq!(ed.world.biomes.len(), n - 1);
    assert!(ed.world.biome.iter().all(|&b| b as usize == last - 1));

    // Columns painted with the removed biome fall back to biome 0.
    ed.world.biome.iter_mut().for_each(|b| *b = 0);
    assert!(remove_biome(&mut ed, 0));
    assert!(ed.world.biome.iter().all(|&b| b == 0));
}

#[test]
fn cannot_delete_the_last_biome() {
    let mut ed = editor(Tool::Biome);
    while ed.world.biomes.len() > 1 {
        assert!(remove_biome(&mut ed, 0));
    }
    assert!(!remove_biome(&mut ed, 0));
    assert_eq!(ed.world.biomes.len(), 1);
}

#[test]
fn cave_presets_fill_the_selected_biome() {
    let mut ed = editor(Tool::Biome);
    let n = ed.world.biomes.len();
    let sel = 0;

    // Lush caves become the real vanilla biome: fixed key/id, moss floor and a Y range.
    apply_cave_preset(&mut ed.world, sel, CavePreset::LushCaves).unwrap();
    let row = &ed.world.biomes[sel];
    assert_eq!(row.key, "lush_caves");
    assert_eq!(row.id, 50);
    assert!(row.style.under.enabled);
    assert_eq!(row.style.under.floor, "MOSS_BLOCK");
    assert_eq!(row.style.under.coverage, 65);
    assert_eq!((row.style.under.min_y, row.style.under.max_y), (-64, 32));

    // Dripstone caves keep id 49 and a dripstone floor.
    apply_cave_preset(&mut ed.world, sel, CavePreset::DripstoneCaves).unwrap();
    let row = &ed.world.biomes[sel];
    assert_eq!(row.key, "dripstone_caves");
    assert_eq!(row.id, 49);
    assert_eq!(row.style.under.floor, "DRIPSTONE_BLOCK");
    assert_eq!(row.style.under.max_y, 40);

    // The deep dark is a custom deep_dark biome restricted to the deepslate layer.
    apply_cave_preset(&mut ed.world, sel, CavePreset::DeepDark).unwrap();
    let row = &ed.world.biomes[sel];
    assert_eq!(row.key, "deep_dark");
    assert!(row.style.under.enabled);
    assert_eq!((row.style.under.min_y, row.style.under.max_y), (-64, -8));

    // Blank only enables the placement and leaves the rest of the biome alone.
    apply_cave_preset(&mut ed.world, sel, CavePreset::Custom).unwrap();
    let row = &ed.world.biomes[sel];
    assert_eq!(row.key, "deep_dark");
    assert!(row.style.under.enabled);
    assert_eq!(row.style.under.floor, "STONE");

    // No biome is added: the preset filled the selected one.
    assert_eq!(ed.world.biomes.len(), n);
}

#[test]
fn add_underground_biome_appends_a_preset_biome() {
    let mut ed = editor(Tool::Biome);
    let n = ed.world.biomes.len();
    let idx = add_underground_biome(&mut ed, CavePreset::DripstoneCaves).unwrap();
    assert_eq!(ed.world.biomes.len(), n + 1);
    assert_eq!(idx, n);
    let row = &ed.world.biomes[idx];
    assert_eq!(row.key, "dripstone_caves");
    assert!(row.style.under.enabled);
    assert_eq!(BiomeTab::Underground, ed.biome_tab);
    assert_eq!(ed.biome, idx);
}

// -- global operations + layers along the editor boundary ---------------

#[test]
fn op_resize_keeps_layers_and_undo_restores_size() {
    let mut ed = editor(Tool::Height);
    // Add a layer and paint a height stroke into it.
    ed.layer_act(LayerPanelAct::Add);
    assert_eq!(ed.layers.len(), 1);
    ed.apply_dab(20.0, 20.0, 0.0);
    let painted = ed.layers.layers[0].height_at(20 * 64 + 20);
    assert!(painted.abs() > 0.5, "height delta {painted}");
    let h0 = ed.world.heights[20 * 64 + 20];
    assert!(
        (h0 - 70.0).abs() > 0.5,
        "composite did not show the stroke: {h0}"
    );

    // Resize bigger: the map carries layers, the old painter column stays at its new index.
    let spec = ResizeSpec {
        width: 96,
        height: 64,
        offset_x: 0,
        offset_z: 0,
        fill: FillMode::Constant,
        fill_height: 50,
        fill_material: 3,
        fill_biome: 1,
    };
    ed.op_resize(&spec).unwrap();
    assert_eq!((ed.world.width, ed.world.height), (96, 64));
    assert_eq!(ed.layers.len(), 1);
    let k_new = 20 * 96 + 20;
    assert!(ed.layers.layers[0].height_at(k_new as u32).abs() > 0.5);
    assert!((ed.world.heights[k_new] - 70.0).abs() > 0.5);
    // The grown area (x >= 64) is the constant fill in the base map.
    assert_eq!(ed.base_world().heights[20 * 96 + 80], 50.0);
    assert_eq!(ed.world.heights[20 * 96 + 80], 50.0);

    // Undo restores size, base map and the live layer stack.
    assert!(ed.undo());
    assert_eq!((ed.world.width, ed.world.height), (64, 64));
    assert_eq!(ed.layers.len(), 1);
    assert!(ed.layers.layers[0].height_at(20 * 64 + 20).abs() > 0.5);
    assert!(ed.undo(), "second undo removes the layer add");
    assert_eq!(ed.layers.len(), 0);
    assert!(!ed.layers_shown());
}

#[test]
fn layer_water_and_material_strokes_composite_over_the_base() {
    let mut ed = editor(Tool::Water);
    ed.layer_act(LayerPanelAct::Add);
    ed.water_level = 90.0;
    ed.water_mode = WaterMode::Fill;
    ed.apply_dab(32.0, 32.0, 0.0);
    let k = 32 * 64 + 32;
    assert!(
        ed.layers.layers[0].water.contains_key(&(k as u32)),
        "water stroke did not land in the layer"
    );
    assert!(
        ed.world.water[k] > 70.5,
        "composite water = {}",
        ed.world.water[k]
    );
    // The base stays dry: hiding the layer removes the water.
    ed.layer_act(LayerPanelAct::SetVisible(0, false));
    assert!(
        ed.world.water[k] <= 70.0,
        "hidden layer still visible: {}",
        ed.world.water[k]
    );
    ed.layer_act(LayerPanelAct::SetVisible(0, true));

    // Material stroke into a second layer over the active one.
    ed.layer_act(LayerPanelAct::Add);
    assert_eq!(ed.layers.len(), 2);
    ed.tool = Tool::Material;
    ed.material = 3;
    ed.apply_dab(10.0, 10.0, 0.0);
    let km = 10 * 64 + 10;
    assert_eq!(ed.world.mat[km], 3);
    assert_eq!(ed.layers.layers[1].materials.get(&(km as u32)), Some(&3));
    // Opacity 0 on the top layer shows the layer below / the base.
    ed.layer_act(LayerPanelAct::SetOpacity(1, 0.0, true));
    assert_ne!(ed.world.mat[km], 3);
    ed.layer_act(LayerPanelAct::SetOpacity(1, 1.0, true));
    assert_eq!(ed.world.mat[km], 3);
}

#[test]
fn op_cut_crop_and_close_gap_preserve_layers() {
    let mut ed = editor(Tool::Material);
    ed.layer_act(LayerPanelAct::Add);
    ed.material = 2;
    ed.apply_dab(48.0, 30.0, 0.0);
    let painted = |ed: &Editor, w: u32, x: u32, z: u32| {
        ed.layers.layers[0].materials.contains_key(&(z * w + x))
    };
    assert!(!ed.layers.layers[0].materials.is_empty());

    // Crop to the right half (x 32..64): the paint at x=48 moves to x=16.
    ed.op_cut(ops::Rect::new(32, 0, 64, 64), ops::CutMode::Crop, false, 70)
        .unwrap();
    assert_eq!((ed.world.width, ed.world.height), (32, 64));
    assert_eq!(ed.world.mat[30 * 32 + 16], 2);
    assert!(painted(&ed, 32, 16, 30));
    assert!(ed.undo());
    assert_eq!((ed.world.width, ed.world.height), (64, 64));

    // CloseGap a 16-wide vertical band at x 24..40: paint right of the band slides left.
    ed.op_cut(
        ops::Rect::new(24, 0, 40, 64),
        ops::CutMode::CloseGap,
        false,
        70,
    )
    .unwrap();
    assert_eq!((ed.world.width, ed.world.height), (48, 64));
    assert_eq!(ed.world.mat[30 * 48 + 32], 2, "paint should slide 16 left");
    assert!(painted(&ed, 48, 32, 30));
    // The band itself is gone.
    let band_col = 30 * 48 + 20;
    assert_ne!(ed.world.mat[band_col], 2);
    assert!(!ed.layers.layers[0].materials.values().any(|_| false));
    assert!(ed.undo());
    assert_eq!((ed.world.width, ed.world.height), (64, 64));
    assert!(painted(&ed, 64, 48, 30));
}

#[test]
fn op_cut_chunks_is_one_undo_step_and_carries_layers() {
    let mut ed = editor(Tool::Material);
    ed.layer_act(LayerPanelAct::Add);
    // Paint in chunk (3,1) and chunk (1,1) on a 64 x 64 map (4 x 4 chunks).
    ed.layers.layers[0].materials.insert(30 * 64 + 48, 2);
    ed.layers.layers[0].materials.insert(30 * 64 + 20, 3);
    ed.refresh_layers();
    let paints = |ed: &Editor, k: u32| ed.layers.layers[0].materials.contains_key(&k);

    // Fill hole on a free-shape selection: chunks (3,1) and (0,0).
    let mut sel = ops::ChunkSel::for_map(64, 64);
    sel.set(3, 1, true);
    sel.set(0, 0, true);
    let undos = ed.undo.len();
    ed.op_cut_chunks(&sel, ops::CutMode::FillHole, 55).unwrap();
    assert_eq!(ed.undo.len(), undos + 1, "cut must be a single undo step");
    assert_eq!((ed.world.width, ed.world.height), (64, 64));
    assert_eq!(ed.base_world().heights[30 * 64 + 48], 55.0);
    assert_eq!(ed.base_world().heights[30 * 64 + 20], 70.0);
    assert!(
        !paints(&ed, 30 * 64 + 48),
        "paint in a removed chunk is gone"
    );
    assert!(paints(&ed, 30 * 64 + 20), "paint outside the cut stays");
    assert!(ed.undo());
    assert_eq!(ed.base_world().heights[30 * 64 + 48], 70.0);
    assert!(paints(&ed, 30 * 64 + 48));

    let mut band = ops::ChunkSel::for_map(64, 64);
    band.set_chunk_rect(1, 0, 2, 4);
    ed.op_cut_chunks(&band, ops::CutMode::CloseGap, 70).unwrap();
    assert_eq!((ed.world.width, ed.world.height), (48, 64));
    assert!(paints(&ed, 30 * 48 + 32), "paint should slide 16 left");
    assert_eq!(ed.world.mat[30 * 48 + 32], 2);
    assert!(ed.undo());
    assert_eq!((ed.world.width, ed.world.height), (64, 64));
    assert!(paints(&ed, 30 * 64 + 48));
    assert_eq!(ed.world.mat[30 * 64 + 48], 2);

    // Non-rectangular Close gap is refused without leaving an undo step behind.
    let mut free = ops::ChunkSel::for_map(64, 64);
    free.set(0, 0, true);
    free.set(1, 0, true);
    free.set(0, 1, true);
    let undos = ed.undo.len();
    assert!(ed.op_cut_chunks(&free, ops::CutMode::CloseGap, 70).is_err());
    assert_eq!(ed.undo.len(), undos);
    // Inverting a single-chunk selection selects the other 15 chunks (still not a rectangle).
    free.clear();
    free.set(1, 1, true);
    free.invert();
    assert_eq!(free.count(), 15);
    assert!(free.as_rect().is_none());
}

#[test]
fn op_cut_and_resize_cuts_first_then_resizes_as_one_undo_step() {
    let mut ed = editor(Tool::Material);
    ed.layer_act(LayerPanelAct::Add);
    ed.layers.layers[0].materials.insert(5 * 64 + 5, 2); // chunk (0,0) - cut
    ed.layers.layers[0].materials.insert(20 * 64 + 20, 3); // chunk (1,1) - kept
    ed.refresh_layers();
    let paints = |ed: &Editor, k: u32| ed.layers.layers[0].materials.contains_key(&k);

    let mut sel = ops::ChunkSel::for_map(64, 64);
    sel.set(0, 0, true);
    let spec = ResizeSpec {
        width: 32,
        height: 32,
        offset_x: 0,
        offset_z: 0,
        fill: FillMode::Clamp,
        fill_height: 70,
        fill_material: 0,
        fill_biome: 0,
    };
    let undos = ed.undo.len();
    ed.op_cut_and_resize(&sel, ops::CutMode::FillHole, 55, &spec)
        .unwrap();
    assert_eq!(ed.undo.len(), undos + 1, "cut + resize is one undo step");
    assert_eq!((ed.world.width, ed.world.height), (32, 32));
    // Chunk (0,0) was flattened to 55 before the resize kept the top-left 32 x 32.
    assert_eq!(ed.base_world().heights[5 * 32 + 5], 55.0);
    assert_eq!(ed.base_world().heights[20 * 32 + 20], 70.0);
    assert!(!paints(&ed, 5 * 32 + 5), "paint in the cut chunk is gone");
    assert!(paints(&ed, 20 * 32 + 20), "paint in the kept area stays");

    // One undo restores both the cut and the resize (size, height and layer paint).
    assert!(ed.undo());
    assert_eq!((ed.world.width, ed.world.height), (64, 64));
    assert_eq!(ed.base_world().heights[5 * 64 + 5], 70.0);
    assert!(paints(&ed, 5 * 64 + 5));
    assert!(paints(&ed, 20 * 64 + 20));

    // With an empty selection the op is a plain resize.
    let empty = ops::ChunkSel::for_map(64, 64);
    let spec48 = ResizeSpec {
        width: 48,
        height: 48,
        ..spec.clone()
    };
    ed.op_cut_and_resize(&empty, ops::CutMode::FillHole, 55, &spec48)
        .unwrap();
    assert_eq!((ed.world.width, ed.world.height), (48, 48));
    assert_eq!(ed.base_world().heights[5 * 48 + 5], 70.0);
    assert!(paints(&ed, 5 * 48 + 5));

    // Cutting every chunk is refused before any undo snapshot is taken.
    let mut all = ops::ChunkSel::for_map(48, 48);
    all.select_all();
    let undos = ed.undo.len();
    assert!(ed
        .op_cut_and_resize(&all, ops::CutMode::FillHole, 55, &spec48)
        .is_err());
    assert_eq!(ed.undo.len(), undos);
}

#[test]
fn op_global_edits_the_base_under_layers_and_undoes() {
    let mut ed = editor(Tool::Height);
    // Build a spike in the base map.
    for z in 30..34 {
        for x in 30..34 {
            ed.world.heights[z * 64 + x] = 120.0;
        }
    }
    let before = ed.world.heights.clone();
    ed.op_global(GlobalOp::Smooth, 4.0, 1).unwrap();
    let peak = ed.world.heights[31 * 64 + 31];
    assert!(peak < 115.0, "smooth did not lower the spike: {peak}");
    assert_ne!(before, ed.world.heights);
    assert!(ed.undo());
    assert_eq!(ed.world.heights, before);
}

fn river_deltas_for_test(water: f32, mat: u8) -> merna_build::rivers::RiverDeltas {
    use merna_build::rivers::{RiverDeltas, RiverStats};
    let mut d = RiverDeltas::default();
    // A 10-cell channel on row 5: cells 10..15 carry water, 15..20 are a dry bed.
    for x in 10..20u32 {
        let i = 5 * 64 + x;
        d.heights.push((i, 60.0));
        d.water.push((i, if x < 15 { water } else { f32::NAN }));
        d.mat.push((i, mat));
        d.biome.push((i, 3));
    }
    d.stats = RiverStats {
        water_cells: 5,
        stream_bed_cells: 5,
        ..Default::default()
    };
    d
}

#[test]
fn op_river_apply_is_one_undo_step_per_dialog_session() {
    let mut ed = editor(Tool::Height);
    ed.dlg_river = Some(crate::river::RiverDialog::new(
        &egui::Context::default(),
        &ed.saved_dir,
    ));
    let before = (
        ed.world.heights.clone(),
        ed.world.water.clone(),
        ed.world.mat.clone(),
        ed.world.biome.clone(),
    );
    ed.op_river_apply(&river_deltas_for_test(61.0, 2));
    assert_eq!(ed.world.heights[5 * 64 + 10], 60.0);
    assert_eq!(ed.world.water[5 * 64 + 10], 61.0);
    // Dry stream bed cells are not water: their water level sits at the new ground.
    assert_eq!(ed.world.water[5 * 64 + 16], 60.0);
    assert_eq!(ed.world.mat[5 * 64 + 10], 2);
    assert_eq!(ed.world.biome[5 * 64 + 10], 3);
    assert_eq!(ed.undo.len(), 1);
    ed.op_river_apply(&river_deltas_for_test(62.0, 4));
    assert_eq!(ed.world.water[5 * 64 + 10], 62.0);
    assert_eq!(ed.world.mat[5 * 64 + 10], 4);
    assert_eq!(ed.undo.len(), 1);
    // The single undo step restores the map as it was before the first Apply.
    assert!(ed.undo());
    assert_eq!(ed.world.heights, before.0);
    assert_eq!(ed.world.water, before.1);
    assert_eq!(ed.world.mat, before.2);
    assert_eq!(ed.world.biome, before.3);
}

#[test]
fn op_river_apply_edits_the_base_under_layers() {
    let mut ed = editor(Tool::Height);
    ed.dlg_river = Some(crate::river::RiverDialog::new(
        &egui::Context::default(),
        &ed.saved_dir,
    ));
    ed.layer_act(LayerPanelAct::Add);
    assert!(ed.base.is_some());
    let base_row_before: Vec<f32> = (10..20)
        .map(|x| ed.base.as_ref().unwrap().heights[5 * 64 + x])
        .collect();
    let rev = ed.layer_rev;
    ed.op_river_apply(&river_deltas_for_test(61.0, 2));
    let base = ed.base.as_ref().unwrap();
    for x in 10..20usize {
        assert_eq!(base.heights[5 * 64 + x], 60.0);
        assert_eq!(base.mat[5 * 64 + x], 2);
    }
    assert_ne!(
        (10..20)
            .map(|x| base.heights[5 * 64 + x])
            .collect::<Vec<f32>>(),
        base_row_before
    );
    // The composite was refreshed and the views were told to redraw.
    assert!(rev != ed.layer_rev);
    assert_eq!(ed.world.heights[5 * 64 + 10], 60.0);
    assert!(ed.undo());
    assert_eq!(ed.layers.len(), 1);
    assert_eq!(
        (10..20)
            .map(|x| ed.base.as_ref().unwrap().heights[5 * 64 + x])
            .collect::<Vec<f32>>(),
        base_row_before
    );
}

#[test]
fn saving_bakes_layers_and_loading_keeps_the_scene_self_contained() {
    let mut ed = editor(Tool::Height);
    ed.layer_act(LayerPanelAct::Add);
    ed.apply_dab(16.0, 16.0, 0.0);
    ed.layer_act(LayerPanelAct::Add);
    ed.tool = Tool::Material;
    ed.material = 4;
    ed.apply_dab(48.0, 48.0, 0.0);
    let shown_peak = ed.world.heights[16 * 64 + 16];
    let shown_mat = ed.world.mat[48 * 64 + 48];
    assert_eq!(ed.layers.len(), 2);
    assert!(shown_peak > 70.5, "height stroke shown: {shown_peak}");

    let dir = std::env::temp_dir().join(format!("merna_layers_bake_test_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();

    let merged = ed.bake_layers_for_save();
    assert_eq!(merged, 2);
    assert!(!ed.layers_shown());
    assert!(ed.layers.is_empty());
    ed.world.save(&dir).unwrap();
    let back = WorldMap::load(&dir).unwrap();
    assert!(
        back.layers.is_none(),
        "layers must not persist in meta.json"
    );
    // 8-bit PNG quantisation rounds heights slightly, so compare with a small tolerance.
    assert!(
        (back.heights[16 * 64 + 16] - shown_peak).abs() < 0.1,
        "baked height {} vs shown {shown_peak}",
        back.heights[16 * 64 + 16]
    );
    assert_eq!(back.mat[48 * 64 + 48], shown_mat);

    // Export stages a baked copy without destroying the editor's live layers.
    let mut ed2 = editor(Tool::Height);
    ed2.layer_act(LayerPanelAct::Add);
    ed2.apply_dab(16.0, 16.0, 0.0);
    let peak2 = ed2.world.heights[16 * 64 + 16];
    let (stage, baked) = ed2.baked_save_map();
    assert_eq!(baked, 1);
    assert!(stage.layers.is_none());
    assert!(
        (stage.heights[16 * 64 + 16] - peak2).abs() < 0.1,
        "staged height {} vs shown {peak2}",
        stage.heights[16 * 64 + 16]
    );
    // The editor itself still has the layer live and shown.
    assert_eq!(ed2.layers.len(), 1);
    assert!(ed2.layers_shown());
    stage.save(&dir).unwrap();
    let staged = WorldMap::load(&dir).unwrap();
    assert!(staged.layers.is_none());
    assert!(
        (staged.heights[16 * 64 + 16] - peak2).abs() < 0.1,
        "staged reload {} vs shown {peak2}",
        staged.heights[16 * 64 + 16]
    );
    let _ = std::fs::remove_dir_all(&dir);
}
#[test]
fn layer_merge_and_duplicate_round_trip() {
    let mut ed = editor(Tool::Height);
    ed.layer_act(LayerPanelAct::Add);
    ed.apply_dab(20.0, 20.0, 0.0);
    let peak = ed.world.heights[20 * 64 + 20];
    ed.layer_act(LayerPanelAct::Duplicate(0));
    assert_eq!(ed.layers.len(), 2);
    // Two identical layers add up: the composite is taller than one.
    assert!(ed.world.heights[20 * 64 + 20] > peak + 0.5);
    // Merging all visible layers bakes both into the base and empties the stack.
    ed.layer_act(LayerPanelAct::MergeAll);
    assert_eq!(ed.layers.len(), 0);
    assert!(!ed.layers_shown());
    assert!(ed.world.heights[20 * 64 + 20] > peak + 0.5);
    // The merge was one undo step.
    assert!(ed.undo());
    assert_eq!(ed.layers.len(), 2);
}

#[test]
fn custom_mask_limits_painted_area() {
    let path = std::env::temp_dir().join(format!("merna_custom_{}.png", std::process::id()));
    let px = [255u8, 0, 255, 0];
    merna_core::png::write_gray_png(&path, 2, 2, &px).unwrap();
    let mask = crate::brush::load_mask(&path).unwrap();
    let _ = std::fs::remove_file(&path);
    let mut ed = editor(Tool::Height);
    ed.brushes = vec![mask];
    ed.radius = 16.0;
    ed.height_step = 1.0;
    ed.pattern = Pattern::Custom(0);
    let before = ed.world.heights.clone();
    ed.apply_dab(32.0, 32.0, 0.0);
    let mut left = 0;
    let mut right = 0;
    for z in 16..48 {
        for x in 16..48 {
            let i = z * 64 + x;
            let changed = (ed.world.heights[i] - before[i]).abs() > 1e-4;
            if changed && x < 32 {
                left += 1;
            }
            if changed && x >= 32 {
                right += 1;
            }
        }
    }
    assert!(left > 100, "masked half should paint, got {left}");
    assert_eq!(right, 0, "empty half must stay untouched, got {right}");
}

#[test]
fn randomize_rotates_custom_mask_orientation() {
    let path = std::env::temp_dir().join(format!("merna_half_{}.png", std::process::id()));
    let w = 8usize;
    let mut px = vec![0u8; w * w];
    for y in 0..w {
        for x in 0..w {
            if x < w / 2 {
                px[y * w + x] = 255;
            }
        }
    }
    merna_core::png::write_gray_png(&path, w as u32, w as u32, &px).unwrap();
    let plain = crate::brush::load_mask(&path).unwrap();
    let rotated = crate::brush::load_mask(&path).unwrap();
    let _ = std::fs::remove_file(&path);

    let mut ed = editor(Tool::Height);
    ed.brushes = vec![plain];
    ed.radius = 16.0;
    ed.height_step = 1.0;
    ed.pattern = Pattern::Custom(0);
    let before = ed.world.heights.clone();
    ed.brush_randomize = false;
    ed.apply_dab(32.0, 32.0, 0.0);
    let right_plain = (16..48)
        .flat_map(|z| (32..48).map(move |x| z * 64 + x))
        .filter(|&i| (ed.world.heights[i] - before[i]).abs() > 1e-4)
        .count();
    assert_eq!(
        right_plain, 0,
        "left-half mask must stay left when not randomized"
    );

    let mut ed = editor(Tool::Height);
    ed.brushes = vec![rotated];
    ed.radius = 16.0;
    ed.height_step = 1.0;
    ed.pattern = Pattern::Custom(0);
    ed.brush_randomize = true;
    ed.rng = 1;
    let before = ed.world.heights.clone();
    ed.apply_dab(32.0, 32.0, 0.0);
    let right_rot = (16..48)
        .flat_map(|z| (32..48).map(move |x| z * 64 + x))
        .filter(|&i| (ed.world.heights[i] - before[i]).abs() > 1e-4)
        .count();
    assert!(
        right_rot > 0,
        "randomized mask should rotate across the centre"
    );
}

#[test]
fn scatter_offsets_dabs_within_radius() {
    let mut ed = editor(Tool::Height);
    ed.radius = 12.0;
    ed.height_step = 1.0;
    ed.pattern = Pattern::Round;
    ed.brush_scatter_pct = 100.0;
    ed.rng = 1;
    let before = ed.world.heights.clone();
    ed.apply_dab(32.0, 32.0, 0.0);
    let (mut sx, mut sy, mut n) = (0.0f32, 0.0f32, 0.0f32);
    for z in 0..64 {
        for x in 0..64 {
            let i = z * 64 + x;
            let changed = (ed.world.heights[i] - before[i]).abs() > 1e-4;
            if changed {
                sx += x as f32 + 0.5;
                sy += z as f32 + 0.5;
                n += 1.0;
            }
        }
    }
    assert!(n > 0.0, "scattered dab should paint");
    let (cx, cy) = (sx / n, sy / n);
    let offset = ((cx - 32.0).powi(2) + (cy - 32.0).powi(2)).sqrt();
    assert!(
        offset > 1.0,
        "scattered dab should shift away from centre, got {offset}"
    );
    let far = (cx - 32.0).abs().max((cy - 32.0).abs());
    assert!(
        far <= 24.0,
        "scatter must stay within the brush radius reach"
    );
}

#[test]
fn spread_stamps_multiple_copies_per_dab() {
    let mut ed = editor(Tool::Height);
    ed.radius = 8.0;
    ed.height_step = 1.0;
    ed.pattern = Pattern::Round;
    ed.brush_scatter_pct = 100.0;
    ed.rng = 7;
    let before = ed.world.heights.clone();
    ed.brush_spread = 1;
    ed.apply_dab(32.0, 32.0, 0.0);
    let single: f32 = ed
        .world
        .heights
        .iter()
        .zip(&before)
        .map(|(a, b)| (a - b).abs())
        .sum();

    let mut ed = editor(Tool::Height);
    ed.radius = 8.0;
    ed.height_step = 1.0;
    ed.pattern = Pattern::Round;
    ed.brush_scatter_pct = 100.0;
    ed.rng = 7;
    ed.brush_spread = 8;
    ed.apply_dab(32.0, 32.0, 0.0);
    let spread: f32 = ed
        .world
        .heights
        .iter()
        .zip(&before)
        .map(|(a, b)| (a - b).abs())
        .sum();
    assert!(
        spread > single * 2.0,
        "spread should stamp more paint per dab: single={single} spread={spread}"
    );
}

#[test]
fn spread_without_scatter_spreads_over_the_brush_area() {
    let mut ed = editor(Tool::Height);
    ed.radius = 8.0;
    ed.height_step = 1.0;
    ed.pattern = Pattern::Round;
    ed.rng = 3;
    ed.brush_spread = 8;
    ed.brush_scatter_pct = 0.0;
    let before = ed.world.heights.clone();
    ed.apply_dab(32.0, 32.0, 0.0);
    let max_dx = (0..64)
        .flat_map(|z| (0..64).map(move |x| (x, z)))
        .filter(|&(x, z)| (ed.world.heights[z * 64 + x] - before[z * 64 + x]).abs() > 1e-4)
        .map(|(x, _)| (x as i32 - 32).abs())
        .max()
        .unwrap_or(0);
    assert!(
        max_dx > 8,
        "spread copies should land outside the plain radius, max dx={max_dx}"
    );
}
