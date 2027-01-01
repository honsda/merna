use crate::terrain::*;

pub const TREE_DY: usize = 9;
pub const DECO_DY: usize = 64;
pub const SUB_DY: usize = 32;
pub const TREE_RADIUS: i32 = 2;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum TreeKind {
    Oak,
    Birch,
    Spruce,
    Mixed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct TreeStyle {
    #[serde(default)]
    pub trunk: u8,
    #[serde(default)]
    pub canopy: u8,
}

impl TreeStyle {
    pub fn sanitized(self) -> TreeStyle {
        TreeStyle {
            trunk: if self.trunk == 0 {
                0
            } else {
                self.trunk.clamp(2, 16)
            },
            canopy: if self.canopy == 0 {
                0
            } else {
                self.canopy.clamp(1, 3)
            },
        }
    }

    pub fn is_auto(&self) -> bool {
        self.trunk == 0 && self.canopy == 0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TreeSpec {
    pub kind: TreeKind,
    pub percent: u8,
    pub style: TreeStyle,
}

pub fn parse(spec: &str) -> Result<Option<TreeSpec>, String> {
    let s = spec.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("none") {
        return Ok(None);
    }
    let (name, percent) = match s.split_once(':') {
        Some((n, p)) => (
            n.trim(),
            p.trim()
                .parse::<u8>()
                .map_err(|_| format!("tree percent {:?} is not a number", p.trim()))?,
        ),
        None => (s, 4),
    };
    let kind = match name.to_ascii_lowercase().as_str() {
        "oak" => TreeKind::Oak,
        "birch" => TreeKind::Birch,
        "spruce" => TreeKind::Spruce,
        "mixed" => TreeKind::Mixed,
        other => {
            return Err(format!(
                "unknown tree kind {other:?} (known: oak, birch, spruce, mixed, none)"
            ))
        }
    };
    if percent == 0 || percent > 100 {
        return Err("tree percent must be 1..=100".into());
    }
    Ok(Some(TreeSpec {
        kind,
        percent,
        style: TreeStyle::default(),
    }))
}

#[derive(Clone, Copy)]
pub struct Tree {
    log: u16,
    leaves: u16,
    trunk: i32,
    canopy: i32,
}

impl TreeSpec {
    pub fn label(&self) -> String {
        let kind = match self.kind {
            TreeKind::Oak => "oak",
            TreeKind::Birch => "birch",
            TreeKind::Spruce => "spruce",
            TreeKind::Mixed => "mixed",
        };
        format!("{kind}:{}", self.percent)
    }

    pub fn tree_at(
        &self,
        seed: u64,
        x: i32,
        z: i32,
        h: i32,
        mat: u8,
        wet: bool,
        slope: i32,
    ) -> Option<Tree> {
        if wet || !matches!(mat, 0 | 1) || slope > 3 || !(2..=300).contains(&h) {
            return None;
        }
        let mut hs = hash(seed, x, z);
        if hs % 100 >= self.percent as u64 {
            return None;
        }
        hs /= 100;
        let kind = match self.kind {
            TreeKind::Mixed => match hs % 3 {
                0 => TreeKind::Oak,
                1 => TreeKind::Birch,
                _ => TreeKind::Spruce,
            },
            k => k,
        };
        hs /= 3;
        Some(Tree::for_kind(kind, hs, self.style))
    }
}

impl TreeKind {
    pub fn code(self) -> u8 {
        match self {
            TreeKind::Oak => 1,
            TreeKind::Birch => 2,
            TreeKind::Spruce => 3,
            TreeKind::Mixed => 4,
        }
    }

    pub fn from_code(code: u8) -> Option<TreeKind> {
        match code {
            1 => Some(TreeKind::Oak),
            2 => Some(TreeKind::Birch),
            3 => Some(TreeKind::Spruce),
            4 => Some(TreeKind::Mixed),
            _ => None,
        }
    }
}

pub fn painted(kind: TreeKind, seed: u64, x: i32, z: i32, style: TreeStyle) -> Tree {
    let mut hs = hash(seed, x, z);
    let kind = match kind {
        TreeKind::Mixed => match hs % 3 {
            0 => TreeKind::Oak,
            1 => TreeKind::Birch,
            _ => TreeKind::Spruce,
        },
        k => k,
    };
    hs /= 3;
    Tree::for_kind(kind, hs, style)
}

impl Tree {
    fn for_kind(kind: TreeKind, hs: u64, style: TreeStyle) -> Tree {
        let style = style.sanitized();
        let trunk = if style.trunk > 0 {
            style.trunk as i32
        } else {
            match kind {
                TreeKind::Spruce => 5 + (hs % 3) as i32,
                TreeKind::Birch => 5 + (hs % 2) as i32,
                _ => 4 + (hs % 3) as i32,
            }
        };
        let canopy = if style.canopy > 0 {
            style.canopy as i32
        } else {
            2
        };
        let (log, leaves) = match kind {
            TreeKind::Birch => (B_BIRCH_LOG, B_BIRCH_LEAVES),
            TreeKind::Spruce => (B_SPRUCE_LOG, B_SPRUCE_LEAVES),
            _ => (B_OAK_LOG, B_OAK_LEAVES),
        };
        Tree {
            log,
            leaves,
            trunk,
            canopy,
        }
    }

    pub fn trunk(&self) -> i32 {
        self.trunk
    }

    pub fn canopy(&self) -> i32 {
        self.canopy
    }

    pub fn blocks(&self, x: i32, y: i32, z: i32, mut f: impl FnMut(i32, i32, i32, u16)) {
        for dy in 1..=self.trunk {
            f(x, y + dy, z, self.log);
        }
        for dy in self.trunk - 2..=self.trunk + 1 {
            let r: i32 = if dy <= self.trunk - 1 {
                self.canopy
            } else {
                1.min(self.canopy)
            };
            for dx in -r..=r {
                for dz in -r..=r {
                    // The trunk owns the centre; drop the far corners for a rounder canopy.
                    if (dx == 0 && dz == 0 && dy <= self.trunk)
                        || (r >= 2 && dx.abs() == r && dz.abs() == r)
                    {
                        continue;
                    }
                    f(x + dx, y + dy, z + dz, self.leaves);
                }
            }
        }
    }
}

pub fn is_tree_block(name: &str) -> bool {
    TREE_BLOCKS.iter().any(|&b| block_name(b) == name)
}

fn block_name(id: u16) -> &'static str {
    BLOCKS[id as usize].0
}

pub fn hash_at(seed: u64, x: i32, z: i32) -> u64 {
    hash(seed, x, z)
}

pub fn scatter_hits(seed: u64, x: i32, z: i32, spacing: u8, density: u8) -> bool {
    let density = density.clamp(1, 100) as u64;
    let step = spacing.max(1) as i32;
    if step == 1 {
        return hash(seed, x, z) % 100 < density;
    }
    let gx = x.div_euclid(step);
    let gz = z.div_euclid(step);
    let h = hash(seed, gx, gz);
    let jitter = (step / 3).max(1);
    let span = (2 * jitter + 1) as u64;
    let cx = gx * step + step / 2 + (h % span) as i32 - jitter;
    let cz = gz * step + step / 2 + ((h >> 8) % span) as i32 - jitter;
    if x != cx || z != cz {
        return false;
    }
    ((h >> 16) % 100) < density
}

fn hash(seed: u64, x: i32, z: i32) -> u64 {
    let mut h = seed
        ^ (x as u32 as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15)
        ^ (z as u32 as u64).rotate_left(32);
    h ^= h >> 30;
    h = h.wrapping_mul(0xBF58_476D_1CE4_E5B9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94D0_49BB_1331_11EB);
    h ^ (h >> 31)
}

fn cell_noise(x: i32, z: i32) -> u32 {
    let mut h = (x as u32)
        .wrapping_mul(0x9E37_79B1)
        .wrapping_add((z as u32).wrapping_mul(0x85EB_CA77));
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    h = h.wrapping_mul(0x297A_2D39);
    h ^ (h >> 15)
}

pub fn scatter(
    (x0, z0, x1, z1): (i32, i32, i32, i32),
    spacing: u8,
    density: u8,
    weight: impl Fn(i32, i32) -> Option<f32>,
    mut put: impl FnMut(i32, i32),
) {
    let step = spacing.max(1) as i32;
    let density = density.clamp(1, 100) as f32 / 100.0;
    let accept = |h: u32, k: f32| ((h >> 16) & 0xff) as f32 / 255.0 <= k * density;
    if step == 1 {
        for z in z0..=z1 {
            for x in x0..=x1 {
                let Some(k) = weight(x, z) else { continue };
                if accept(cell_noise(x, z), k) {
                    put(x, z);
                }
            }
        }
        return;
    }
    let jitter = (step / 3).max(1);
    let span = (2 * jitter + 1) as u32;
    for gz in z0.div_euclid(step)..=z1.div_euclid(step) {
        for gx in x0.div_euclid(step)..=x1.div_euclid(step) {
            let h = cell_noise(gx, gz);
            let x = gx * step + step / 2 + (h % span) as i32 - jitter;
            let z = gz * step + step / 2 + ((h >> 8) % span) as i32 - jitter;
            if x < x0 || x > x1 || z < z0 || z > z1 {
                continue;
            }
            let Some(k) = weight(x, z) else { continue };
            if accept(h, k) {
                put(x, z);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kinds_and_percentages() {
        assert!(parse("").unwrap().is_none());
        assert!(parse("none").unwrap().is_none());
        assert_eq!(parse("oak").unwrap().unwrap().percent, 4);
        assert_eq!(parse("Spruce:25").unwrap().unwrap().kind, TreeKind::Spruce);
        assert_eq!(parse("mixed:100").unwrap().unwrap().percent, 100);
        assert!(parse("oak:0").is_err());
        assert!(parse("oak:101").is_err());
        assert!(parse("palm").is_err());
        assert!(parse("oak:x").is_err());
    }

    #[test]
    fn only_dry_flat_grass_or_podzol_gets_trees() {
        let spec = TreeSpec {
            kind: TreeKind::Oak,
            percent: 100,
            style: TreeStyle::default(),
        };
        assert!(spec.tree_at(1, 0, 0, 64, 0, false, 0).is_some());
        assert!(spec.tree_at(1, 0, 0, 64, 1, false, 3).is_some());
        assert!(spec.tree_at(1, 0, 0, 64, 2, false, 0).is_none()); // stone
        assert!(spec.tree_at(1, 0, 0, 64, 0, true, 0).is_none()); // underwater
        assert!(spec.tree_at(1, 0, 0, 64, 0, false, 4).is_none()); // too steep
        assert!(spec.tree_at(1, 0, 0, 1, 0, false, 0).is_none()); // no room
    }

    #[test]
    fn scatter_is_deterministic_and_density_the_sensible_way() {
        let sparse = TreeSpec {
            kind: TreeKind::Oak,
            percent: 1,
            style: TreeStyle::default(),
        };
        let dense = TreeSpec {
            kind: TreeKind::Oak,
            percent: 100,
            style: TreeStyle::default(),
        };
        let count = |spec: &TreeSpec| {
            (0..64)
                .flat_map(|z| (0..64).map(move |x| (x, z)))
                .filter(|&(x, z)| spec.tree_at(42, x, z, 64, 0, false, 0).is_some())
                .count()
        };
        assert_eq!(count(&dense), 64 * 64);
        let a = count(&sparse);
        assert_eq!(a, count(&sparse));
        assert!(a > 0 && a < 64 * 64 / 5);
    }

    #[test]
    fn canopy_fits_the_overlay_and_has_a_trunk() {
        let spec = TreeSpec {
            kind: TreeKind::Spruce,
            percent: 100,
            style: TreeStyle::default(),
        };
        let tree = spec.tree_at(7, 3, 3, 64, 0, false, 0).unwrap();
        let mut logs = 0;
        let mut leaves = 0;
        let mut max_dy = 0;
        tree.blocks(3, 64, 3, |_, by, _, block| {
            max_dy = max_dy.max(by - 64);
            if block == tree.log {
                logs += 1;
            } else {
                assert_eq!(block, tree.leaves);
                leaves += 1;
            }
        });
        assert_eq!(logs, tree.trunk as usize);
        assert!(leaves >= 15);
        assert!((1..TREE_DY as i32).contains(&max_dy));
        assert!(is_tree_block("minecraft:oak_leaves"));
        assert!(!is_tree_block("minecraft:grass_block"));
    }
    #[test]
    fn scatter_leaves_gaps_and_fills_exact_at_spacing_one() {
        let mut cells = Vec::new();
        scatter(
            (0, 0, 63, 63),
            4,
            100,
            |_, _| Some(1.0),
            |x, z| cells.push((x, z)),
        );
        assert!(cells.len() > 100, "only {} cells", cells.len());
        for (i, a) in cells.iter().enumerate() {
            for b in &cells[i + 1..] {
                let d = (a.0 - b.0).abs().max((a.1 - b.1).abs());
                assert!(d >= 2, "{a:?} and {b:?} are adjacent");
            }
        }

        let mut all = Vec::new();
        scatter(
            (0, 0, 7, 7),
            1,
            100,
            |_, _| Some(1.0),
            |x, z| all.push((x, z)),
        );
        assert_eq!(all.len(), 64);
    }
}
