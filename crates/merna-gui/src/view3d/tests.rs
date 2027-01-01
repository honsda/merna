use super::build::*;
use super::math::*;
use super::mesh::*;
use super::*;
use crate::world::{self, WorldMap};
use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use egui::epaint::Vertex;
use merna_core::schem::{self, Blueprint};
use std::collections::HashMap;

fn view_rect() -> Rect {
    Rect::from_min_size(Pos2::new(0.0, 0.0), Vec2::new(800.0, 600.0))
}

fn test_cam() -> Camera3d {
    Camera3d {
        dist: 4.0,
        ..Camera3d::default()
    }
}

#[test]
fn culls_quads_past_a_viewport_edge() {
    let basis = Basis::new(&Camera3d::default());
    let rect = Rect::from_min_size(Pos2::ZERO, Vec2::new(400.0, 400.0));
    let corners = |cx: f32| {
        [
            V3::new(cx - 0.5, -0.5, -0.5),
            V3::new(cx + 0.5, -0.5, -0.5),
            V3::new(cx + 0.5, 0.5, -0.5),
            V3::new(cx - 0.5, 0.5, -0.5),
        ]
    };
    // Far along -x: in front of the default camera but far past the right edge.
    let mut far = Vec::new();
    push_quad(&mut far, &basis, rect, corners(-400.0), Color32::WHITE);
    assert!(far.is_empty(), "off-screen quad should be culled");

    // At the centre it stays.
    let mut near = Vec::new();
    push_quad(&mut near, &basis, rect, corners(0.0), Color32::WHITE);
    assert_eq!(near.len(), 1, "centre quad should be kept");
}

fn solid_png(rgba: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, 16, 16);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().unwrap();
        let mut data = Vec::with_capacity(16 * 16 * 4);
        for _ in 0..16 * 16 {
            data.extend_from_slice(&rgba);
        }
        w.write_image_data(&data).unwrap();
    }
    out
}

#[test]
fn textured_faces_sample_the_tile_right_side_up() {
    // A one-block step between the two halves exposes vertical walls.
    let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, merna_core::terrain::MAT_GRASS, 0);
    for z in 0..48 {
        for x in 0..32 {
            w.heights[z * 64 + x] = 68.0;
        }
    }

    let dir = std::env::temp_dir().join(format!("merna_uv_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let block = dir.join("assets/minecraft/textures/block");
    std::fs::create_dir_all(&block).unwrap();
    for name in ["grass_block_side", "grass_block_top", "dirt"] {
        std::fs::write(
            block.join(format!("{name}.png")),
            solid_png([120, 160, 90, 255]),
        )
        .unwrap();
    }
    let pack = crate::textures::load_pack(&dir).unwrap();

    let opts = RenderOpts {
        textured: true,
        lighting: true,
    };
    let mut quads = build_quads_pack_ext(&w, &test_cam(), view_rect(), Some(&pack), None, opts);
    let mesh = mesh_from(&mut quads, egui::TextureId::default());

    let mut vertical = 0;
    let side = pack.tile_rect(pack.face("minecraft:grass_block").slot(false).unwrap());
    for quad in mesh.vertices.chunks(4) {
        if (quad[0].uv.x - side.min.x).abs() > 1e-4 || (quad[0].uv.y - side.min.y).abs() > 1e-4 {
            continue;
        }
        let top = quad
            .iter()
            .min_by(|a, b| a.pos.y.partial_cmp(&b.pos.y).unwrap())
            .unwrap();
        let bottom = quad
            .iter()
            .max_by(|a, b| a.pos.y.partial_cmp(&b.pos.y).unwrap())
            .unwrap();
        if (top.pos.y - bottom.pos.y).abs() <= 1.0 {
            continue; // edge-on: cannot tell up from down
        }
        vertical += 1;
        assert!(
            (top.uv.y - side.min.y).abs() < 1e-4 && (bottom.uv.y - side.max.y).abs() < 1e-4,
            "the tile's top edge must map to the top of the wall"
        );
    }
    assert!(vertical > 0, "expected at least one textured vertical wall");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn flat_world_projects_to_visible_quads() {
    let w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
    let mut quads = build_quads(&w, &test_cam(), view_rect());
    assert!(!quads.is_empty(), "expected a non-empty terrain mesh");
    assert!(quads.iter().all(|q| q.depth > 0.0));
    // A flat 64x48 world keeps one cell per block: one top quad each, no walls or water.
    assert_eq!(quads.len(), 64 * 48);
    let n = quads.len();
    let mesh = quads_to_mesh(&mut quads);
    assert_eq!(mesh.vertices.len(), n * 4);
    assert_eq!(mesh.indices.len(), n * 6);
}

#[test]
fn water_and_big_worlds_add_cells_but_stay_bounded() {
    let mut w = WorldMap::new_flat("t", "Test", 1024, 1024, 80, 3, 0);
    // Flood the middle third: those cells must get a translucent water quad too.
    for z in 300..700 {
        for x in 300..700 {
            let i = w.index(x, z);
            w.water[i] = 90.0;
            w.heights[i] = 70.0;
        }
    }
    let cam = test_cam();
    let quads = build_quads(&w, &cam, view_rect());
    assert!(!quads.is_empty());
    assert!(quads.len() < 1024 * 1024 / 2, "{} quads", quads.len());
    let mut dry = w.clone();
    for v in dry.water.iter_mut() {
        *v = 0.0;
    }
    let dry_quads = build_quads(&dry, &cam, view_rect());
    assert!(
        quads.len() > dry_quads.len() + 100,
        "water must add quads: {} vs dry {}",
        quads.len(),
        dry_quads.len()
    );
}

#[test]
fn zoomed_in_band_map_renders_block_detail_only_inside_the_view() {
    let (width, height) = (11_596u32, 3_420u32);
    let mut w = WorldMap::new_flat("band", "Band", width, height, 64, 0, 0);
    for (i, h) in w.heights.iter_mut().enumerate() {
        let x = (i as u32) % width;
        let z = (i as u32) / width;
        *h = 64.0 + ((x / 7 + z / 5) % 400) as f32;
    }
    let rect = view_rect();
    // At the default fit distance the terrain fills the viewport at LOD ~ one cell per pixel.
    let fit = Camera3d::default();
    let fit_quads = build_quads(&w, &fit, rect);
    assert!(!fit_quads.is_empty());
    assert!(
        fit_quads.len() < 2 * (width as usize * height as usize) / 4,
        "fit view must be LOD-decimated, got {} quads",
        fit_quads.len()
    );

    let mut close = Camera3d::default();
    close.dist = 0.008;
    close.target = V3::new(0.0, 0.0, 0.0);
    // A tile right in front of the camera (near depth ~0.015 units) gets one-block cells.
    let px_scale = 2.0 * (FOV * 0.5).tan() * 5798.0 / rect.height();
    assert_eq!(lod_step(0.0149, px_scale, LOD_PIXELS), 1);
    let close_quads = build_quads(&w, &close, rect);
    assert!(
        !close_quads.is_empty(),
        "zoomed-in view should show terrain"
    );
    assert!(
        close_quads.len() < 250_000,
        "visible-only block detail must stay bounded, got {}",
        close_quads.len()
    );
    assert!(
        close_quads.len() < (width as usize * height as usize) / 100,
        "zoomed-in view must not sample the whole map, got {}",
        close_quads.len()
    );

    let area = |q: &Quad| {
        let a = q.pts[0];
        let b = q.pts[1];
        let c = q.pts[2];
        let d = q.pts[3];
        ((b.x - a.x).abs() * (c.y - a.y).abs() + (d.x - a.x).abs() * (b.y - a.y).abs()) * 0.5
    };
    let mean_fit: f32 = fit_quads.iter().map(area).sum::<f32>() / fit_quads.len() as f32;
    let mean_close: f32 = close_quads.iter().map(area).sum::<f32>() / close_quads.len() as f32;
    assert!(
            mean_close > 1.0 && mean_close > mean_fit * 4.0,
            "block-scale quads should be large on screen (fit mean {mean_fit}, close mean {mean_close})"
        );
}

#[test]
fn camera_looking_away_from_the_map_culls_every_tile() {
    let w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
    let mut cam = test_cam();
    cam.target = V3::new(50.0, 0.0, 50.0);
    assert!(build_quads(&w, &cam, view_rect()).is_empty());
}

#[test]
fn frustum_rejects_boxes_behind_and_beside_the_camera() {
    let basis = Basis::new(&test_cam());
    let f = Frustum::new(&basis, view_rect());
    // The model's centre is in view, as is a box sitting on it.
    assert!(!f.culls(0.0, 0.0, 0.0, 0.6, 0.5, 0.6));
    // A box at the same height but far behind the camera is culled by the near plane.
    let behind = basis.eye.sub(basis.f.scale(3.0));
    assert!(f.culls(behind.x, behind.y, behind.z, 0.2, 0.2, 0.2));
    // A box far off to one side at target depth is culled by the side plane.
    let side = basis
        .eye
        .add(basis.f.scale(test_cam().dist * 2.55))
        .add(basis.right().scale(40.0));
    assert!(f.culls(side.x, side.y, side.z, 0.2, 0.2, 0.2));
    // The same box moved inside the view is kept.
    assert!(!f.culls(0.0, 0.0, 0.0, 0.2, 0.2, 0.2));
}

#[test]
fn lod_step_grows_with_depth_and_reaches_one_block_when_close() {
    let ext = 5798.0;
    let rect = view_rect();
    let px_scale = 2.0 * (FOV * 0.5).tan() * ext / rect.height();
    let fit = lod_step(2.55, px_scale, LOD_PIXELS);
    assert!(
        fit > 16,
        "fit view should merge blocks into coarser cells, got {fit}"
    );
    // Close up, cells shrink to a single block.
    assert_eq!(lod_step(0.012, px_scale, LOD_PIXELS), 1);
    let mut prev = 0usize;
    for z in [0.001f32, 0.01, 0.1, 0.5, 1.0, 2.55, 6.0, 15.0] {
        let s = lod_step(z, px_scale, LOD_PIXELS);
        assert!(s >= prev, "step must not shrink with depth");
        prev = s;
    }
    // A larger pixel target only makes the cells coarser.
    assert!(lod_step(2.55, px_scale, LOD_PIXELS * 2.0) > fit);
}

#[test]
fn flat_cells_emit_only_a_top_face() {
    let w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
    let quads = build_quads(&w, &test_cam(), view_rect());
    assert_eq!(quads.len(), 64 * 48);
}

#[test]
fn raised_block_shows_only_the_sides_facing_the_camera() {
    let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
    let i = w.index(10, 10);
    w.heights[i] = 74.0;
    let quads = build_quads(&w, &test_cam(), view_rect());
    // Four exposed walls, but the default camera sees just the +x and -z pair.
    assert_eq!(quads.len(), 64 * 48 + 2);

    // Turning the camera around reveals the opposite pair and still hides the near ones.
    let mut cam = test_cam();
    cam.yaw += std::f32::consts::PI;
    let quads = build_quads(&w, &cam, view_rect());
    assert_eq!(quads.len(), 64 * 48 + 2);
}

#[test]
fn painted_tree_areas_do_not_spawn_runtime_trees() {
    let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
    let i = w.index(20, 20);
    w.tree[i] = 1; // painted tree-preset area (expanded at export time, not in 3D editor)
    let quads = build_quads(&w, &test_cam(), view_rect());
    assert_eq!(quads.len(), 64 * 48);
}

fn block_model(key: &str, kind: &str) -> world::SchematicEntry {
    world::SchematicEntry {
        def: merna_core::meta::SchematicDef {
            key: key.into(),
            file: format!("schematics/{key}.schem"),
            kind: kind.into(),
        },
        bp: Blueprint {
            name: key.into(),
            size: [1, 1, 1],
            palette: vec![merna_core::palette::parse_block("minecraft:oak_planks").unwrap()],
            blocks: vec![schem::SchemBlock {
                x: 0,
                y: 0,
                z: 0,
                block: 0,
            }],
        },
    }
}

#[test]
fn structures_and_schematic_trees_render_as_voxels() {
    // A stamped structure: one cube resting on the surface at (10, 10).
    let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
    w.schematics.push(block_model("hut", "structure"));
    w.structures.push(merna_core::meta::StructureDef {
        key: "hut".into(),
        x: 10,
        z: 10,
        offset: 0,
    });
    let quads = build_quads(&w, &test_cam(), view_rect());
    // Top plus the two sides facing the default camera; the back sides are culled.
    assert_eq!(quads.len(), 64 * 48 + 3);

    // A painted schematic tree (`5 + 0`) stamps the same model on its column.
    let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
    w.schematics.push(block_model("pine", "tree"));
    let i = w.index(20, 20);
    w.tree[i] = 5;
    let quads = build_quads(&w, &test_cam(), view_rect());
    assert_eq!(quads.len(), 64 * 48 + 3);

    let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
    w.schematics.push(block_model("hut", "structure"));
    let i = w.index(20, 20);
    w.tree[i] = 5;
    let quads = build_quads(&w, &test_cam(), view_rect());
    assert_eq!(quads.len(), 64 * 48);
}

#[test]
fn hidden_voxel_faces_are_culled() {
    let mut w = WorldMap::new_flat("t", "Test", 64, 48, 64, 0, 0);
    w.schematics.push(world::SchematicEntry {
        def: merna_core::meta::SchematicDef {
            key: "post".into(),
            file: "schematics/post.schem".into(),
            kind: "structure".into(),
        },
        bp: Blueprint {
            name: "post".into(),
            size: [1, 2, 1],
            palette: vec![merna_core::palette::parse_block("minecraft:oak_log").unwrap()],
            blocks: vec![
                schem::SchemBlock {
                    x: 0,
                    y: 0,
                    z: 0,
                    block: 0,
                },
                schem::SchemBlock {
                    x: 0,
                    y: 1,
                    z: 0,
                    block: 0,
                },
            ],
        },
    });
    w.structures.push(merna_core::meta::StructureDef {
        key: "post".into(),
        x: 10,
        z: 10,
        offset: 0,
    });
    let quads = build_quads(&w, &test_cam(), view_rect());
    assert_eq!(quads.len(), 64 * 48 + 5);
}

#[test]
fn camera_reset_restores_defaults() {
    let mut cam = Camera3d::default();
    cam.yaw = 2.0;
    cam.dist = 4.0;
    cam.pan(30.0, 12.0, 600.0);
    cam.reset();
    assert_eq!(cam.yaw, Camera3d::default().yaw);
    assert_eq!(cam.pitch, Camera3d::default().pitch);
    assert_eq!(cam.dist, Camera3d::default().dist);
    assert_eq!(cam.target.x, 0.0);
    assert_eq!(cam.target.y, 0.0);
    assert_eq!(cam.target.z, 0.0);
}

#[test]
fn panning_slides_the_target() {
    let mut cam = Camera3d::default();
    let before = cam.target;
    cam.pan(40.0, 0.0, 600.0);
    assert!(
        (cam.target.x - before.x).abs() + (cam.target.z - before.z).abs() > 1e-4,
        "a horizontal drag must move the target"
    );
    // Panning moves the eye with the target, so the model appears to follow the pointer.
    let eye = Basis::new(&cam).eye;
    assert!((eye.x - cam.target.x).abs() + (eye.z - cam.target.z).abs() > 0.0);
}

#[test]
fn trees_behind_a_pillar_sort_behind_it_with_textures_on() {
    let mut w = WorldMap::new_flat("t", "Test", 64, 64, 64, merna_core::terrain::MAT_GRASS, 0);
    for z in 24..40 {
        for x in 24..40 {
            w.heights[z * 64 + x] = 140.0;
        }
    }
    let mut extra_vox = HashMap::new();
    for y in 65..=70 {
        extra_vox.insert((32, y, 52), [0.30, 0.55, 0.24]);
    }
    let extras = QuadExtras {
        vox: &extra_vox,
        tint: None,
        center_y: None,
    };

    let dir = std::env::temp_dir().join(format!("merna_occl_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let block = dir.join("assets/minecraft/textures/block");
    std::fs::create_dir_all(&block).unwrap();
    for name in ["grass_block_side", "grass_block_top", "dirt"] {
        std::fs::write(
            block.join(format!("{name}.png")),
            solid_png([120, 160, 90, 255]),
        )
        .unwrap();
    }
    let pack = crate::textures::load_pack(&dir).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let cam = Camera3d {
        yaw: -std::f32::consts::FRAC_PI_2,
        dist: 4.0,
        ..Camera3d::default()
    };
    let opts = RenderOpts {
        textured: true,
        lighting: true,
    };
    let mut quads = build_quads_pack_ext(&w, &cam, view_rect(), Some(&pack), Some(&extras), opts);
    let mesh = build_draw_mesh(
        &mut quads,
        opts,
        Some(egui::TextureId::User(1)),
        Some(&pack),
    )
    .expect("a textured viewport builds an atlas mesh");

    let white = pack.white_rect();
    let quads: Vec<&[Vertex]> = mesh.vertices.chunks(4).collect();
    assert!(quads.iter().all(|q| q.len() == 4));
    let is_flat = |q: &[Vertex]| {
        (q[0].uv - white.left_top()).length() < 1e-6
            && (q[2].uv - white.right_bottom()).length() < 1e-6
    };
    let bbox = |q: &[Vertex]| {
        let (mut lo, mut hi) = (Pos2::new(f32::MAX, f32::MAX), Pos2::new(f32::MIN, f32::MIN));
        for v in q {
            lo.x = lo.x.min(v.pos.x);
            lo.y = lo.y.min(v.pos.y);
            hi.x = hi.x.max(v.pos.x);
            hi.y = hi.y.max(v.pos.y);
        }
        (lo, hi)
    };
    let tree: Vec<usize> = (0..quads.len()).filter(|&i| is_flat(quads[i])).collect();
    assert!(
        !tree.is_empty(),
        "the painted tree emits flat-coloured quads"
    );
    // Every tree face samples the reserved white tile instead of a separate texture.
    assert!(tree.len() >= 6, "trunk and canopy faces: {}", tree.len());

    let t = tree[0];
    let (lo, hi) = bbox(quads[t]);
    let centre = Pos2::new((lo.x + hi.x) * 0.5, (lo.y + hi.y) * 0.5);
    let covered_later = (t + 1..quads.len()).any(|i| {
        !is_flat(quads[i]) && {
            let (l, h) = bbox(quads[i]);
            centre.x >= l.x && centre.x <= h.x && centre.y >= l.y && centre.y <= h.y
        }
    });
    assert!(
        covered_later,
        "a textured wall closer to the camera must be drawn after the tree behind it"
    );
}
