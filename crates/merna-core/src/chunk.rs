//! Chunk encoder: column data -> 1.18 chunk NBT (chunk `DataVersion` 2860), written directly as
//! bytes. The chunk layout has not changed since 1.18; `level.dat` carries the target release.
//!
//! Layout written (matching the WorldPainter reference chunks):
//! * 24 sections, Y = -4..19, each with `biomes` (4x4x4 cells, 2D biome replicated over Y) and
//!   `block_states` (paletted, non-straddling longs, no `data` for single-entry palettes);
//! * no light arrays, `isLightOn = 0` (singleplayer relights on load);
//! * `Heightmaps` with MOTION_BLOCKING / OCEAN_FLOOR / WORLD_SURFACE (9 bits, 37 longs each);
//! * `block_entities` empty; `fluid_ticks` holds a water tick for the surface block of every
//!   water column (rivers, streams, lakes and sea), so the game starts all generated water
//!   flowing as soon as the chunk is loaded.

use crate::meta::CaveSettings;
use crate::nbt::*;
use crate::palette::Palette;
use crate::terrain::*;
use crate::tree::{DECO_DY, SUB_DY};

pub const DATA_VERSION: i32 = 2860;

/// Per-chunk column inputs. Heights/water are world Y values (`png - hoff`).
#[derive(Clone)]
pub struct ChunkColumns {
    pub h: [i32; 256],
    pub w: [i32; 256],
    pub mat: [u8; 256],
    /// Top-layer depth in blocks (0 = bare rock), from `terrain::layer_depth`.
    pub depth: [i8; 256],
    /// Mesa strata noise offset (0 for non-mesa columns).
    pub mesa_off: [f32; 256],
    /// 4x4 biome cells (index `z4 * 4 + x4`), numeric Minecraft biome ids.
    pub biome_cell: [u16; 16],
    /// Underground biome id per 4x4 cell (0 = no cave biome in the cell). Written only inside the
    /// biome's Y range; `biome_cell` stays in use above it.
    pub under_cell: [u16; 16],
    /// Cave floor/ceiling block per 4x4 cell (0 = leave cave surfaces alone) and coverage percent.
    pub under_floor: [u16; 16],
    pub under_cov: [u8; 16],
    /// Decoration overlay (trees, structures): column-major `[ci * DECO_DY + dy]`,
    /// dy = `y - max(h, w) - 1` (0 = empty).
    pub deco: [u16; 256 * DECO_DY],
    /// Highest world Y written by the overlay (`i32::MIN` when there are no trees).
    pub deco_top: i32,
    /// Sunk decoration overlay (half-buried models, submerged patches): column-major
    /// `[ci * SUB_DY + d]`, d = `max(h, w) - y` (0 = surface, 0 = empty).
    pub sub: [u16; 256 * SUB_DY],
    /// Lowest world Y written by the sunk overlay (`i32::MAX` when empty).
    pub sub_bottom: i32,
    /// Column is water (`w > h`): the exporter schedules a water fluid tick on its
    /// surface block so the game starts every generated water column flowing on load.
    pub fluid_tick: [bool; 256],
}

impl Default for ChunkColumns {
    fn default() -> Self {
        ChunkColumns {
            h: [0; 256],
            w: [0; 256],
            mat: [0; 256],
            depth: [0; 256],
            mesa_off: [0.0; 256],
            biome_cell: [1; 16],
            under_cell: [0; 16],
            under_floor: [0; 16],
            under_cov: [0; 16],
            deco: [0; 256 * DECO_DY],
            deco_top: i32::MIN,
            fluid_tick: [false; 256],
            sub: [0; 256 * SUB_DY],
            sub_bottom: i32::MAX,
        }
    }
}

/// Reusable per-thread scratch for chunk encoding.
pub struct ChunkScratch {
    blocks: Box<[u16; 4096]>,
    longs: Vec<i64>,
    top: [u16; 256],
    sub: [u16; 256],
    depth: [i8; 256],
    mesa: [u8; 256],
    mesa_off: [f32; 256],
}

impl ChunkScratch {
    pub fn new() -> ChunkScratch {
        ChunkScratch {
            blocks: Box::new([0u16; 4096]),
            longs: vec![0i64; 512],
            top: [0u16; 256],
            sub: [0u16; 256],
            depth: [0i8; 256],
            mesa: [0u8; 256],
            mesa_off: [0.0f32; 256],
        }
    }
}

impl Default for ChunkScratch {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn bits_for(k: usize, min_bits: u32) -> u32 {
    let b = if k <= 1 {
        0
    } else {
        32 - ((k as u32) - 1).leading_zeros()
    };
    b.max(min_bits)
}

#[inline]
pub fn block_at(
    y: i32,
    h: i32,
    w: i32,
    top: u16,
    sub: u16,
    depth: i32,
    mesa: bool,
    mesa_off: f32,
) -> u16 {
    if y > h {
        if y <= w {
            B_WATER
        } else {
            B_AIR
        }
    } else if y == h {
        if mesa {
            mesa_block(h as f32, mesa_off)
        } else {
            top
        }
    } else if y >= h - depth + 1 {
        if mesa {
            mesa_block(y as f32, mesa_off)
        } else {
            sub
        }
    } else if y < 0 {
        if y == MIN_Y {
            B_BEDROCK
        } else {
            B_DEEPSLATE
        }
    } else {
        B_STONE
    }
}

/// Blocks caves are allowed to carve through: the natural stone/dirt layers only.
#[inline]
pub fn is_carvable(b: u16) -> bool {
    matches!(
        b,
        B_STONE | B_DEEPSLATE | B_DIRT | B_GRAVEL | B_SAND | B_MUD | B_RED_SAND
    ) || (B_TERRACOTTA..=B_RED_TERRACOTTA).contains(&b)
}

fn write_block_entry(out: &mut Vec<u8>, pal: &Palette, b: u16) {
    let def = pal.block(b);
    let (name, props) = (def.name.as_str(), def.props.as_slice());
    // Compound payload only: list elements carry no tag byte or name.
    out.push(TAG_STRING);
    w_str(out, "Name");
    w_str(out, name);
    if !props.is_empty() {
        out.push(TAG_COMPOUND);
        w_str(out, "Properties");
        for (k, v) in props {
            out.push(TAG_STRING);
            w_str(out, k);
            w_str(out, v);
        }
        out.push(TAG_END);
    }
    out.push(TAG_END);
}

fn write_palette_list(out: &mut Vec<u8>, table: &Palette, pal: &[u16]) {
    w_tag(out, TAG_LIST, "palette");
    out.push(TAG_COMPOUND);
    w_i32(out, pal.len() as i32);
    for &b in pal {
        write_block_entry(out, table, b);
    }
}

fn write_section_biomes(out: &mut Vec<u8>, cols: &ChunkColumns, biomes: &BiomeTable, ymin: i32) {
    let mut cell_ids = [0u16; 16];
    for cell in 0..16usize {
        cell_ids[cell] = biomes.cell_biome(cols.biome_cell[cell], cols.under_cell[cell], ymin);
    }
    let mut ids = cell_ids;
    ids.sort_unstable();
    let mut k = 0usize;
    for i in 0..16 {
        if i == 0 || ids[i] != ids[i - 1] {
            ids[k] = ids[i];
            k += 1;
        }
    }
    let ids = &ids[..k];
    w_tag(out, TAG_COMPOUND, "biomes");
    w_tag(out, TAG_LIST, "palette");
    out.push(TAG_STRING);
    w_i32(out, k as i32);
    for &id in ids {
        w_str(out, biomes.name_by_id(id));
    }
    if k > 1 {
        let bits = bits_for(k, 1);
        let per = (64 / bits) as usize;
        let n = (64 + per - 1) / per;
        let mut data = [0i64; 16];
        let mut local = [0u64; 16];
        for cell in 0..16 {
            local[cell] = ids.binary_search(&cell_ids[cell]).unwrap() as u64;
        }
        // 64 cells: index = (y4 << 4) | (z4 << 2) | x4; the biome id is constant per 4x4 cell
        // (underground biomes already resolved for this section's Y), so every y4 slice matches.
        let mut li = 0usize;
        let mut sh = 0u32;
        for i in 0..64 {
            if sh + bits > 64 {
                sh = 0;
                li += 1;
            }
            let cell = i & 15;
            data[li] |= (local[cell] << sh) as i64;
            sh += bits;
        }
        w_tag(out, TAG_LONG_ARRAY, "data");
        w_i32(out, n as i32);
        for v in &data[..n] {
            w_i64(out, *v);
        }
    }
    out.push(TAG_END);
}

fn write_section_blocks(
    out: &mut Vec<u8>,
    cx: i32,
    cz: i32,
    sy: i32,
    cols: &ChunkColumns,
    table: &Palette,
    biomes: &BiomeTable,
    sc: &mut ChunkScratch,
    min_layer_bottom: i32,
    max_top: i32,
    caves: &CaveSettings,
    seed: u64,
) {
    let ymin = sy * 16;
    let ymax = ymin + 15;
    let cave_lo = caves.min_y.max(MIN_Y + 1);
    // Sections outside the cave Y range can still use the uniform fast paths.
    let cave_hit = caves.active() && ymax >= cave_lo && ymin <= caves.max_y;
    w_tag(out, TAG_COMPOUND, "block_states");

    // --- fast path: section is entirely air ---
    if ymin > max_top {
        write_palette_list(out, table, &[B_AIR]);
        out.push(TAG_END);
        return;
    }

    // --- fast path: section lies entirely below every top layer ---
    if ymax < min_layer_bottom && !cave_hit {
        if sy == MIN_SECTION {
            // Y = -64 is bedrock, -63..-49 is deepslate: 2 palette entries, 256 longs.
            write_palette_list(out, table, &[B_BEDROCK, B_DEEPSLATE]);
            w_tag(out, TAG_LONG_ARRAY, "data");
            w_i32(out, 256);
            w_i64(out, 0); // ly = 0: all bedrock (palette index 0) for lz = 0..15
            for _ in 1..16 {
                w_i64(out, 0);
            }
            for _ in 16..256 {
                w_i64(out, 0x1111_1111_1111_1111u64 as i64);
            }
            out.push(TAG_END);
            return;
        }
        if ymax < 0 {
            write_palette_list(out, table, &[B_DEEPSLATE]);
            out.push(TAG_END);
            return;
        }
        if ymin >= 0 {
            write_palette_list(out, table, &[B_STONE]);
            out.push(TAG_END);
            return;
        }
    }

    // --- general path: fill the 4096 block states ---
    let mut mask = [0u64; MAX_BLOCKS / 64];
    let blocks = &mut *sc.blocks;
    let wx0 = cx * 16;
    let wz0 = cz * 16;
    // Cave floor decoration only inside sections where the cell's underground biome applies.
    let mut floors = [0u16; 16];
    if caves.active() {
        for cell in 0..16usize {
            let u = cols.under_cell[cell];
            if u != 0
                && biomes.cell_biome(cols.biome_cell[cell], u, ymin) == u
                && cols.under_floor[cell] != 0
            {
                floors[cell] = cols.under_floor[cell];
            }
        }
    }
    for lz in 0..16usize {
        for lx in 0..16usize {
            let ci = lz * 16 + lx;
            let h = cols.h[ci];
            let w = cols.w[ci];
            let top = sc.top[ci];
            let sub = sc.sub[ci];
            let depth = sc.depth[ci] as i32;
            let mesa_off = sc.mesa_off[ci];
            let base = (lz << 4) | lx;
            let surface = h.max(w);
            let deco = &cols.deco[ci * DECO_DY..(ci + 1) * DECO_DY];
            let sunk = &cols.sub[ci * SUB_DY..(ci + 1) * SUB_DY];
            let wx = wx0 + lx as i32;
            let wz = wz0 + lz as i32;
            for ly in 0..16usize {
                let y = ymin + ly as i32;
                let dy = y - surface - 1;
                let over = if (0..DECO_DY as i32).contains(&dy) {
                    deco[dy as usize]
                } else {
                    0
                };
                let b = if over != 0 {
                    over
                } else {
                    // Sunk overlay: `d = surface - y` for y at/below the surface.
                    let under = if y <= surface {
                        let d = (surface - y) as usize;
                        if d < SUB_DY {
                            sunk[d]
                        } else {
                            0
                        }
                    } else {
                        0
                    };
                    if under != 0 {
                        under
                    } else {
                        let mut b = block_at(y, h, w, top, sub, depth, sc.mesa[ci] != 0, mesa_off);
                        // Caves: keep the top layer and the block below it solid, never carve
                        // bedrock/water/decoration, and stay inside the configured Y range.
                        if caves.active()
                            && y <= h - 2
                            && y >= cave_lo
                            && y <= caves.max_y
                            && is_carvable(b)
                            && caves.carves(seed, wx, y, wz)
                        {
                            b = caves.carved_block(y);
                        }
                        b
                    }
                };
                blocks[(ly << 8) | base] = b;
                mask[(b >> 6) as usize] |= 1u64 << (b & 63);
            }

            // Underground biome surfaces: moss/dripstone/sculk on solid blocks touching a carved
            // cave, deterministically chosen by the coverage percentage.
            let cell = ((lz >> 2) << 2) | (lx >> 2);
            let floor = floors[cell];
            if floor != 0 {
                let cov = cols.under_cov[cell];
                for ly in 0..16usize {
                    let idx = (ly << 8) | base;
                    if !is_carvable(blocks[idx]) {
                        continue;
                    }
                    let above = ly + 1 < 16 && blocks[idx + 256] == B_CAVE_AIR;
                    let below = ly > 0 && blocks[idx - 256] == B_CAVE_AIR;
                    if (above || below) && crate::cave::covers(seed, wx, ymin + ly as i32, wz, cov)
                    {
                        blocks[idx] = floor;
                        mask[(floor >> 6) as usize] |= 1u64 << (floor & 63);
                    }
                }
            }
        }
    }

    let k = mask.iter().map(|w| w.count_ones() as usize).sum::<usize>();
    if k == 1 {
        let w = *mask.iter().find(|w| **w != 0).unwrap();
        let b =
            (mask.iter().position(|w| *w != 0).unwrap() * 64) as u16 + w.trailing_zeros() as u16;
        write_palette_list(out, table, &[b]);
        out.push(TAG_END);
        return;
    }

    let mut pal = [0u16; MAX_BLOCKS];
    let mut kk = 0usize;
    for (wi, &word) in mask.iter().enumerate() {
        let mut m = word;
        while m != 0 {
            pal[kk] = (wi * 64) as u16 + m.trailing_zeros() as u16;
            kk += 1;
            m &= m - 1;
        }
    }
    let mut local = [0u8; MAX_BLOCKS];
    for (i, &b) in pal[..kk].iter().enumerate() {
        local[b as usize] = i as u8;
    }

    let bits = bits_for(kk, 4);
    let per = (64 / bits) as usize;
    let n = (4096 + per - 1) / per;
    let data = &mut sc.longs[..n];
    data.fill(0);
    if bits == 4 {
        for g in 0..256usize {
            let base = g * 16;
            let mut word = 0u64;
            for j in 0..16usize {
                word |= (local[blocks[base + j] as usize] as u64) << (j * 4);
            }
            data[g] = word as i64;
        }
    } else {
        let mut li = 0usize;
        let mut sh = 0u32;
        for i in 0..4096usize {
            if sh + bits > 64 {
                sh = 0;
                li += 1;
            }
            data[li] |= ((local[blocks[i] as usize] as u64) << sh) as i64;
            sh += bits;
        }
    }

    write_palette_list(out, table, &pal[..kk]);
    w_tag(out, TAG_LONG_ARRAY, "data");
    w_i32(out, n as i32);
    for v in data.iter() {
        w_i64(out, *v);
    }
    out.push(TAG_END);
}

fn write_heightmap(out: &mut Vec<u8>, name: &str, cols: &ChunkColumns, use_water: bool) {
    let mut data = [0u64; 37];
    for i in 0..256usize {
        let y = if use_water {
            cols.h[i].max(cols.w[i])
        } else {
            cols.h[i]
        };
        let v = (y - MIN_Y + 1).clamp(0, 511) as u64;
        let li = i / 7;
        let sh = (i % 7) * 9;
        data[li] |= v << sh;
    }
    w_tag(out, TAG_LONG_ARRAY, name);
    w_i32(out, 37);
    for v in data {
        w_i64(out, v as i64);
    }
}

/// Encode one chunk (16x16 columns) into `out` as a root compound named "".
pub fn build_chunk_nbt(
    cx: i32,
    cz: i32,
    cols: &ChunkColumns,
    biomes: &BiomeTable,
    pal: &Palette,
    sc: &mut ChunkScratch,
    caves: &CaveSettings,
    seed: u64,
    out: &mut Vec<u8>,
) {
    out.clear();

    // Per-column terrain profile (top block, sub-layer block, layer depth).
    let mut max_top = i32::MIN;
    let mut min_layer_bottom = i32::MAX;
    for ci in 0..256usize {
        let h = cols.h[ci];
        let w = cols.w[ci];
        let mat = cols.mat[ci];
        let (top, sub) = pal.profile(mat);
        let mesa = pal.is_mesa(mat);
        // Depth and mesa offsets are precomputed per *clamped* map column in `fill_columns`
        // (the padding columns of a partial edge chunk replicate the edge pixel).
        let depth = cols.depth[ci] as i32;
        sc.top[ci] = top;
        sc.sub[ci] = sub;
        sc.depth[ci] = depth as i8;
        sc.mesa[ci] = mesa as u8;
        sc.mesa_off[ci] = cols.mesa_off[ci];
        let t = h.max(w);
        if t > max_top {
            max_top = t;
        }
        let lb = h - depth + 1;
        if lb < min_layer_bottom {
            min_layer_bottom = lb;
        }
    }
    max_top = max_top.max(cols.deco_top);
    // Sections holding sunk decoration must take the general path instead of the deepslate fast
    // path (which triggers for sections entirely below `min_layer_bottom`).
    if cols.sub_bottom != i32::MAX {
        min_layer_bottom = min_layer_bottom.min(cols.sub_bottom);
    }

    w_tag(out, TAG_COMPOUND, "");
    w_tag(out, TAG_INT, "DataVersion");
    w_i32(out, DATA_VERSION);
    w_tag(out, TAG_INT, "xPos");
    w_i32(out, cx);
    w_tag(out, TAG_INT, "zPos");
    w_i32(out, cz);
    w_tag(out, TAG_INT, "yPos");
    w_i32(out, MIN_SECTION);
    w_tag(out, TAG_STRING, "Status");
    w_str(out, "full");
    w_tag(out, TAG_LONG, "LastUpdate");
    w_i64(out, 0);
    w_tag(out, TAG_LONG, "InhabitedTime");
    w_i64(out, 0);
    w_tag(out, TAG_BYTE, "isLightOn");
    out.push(0);

    w_tag(out, TAG_LIST, "sections");
    out.push(TAG_COMPOUND);
    w_i32(out, SECTION_COUNT as i32);
    for si in 0..SECTION_COUNT {
        let sy = MIN_SECTION + si as i32;
        // List element: compound payload only (no tag byte / name).
        w_tag(out, TAG_BYTE, "Y");
        out.push(sy as u8);
        write_section_biomes(out, cols, biomes, sy * 16);
        write_section_blocks(
            out,
            cx,
            cz,
            sy,
            cols,
            pal,
            biomes,
            sc,
            min_layer_bottom,
            max_top,
            caves,
            seed,
        );
        out.push(TAG_END);
    }

    w_tag(out, TAG_LIST, "block_entities");
    out.push(TAG_END);
    w_i32(out, 0);

    // Scheduled fluid ticks for every water column's surface block: the game
    // normally leaves generated water static until a block update reaches it, so
    // each column gets a pending water tick that starts its flow on chunk load.
    let n_ticks = cols.fluid_tick.iter().filter(|&&t| t).count();
    w_tag(out, TAG_LIST, "fluid_ticks");
    out.push(TAG_COMPOUND);
    w_i32(out, n_ticks as i32);
    for ci in 0..256usize {
        if !cols.fluid_tick[ci] {
            continue;
        }
        let (lx, lz) = ((ci % 16) as i32, (ci / 16) as i32);
        w_tag(out, TAG_STRING, "i");
        w_str(out, "minecraft:water");
        w_tag(out, TAG_INT, "p");
        w_i32(out, 0);
        w_tag(out, TAG_INT, "t");
        w_i32(out, 2);
        w_tag(out, TAG_INT, "x");
        w_i32(out, cx * 16 + lx);
        w_tag(out, TAG_INT, "y");
        w_i32(out, cols.w[ci]);
        w_tag(out, TAG_INT, "z");
        w_i32(out, cz * 16 + lz);
        out.push(TAG_END);
    }

    w_tag(out, TAG_COMPOUND, "Heightmaps");
    write_heightmap(out, "MOTION_BLOCKING", cols, true);
    write_heightmap(out, "OCEAN_FLOOR", cols, false);
    write_heightmap(out, "WORLD_SURFACE", cols, true);
    out.push(TAG_END);

    out.push(TAG_END); // root end
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::SceneMeta;

    #[test]
    fn stream_source_writes_a_fluid_tick() {
        let meta = SceneMeta::parse(r#"{"id":"t","width":16,"height":16,"hoff":64}"#).unwrap();
        let pal = Palette::builtin();
        let biomes = BiomeTable::from_meta(&meta);
        let mut cols = ChunkColumns::default();
        cols.h = [64; 256];
        cols.w = [64; 256];
        cols.depth = [4; 256];
        let ci = 2 * 16 + 5;
        cols.h[ci] = 63;
        cols.w[ci] = 64;
        cols.fluid_tick[ci] = true;
        let mut sc = ChunkScratch::new();
        let mut out = Vec::new();
        build_chunk_nbt(
            2,
            -3,
            &cols,
            &biomes,
            &pal,
            &mut sc,
            &CaveSettings::default(),
            0,
            &mut out,
        );
        let root = crate::nbt::read_compound(&out).unwrap();
        let ticks = root
            .get("fluid_ticks")
            .and_then(|v| v.as_list())
            .expect("fluid_ticks list");
        assert_eq!(ticks.len(), 1);
        let t = &ticks[0];
        assert_eq!(t.get("i").and_then(|v| v.as_str()), Some("minecraft:water"));
        assert_eq!(t.get("p").and_then(|v| v.as_i32()), Some(0));
        assert!(t.get("t").and_then(|v| v.as_i32()).unwrap() >= 1);
        assert_eq!(t.get("x").and_then(|v| v.as_i32()), Some(2 * 16 + 5));
        assert_eq!(t.get("y").and_then(|v| v.as_i32()), Some(64));
        assert_eq!(t.get("z").and_then(|v| v.as_i32()), Some(-3 * 16 + 2));
    }

    #[test]
    fn tree_overlay_is_encoded_above_the_surface() {
        let meta = SceneMeta::parse(r#"{"id":"t","width":16,"height":16,"hoff":64}"#).unwrap();
        let pal = Palette::builtin();
        let biomes = BiomeTable::from_meta(&meta);
        let mut cols = ChunkColumns::default();
        cols.h = [64; 256];
        cols.w = [63; 256];
        cols.depth = [4; 256];
        cols.deco[0] = B_OAK_LOG; // (0, 0) at y 65
        cols.deco[1 + DECO_DY] = B_OAK_LEAVES; // (1, 0) at y 66
        cols.deco_top = 66;

        let mut sc = ChunkScratch::new();
        let mut out = Vec::new();
        build_chunk_nbt(
            0,
            0,
            &cols,
            &biomes,
            &pal,
            &mut sc,
            &CaveSettings::default(),
            0,
            &mut out,
        );
        let txt = String::from_utf8_lossy(&out);
        assert!(txt.contains("minecraft:oak_log"));
        assert!(txt.contains("minecraft:oak_leaves"));

        // Without an overlay the same columns stay pure terrain.
        let mut plain = cols.clone();
        plain.deco = [0; 256 * DECO_DY];
        plain.deco_top = i32::MIN;
        let mut out = Vec::new();
        build_chunk_nbt(
            0,
            0,
            &plain,
            &biomes,
            &pal,
            &mut sc,
            &CaveSettings::default(),
            0,
            &mut out,
        );
        assert!(!String::from_utf8_lossy(&out).contains("minecraft:oak_log"));
    }

    #[test]
    fn sunk_overlay_replaces_surface_and_deeper_blocks() {
        let meta = SceneMeta::parse(r#"{"id":"t","width":16,"height":16,"hoff":64}"#).unwrap();
        let pal = Palette::builtin();
        let biomes = BiomeTable::from_meta(&meta);
        let mut cols = ChunkColumns::default();
        cols.h = [64; 256];
        cols.w = [63; 256];
        cols.depth = [4; 256];
        // (0,0) at the surface y=64 (d=0); (1,0) three blocks down at y=61 (d=3).
        cols.sub[0] = B_OAK_LOG;
        cols.sub[SUB_DY + 3] = B_OAK_LEAVES;
        cols.sub_bottom = 61;

        let mut sc = ChunkScratch::new();
        let mut out = Vec::new();
        build_chunk_nbt(
            0,
            0,
            &cols,
            &biomes,
            &pal,
            &mut sc,
            &CaveSettings::default(),
            0,
            &mut out,
        );
        let txt = String::from_utf8_lossy(&out);
        assert!(txt.contains("minecraft:oak_log"));
        assert!(txt.contains("minecraft:oak_leaves"));

        // Without the sunk overlay the terrain keeps grass and dirt there.
        let mut plain = cols.clone();
        plain.sub = [0; 256 * SUB_DY];
        plain.sub_bottom = i32::MAX;
        let mut out = Vec::new();
        build_chunk_nbt(
            0,
            0,
            &plain,
            &biomes,
            &pal,
            &mut sc,
            &CaveSettings::default(),
            0,
            &mut out,
        );
        assert!(!String::from_utf8_lossy(&out).contains("minecraft:oak_log"));
    }

    #[test]
    fn sunk_overlay_forces_a_deep_section_off_the_fast_path() {
        let meta = SceneMeta::parse(r#"{"id":"t","width":16,"height":16,"hoff":64}"#).unwrap();
        let pal = Palette::builtin();
        let biomes = BiomeTable::from_meta(&meta);
        let mut cols = ChunkColumns::default();
        cols.h = [64; 256];
        cols.w = [63; 256];
        cols.depth = [4; 256];
        // d = 31 -> y = 33 in the section y=32..47, which the deepslate fast path would skip.
        cols.sub[5 * SUB_DY + 31] = B_OAK_LOG;
        cols.sub_bottom = 33;

        let mut sc = ChunkScratch::new();
        let mut out = Vec::new();
        build_chunk_nbt(
            0,
            0,
            &cols,
            &biomes,
            &pal,
            &mut sc,
            &CaveSettings::default(),
            0,
            &mut out,
        );
        assert!(String::from_utf8_lossy(&out).contains("minecraft:oak_log"));

        // Had `sub_bottom` not lowered the fast-path threshold, the block would be dropped.
        let mut broken = cols.clone();
        broken.sub_bottom = i32::MAX;
        let mut out = Vec::new();
        build_chunk_nbt(
            0,
            0,
            &broken,
            &biomes,
            &pal,
            &mut sc,
            &CaveSettings::default(),
            0,
            &mut out,
        );
        assert!(!String::from_utf8_lossy(&out).contains("minecraft:oak_log"));
    }
}
