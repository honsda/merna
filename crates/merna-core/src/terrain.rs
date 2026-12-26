//! Block / terrain model.
//!
//! merna writes a clean, deterministic version of the WorldPainter terrain profile:
//!
//! * `bedrock` at Y = -64, `deepslate` from -63 to -1, `stone` from 0 upwards;
//! * a top layer per material (grass_block + dirt, podzol + dirt, sand, snow_block, gravel,
//!   mud, red_sand, layered terracotta for mesa, sand for desert);
//! * water from `terrain top + 1` to the water level (`water.png - hoff`).
//!
//! WorldPainter additionally populates ores, caves, aquifers, plants, chests, high-altitude snow
//! and random gravel/dirt/tuff blobs, and varies the layer depth with noise. None of that changes
//! the walkable surface, heights or biomes, and none of it is needed for our scenes.

use crate::meta::{BiomeDef, SceneMeta};
use std::sync::OnceLock;

pub const MIN_Y: i32 = -64;
pub const MAX_Y: i32 = 320;
pub const MIN_SECTION: i32 = MIN_Y >> 4; // -4
pub const MAX_SECTION: i32 = (MAX_Y >> 4) - 1; // 19
pub const SECTION_COUNT: usize = (MAX_SECTION - MIN_SECTION + 1) as usize; // 24

/// Maximum thickness of a top layer (used for fast-path section tests).
pub const MAX_LAYER_DEPTH: i32 = 6;

// Global block-state ids (dense, small; used as bits in a u64 presence mask).
pub const B_AIR: u16 = 0;
pub const B_BEDROCK: u16 = 1;
pub const B_DEEPSLATE: u16 = 2;
pub const B_STONE: u16 = 3;
pub const B_DIRT: u16 = 4;
pub const B_GRASS_BLOCK: u16 = 5;
pub const B_PODZOL: u16 = 6;
pub const B_SAND: u16 = 7;
pub const B_GRAVEL: u16 = 8;
pub const B_MUD: u16 = 9;
pub const B_SNOW_BLOCK: u16 = 10;
pub const B_RED_SAND: u16 = 11;
pub const B_TERRACOTTA: u16 = 12;
pub const B_ORANGE_TERRACOTTA: u16 = 13;
pub const B_YELLOW_TERRACOTTA: u16 = 14;
pub const B_BROWN_TERRACOTTA: u16 = 15;
pub const B_WHITE_TERRACOTTA: u16 = 16;
pub const B_LIGHT_GRAY_TERRACOTTA: u16 = 17;
pub const B_RED_TERRACOTTA: u16 = 18;
pub const B_WATER: u16 = 19;
// Decoration blocks (deterministic tree scatter). Never written by terrain_at; only the
// overlay path in the chunk encoder uses them.
pub const B_OAK_LOG: u16 = 20;
pub const B_OAK_LEAVES: u16 = 21;
pub const B_BIRCH_LOG: u16 = 22;
pub const B_BIRCH_LEAVES: u16 = 23;
pub const B_SPRUCE_LOG: u16 = 24;
pub const B_SPRUCE_LEAVES: u16 = 25;
// Cave blocks: written by the cave carver and by underground-biome surface decoration.
pub const B_CAVE_AIR: u16 = 26;
pub const B_LAVA: u16 = 27;
pub const B_MOSS_BLOCK: u16 = 28;
pub const B_SCULK: u16 = 29;
pub const B_DRIPSTONE_BLOCK: u16 = 30;
pub const BLOCK_COUNT: usize = 31;
/// Tree blocks accepted by `verify` above the terrain surface.
pub const TREE_BLOCKS: [u16; 6] = [
    B_OAK_LOG,
    B_OAK_LEAVES,
    B_BIRCH_LOG,
    B_BIRCH_LEAVES,
    B_SPRUCE_LOG,
    B_SPRUCE_LEAVES,
];
/// Upper bound on the resolved block table: the built-ins plus palette entries
/// (`meta.palette`, trees and structures refuse to grow past 256 blocks).
pub const MAX_BLOCKS: usize = 256;

/// `(name, properties)` for every global block id. Matches the palette entries WorldPainter
/// writes for the same blocks (e.g. `grass_block` carries `snowy=false`, `water` carries
/// `level=0`).
pub const BLOCKS: [(&str, &[(&str, &str)]); BLOCK_COUNT] = [
    ("minecraft:air", &[]),
    ("minecraft:bedrock", &[]),
    ("minecraft:deepslate", &[]),
    ("minecraft:stone", &[]),
    ("minecraft:dirt", &[]),
    ("minecraft:grass_block", &[("snowy", "false")]),
    ("minecraft:podzol", &[("snowy", "false")]),
    ("minecraft:sand", &[]),
    ("minecraft:gravel", &[]),
    ("minecraft:mud", &[]),
    ("minecraft:snow_block", &[]),
    ("minecraft:red_sand", &[]),
    ("minecraft:terracotta", &[]),
    ("minecraft:orange_terracotta", &[]),
    ("minecraft:yellow_terracotta", &[]),
    ("minecraft:brown_terracotta", &[]),
    ("minecraft:white_terracotta", &[]),
    ("minecraft:light_gray_terracotta", &[]),
    ("minecraft:red_terracotta", &[]),
    ("minecraft:water", &[("level", "0")]),
    ("minecraft:oak_log", &[("axis", "y")]),
    (
        "minecraft:oak_leaves",
        &[("distance", "1"), ("persistent", "true")],
    ),
    ("minecraft:birch_log", &[("axis", "y")]),
    (
        "minecraft:birch_leaves",
        &[("distance", "1"), ("persistent", "true")],
    ),
    ("minecraft:spruce_log", &[("axis", "y")]),
    (
        "minecraft:spruce_leaves",
        &[("distance", "1"), ("persistent", "true")],
    ),
    ("minecraft:cave_air", &[]),
    ("minecraft:lava", &[("level", "0")]),
    ("minecraft:moss_block", &[]),
    ("minecraft:sculk", &[]),
    ("minecraft:dripstone_block", &[]),
];

/// Look up a global block id by its resource name (used by `verify`).
pub fn block_id_by_name(name: &str) -> Option<u16> {
    BLOCKS
        .iter()
        .position(|(n, _)| *n == name)
        .map(|i| i as u16)
}

/// Resource name (e.g. `minecraft:grass_block`) for a global block id.
pub fn block_name(id: u16) -> &'static str {
    BLOCKS
        .get(id as usize)
        .map(|(n, _)| *n)
        .unwrap_or("minecraft:stone")
}

/// Resolve an underground-biome floor material. Accepts the scene terrain keys used elsewhere
/// (`MOSS_BLOCK`, `DRIPSTONE_BLOCK`, `SCULK`, ...) and full `minecraft:` block names.
pub fn cave_surface_id(name: &str) -> Option<u16> {
    let raw = name.trim();
    if raw.is_empty() {
        return None;
    }
    let bare = raw
        .strip_prefix("minecraft:")
        .unwrap_or(raw)
        .to_ascii_lowercase();
    let id = match bare.as_str() {
        "grass" | "grass_block" => B_GRASS_BLOCK,
        "podzol" => B_PODZOL,
        "stone" => B_STONE,
        "deepslate" => B_DEEPSLATE,
        "dirt" => B_DIRT,
        "sand" => B_SAND,
        "gravel" => B_GRAVEL,
        "mud" => B_MUD,
        "snow" | "snow_block" => B_SNOW_BLOCK,
        "red_sand" => B_RED_SAND,
        "moss" | "moss_block" => B_MOSS_BLOCK,
        "sculk" => B_SCULK,
        "dripstone" | "dripstone_block" => B_DRIPSTONE_BLOCK,
        "water" => B_WATER,
        _ => return block_id_by_name(&format!("minecraft:{bare}")),
    };
    Some(id)
}

/// Terrain material indices as produced by the scene builder (`materials.png`).
pub const MAT_GRASS: u8 = 0;
pub const MAT_PODZOL: u8 = 1;
pub const MAT_STONE: u8 = 2;
pub const MAT_SAND: u8 = 3;
pub const MAT_DEEP_SNOW: u8 = 4;
pub const MAT_GRAVEL: u8 = 5;
pub const MAT_MUD: u8 = 6;
pub const MAT_DESERT: u8 = 7;
pub const MAT_MESA: u8 = 8;
pub const MAT_RED_SAND: u8 = 9;

// ---------------------------------------------------------------------------
// WorldPainter-compatible Perlin noise + mesa strata
// ---------------------------------------------------------------------------
//
// WorldPainter's mesa terrain picks its strata from a 64-entry layer table built from
// `new java.util.Random(seed)` indexed by the column's height plus a sum of four octaves of
// Perlin noise (`org.pepsoft.util.FastPerlin`, seed + 110335839). merna uses seed 0 and
// reproduces that arithmetic bit-for-bit (verified against a Java oracle built from the
// WorldPainter jars). Note: when WorldPainter imports a height map it gives the tile factory
// a fresh `new Random().nextLong()` seed and does not record it in the exported world, so a
// WorldPainter reference export uses an unknown random strata seed; merna's output is
// therefore structurally identical but not block-identical to such a reference.

struct JavaRandom {
    seed: u64,
}

impl JavaRandom {
    fn new(seed: i64) -> JavaRandom {
        JavaRandom {
            seed: (seed as u64) ^ 0x5DEECE66D,
        }
    }

    fn next(&mut self, bits: u32) -> i32 {
        self.seed = self.seed.wrapping_mul(0x5DEECE66D).wrapping_add(0xB);
        ((self.seed & ((1u64 << 48) - 1)) >> (48 - bits)) as i32
    }

    fn next_int(&mut self, bound: i32) -> i32 {
        let r = self.next(31);
        let m = bound - 1;
        if (bound & m) == 0 {
            ((bound as u64 * r as u64) >> 31) as i32
        } else {
            let mut u = r;
            loop {
                let rem = u % bound;
                if u - rem + m >= 0 {
                    return rem;
                }
                u = self.next(31);
            }
        }
    }
}

/// Gradient table of `org.pepsoft.util.FastPerlin` (16 gradients, 3 components each).
const GRAD_LUT: [f32; 48] = [
    1.0, 1.0, 0.0, -1.0, 1.0, 0.0, 1.0, -1.0, 0.0, -1.0, -1.0, 0.0, //
    1.0, 0.0, 1.0, -1.0, 0.0, 1.0, 1.0, 0.0, -1.0, -1.0, 0.0, -1.0, //
    0.0, 1.0, 1.0, 0.0, -1.0, 1.0, 0.0, 1.0, -1.0, 0.0, -1.0, -1.0, //
    1.0, 1.0, 0.0, 0.0, -1.0, 1.0, -1.0, 1.0, 0.0, 0.0, -1.0, -1.0,
];

/// Bit-exact port of `org.pepsoft.util.FastPerlin` (the noise generator behind
/// `org.pepsoft.util.PerlinNoise`): a 256-entry permutation table shuffled with Java's
/// LCG and non-straddling gradient noise with fused multiply-adds.
#[derive(Clone)]
pub struct FastPerlin {
    perm_pair: [u16; 256],
}

impl FastPerlin {
    pub fn new(seed: i64) -> FastPerlin {
        let mut r = JavaRandom::new(seed);
        let mut perm = [0u8; 256];
        for i in 0..256 {
            perm[i] = i as u8;
        }
        for i in 0..256 {
            let j = r.next_int(256 - i as i32) as usize;
            perm.swap(255 - i, j);
        }
        let mut perm_pair = [0u16; 256];
        for i in 0..256 {
            perm_pair[i] = (perm[i] as u16) | ((perm[(i + 1) & 255] as u16) << 8);
        }
        FastPerlin { perm_pair }
    }

    #[inline]
    fn pair(&self, idx: i32) -> i32 {
        self.perm_pair[(idx & 0xFF) as usize] as i32
    }

    #[inline]
    fn fade(v: f32) -> f32 {
        v * v * v * v.mul_add(v.mul_add(6.0, -15.0), 10.0)
    }

    #[inline]
    fn grad2(v: i32, x: f32, y: f32) -> f32 {
        let v = ((v & 15) * 3) as usize;
        x.mul_add(GRAD_LUT[v], y * GRAD_LUT[v + 1])
    }

    #[inline]
    fn grad3(v: i32, x: f32, y: f32, z: f32) -> f32 {
        let v = ((v & 15) * 3) as usize;
        x.mul_add(GRAD_LUT[v], y.mul_add(GRAD_LUT[v + 1], z * GRAD_LUT[v + 2]))
    }

    #[inline]
    fn lerp(p: f32, a: f32, b: f32) -> f32 {
        (b - a).mul_add(p, a)
    }

    pub fn sample2(&self, x: f64, y: f64) -> f32 {
        let floor_x = x.floor();
        let floor_y = y.floor();
        let by = floor_y as i32;
        let lx = (x - floor_x) as f32;
        let ly = (y - floor_y) as f32;
        let px = self.pair(floor_x as i32);
        let x0y = self.pair(px + by);
        let x1y = self.pair((px >> 8) + by);
        let py = Self::fade(ly);
        Self::lerp(
            Self::fade(lx),
            Self::lerp(
                py,
                Self::grad2(self.pair(x0y), lx, ly),
                Self::grad2(self.pair(x0y >> 8), lx, ly - 1.0),
            ),
            Self::lerp(
                py,
                Self::grad2(self.pair(x1y), lx - 1.0, ly),
                Self::grad2(self.pair(x1y >> 8), lx - 1.0, ly - 1.0),
            ),
        )
    }

    #[allow(dead_code)]
    pub fn sample3(&self, x: f64, y: f64, z: f64) -> f32 {
        let floor_x = x.floor();
        let floor_y = y.floor();
        let floor_z = z.floor();
        let by = floor_y as i32;
        let bz = floor_z as i32;
        let lx = (x - floor_x) as f32;
        let ly = (y - floor_y) as f32;
        let lz = (z - floor_z) as f32;
        let px = self.pair(floor_x as i32);
        let x0y = self.pair(px + by);
        let x1y = self.pair((px >> 8) + by);
        let x0y0z = self.pair(x0y + bz);
        let x0y1z = self.pair((x0y >> 8) + bz);
        let x1y0z = self.pair(x1y + bz);
        let x1y1z = self.pair((x1y >> 8) + bz);
        let py = Self::fade(ly);
        let pz = Self::fade(lz);
        Self::lerp(
            Self::fade(lx),
            Self::lerp(
                py,
                Self::lerp(
                    pz,
                    Self::grad3(x0y0z, lx, ly, lz),
                    Self::grad3(x0y0z >> 8, lx, ly, lz - 1.0),
                ),
                Self::lerp(
                    pz,
                    Self::grad3(x0y1z, lx, ly - 1.0, lz),
                    Self::grad3(x0y1z >> 8, lx, ly - 1.0, lz - 1.0),
                ),
            ),
            Self::lerp(
                py,
                Self::lerp(
                    pz,
                    Self::grad3(x1y0z, lx - 1.0, ly, lz),
                    Self::grad3(x1y0z >> 8, lx - 1.0, ly, lz - 1.0),
                ),
                Self::lerp(
                    pz,
                    Self::grad3(x1y1z, lx - 1.0, ly - 1.0, lz),
                    Self::grad3(x1y1z >> 8, lx - 1.0, ly - 1.0, lz - 1.0),
                ),
            ),
        )
    }
}

const MESA_LAYER_COUNT: usize = 64;
const MESA_SEED: i64 = 0;
const MESA_NOISE_SEED_OFFSET: i64 = 110_335_839;
const MESA_GIGANTIC_BLOBS: f32 = 524.309;
const MESA_HUGE_BLOBS: f32 = 131.101;
const MESA_LARGE_BLOBS: f32 = 65.537;
const MESA_SMALL_BLOBS: f32 = 16.411;

/// WorldPainter's mesa strata: a 64-entry layer table (pairs of equal blocks) plus the
/// Perlin noise that offsets the band index per column.
pub struct MesaStrata {
    layers: [u16; MESA_LAYER_COUNT],
    noise: FastPerlin,
}

impl MesaStrata {
    fn new() -> MesaStrata {
        let mut layers = [B_TERRACOTTA; MESA_LAYER_COUNT];
        let mut r = JavaRandom::new(MESA_SEED);
        const MATERIALS: [u16; 8] = [
            B_RED_SAND,
            B_TERRACOTTA,
            B_WHITE_TERRACOTTA,
            B_LIGHT_GRAY_TERRACOTTA,
            B_YELLOW_TERRACOTTA,
            B_ORANGE_TERRACOTTA,
            B_RED_TERRACOTTA,
            B_BROWN_TERRACOTTA,
        ];
        for _ in 0..MESA_LAYER_COUNT / 2 {
            let index = r.next_int((MESA_LAYER_COUNT - 1) as i32) as usize;
            let material = MATERIALS[r.next_int(MATERIALS.len() as i32) as usize];
            layers[index] = material;
            layers[index + 1] = material;
        }
        MesaStrata {
            layers,
            noise: FastPerlin::new(MESA_SEED + MESA_NOISE_SEED_OFFSET),
        }
    }

    /// `PerlinNoise.getPerlinNoise(x / scale, z / scale)`: 2D noise scaled by 0.5.
    #[inline]
    fn octave(&self, x: f32, z: f32, scale: f32) -> f32 {
        let sx = (x / scale) as f64;
        let sz = (z / scale) as f64;
        (self.noise.sample2(sx, sz) as f64 * 0.5) as f32
    }

    /// Height-independent part of the band index: `noise * 8` as WorldPainter computes it.
    pub fn offset(&self, x: i32, z: i32) -> f32 {
        let fx = x as f32;
        let fz = z as f32;
        let n = self.octave(fx, fz, MESA_GIGANTIC_BLOBS) * 4.0
            + self.octave(fx, fz, MESA_HUGE_BLOBS)
            + self.octave(fx, fz, MESA_LARGE_BLOBS)
            + self.octave(fx, fz, MESA_SMALL_BLOBS) / 4.0
            + 3.125;
        n * 8.0
    }

    #[inline]
    pub fn block(&self, offset: f32, y: f32) -> u16 {
        let idx = ((y + offset) as i32).rem_euclid(MESA_LAYER_COUNT as i32) as usize;
        self.layers[idx]
    }
}

/// The process-wide mesa strata table (built once, lazily).
pub fn mesa_strata() -> &'static MesaStrata {
    static MESA: OnceLock<MesaStrata> = OnceLock::new();
    MESA.get_or_init(MesaStrata::new)
}

/// Height-independent mesa band offset for one column.
#[inline]
pub fn mesa_offset(x: i32, z: i32) -> f32 {
    mesa_strata().offset(x, z)
}

/// Mesa block at height `y` (`y == h` uses the float surface height, lower blocks their
/// integer Y), given the column's precomputed `mesa_offset`.
#[inline]
pub fn mesa_block(y: f32, offset: f32) -> u16 {
    mesa_strata().block(offset, y)
}

/// WorldPainter's `getMostPrevalentBiome` for one 4x4 cell of numeric biome ids:
/// values are scanned row-major (`z` outer, `x` inner); the first biome to reach 8 occurrences
/// wins immediately (this decides 8-8 ties), otherwise the most prevalent biome wins and ties go
/// to the lowest numeric biome id.
pub fn majority_biome_id(cell: &[u16; 16]) -> u16 {
    let mut ids = [0u16; 16];
    let mut counts = [0u8; 16];
    let mut n = 0usize;
    for &id in cell {
        let mut slot = usize::MAX;
        for j in 0..n {
            if ids[j] == id {
                slot = j;
                break;
            }
        }
        if slot == usize::MAX {
            slot = n;
            ids[n] = id;
            counts[n] = 0;
            n += 1;
        }
        counts[slot] += 1;
        if counts[slot] > 7 {
            return id;
        }
    }
    let mut best = 0usize;
    for j in 1..n {
        if counts[j] > counts[best] || (counts[j] == counts[best] && ids[j] < ids[best]) {
            best = j;
        }
    }
    ids[best]
}

/// Cheap deterministic 2D hash (per column). Kept for the `block_at` signature and diagnostics.
#[inline]
pub fn hash2(x: i32, z: i32) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (z as u32).wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0xC2B2_AE3D);
    h ^ (h >> 13)
}

/// Column profile for a material: `(top block, layer block)`.
///
/// The layer depth is not part of the profile: like WorldPainter it comes from a 3D Perlin
/// noise field (`top_layer_depth`), seeded with the world seed (0 here).
#[inline]
pub fn profile(mat: u8) -> (u16, u16) {
    match mat {
        MAT_GRASS => (B_GRASS_BLOCK, B_DIRT),
        MAT_PODZOL => (B_PODZOL, B_DIRT),
        MAT_STONE => (B_STONE, B_STONE),
        MAT_SAND => (B_SAND, B_SAND),
        MAT_DEEP_SNOW => (B_SNOW_BLOCK, B_SNOW_BLOCK),
        MAT_GRAVEL => (B_GRAVEL, B_GRAVEL),
        MAT_MUD => (B_MUD, B_MUD),
        MAT_DESERT => (B_SAND, B_SAND),
        // The top block of a mesa column is decided per column by `mesa_block` (banded strata).
        MAT_MESA => (B_TERRACOTTA, B_TERRACOTTA),
        MAT_RED_SAND => (B_RED_SAND, B_RED_SAND),
        _ => (B_STONE, B_STONE),
    }
}

/// Layer depth in blocks (counting the top block itself) for a column, from WorldPainter's
/// `Dimension.getTopLayerDepth`: `3 + round((noise(x, z, h) + 0.5) * 4)` with 3D Perlin noise
/// (seed 0 + 180728193) sampled at `x/16.411, z/16.411, h/16.411`. Bare rock (`MAT_STONE`)
/// has no top layer.
#[inline]
pub fn layer_depth(mat: u8, wx: i32, wz: i32, h: i32) -> i32 {
    if mat == MAT_STONE {
        return 0;
    }
    top_layer_depth(wx, wz, h)
}

/// WorldPainter `Dimension.getTopLayerDepth(x, z, height)` for the default settings
/// (`topLayerMinDepth = 3`, `topLayerVariation = 4`).
pub fn top_layer_depth(x: i32, z: i32, h: i32) -> i32 {
    static DEPTH_NOISE: OnceLock<FastPerlin> = OnceLock::new();
    let noise =
        DEPTH_NOISE.get_or_init(|| FastPerlin::new(MESA_SEED + TOP_LAYER_DEPTH_SEED_OFFSET));
    let s = MESA_SMALL_BLOBS;
    let n = (noise.sample3(
        (x as f32 / s) as f64,
        (z as f32 / s) as f64,
        (h as f32 / s) as f64,
    ) as f64
        * 0.4824607142760952) as f32;
    // Java: Math.round((n + 0.5f) * topLayerVariation) with variation = 4
    let v = ((n + 0.5) * 4.0 + 0.5).floor() as i32;
    3 + v
}

const TOP_LAYER_DEPTH_SEED_OFFSET: i64 = 180_728_193;

/// Biome table: maps the `biomes.png` index to a Minecraft numeric id + resource name.
#[derive(Debug, Clone)]
pub struct BiomeTable {
    pub entries: Vec<BiomeEntry>,
}

#[derive(Debug, Clone)]
pub struct BiomeEntry {
    pub id: u16,
    pub key: String,
    /// Full resource name: `minecraft:<key>` for bare keys, the key itself when it carries a
    /// namespace (`mypack:meadow`), or a fallback from the numeric id.
    pub name: String,
    /// When set, this biome is written only into chunk sections inside this Y range; `above` is
    /// written elsewhere in the same column.
    pub under: Option<(i32, i32)>,
    /// Block used for carved cave floors/ceilings in this underground biome.
    pub floor: Option<u16>,
    /// Percent of cave surfaces that get `floor`.
    pub coverage: u8,
    /// Numeric id written above the underground range (surface biome of the column).
    pub above: Option<u16>,
}

/// Numeric biome ids used by the scenes -> resource names (1.18.2 / DataVersion 2860).
const BIOME_ID_NAMES: &[(u16, &str)] = &[
    (0, "minecraft:ocean"),
    (1, "minecraft:plains"),
    (2, "minecraft:desert"),
    (3, "minecraft:windswept_hills"),
    (4, "minecraft:forest"),
    (5, "minecraft:taiga"),
    (6, "minecraft:swamp"),
    (7, "minecraft:river"),
    (8, "minecraft:nether_wastes"),
    (9, "minecraft:the_end"),
    (10, "minecraft:frozen_ocean"),
    (11, "minecraft:frozen_river"),
    (12, "minecraft:snowy_plains"),
    (13, "minecraft:snowy_beach"),
    (14, "minecraft:snowy_taiga"),
    (16, "minecraft:beach"),
    (21, "minecraft:jungle"),
    (24, "minecraft:deep_ocean"),
    (26, "minecraft:stony_shore"),
    (29, "minecraft:meadow"),
    (30, "minecraft:forest"),
    (32, "minecraft:old_growth_pine_taiga"),
    (34, "minecraft:wooded_mountains"),
    (35, "minecraft:savanna"),
    (37, "minecraft:badlands"),
    (38, "minecraft:wooded_badlands"),
    (46, "minecraft:badlands_plateau"),
    (179, "minecraft:soul_sand_valley"),
    (249, "minecraft:frozen_peaks"),
    (250, "minecraft:jagged_peaks"),
    (251, "minecraft:stony_peaks"),
];

/// Legacy numeric ids used by older scenes without a biome key -> resource names, used only as a
/// fallback by [`BiomeTable::from_meta`]. Exact 1.18.2 vanilla biomes (ids, keys, colours and the
/// full worldgen JSON) live in [`crate::vanilla`].

impl BiomeTable {
    pub fn from_meta(meta: &SceneMeta) -> BiomeTable {
        let mut entries: Vec<BiomeEntry> = meta
            .biomes
            .iter()
            .map(|b: &BiomeDef| {
                let name = if b.key.is_empty() {
                    BIOME_ID_NAMES
                        .iter()
                        .find(|(id, _)| *id == b.id)
                        .map(|(_, n)| n.to_string())
                        .unwrap_or_else(|| "minecraft:plains".to_string())
                } else if b.key.contains(':') {
                    // A key with a namespace is a full resource name (`mypack:meadow`); a bare
                    // key belongs to the vanilla namespace (`plains` -> `minecraft:plains`).
                    b.key.clone()
                } else {
                    format!("minecraft:{}", b.key)
                };
                BiomeEntry {
                    id: b.id,
                    key: b.key.clone(),
                    name,
                    under: None,
                    floor: None,
                    coverage: 0,
                    above: None,
                }
            })
            .collect();
        // Underground placement: resolve each biome's style, Y range, floor block and the surface
        // biome used above it (its explicit `above` key, else the first surface biome).
        let meta_under: Vec<Option<crate::meta::UndergroundStyle>> = meta
            .biomes
            .iter()
            .map(|b| b.style.as_ref().map(|s| s.under.clone()))
            .collect();
        for (i, u) in meta_under.iter().enumerate() {
            let Some(u) = u else { continue };
            if !u.enabled || entries[i].under.is_some() {
                continue;
            }
            let lo = u.min_y.clamp(MIN_Y, MAX_Y - 1);
            let hi = u.max_y.clamp(lo + 1, MAX_Y);
            entries[i].under = Some((lo, hi));
            entries[i].floor = cave_surface_id(&u.floor);
            entries[i].coverage = u.coverage.min(100);
        }
        let first_surface = entries.iter().find(|e| e.under.is_none()).map(|e| e.id);
        let ids_by_key: Vec<(String, u16)> = meta
            .biomes
            .iter()
            .enumerate()
            .map(|(i, b)| (b.key.to_ascii_lowercase(), entries[i].id))
            .collect();
        for i in 0..entries.len() {
            if entries[i].under.is_none() {
                continue;
            }
            let want = meta_under[i]
                .as_ref()
                .map(|u| u.above.trim().to_ascii_lowercase())
                .unwrap_or_default();
            let mut above = None;
            if !want.is_empty() {
                let bare = want.strip_prefix("minecraft:").unwrap_or(&want);
                above = ids_by_key.iter().find_map(|(k, id)| {
                    let kb = k.strip_prefix("minecraft:").unwrap_or(k);
                    (*id != entries[i].id && (k == &want || kb == bare)).then_some(*id)
                });
            }
            // Never place an underground biome above another one.
            if above.is_some_and(|id| entries.iter().any(|e| e.id == id && e.under.is_some())) {
                above = None;
            }
            entries[i].above = Some(above.or(first_surface).unwrap_or(entries[i].id));
        }
        BiomeTable { entries }
    }

    /// Numeric id written above the surface for a painted biome index (the biome itself for
    /// surface biomes, its `above` biome for underground ones).
    pub fn surface_id(&self, index: usize) -> u16 {
        match self.entries.get(index) {
            Some(e) => e.above.unwrap_or(e.id),
            None => 1,
        }
    }

    /// `(id, lo, hi, floor, coverage)` for an underground biome index.
    pub fn under_of(&self, index: usize) -> Option<(u16, i32, i32, u16, u8)> {
        let e = self.entries.get(index)?;
        let (lo, hi) = e.under?;
        Some((e.id, lo, hi, e.floor.unwrap_or(0), e.coverage))
    }

    /// Y range of an underground biome id, used by verification.
    pub fn under_range(&self, id: u16) -> Option<(i32, i32)> {
        self.entries.iter().find(|e| e.id == id)?.under
    }

    /// Cave floor block and coverage percent for an underground biome id.
    pub fn under_decoration(&self, id: u16) -> Option<(u16, u8)> {
        let e = self.entries.iter().find(|e| e.id == id)?;
        e.under?;
        Some((e.floor.unwrap_or(0), e.coverage))
    }

    /// Biome id a section starting at `ymin` gets for a cell whose surface biome is `surface` and
    /// underground biome is `under` (0 = none).
    pub fn cell_biome(&self, surface: u16, under: u16, ymin: i32) -> u16 {
        if under != 0 {
            if let Some((lo, hi)) = self.under_range(under) {
                if ymin >= lo && ymin <= hi {
                    return under;
                }
            }
        }
        surface
    }

    /// Majority surface and underground biome ids per 4x4 cell for 16x16 map biome indices.
    pub fn cells(&self, btmp: &[u8; 256]) -> ([u16; 16], [u16; 16]) {
        let mut surface = [1u16; 16];
        let mut under = [0u16; 16];
        for z4 in 0..4usize {
            for x4 in 0..4usize {
                let mut sc = [0u16; 16];
                let mut uc = [0u16; 16];
                let mut any_under = false;
                for dz in 0..4usize {
                    let base = (z4 * 4 + dz) * 16 + x4 * 4;
                    for dx in 0..4usize {
                        let bi = btmp[base + dx] as usize;
                        sc[dz * 4 + dx] = self.surface_id(bi);
                        if let Some((id, _, _, _, _)) = self.under_of(bi) {
                            uc[dz * 4 + dx] = id;
                            any_under = true;
                        }
                    }
                }
                let cell = z4 * 4 + x4;
                surface[cell] = majority_biome_id(&sc);
                if any_under {
                    // Cells mixing surface and cave columns keep the cave biome: the cave id is
                    // only written inside the underground range, so this cannot leak upwards.
                    let mut best = 0u16;
                    let mut best_n = 0usize;
                    for &id in uc.iter() {
                        if id == 0 {
                            continue;
                        }
                        let n = uc.iter().filter(|&&o| o == id).count();
                        if n > best_n || (n == best_n && (best == 0 || id < best)) {
                            best = id;
                            best_n = n;
                        }
                    }
                    under[cell] = best;
                }
            }
        }
        (surface, under)
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    pub fn id_at(&self, index: usize) -> u16 {
        self.entries.get(index).map(|e| e.id).unwrap_or(1)
    }

    /// Resource name for a numeric biome id (linear scan; tables are tiny).
    #[inline]
    pub fn name_by_id(&self, id: u16) -> &str {
        for e in &self.entries {
            if e.id == id {
                return &e.name;
            }
        }
        "minecraft:plains"
    }

    /// Numeric biome id for a resource name (used by `verify`).
    pub fn id_by_name(&self, name: &str) -> Option<u16> {
        self.entries.iter().find(|e| e.name == name).map(|e| e.id)
    }
}

impl Default for BiomeTable {
    fn default() -> Self {
        BiomeTable {
            entries: vec![BiomeEntry {
                id: 1,
                key: "plains".into(),
                name: "minecraft:plains".into(),
                under: None,
                floor: None,
                coverage: 0,
                above: None,
            }],
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn biome_names_respect_custom_namespaces() {
        let meta = SceneMeta::parse(
            r#"{"id":"t","width":16,"height":16,"hoff":64,"biomes":[
                {"key":"plains","id":1},
                {"key":"cherry_grove","id":500},
                {"key":"mypack:meadow","id":501}
            ]}"#,
        )
        .unwrap();
        let table = BiomeTable::from_meta(&meta);
        assert_eq!(table.name_by_id(1), "minecraft:plains");
        assert_eq!(table.name_by_id(500), "minecraft:cherry_grove");
        assert_eq!(table.name_by_id(501), "mypack:meadow");
        assert_eq!(table.id_by_name("mypack:meadow"), Some(501));
        assert_eq!(table.id_by_name("minecraft:plains"), Some(1));
    }

    #[test]
    fn underground_biomes_resolve_range_floor_and_surface() {
        let meta = SceneMeta::parse(
            r#"{
            "id":"cave_test","size":16,"hoff":0,
            "biomes":[
                {"key":"plains","id":1,"name":"Plains"},
                {"key":"lush_caves","id":50,"name":"Lush Caves","style":{"under":{
                    "enabled":true,"min_y":-64,"max_y":32,
                    "floor":"MOSS_BLOCK","coverage":65}}},
                {"key":"dripstone_caves","id":49,"name":"Dripstone Caves","style":{"under":{
                    "enabled":true,"min_y":-64,"max_y":40,
                    "floor":"minecraft:dripstone_block","coverage":45,"above":"plains"}}}
            ]
        }"#,
        )
        .unwrap();
        let table = BiomeTable::from_meta(&meta);
        // Both cave biomes resolve their surface biome: the explicit one, else the first surface.
        assert_eq!(table.surface_id(0), 1);
        assert_eq!(table.surface_id(1), 1);
        assert_eq!(table.surface_id(2), 1);
        assert_eq!(table.under_of(1), Some((50, -64, 32, B_MOSS_BLOCK, 65)));
        assert_eq!(
            table.under_of(2),
            Some((49, -64, 40, B_DRIPSTONE_BLOCK, 45))
        );
        assert_eq!(table.under_of(0), None);
        // Biomes are per 4x4 cell and per section: the section starting at Y 32 is the last
        // underground one for lush caves, 48 is already the surface biome.
        assert_eq!(table.cell_biome(1, 50, -16), 50);
        assert_eq!(table.cell_biome(1, 50, 32), 50);
        assert_eq!(table.cell_biome(1, 50, 48), 1);
        assert_eq!(table.cell_biome(1, 0, -16), 1);

        // A painted cave column keeps its surface biome above and its id below.
        let btmp = [1u8; 256];
        let (surface, under) = table.cells(&btmp);
        assert_eq!(surface[0], 1);
        assert_eq!(under[0], 50);
    }
}
