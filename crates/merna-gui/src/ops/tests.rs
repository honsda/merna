use super::*;
use crate::world::WorldMap;

fn h_at(w: &WorldMap, x: u32, z: u32) -> f32 {
    w.heights[w.index(x, z)]
}

fn set_h(w: &mut WorldMap, x: u32, z: u32, v: f32) {
    let i = w.index(x, z);
    w.heights[i] = v;
}

fn flat(w: u32, h: u32) -> WorldMap {
    WorldMap::new_flat("t", "T", w, h, 64, 0, 0)
}

#[test]
fn resize_grow_copies_and_fills_new_columns() {
    let mut base = flat(8, 6);
    for z in 0..6u32 {
        for x in 0..8u32 {
            let i = base.index(x, z);
            base.heights[i] = (60 + x + z * 10) as f32;
            base.mat[i] = (x % 3) as u8;
            base.biome[i] = (z % 2) as u8;
            base.tree[i] = if x == 7 { 2 } else { 0 };
        }
    }
    // Grow 4 blocks on the right and 2 on the top: old top-left moves to (0, 2).
    let spec = ResizeSpec {
        width: 12,
        height: 8,
        offset_x: 0,
        offset_z: 2,
        fill: FillMode::Clamp,
        fill_height: 64,
        fill_material: 5,
        fill_biome: 1,
    };
    let out = resize(&base, &spec).unwrap();
    assert_eq!((out.width, out.height), (12, 8));
    for z in 0..6u32 {
        for x in 0..8u32 {
            let s = base.index(x, z);
            let d = out.index(x, z + 2);
            assert_eq!(out.heights[d], base.heights[s]);
            assert_eq!(out.mat[d], base.mat[s]);
            assert_eq!(out.biome[d], base.biome[s]);
            assert_eq!(out.tree[d], base.tree[s]);
        }
    }
    // The right strip stretches the last existing column of each row.
    for z in 2..8u32 {
        assert_eq!(h_at(&out, 11, z), h_at(&base, 7, z - 2));
    }
    // New rows above the old map stretch the top row of the old map (clamp fill).
    for x in 0..8u32 {
        assert_eq!(h_at(&out, x, 0), h_at(&base, x, 0));
    }
    for x in 8..12u32 {
        assert_eq!(h_at(&out, x, 0), h_at(&base, 7, 0));
    }
    // Tile fill repeats the map.
    let t = resize(
        &base,
        &ResizeSpec {
            fill: FillMode::Tile,
            ..spec
        },
    )
    .unwrap();
    for x in 0..12u32 {
        // Row 0 of the new map is 2 rows above the old map: -2 mod 6 = 4.
        let expect = h_at(&base, x % 8, 4);
        assert_eq!(h_at(&t, x, 0), expect);
    }
    // FillMode::Constant leaves new columns at the fill height/material.
    let c = resize(
        &base,
        &ResizeSpec {
            fill: FillMode::Constant,
            ..spec
        },
    )
    .unwrap();
    assert_eq!(h_at(&c, 11, 3), 64.0);
    assert_eq!(c.mat[c.index(11, 3)], 5);
}

#[test]
fn resize_crop_centred_and_shift_structures() {
    let mut w = flat(10, 10);
    for z in 0..10u32 {
        for x in 0..10u32 {
            set_h(&mut w, x, z, (x + z) as f32);
        }
    }
    let st = merna_core::meta::StructureDef {
        key: "k".into(),
        x: 8,
        z: 2,
        offset: 0,
    };
    w.structures.push(st);
    let spec = ResizeSpec::crop(&w, 6, 6);
    let out = resize(&w, &spec).unwrap();
    assert_eq!(out.width, 6);
    // Crop is centred: old (2,2) lands at (0,0).
    for z in 0..6u32 {
        for x in 0..6u32 {
            assert_eq!(h_at(&out, x, z), ((x + 2) + (z + 2)) as f32);
        }
    }
    // The structure at old (8, 2) is clamped into the 6x6 crop: old (2,2) was its corner.
    assert_eq!(out.structures[0].x, 5);
    assert_eq!(out.structures[0].z, 0);
    // Invalid sizes are refused.
    assert!(resize(
        &w,
        &ResizeSpec {
            width: 0,
            ..spec.clone()
        }
    )
    .is_err());
    assert!(resize(
        &w,
        &ResizeSpec {
            width: MAX_SIDE + 1,
            height: 1,
            ..spec
        }
    )
    .is_err());
}

#[test]
fn scale_doubles_exactly_and_halves_smoothly() {
    let mut w = flat(4, 4);
    for z in 0..4u32 {
        for x in 0..4u32 {
            let i = w.index(x, z);
            w.heights[i] = (10 * x + z) as f32;
            w.mat[i] = (x % 3) as u8;
        }
    }
    let up = scale(&w, 8, 8).unwrap();
    for z in 0..4u32 {
        for x in 0..4u32 {
            let s = w.index(x, z);
            for dz in 0..2u32 {
                for dx in 0..2u32 {
                    let d = up.index(x * 2 + dx, z * 2 + dz);
                    assert_eq!(up.heights[d], w.heights[s]);
                    assert_eq!(up.mat[d], w.mat[s]);
                    assert_eq!(up.biome[d], w.biome[s]);
                }
            }
        }
    }
    let down = scale(&w, 2, 2).unwrap();
    assert_eq!((down.width, down.height), (2, 2));
    for &h in &down.heights {
        assert!((0.0..=170.0).contains(&h), "{h}");
    }
    assert!(scale(&w, 0, 4).is_err());
}

#[test]
fn cut_closes_gap_fills_hole_and_crops() {
    let mut w = flat(16, 16);
    for z in 0..16u32 {
        for x in 0..16u32 {
            let i = w.index(x, z);
            w.heights[i] = (z * 16 + x) as f32;
            w.tree[i] = if x == 2 && z == 2 { 1 } else { 0 };
        }
    }
    let s = merna_core::meta::StructureDef {
        key: "k".into(),
        x: 6,
        z: 1,
        offset: 0,
    };
    let inside = merna_core::meta::StructureDef {
        key: "k".into(),
        x: 5,
        z: 5,
        offset: 0,
    };
    w.structures.push(s);
    w.structures.push(inside);

    // Interior cut [4,8) x [4,8): the map shrinks to 12x12 and blocks right/below slide in.
    let r = Rect::new(4, 4, 8, 8);
    let out = cut_region(&w, r, CutMode::CloseGap, 64.0).unwrap();
    assert_eq!((out.width, out.height), (12, 12));
    // Row 5 is below the cut rows, so it pulls from old row 9; column 4 pulls from old column 8.
    assert_eq!(h_at(&out, 4, 5), h_at(&w, 8, 9));
    assert_eq!(h_at(&out, 5, 4), h_at(&w, 9, 8));
    assert_eq!(h_at(&out, 5, 5), h_at(&w, 9, 9));
    assert_eq!(h_at(&out, 2, 2), h_at(&w, 2, 2));
    assert_eq!(out.tree[out.index(2, 2)], 1);
    assert_eq!(out.structures.len(), 1);
    assert_eq!(out.structures[0].x, 6);
    assert_eq!(out.structures[0].z, 1);

    // A band spanning the full width removes only those rows (the map gets shorter).
    let band = cut_region(&w, Rect::new(0, 5, 16, 9), CutMode::CloseGap, 64.0).unwrap();
    assert_eq!((band.width, band.height), (16, 12));
    assert_eq!(h_at(&band, 3, 5), h_at(&w, 3, 9));
    assert_eq!(h_at(&band, 3, 4), h_at(&w, 3, 4));

    // Cut touching the right edge shrinks the width.
    let e = cut_region(&w, Rect::new(12, 0, 16, 16), CutMode::CloseGap, 64.0).unwrap();
    assert_eq!((e.width, e.height), (12, 16));
    assert_eq!(h_at(&e, 11, 3), h_at(&w, 11, 3));

    // Cut touching the bottom edge shrinks the height.
    let b = cut_region(&w, Rect::new(0, 10, 16, 16), CutMode::CloseGap, 64.0).unwrap();
    assert_eq!((b.width, b.height), (16, 10));

    // Fill mode keeps the size and flattens the hole.
    let f = cut_region(&w, Rect::new(2, 2, 6, 6), CutMode::FillHole, 40.0).unwrap();
    assert_eq!((f.width, f.height), (16, 16));
    for z in 2..6u32 {
        for x in 2..6u32 {
            assert_eq!(h_at(&f, x, z), 40.0);
            assert_eq!(f.mat[f.index(x, z)], 0);
        }
    }
    assert_eq!(h_at(&f, 7, 7), h_at(&w, 7, 7));

    // Crop keeps only the rectangle and shifts its origin to (0,0).
    let c = cut_region(&w, Rect::new(4, 6, 10, 12), CutMode::Crop, 64.0).unwrap();
    assert_eq!((c.width, c.height), (6, 6));
    for z in 0..6u32 {
        for x in 0..6u32 {
            assert_eq!(h_at(&c, x, z), h_at(&w, x + 4, z + 6));
        }
    }
}

#[test]
fn cut_chunk_aligned_snaps_outward_and_rejects_everything() {
    let r = Rect::new(17, 3, 30, 31).chunk_aligned();
    assert_eq!(r, Rect::new(16, 0, 32, 32));
    assert_eq!(chunks_in(r), 2);
    let w = flat(32, 32);
    assert!(cut_region(&w, Rect::new(0, 0, 32, 32), CutMode::CloseGap, 64.0).is_err());
    assert!(cut_region(&w, Rect::new(32, 0, 32, 5), CutMode::CloseGap, 64.0).is_err());
    assert!(cut_region(&w, Rect::new(0, 0, 0, 5), CutMode::Crop, 64.0).is_err());
}

#[test]
fn chunk_selection_invert_bbox_and_rect() {
    let mut s = ChunkSel::new(5, 3);
    assert!(s.is_empty() && !s.is_all() && s.as_rect().is_none());
    s.set(1, 1, true);
    s.set(3, 0, true);
    assert_eq!(s.count(), 2);
    assert_eq!(s.chunk_bbox(), Some(Rect::new(1, 0, 4, 2)));
    assert!(s.as_rect().is_none());
    s.invert();
    assert_eq!(s.count(), 13);
    assert!(s.block_selected(0, 0));
    assert!(!s.block_selected(16, 16));
    s.select_all();
    assert!(s.is_all());
    assert_eq!(s.as_rect(), Some(Rect::new(0, 0, 5, 3)));
    s.clear();
    s.set_chunk_rect(1, 1, 3, 3);
    assert_eq!(s.as_rect(), Some(Rect::new(1, 1, 3, 3)));
    assert_eq!(s.count(), 4);
    s.toggle(1, 1);
    assert_eq!(s.count(), 3);
    assert!(s.as_rect().is_none());
    // Block rectangles snap outward to every chunk they touch.
    let mut t = ChunkSel::for_map(40, 24); // 3 x 2 chunks, the last ones partial
    assert_eq!((t.cols, t.rows), (3, 2));
    t.set_block_rect(40, 24, Rect::new(15, 5, 17, 20));
    assert_eq!(t.as_rect(), Some(Rect::new(0, 0, 2, 2)));
    assert_eq!(t.block_bbox(40, 24), Some(Rect::new(0, 0, 32, 24)));
    t.set_block_rect(40, 24, Rect::new(32, 0, 40, 10));
    assert_eq!(t.block_bbox(40, 24), Some(Rect::new(32, 0, 40, 16)));
    // An empty block rectangle clears the selection.
    t.set_block_rect(40, 24, Rect::new(10, 10, 10, 20));
    assert!(t.is_empty());
}

#[test]
fn cut_chunks_fill_hole_clears_exactly_the_selected_chunks() {
    let mut w = flat(48, 32); // 3 x 2 chunks
    for z in 0..32u32 {
        for x in 0..48u32 {
            set_h(&mut w, x, z, 60.0 + x as f32 * 0.1 + z as f32 * 0.01);
        }
    }
    let mut stack = LayerStack::new();
    stack.add_layer(Some("L"));
    stack.layers[0].materials.insert(w.index(5, 5) as u32, 4); // chunk (0,0) - selected
    stack.layers[0].materials.insert(w.index(20, 5) as u32, 4); // chunk (1,0) - kept
    w.layers = Some(Box::new(stack));
    let mut sel = ChunkSel::for_map(48, 32);
    sel.set(0, 0, true);
    sel.set(1, 1, true);
    let out = cut_chunks(&w, &sel, CutMode::FillHole, 50.0).unwrap();
    assert_eq!((out.width, out.height), (48, 32));
    for z in 0..32u32 {
        for x in 0..48u32 {
            let inside = (x < 16 && z < 16) || (x >= 16 && x < 32 && z >= 16);
            if inside {
                assert_eq!(h_at(&out, x, z), 50.0, "({x},{z}) should be flattened");
                assert_eq!(out.mat[out.index(x, z)], 0);
            } else {
                assert_eq!(h_at(&out, x, z), h_at(&w, x, z), "({x},{z}) must be kept");
            }
        }
    }
    let l = &out.layers.as_ref().unwrap().layers[0];
    assert!(!l.materials.contains_key(&(out.index(5, 5) as u32)));
    assert!(l.materials.contains_key(&(out.index(20, 5) as u32)));
}

#[test]
fn cut_chunks_crop_keeps_bbox_and_flattens_unselected_chunks() {
    let mut w = flat(48, 32);
    for z in 0..32u32 {
        for x in 0..48u32 {
            set_h(&mut w, x, z, 60.0 + x as f32 * 0.1);
        }
    }
    // Structure in chunk (1,0) (selected) and chunk (1,1) (not selected).
    w.structures.push(merna_core::meta::StructureDef {
        key: "a".into(),
        x: 20,
        z: 5,
        offset: 0,
    });
    w.structures.push(merna_core::meta::StructureDef {
        key: "b".into(),
        x: 20,
        z: 20,
        offset: 0,
    });
    w.structures.push(merna_core::meta::StructureDef {
        key: "c".into(),
        x: 40,
        z: 20,
        offset: 0,
    });
    let mut sel = ChunkSel::for_map(48, 32);
    sel.set(1, 0, true);
    sel.set(2, 0, true);
    sel.set(2, 1, true);
    // L-shape: chunk bbox x 1..3, z 0..2 -> blocks x 16..48, z 0..32.
    assert_eq!(cut_chunks_size(48, 32, &sel, CutMode::Crop), Ok((32, 32)));
    let out = cut_chunks(&w, &sel, CutMode::Crop, 50.0).unwrap();
    assert_eq!((out.width, out.height), (32, 32));
    assert_eq!(h_at(&out, 4, 5), h_at(&w, 20, 5)); // chunk (1,0) kept
    assert_eq!(h_at(&out, 24, 5), h_at(&w, 40, 5)); // chunk (2,0) kept
    assert_eq!(h_at(&out, 4, 20), 50.0); // chunk (1,1) flattened
    assert_eq!(h_at(&out, 24, 20), h_at(&w, 40, 20)); // chunk (2,1) kept
                                                      // Structures in flattened chunks are dropped; the others move with the crop.
    let keys: Vec<&str> = out.structures.iter().map(|s| s.key.as_str()).collect();
    assert_eq!(keys, vec!["a", "c"]);
    let a = out.structures.iter().find(|s| s.key == "a").unwrap();
    assert_eq!((a.x, a.z), (4, 5));
    let c = out.structures.iter().find(|s| s.key == "c").unwrap();
    assert_eq!((c.x, c.z), (24, 20));
}

#[test]
fn cut_chunks_close_gap_needs_a_rectangle() {
    let mut w = flat(64, 48); // 4 x 3 chunks
    for z in 0..48u32 {
        for x in 0..64u32 {
            set_h(&mut w, x, z, 60.0 + (z * 64 + x) as f32 * 0.001);
        }
    }
    // Non-rectangular selection is refused for CloseGap...
    let mut sel = ChunkSel::for_map(64, 48);
    sel.set(0, 0, true);
    sel.set(1, 0, true);
    sel.set(0, 1, true);
    assert!(cut_chunks(&w, &sel, CutMode::CloseGap, 50.0).is_err());
    assert!(cut_chunks_size(64, 48, &sel, CutMode::CloseGap).is_err());
    // ...but works for a rectangle of chunks: x 16..48, z 16..32.
    let mut rsel = ChunkSel::for_map(64, 48);
    rsel.set(1, 1, true);
    rsel.set(2, 1, true);
    assert_eq!(
        cut_chunks_size(64, 48, &rsel, CutMode::CloseGap),
        Ok((32, 32))
    );
    let out = cut_chunks(&w, &rsel, CutMode::CloseGap, 50.0).unwrap();
    assert_eq!((out.width, out.height), (32, 32));
    // Same result as the block-rectangle version.
    let by_rect = cut_region(&w, Rect::new(16, 16, 48, 32), CutMode::CloseGap, 50.0).unwrap();
    assert_eq!(out.heights, by_rect.heights);
    assert_eq!(out.water, by_rect.water);
    assert_eq!(out.mat, by_rect.mat);
    // A full-width band of chunks trims the map.
    let mut band = ChunkSel::for_map(64, 48);
    band.set_chunk_rect(0, 1, 4, 2);
    assert_eq!(
        cut_chunks_size(64, 48, &band, CutMode::CloseGap),
        Ok((64, 32))
    );
    // Inverting a single-chunk selection leaves a hole, which is not a rectangle.
    let mut one = ChunkSel::for_map(64, 48);
    one.set(1, 1, true);
    one.invert();
    assert!(one.as_rect().is_none());
    let mut all = ChunkSel::for_map(64, 48);
    all.select_all();
    assert!(cut_chunks(&w, &all, CutMode::FillHole, 50.0).is_err());
    assert!(cut_chunks(&w, &all, CutMode::Crop, 50.0).is_err());
    assert!(cut_chunks(&w, &all, CutMode::CloseGap, 50.0).is_err());
    all.invert();
    assert!(all.is_empty());
    assert!(cut_chunks(&w, &all, CutMode::FillHole, 50.0).is_err());
    let empty = ChunkSel::for_map(64, 48);
    assert!(cut_chunks(&w, &empty, CutMode::FillHole, 50.0).is_err());
    // A selection built for another map size is rejected.
    assert!(cut_chunks(&w, &ChunkSel::for_map(32, 32), CutMode::FillHole, 50.0).is_err());
}

#[test]
fn smooth_blurs_a_spike_and_keeps_wet_columns_wet() {
    let mut w = flat(9, 9);
    for h in w.heights.iter_mut() {
        *h = 64.0;
    }
    set_h(&mut w, 4, 4, 74.0);
    let wi = w.index(0, 0);
    w.water[wi] = 70.0;
    smooth_heights(&mut w, 1);
    let c = h_at(&w, 4, 4);
    assert!(c < 74.0 && c > 66.0, "spike centre after one pass: {c}");
    assert!(h_at(&w, 3, 4) > 64.0);
    // One pass spreads a spike by exactly one block.
    assert_eq!(h_at(&w, 1, 4), 64.0);
    // Water survives where the terrain after smoothing is still below it.
    assert!(w.water[w.index(0, 0)] >= h_at(&w, 0, 0));
    // More passes melt the spike further.
    let after_one = c;
    smooth_heights(&mut w, 3);
    assert!(h_at(&w, 4, 4) < after_one);
}

#[test]
fn layers_composite_additively_and_merge_in_order() {
    let base = flat(8, 8);
    let mut stack = LayerStack::new();
    let a = stack.add_layer(Some("Raise"));
    assert_eq!(a, 0);
    stack.layers[0].add_height(0, 5.0);
    stack.layers[0].materials.insert(1, 3);
    let b = stack.add_layer(Some("More"));
    assert_eq!(b, 1);
    stack.layers[1].add_height(0, 7.0);
    stack.layers[1].add_height(1, -2.0);
    stack.layers[1].biomes.insert(1, 1);
    stack.bump();

    let comp = stack.composite(&base);
    assert!(comp.any);
    assert_eq!(comp.world.heights[comp.world.index(0, 0)], 64.0 + 12.0);
    assert_eq!(comp.world.heights[comp.world.index(1, 0)], 62.0);
    assert_eq!(comp.world.mat[1], 3);
    assert_eq!(comp.world.biome[1], 1);
    // The base map is untouched by compositing.
    assert_eq!(base.heights[0], 64.0);

    // Hiding a layer removes its effect.
    stack.set_visible(1, false);
    let comp = stack.composite(&base);
    assert_eq!(comp.world.heights[comp.world.index(0, 0)], 69.0);
    assert_eq!(comp.world.heights[comp.world.index(1, 0)], 64.0);
    assert_eq!(comp.world.biome[1], 0);
    stack.set_visible(1, true);

    // Opacity scales the height delta proportionally.
    stack.set_opacity(1, 0.5);
    let comp = stack.composite(&base);
    assert_eq!(comp.world.heights[comp.world.index(0, 0)], 69.0 + 3.5);
    assert_eq!(comp.world.heights[comp.world.index(1, 0)], 63.0);
    stack.set_opacity(1, 1.0);

    // Merge the bottom layer only.
    let mut merged = base.clone();
    stack.merge_into(0, &mut merged);
    assert_eq!(merged.heights[0], 69.0);
    assert_eq!(merged.mat[1], 3);
    assert_eq!(stack.len(), 1);
    // The remaining layer still sits on top of the merged base.
    let comp = stack.composite(&merged);
    assert_eq!(comp.world.heights[0], 76.0);
    assert_eq!(comp.world.heights[1], 62.0);
    assert_eq!(comp.world.biome[1], 1);

    let n = stack.merge_all(&mut merged);
    assert_eq!(n, 1);
    assert!(stack.is_empty());
    assert_eq!(merged.heights[0], 76.0);
    assert_eq!(merged.heights[1], 62.0);
}

#[test]
fn hidden_layers_are_not_merged() {
    let mut base = flat(4, 4);
    let mut s = LayerStack::new();
    let a = s.add_layer(Some("Shown"));
    s.layers[a].add_height(0, 3.0);
    let b = s.add_layer(Some("Hidden"));
    s.layers[b].add_height(0, 10.0);
    s.set_visible(b, false);
    let n = s.merge_all(&mut base);
    assert_eq!(n, 1);
    assert_eq!(base.heights[0], 67.0);
    assert_eq!(s.len(), 1);
    assert_eq!(s.layers[0].name, "Hidden");
}

#[test]
fn layer_stack_undo_redo_covers_add_remove_move_and_clear() {
    let mut s = LayerStack::new();
    let a = s.add_layer(Some("A"));
    let b = s.add_layer(Some("B"));
    assert_eq!(s.len(), 2);
    s.layers[b].add_height(0, 3.0);
    let before = Layer::empty(s.layers[b].id, "B");
    s.record_change(b, before);
    s.undo();
    assert_eq!(s.layers[b].height_at(0), 0.0);
    s.redo();
    assert_eq!(s.layers[b].height_at(0), 3.0);
    // Move A above B, then undo.
    s.move_layer(a, 1);
    assert_eq!(s.layers[1].name, "A");
    s.undo();
    assert_eq!(s.layers[0].name, "A");
    // Remove and restore via undo.
    s.remove(0);
    assert_eq!(s.len(), 1);
    s.undo();
    assert_eq!(s.len(), 2);
    // Clear is undoable.
    s.clear_layer(b);
    assert!(s.layers[b].is_empty());
    s.undo();
    assert_eq!(s.layers[b].height_at(0), 3.0);
    // Visibility toggles are undoable too.
    s.set_visible(0, false);
    assert!(!s.is_visible(0));
    s.undo();
    assert!(s.is_visible(0));
}

#[test]
fn layer_stack_resizes_crops_and_serialises_with_the_map() {
    let mut base = flat(4, 4);
    base.layers = Some(Box::new(LayerStack::new()));
    {
        let s = base.layers.as_mut().unwrap();
        let i = s.add_layer(Some("L"));
        s.layers[i].add_height(5, 2.0);
        s.layers[i].materials.insert(5, 2.0 as u8);
    }
    // Shift the old map down by one row inside a 6x6 canvas: block (1,1) -> (1,2).
    let spec = ResizeSpec {
        width: 6,
        height: 6,
        offset_x: 0,
        offset_z: 1,
        fill: FillMode::Constant,
        fill_height: 64,
        fill_material: 0,
        fill_biome: 0,
    };
    let out = resize(&base, &spec).unwrap();
    let stack = out.layers.as_ref().unwrap();
    assert_eq!(stack.layers[0].height_at(2 * 6 + 1), 2.0);
    assert_eq!(stack.layers[0].materials.get(&(2 * 6 + 1)), Some(&2));

    // Crop the resized map to the region holding the layer data: old (1,2) sits at (0,0).
    let cropped = cut_region(&out, Rect::new(1, 2, 5, 6), CutMode::Crop, 64.0).unwrap();
    let stack = cropped.layers.as_ref().unwrap();
    assert_eq!(stack.layers[0].height_at(0), 2.0);
    assert_eq!(stack.layers[0].materials.get(&0), Some(&2));

    // Serialises and reloads intact, including visibility and opacity.
    {
        let s = base.layers.as_mut().unwrap();
        s.set_visible(0, false);
        s.set_opacity(0, 0.25);
    }
    let json = serde_json::to_string(base.layers.as_ref().unwrap()).unwrap();
    let mut back: LayerStack = serde_json::from_str(&json).unwrap();
    back.repair();
    assert_eq!(back.len(), 1);
    assert_eq!(back.layers[0].name, "L");
    assert_eq!(back.layers[0].height_at(5), 2.0);
    assert!(!back.is_visible(0));
    assert!((back.opacity(0) - 0.25).abs() < 1e-4);
    // A new layer added after load gets a fresh id.
    let n = back.add_layer(Some("M"));
    assert_ne!(back.layers[n].id, back.layers[0].id);
}

#[test]
fn global_ops_change_heights_as_documented() {
    let mut w = flat(16, 16);
    for z in 0..16u32 {
        for x in 0..16u32 {
            set_h(&mut w, x, z, 64.0 + x as f32 * 0.25);
        }
    }
    // Shift adds the amount to every height (negative lowers).
    let mut e = w.clone();
    apply_global_op(&mut e, GlobalOp::Erode, -2.0, 1);
    assert_eq!(h_at(&e, 0, 0), 62.0);
    apply_global_op(&mut e, GlobalOp::Erode, 5.0, 1);
    assert_eq!(h_at(&e, 0, 0), 67.0);
    // Terrace quantises to multiples of the step.
    let mut t = w.clone();
    apply_global_op(&mut t, GlobalOp::Terrace, 4.0, 1);
    for &h in &t.heights {
        let r = (h - 127.5) / 4.0;
        assert!((r - r.round()).abs() < 1e-4, "{h}");
    }
    // Noise is deterministic and bounded.
    let mut n1 = w.clone();
    let mut n2 = w.clone();
    apply_global_op(&mut n1, GlobalOp::Noise, 3.0, 42);
    apply_global_op(&mut n2, GlobalOp::Noise, 3.0, 42);
    assert_eq!(n1.heights, n2.heights);
    for (a, b) in n1.heights.iter().zip(&w.heights) {
        assert!((a - b).abs() <= 3.0 + 1e-4);
    }
    // Sharpen moves a peak up.
    let mut s = w.clone();
    set_h(&mut s, 8, 8, 80.0);
    let before = h_at(&s, 8, 8);
    apply_global_op(&mut s, GlobalOp::Sharpen, 1.0, 1);
    assert!(h_at(&s, 8, 8) > before);
    // Smooth pass count must not panic on a tiny map.
    let mut tiny = flat(2, 2);
    apply_global_op(&mut tiny, GlobalOp::Smooth, 3.0, 1);
}
