//! Schematic models (`.schem`, `.nbt`, `.schematic`) used as custom trees and structures.
//!
//! The editor and the exporter share this loader: a schematic becomes a [`Blueprint`] — a dense
//! list of non-air blocks with palette entries already parsed into [`BlockDef`]s. Nothing here
//! knows about world placement; [`place`] turns a blueprint into world-space block positions.
//!
//! Supported on disk:
//! * Sponge `.schem` v2 and v3 (the format WorldEdit/WorldPainter write);
//! * Minecraft structure files (`.nbt` from a structure block);
//! * MCEdit `.schematic` (legacy numeric block ids, mapped to the modern blocks we know);
//! * Litematica `.litematic` (regions of palette + bit-packed long arrays).

use crate::nbt::{self, Value};
use crate::palette::parse_block;
use crate::palette::BlockDef;

/// Largest allowed side of a schematic (blocks). Bigger models are almost certainly a mistake.
pub const MAX_SIDE: i32 = 256;
/// Upper bound on decoded blocks, to keep a stray/oversized file from exhausting memory.
pub const MAX_BLOCKS: usize = 2_000_000;
/// Looser caps for the standalone 3D model viewer: a build can be inspected even when it is far
/// too big to stamp into a scene (a 400-block cathedral, a whole castle).
pub const VIEW_MAX_SIDE: i32 = 1024;
/// Upper bound on blocks decoded for viewing (~200 MB of [`SchemBlock`]s).
pub const VIEW_MAX_BLOCKS: usize = 24_000_000;

// The active size caps. Placement keeps them strict; [`parse_model`] widens them for one call on
// the current thread, so the same decoders serve both without threading a parameter everywhere.
thread_local! {
    static SIZE_LIMITS: std::cell::Cell<(i32, usize)> =
        const { std::cell::Cell::new((MAX_SIDE, MAX_BLOCKS)) };
}

/// One non-air block, in schematic-local coordinates (`0..size`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SchemBlock {
    pub x: i16,
    pub y: i16,
    pub z: i16,
    /// Index into [`Blueprint::palette`].
    pub block: u16,
}

/// A parsed schematic, ready to be stamped into a world.
#[derive(Clone, Debug, Default)]
pub struct Blueprint {
    /// Display name (file stem by default).
    pub name: String,
    /// `[width, height, length]` in blocks.
    pub size: [i32; 3],
    /// Distinct block states used by the model.
    pub palette: Vec<BlockDef>,
    /// Every non-air block.
    pub blocks: Vec<SchemBlock>,
}

/// Load a schematic from disk, decompressing gzip when present.
pub fn load(path: &std::path::Path) -> Result<Blueprint, String> {
    let raw = std::fs::read(path)
        .map_err(|e| format!("schematic: cannot read {}: {e}", path.display()))?;
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "schematic".into());
    parse(&raw, &name)
}

/// Load a model for the 3D viewer: same formats, but large builds that are too big to stamp are
/// accepted (see [`VIEW_MAX_SIDE`] / [`VIEW_MAX_BLOCKS`]).
pub fn load_model(path: &std::path::Path) -> Result<Blueprint, String> {
    let raw = std::fs::read(path)
        .map_err(|e| format!("schematic: cannot read {}: {e}", path.display()))?;
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "schematic".into());
    parse_model(&raw, &name)
}

/// Parse a model with the viewer's looser size caps.
pub fn parse_model(data: &[u8], name: &str) -> Result<Blueprint, String> {
    let prev = SIZE_LIMITS.with(|c| c.replace((VIEW_MAX_SIDE, VIEW_MAX_BLOCKS)));
    let out = parse(data, name);
    SIZE_LIMITS.with(|c| c.set(prev));
    out
}

/// Parse an in-memory schematic (gzip or plain NBT).
pub fn parse(data: &[u8], name: &str) -> Result<Blueprint, String> {
    let plain;
    let data = if data.starts_with(&[0x1f, 0x8b]) {
        plain = crate::level::gzip_decompress(data, 64 * 1024 * 1024)?;
        plain.as_slice()
    } else {
        data
    };
    let (_, root) = nbt::read_root(data)?;
    parse_nbt(&root, name)
}

fn parse_nbt(root: &Value, name: &str) -> Result<Blueprint, String> {
    if root.as_compound().is_none() {
        return Err("schematic: NBT root is not a compound".into());
    }
    // Sponge v3 nests the block data in `Blocks`.
    if let Some(blocks) = root.get("Blocks").filter(|v| v.as_compound().is_some()) {
        if let (Some(data), Some(palette)) = (
            blocks.get("Data").and_then(|v| v.as_byte_array()),
            blocks.get("Palette").and_then(|v| v.as_compound()),
        ) {
            let size = size_of(root)?;
            let table = palette_from_compound(palette)?;
            return decode_indices(size, data, &table, name);
        }
    }
    // Sponge v2.
    if let (Some(data), Some(palette)) = (
        root.get("BlockData").and_then(|v| v.as_byte_array()),
        root.get("Palette").and_then(|v| v.as_compound()),
    ) {
        let size = size_of(root)?;
        let table = palette_from_compound(palette)?;
        return decode_indices(size, data, &table, name);
    }
    // Minecraft structure file (a list of {state, pos}).
    if let (Some(blocks), Some(palette)) = (
        root.get("blocks").and_then(|v| v.as_list()),
        root.get("palette").and_then(|v| v.as_list()),
    ) {
        let size = structure_size(root)?;
        let table = palette_from_list(palette)?;
        return decode_blocks(size, blocks, &table, name);
    }
    // Litematica `.litematic`: named regions of a palette and bit-packed long arrays.
    if let Some(regions) = root.get("Regions").and_then(|v| v.as_compound()) {
        return decode_litematic(regions, name);
    }
    // MCEdit .schematic: legacy numeric ids.
    if let Some(blocks) = root.get("Blocks").and_then(|v| v.as_byte_array()) {
        let size = size_of(root)?;
        let add = root.get("AddBlocks").and_then(|v| v.as_byte_array());
        return decode_legacy(size, blocks, add, name);
    }
    Err(
        "schematic: unknown format (expected Sponge .schem, structure .nbt, MCEdit .schematic or \
         Litematica .litematic)"
            .into(),
    )
}

fn size_of(root: &Value) -> Result<[i32; 3], String> {
    let get = |k: &str| -> i32 { root.get(k).and_then(|v| v.as_i32()).unwrap_or(0) };
    let size = [get("Width"), get("Height"), get("Length")];
    check_size(size)?;
    Ok(size)
}

fn structure_size(root: &Value) -> Result<[i32; 3], String> {
    let list = root
        .get("size")
        .and_then(|v| v.as_list())
        .ok_or_else(|| "schematic: structure has no size".to_string())?;
    if list.len() != 3 {
        return Err("schematic: structure size must have three entries".into());
    }
    let size = [
        list[0].as_i32().unwrap_or(0),
        list[1].as_i32().unwrap_or(0),
        list[2].as_i32().unwrap_or(0),
    ];
    check_size(size)?;
    Ok(size)
}

fn check_size(size: [i32; 3]) -> Result<(), String> {
    let (max_side, max_blocks) = SIZE_LIMITS.with(|c| c.get());
    let [w, h, l] = size;
    if w <= 0 || h <= 0 || l <= 0 {
        return Err(format!("schematic: invalid size {w}x{h}x{l}"));
    }
    if w > max_side || h > max_side || l > max_side {
        return Err(format!(
            "schematic: {w}x{h}x{l} exceeds the {max_side}-block side limit"
        ));
    }
    if (w as i64) * (h as i64) * (l as i64) > max_blocks as i64 {
        return Err(format!(
            "schematic: {w}x{h}x{l} exceeds the {max_blocks}-block limit"
        ));
    }
    Ok(())
}

fn palette_from_compound(palette: &[(String, Value)]) -> Result<Vec<Option<BlockDef>>, String> {
    let mut entries: Vec<(String, i32)> = Vec::new();
    let mut max = 0i32;
    for (name, value) in palette {
        let id = value
            .as_i32()
            .ok_or_else(|| format!("schematic: palette entry {name:?} is not an integer"))?;
        if id < 0 {
            return Err(format!("schematic: negative palette id {id} for {name:?}"));
        }
        max = max.max(id);
        entries.push((name.clone(), id));
    }
    let mut slots: Vec<Option<BlockDef>> = vec![None; max as usize + 1];
    for (name, id) in entries {
        if is_air(&name) {
            continue;
        }
        slots[id as usize] = Some(parse_block(&name)?);
    }
    Ok(slots)
}

fn palette_from_list(palette: &[Value]) -> Result<Vec<Option<BlockDef>>, String> {
    let mut out = Vec::with_capacity(palette.len());
    for entry in palette {
        let name = entry
            .get("Name")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "schematic: structure palette entry has no Name".to_string())?;
        let mut raw = name.to_string();
        if let Some(props) = entry.get("Properties").and_then(|v| v.as_compound()) {
            let mut pairs: Vec<(String, String)> = props
                .iter()
                .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                .collect();
            pairs.sort();
            if !pairs.is_empty() {
                let body = pairs
                    .iter()
                    .map(|(k, v)| format!("{k}={v}"))
                    .collect::<Vec<_>>()
                    .join(",");
                raw = format!("{raw}[{body}]");
            }
        }
        if is_air(&raw) {
            out.push(None);
        } else {
            out.push(Some(parse_block(&raw)?));
        }
    }
    Ok(out)
}

/// A 3-vector as Litematica stores it: an int array, a list, or a compound with x/y/z or X/Y/Z.
fn vec3i(v: &Value) -> Option<[i32; 3]> {
    if let Some(a) = v.as_int_array() {
        if a.len() == 3 {
            return Some([a[0], a[1], a[2]]);
        }
    }
    if let Some(l) = v.as_list() {
        if l.len() == 3 {
            return Some([l[0].as_i32()?, l[1].as_i32()?, l[2].as_i32()?]);
        }
    }
    let get = |k: &str| v.get(k).and_then(|x| x.as_i32());
    Some([
        get("x").or_else(|| get("X"))?,
        get("y").or_else(|| get("Y"))?,
        get("z").or_else(|| get("Z"))?,
    ])
}

/// Decode a Litematica schematic: each region has a `BlockStatePalette` and a `BlockStates` long
/// array with palette indices packed continuously (values cross long boundaries). Regions are
/// merged into one blueprint in the bounding box of all of them.
fn decode_litematic(regions: &[(String, Value)], name: &str) -> Result<Blueprint, String> {
    struct Region<'a> {
        min: [i32; 3],
        dim: [i32; 3],
        bits: u32,
        palette: Vec<Option<BlockDef>>,
        states: &'a [i64],
    }

    let mut parsed = Vec::new();
    for (key, region) in regions {
        let pos = region
            .get("Position")
            .and_then(vec3i)
            .ok_or_else(|| format!("schematic: litematic region {key:?} has no Position"))?;
        let size = region
            .get("Size")
            .and_then(vec3i)
            .ok_or_else(|| format!("schematic: litematic region {key:?} has no Size"))?;
        let palette = region
            .get("BlockStatePalette")
            .and_then(|v| v.as_list())
            .ok_or_else(|| format!("schematic: litematic region {key:?} has no palette"))?;
        let states = region
            .get("BlockStates")
            .and_then(|v| v.as_long_array())
            .ok_or_else(|| format!("schematic: litematic region {key:?} has no BlockStates"))?;
        // Litematica stores negative sizes for regions that extend towards the origin.
        let mut min = [0i32; 3];
        let mut dim = [0i32; 3];
        for k in 0..3 {
            if size[k] >= 0 {
                min[k] = pos[k];
                dim[k] = size[k];
            } else {
                min[k] = pos[k] + size[k] + 1;
                dim[k] = -size[k];
            }
        }
        if dim.iter().any(|&d| d == 0) {
            continue;
        }
        let table = palette_from_list(palette)?;
        let n = table.len().max(1) as u32;
        let bits = (32 - (n - 1).leading_zeros()).max(2);
        parsed.push(Region {
            min,
            dim,
            bits,
            palette: table,
            states,
        });
    }
    if parsed.is_empty() {
        return Err("schematic: litematic has no regions with blocks".into());
    }

    let mut gmin = [i32::MAX; 3];
    let mut gmax = [i32::MIN; 3];
    for r in &parsed {
        for k in 0..3 {
            gmin[k] = gmin[k].min(r.min[k]);
            gmax[k] = gmax[k].max(r.min[k] + r.dim[k]);
        }
    }
    let size = [gmax[0] - gmin[0], gmax[1] - gmin[1], gmax[2] - gmin[2]];
    check_size(size)?;

    let mut blocks = Vec::new();
    let mut used = Vec::new();
    let mut index = std::collections::HashMap::new();
    for r in &parsed {
        let volume = r.dim[0] as usize * r.dim[1] as usize * r.dim[2] as usize;
        let needed = (volume as u64 * r.bits as u64).div_ceil(64) as usize;
        if r.states.len() < needed {
            return Err(format!(
                "schematic: litematic BlockStates has {} longs, {} needed",
                r.states.len(),
                needed
            ));
        }
        for y in 0..r.dim[1] {
            for z in 0..r.dim[2] {
                for x in 0..r.dim[0] {
                    let i = ((y as usize * r.dim[2] as usize) + z as usize) * r.dim[0] as usize
                        + x as usize;
                    let state = packed_at(r.states, r.bits, i) as u16;
                    let pos = [
                        (r.min[0] + x - gmin[0]) as i16,
                        (r.min[1] + y - gmin[1]) as i16,
                        (r.min[2] + z - gmin[2]) as i16,
                    ];
                    intern(
                        &r.palette,
                        &mut blocks,
                        &mut used,
                        &mut index,
                        state,
                        pos,
                        "litematic",
                    )?;
                }
            }
        }
    }

    Ok(Blueprint {
        name: name.to_string(),
        size,
        palette: used,
        blocks,
    })
}

/// Read palette index `index` from a Litematica bit array: little-endian, packed contiguously
/// with values allowed to straddle a long boundary.
fn packed_at(longs: &[i64], bits: u32, index: usize) -> u32 {
    let mask = (1u64 << bits) - 1;
    let start = index as u64 * bits as u64;
    let first = (start >> 6) as usize;
    let last = ((start + bits as u64 - 1) >> 6) as usize;
    let shift = (start & 63) as u32;
    let mut value = (longs[first] as u64) >> shift;
    if last != first {
        value |= (longs[last] as u64) << (64 - shift);
    }
    (value & mask) as u32
}

fn is_air(raw: &str) -> bool {
    let name = raw.split('[').next().unwrap_or(raw).trim();
    let name = name.strip_prefix("minecraft:").unwrap_or(name);
    name == "air"
        || name == "cave_air"
        || name == "void_air"
        || name == "structure_void"
        || name == "barrier"
}

fn read_varint(data: &[u8], at: &mut usize) -> Result<u32, String> {
    let mut value = 0u32;
    let mut shift = 0;
    for _ in 0..5 {
        let byte = *data
            .get(*at)
            .ok_or_else(|| "schematic: block data ended early".to_string())?;
        *at += 1;
        value |= ((byte & 0x7f) as u32) << shift;
        if byte & 0x80 == 0 {
            return Ok(value);
        }
        shift += 7;
    }
    Err("schematic: varint is too long".into())
}

fn intern(
    palette: &[Option<BlockDef>],
    blocks: &mut Vec<SchemBlock>,
    used: &mut Vec<BlockDef>,
    index: &mut std::collections::HashMap<u16, u16>,
    state: u16,
    pos: [i16; 3],
    where_: &str,
) -> Result<(), String> {
    if state as usize >= palette.len() {
        return Err(format!(
            "schematic: {where_} block {state} is outside the palette (len {})",
            palette.len()
        ));
    }
    let Some(def) = &palette[state as usize] else {
        return Ok(());
    };
    let local = match index.get(&state) {
        Some(&id) => id,
        None => {
            let id = used.len() as u16;
            used.push(def.clone());
            index.insert(state, id);
            id
        }
    };
    blocks.push(SchemBlock {
        x: pos[0],
        y: pos[1],
        z: pos[2],
        block: local,
    });
    Ok(())
}

fn decode_indices(
    size: [i32; 3],
    data: &[u8],
    palette: &[Option<BlockDef>],
    name: &str,
) -> Result<Blueprint, String> {
    let [w, h, l] = size;
    let count = (w as usize) * (h as usize) * (l as usize);
    let mut blocks = Vec::new();
    let mut used = Vec::new();
    let mut index = std::collections::HashMap::new();
    let mut at = 0usize;
    for i in 0..count {
        let state = read_varint(data, &mut at)? as u16;
        let x = i % w as usize;
        let z = (i / w as usize) % l as usize;
        let y = i / (w as usize * l as usize);
        intern(
            palette,
            &mut blocks,
            &mut used,
            &mut index,
            state,
            [x as i16, y as i16, z as i16],
            name,
        )?;
    }
    Ok(Blueprint {
        name: name.to_string(),
        size,
        palette: used,
        blocks,
    })
}

fn decode_blocks(
    size: [i32; 3],
    list: &[Value],
    palette: &[Option<BlockDef>],
    name: &str,
) -> Result<Blueprint, String> {
    let mut blocks = Vec::new();
    let mut used = Vec::new();
    let mut index = std::collections::HashMap::new();
    for entry in list {
        let state = entry
            .get("state")
            .and_then(|v| v.as_i32())
            .ok_or_else(|| "schematic: structure block has no state".to_string())?
            as u16;
        let pos = entry
            .get("pos")
            .and_then(|v| v.as_list())
            .ok_or_else(|| "schematic: structure block has no pos".to_string())?;
        if pos.len() != 3 {
            return Err("schematic: structure pos must have three entries".into());
        }
        let p = [
            pos[0].as_i32().unwrap_or(0) as i16,
            pos[1].as_i32().unwrap_or(0) as i16,
            pos[2].as_i32().unwrap_or(0) as i16,
        ];
        intern(palette, &mut blocks, &mut used, &mut index, state, p, name)?;
    }
    Ok(Blueprint {
        name: name.to_string(),
        size,
        palette: used,
        blocks,
    })
}

fn decode_legacy(
    size: [i32; 3],
    data: &[u8],
    add: Option<&Vec<u8>>,
    name: &str,
) -> Result<Blueprint, String> {
    let [w, h, l] = size;
    let count = (w as usize) * (h as usize) * (l as usize);
    if data.len() < count {
        return Err(format!(
            "schematic: legacy Blocks has {} entries, expected {count}",
            data.len()
        ));
    }
    let mut blocks = Vec::new();
    let mut used = Vec::new();
    let mut index = std::collections::HashMap::new();
    for i in 0..count {
        let mut id = data[i] as u16;
        if let Some(add) = add {
            // AddBlocks packs one 4-bit high nibble per block, two blocks per byte.
            let nibble = if i % 2 == 0 {
                add[i / 2] & 0x0f
            } else {
                add[i / 2] >> 4
            };
            id |= (nibble as u16) << 8;
        }
        let Some(raw) = legacy_block(id) else {
            continue;
        };
        let def = parse_block(raw)?;
        let local = match index.get(&id) {
            Some(&b) => b,
            None => {
                let b = used.len() as u16;
                used.push(def);
                index.insert(id, b);
                b
            }
        };
        let x = i % w as usize;
        let z = (i / w as usize) % l as usize;
        let y = i / (w as usize * l as usize);
        blocks.push(SchemBlock {
            x: x as i16,
            y: y as i16,
            z: z as i16,
            block: local,
        });
    }
    Ok(Blueprint {
        name: name.to_string(),
        size,
        palette: used,
        blocks,
    })
}

/// A small legacy-id map, enough for the decorative builds people actually use as objects.
fn legacy_block(id: u16) -> Option<&'static str> {
    Some(match id {
        0 => return None,
        1 => "minecraft:stone",
        2 => "minecraft:grass_block",
        3 => "minecraft:dirt",
        4 => "minecraft:cobblestone",
        5 => "minecraft:oak_planks",
        7 => "minecraft:bedrock",
        8 => "minecraft:water",
        9 => "minecraft:water",
        12 => "minecraft:sand",
        13 => "minecraft:gravel",
        17 => "minecraft:oak_log",
        18 => "minecraft:oak_leaves",
        20 => "minecraft:glass",
        24 => "minecraft:sandstone",
        35 => "minecraft:white_wool",
        41 => "minecraft:gold_block",
        42 => "minecraft:iron_block",
        43 => "minecraft:smooth_stone",
        44 => "minecraft:smooth_stone_slab",
        45 => "minecraft:bricks",
        47 => "minecraft:bookshelf",
        48 => "minecraft:mossy_cobblestone",
        49 => "minecraft:obsidian",
        50 => "minecraft:torch",
        53 => "minecraft:oak_stairs",
        54 => "minecraft:chest",
        57 => "minecraft:diamond_block",
        58 => "minecraft:crafting_table",
        60 => "minecraft:farmland",
        65 => "minecraft:ladder",
        67 => "minecraft:cobblestone_stairs",
        80 => "minecraft:snow_block",
        85 => "minecraft:oak_fence",
        87 => "minecraft:netherrack",
        89 => "minecraft:glowstone",
        98 => "minecraft:stone_bricks",
        101 => "minecraft:iron_bars",
        102 => "minecraft:glass_pane",
        126 => "minecraft:oak_slab",
        128 => "minecraft:sandstone_stairs",
        134 => "minecraft:spruce_stairs",
        135 => "minecraft:birch_stairs",
        136 => "minecraft:jungle_stairs",
        139 => "minecraft:cobblestone_wall",
        155 => "minecraft:quartz_block",
        159 => "minecraft:terracotta",
        161 => "minecraft:acacia_leaves",
        162 => "minecraft:acacia_log",
        172 => "minecraft:terracotta",
        179 => "minecraft:red_sandstone",
        181 => "minecraft:red_sandstone_slab",
        _ => return None,
    })
}

fn write_varint(out: &mut Vec<u8>, mut value: u32) {
    loop {
        let byte = (value & 0x7f) as u8;
        value >>= 7;
        if value == 0 {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

/// Write `bp` as a Sponge `.schem` v3 file (gzip-compressed NBT).
///
/// Normalising every imported model to this format keeps scene folders portable: a scene only
/// needs its `schematics/*.schem` files, whatever the user imported originally.
pub fn write_sponge(path: &std::path::Path, bp: &Blueprint) -> Result<(), String> {
    let [w, h, l] = bp.size;
    let count = (w as usize) * (h as usize) * (l as usize);
    let mut states = vec![0u16; count];
    for b in &bp.blocks {
        let i = ((b.y as usize) * l as usize + b.z as usize) * w as usize + b.x as usize;
        if i < count {
            states[i] = b.block + 1; // 0 = air
        }
    }

    let mut data = Vec::with_capacity(count);
    for state in states {
        write_varint(&mut data, state as u32);
    }

    let mut out = Vec::new();
    nbt::w_tag(&mut out, nbt::TAG_COMPOUND, "Schematic");
    nbt::w_tag(&mut out, nbt::TAG_INT, "Version");
    nbt::w_i32(&mut out, 3);
    nbt::w_tag(&mut out, nbt::TAG_INT, "DataVersion");
    nbt::w_i32(&mut out, 2860);
    nbt::w_tag(&mut out, nbt::TAG_SHORT, "Width");
    nbt::w_i16(&mut out, w as i16);
    nbt::w_tag(&mut out, nbt::TAG_SHORT, "Height");
    nbt::w_i16(&mut out, h as i16);
    nbt::w_tag(&mut out, nbt::TAG_SHORT, "Length");
    nbt::w_i16(&mut out, l as i16);
    nbt::w_tag(&mut out, nbt::TAG_COMPOUND, "Blocks");
    nbt::w_tag(&mut out, nbt::TAG_COMPOUND, "Palette");
    // Palette id 0 is air.
    nbt::w_tag(&mut out, nbt::TAG_INT, "minecraft:air");
    nbt::w_i32(&mut out, 0);
    for (i, def) in bp.palette.iter().enumerate() {
        let mut raw = def.name.clone();
        if !def.props.is_empty() {
            let body = def
                .props
                .iter()
                .map(|(k, v)| format!("{k}={v}"))
                .collect::<Vec<_>>()
                .join(",");
            raw = format!("{raw}[{body}]");
        }
        nbt::w_tag(&mut out, nbt::TAG_INT, &raw);
        nbt::w_i32(&mut out, i as i32 + 1);
    }
    out.push(nbt::TAG_END);
    nbt::w_tag(&mut out, nbt::TAG_BYTE_ARRAY, "Data");
    nbt::w_i32(&mut out, data.len() as i32);
    out.extend_from_slice(&data);
    nbt::w_tag(&mut out, nbt::TAG_LIST, "BlockEntities");
    out.push(nbt::TAG_COMPOUND);
    nbt::w_i32(&mut out, 0);
    out.push(nbt::TAG_END);
    out.push(nbt::TAG_END);

    let gz = crate::level::gzip_compress(&out, 6)?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("schematic: cannot create {}: {e}", parent.display()))?;
    }
    std::fs::write(path, gz).map_err(|e| format!("schematic: cannot write {}: {e}", path.display()))
}

/// Stamp `bp` into world space with its bottom-centre at `(x, base_y, z)`.
///
/// `f` receives absolute block coordinates. The Y coordinate uses the chest-style convention:
/// the first block sits at `base_y`, so a caller that wants the model to rest *on* the surface
/// passes `surface + 1`.
pub fn place(bp: &Blueprint, x: i32, base_y: i32, z: i32, mut f: impl FnMut(i32, i32, i32, u16)) {
    let [w, _, l] = bp.size;
    let ox = x - w / 2;
    let oz = z - l / 2;
    for b in &bp.blocks {
        f(
            ox + b.x as i32,
            base_y + b.y as i32,
            oz + b.z as i32,
            b.block,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn varints_decode_like_leb128() {
        for (bytes, want) in [
            (&[0u8][..], 0u32),
            (&[0x7f][..], 127),
            (&[0x80, 0x01][..], 128),
            (&[0xff, 0x7f][..], 16383),
        ] {
            let mut at = 0;
            assert_eq!(read_varint(bytes, &mut at).unwrap(), want);
            assert_eq!(at, bytes.len());
        }
        let mut at = 0;
        assert!(read_varint(&[0x80, 0x80], &mut at).is_err());
    }

    #[test]
    fn air_names_are_skipped() {
        assert!(is_air("minecraft:air"));
        assert!(is_air("air"));
        assert!(is_air("minecraft:cave_air"));
        assert!(is_air("minecraft:structure_void"));
        assert!(!is_air("minecraft:oak_log[axis=y]"));
        assert!(!is_air("minecraft:air_tight"));
    }

    #[test]
    fn legacy_ids_map_or_skip() {
        assert_eq!(legacy_block(1), Some("minecraft:stone"));
        assert_eq!(legacy_block(17), Some("minecraft:oak_log"));
        assert_eq!(legacy_block(0), None);
        assert_eq!(legacy_block(999), None);
    }

    /// A 2x2x2 Sponge v3 schematic with air in one corner.
    #[test]
    fn parses_sponge_v3_and_places_bottom_centred() {
        // palette: 0 = air, 1 = stone, 2 = oak_log
        // y-major order: index = (y * L + z) * W + x
        let data = [1u8, 1, 1, 2, 2, 2, 0, 1];

        let mut blocks = Vec::new();
        nbt::w_tag(&mut blocks, nbt::TAG_COMPOUND, "Palette");
        nbt::w_tag(&mut blocks, nbt::TAG_INT, "minecraft:air");
        nbt::w_i32(&mut blocks, 0);
        nbt::w_tag(&mut blocks, nbt::TAG_INT, "minecraft:stone");
        nbt::w_i32(&mut blocks, 1);
        nbt::w_tag(&mut blocks, nbt::TAG_INT, "minecraft:oak_log[axis=y]");
        nbt::w_i32(&mut blocks, 2);
        blocks.push(nbt::TAG_END);
        nbt::w_tag(&mut blocks, nbt::TAG_BYTE_ARRAY, "Data");
        nbt::w_i32(&mut blocks, data.len() as i32);
        blocks.extend_from_slice(&data);
        blocks.push(nbt::TAG_END);

        let mut root = Vec::new();
        nbt::w_tag(&mut root, nbt::TAG_COMPOUND, "Schematic");
        nbt::w_tag(&mut root, nbt::TAG_INT, "Version");
        nbt::w_i32(&mut root, 3);
        nbt::w_tag(&mut root, nbt::TAG_SHORT, "Width");
        nbt::w_i16(&mut root, 2);
        nbt::w_tag(&mut root, nbt::TAG_SHORT, "Height");
        nbt::w_i16(&mut root, 2);
        nbt::w_tag(&mut root, nbt::TAG_SHORT, "Length");
        nbt::w_i16(&mut root, 2);
        nbt::w_tag(&mut root, nbt::TAG_COMPOUND, "Blocks");
        root.extend_from_slice(&blocks);
        root.push(nbt::TAG_END);

        let bp = parse(&root, "tiny").unwrap();
        assert_eq!(bp.size, [2, 2, 2]);
        assert_eq!(bp.palette.len(), 2);
        assert_eq!(bp.blocks.len(), 7);
        assert_eq!(bp.palette[0].name, "minecraft:stone");
        assert_eq!(bp.palette[1].props[0].1, "y");

        let mut placed = Vec::new();
        place(&bp, 10, 65, 20, |x, y, z, id| placed.push((x, y, z, id)));
        assert_eq!(placed.len(), 7);
        // Bottom-centre: ox = 10 - 1, oz = 20 - 1.
        assert!(placed.iter().any(|&(x, y, z, _)| (x, y, z) == (9, 65, 19)));
        assert!(placed
            .iter()
            .all(|&(x, _, z, _)| x >= 9 && x <= 10 && z >= 19 && z <= 20));
    }

    #[test]
    fn write_sponge_roundtrips_through_load() {
        let bp = Blueprint {
            name: "tiny".into(),
            size: [3, 2, 4],
            palette: vec![
                parse_block("minecraft:stone").unwrap(),
                parse_block("minecraft:oak_log[axis=y]").unwrap(),
            ],
            blocks: vec![
                SchemBlock {
                    x: 0,
                    y: 0,
                    z: 0,
                    block: 0,
                },
                SchemBlock {
                    x: 2,
                    y: 1,
                    z: 3,
                    block: 1,
                },
                SchemBlock {
                    x: 1,
                    y: 1,
                    z: 2,
                    block: 0,
                },
            ],
        };
        let path = std::env::temp_dir().join(format!("merna_schem_{}.schem", std::process::id()));
        write_sponge(&path, &bp).unwrap();
        let back = load(&path).unwrap();
        let _ = std::fs::remove_file(&path);
        assert_eq!(back.size, bp.size);
        assert_eq!(back.palette.len(), 2);
        // Block-state properties survive the normalising write.
        assert!(back.palette.iter().any(|p| {
            p.name == "minecraft:oak_log" && p.props == [("axis".to_string(), "y".to_string())]
        }));
        let key = |b: &SchemBlock| (b.x, b.y, b.z);
        let mut want: Vec<_> = bp.blocks.iter().map(key).collect();
        let mut got: Vec<_> = back.blocks.iter().map(key).collect();
        want.sort();
        got.sort();
        assert_eq!(got, want);
        // Ids resolve back to the same block states.
        for b in &back.blocks {
            let at = bp.blocks.iter().find(|w| key(w) == key(b)).unwrap();
            assert_eq!(
                back.palette[b.block as usize].name,
                bp.palette[at.block as usize].name
            );
        }
    }
    /// Write one Litematica region into `out` (a compound named `key`).
    fn litematic_region(
        out: &mut Vec<u8>,
        key: &str,
        pos: [i32; 3],
        size: [i32; 3],
        palette: &[&str],
        word: i64,
    ) {
        nbt::w_tag(out, nbt::TAG_COMPOUND, key);
        nbt::w_tag(out, nbt::TAG_INT_ARRAY, "Position");
        nbt::w_i32(out, 3);
        for v in pos {
            nbt::w_i32(out, v);
        }
        nbt::w_tag(out, nbt::TAG_INT_ARRAY, "Size");
        nbt::w_i32(out, 3);
        for v in size {
            nbt::w_i32(out, v);
        }
        nbt::w_tag(out, nbt::TAG_LIST, "BlockStatePalette");
        out.push(nbt::TAG_COMPOUND);
        nbt::w_i32(out, palette.len() as i32);
        for name in palette {
            nbt::w_tag(out, nbt::TAG_STRING, "Name");
            nbt::w_str(out, name);
            out.push(nbt::TAG_END);
        }
        nbt::w_tag(out, nbt::TAG_LONG_ARRAY, "BlockStates");
        nbt::w_i32(out, 1);
        nbt::w_i64(out, word);
        out.push(nbt::TAG_END);
    }

    /// Pack `values` as a Litematica bit array (little-endian, straddling long boundaries).
    fn pack(values: &[u32], bits: u32) -> Vec<i64> {
        let mut longs = vec![0u64; (values.len() * bits as usize).div_ceil(64)];
        for (i, &v) in values.iter().enumerate() {
            let bit = i * bits as usize;
            let first = bit / 64;
            let shift = bit % 64;
            longs[first] |= (v as u64) << shift;
            if shift + bits as usize > 64 {
                longs[first + 1] |= (v as u64) >> (64 - shift);
            }
        }
        longs.into_iter().map(|v| v as i64).collect()
    }

    #[test]
    fn packed_indices_cross_long_boundaries() {
        let values: Vec<u32> = (0..20).map(|i| (i * 7 % 32) as u32).collect();
        let longs = pack(&values, 5);
        for (i, &v) in values.iter().enumerate() {
            assert_eq!(packed_at(&longs, 5, i), v, "index {i}");
        }
    }

    /// A 2x2x2 Litematica region, 2 bits per index, x fastest then z then y.
    #[test]
    fn parses_litematic_and_places_bottom_centred() {
        let mut regions = Vec::new();
        nbt::w_tag(&mut regions, nbt::TAG_COMPOUND, "Regions");
        // palette: 0 = air, 1 = stone, 2 = oak_log; values in index order.
        let values = [1u32, 1, 1, 2, 2, 2, 0, 1];
        let longs = pack(&values, 2);
        litematic_region(
            &mut regions,
            "main",
            [10, 0, 20],
            [2, 2, 2],
            &[
                "minecraft:air",
                "minecraft:stone",
                "minecraft:oak_log[axis=y]",
            ],
            longs[0],
        );
        regions.push(nbt::TAG_END);

        let mut root = Vec::new();
        nbt::w_tag(&mut root, nbt::TAG_COMPOUND, "Litematic");
        nbt::w_tag(&mut root, nbt::TAG_INT, "Version");
        nbt::w_i32(&mut root, 6);
        nbt::w_tag(&mut root, nbt::TAG_INT, "MinecraftDataVersion");
        nbt::w_i32(&mut root, 3955);
        root.extend_from_slice(&regions);
        root.push(nbt::TAG_END);

        let bp = parse(&root, "litematic").unwrap();
        assert_eq!(bp.size, [2, 2, 2]);
        assert_eq!(bp.blocks.len(), 7);
        assert_eq!(bp.palette[0].name, "minecraft:stone");
        assert_eq!(bp.palette[1].name, "minecraft:oak_log");
        let at = |x: i16, y: i16, z: i16| {
            bp.blocks
                .iter()
                .find(|b| (b.x, b.y, b.z) == (x, y, z))
                .map(|b| bp.palette[b.block as usize].name.clone())
        };
        assert_eq!(at(1, 1, 1).as_deref(), Some("minecraft:stone"));
        assert_eq!(at(0, 1, 1), None);

        let mut placed = Vec::new();
        place(&bp, 10, 65, 20, |x, y, z, id| placed.push((x, y, z, id)));
        assert_eq!(placed.len(), 7);
        // Bottom-centre: ox = 10 - 1, oz = 20 - 1.
        assert!(placed.iter().any(|&(x, y, z, _)| (x, y, z) == (9, 65, 19)));
    }

    #[test]
    fn litematic_negative_size_is_normalised() {
        let mut regions = Vec::new();
        nbt::w_tag(&mut regions, nbt::TAG_COMPOUND, "Regions");
        let values = [1u32; 8];
        let longs = pack(&values, 2);
        litematic_region(
            &mut regions,
            "neg",
            [10, 5, 20],
            [-2, -2, -2],
            &["minecraft:air", "minecraft:stone"],
            longs[0],
        );
        regions.push(nbt::TAG_END);

        let mut root = Vec::new();
        nbt::w_tag(&mut root, nbt::TAG_COMPOUND, "Litematic");
        root.extend_from_slice(&regions);
        root.push(nbt::TAG_END);

        let bp = parse(&root, "neg").unwrap();
        assert_eq!(bp.size, [2, 2, 2]);
        assert_eq!(bp.blocks.len(), 8);
    }
}
