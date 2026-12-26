//! Runtime block / material table built from `meta.terrain` and `meta.palette`.
//!
//! The exporter ships with ten built-in materials (`GRASS … RED_SAND`) and a
//! fixed block profile for each. A scene can override any of them, or add new
//! materials, from `meta`:
//!
//! ```json
//! "terrain": ["GRASS", "PODZOL", "STONE", "SAND", "DEEP_SNOW",
//!             "GRAVEL", "MUD", "DESERT", "MESA", "RED_SAND", "MOSS"],
//! "palette": [
//!   {"name": "GRASS", "top": "minecraft:moss_block", "sub": "minecraft:dirt", "profile": "grass"},
//!   {"name": "MOSS",  "top": "minecraft:moss_block", "profile": "bare"}
//! ]
//! ```
//!
//! `materials.png` stores the material *index*: the first ten indices keep their
//! WorldPainter meaning, extra palette entries follow in file order. The palette
//! is resolved once per export, so the writer never guesses.

use crate::meta::SceneMeta;
use crate::terrain::*;
use std::collections::HashMap;

/// Built-in material names, in `materials.png` index order.
pub const DEFAULT_MATERIAL_NAMES: [&str; 10] = [
    "GRASS",
    "PODZOL",
    "STONE",
    "SAND",
    "DEEP_SNOW",
    "GRAVEL",
    "MUD",
    "DESERT",
    "MESA",
    "RED_SAND",
];

/// One block state: resource name plus sorted properties.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlockDef {
    pub name: String,
    pub props: Vec<(String, String)>,
}

/// One column material: what the top block and the layer below it are.
#[derive(Debug, Clone)]
pub struct Material {
    pub name: String,
    pub top: u16,
    pub sub: u16,
    /// Bare rock: no soil layer, the top block is stone (or the palette's top).
    pub bare: bool,
    /// Draw WorldPainter's layered terracotta strata for this material.
    pub mesa: bool,
    /// Profile hint from the descriptor (`grass`, `sand`, `bare`, ...).
    pub profile: String,
}

/// The resolved block + material table for one export.
#[derive(Debug, Clone)]
pub struct Palette {
    pub blocks: Vec<BlockDef>,
    pub materials: Vec<Material>,
    /// Editor custom blocks: `custom:<name>` resolves to the vanilla block state used when the
    /// scene is exported (custom blocks need a resource pack to show their painted texture).
    pub custom: HashMap<String, BlockDef>,
}

fn norm(s: &str) -> String {
    s.trim()
        .replace('-', "_")
        .trim_start_matches("minecraft:")
        .to_ascii_lowercase()
}

pub fn parse_block(raw: &str) -> Result<BlockDef, String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return Err("palette: empty block name".into());
    }
    let (name, mut props) = match raw.split_once('[') {
        Some((n, rest)) => {
            let rest = rest
                .strip_suffix(']')
                .ok_or_else(|| format!("palette: unterminated properties in {raw:?}"))?;
            let mut props = Vec::new();
            for item in rest.split(',') {
                let item = item.trim();
                if item.is_empty() {
                    continue;
                }
                let (k, v) = item
                    .split_once('=')
                    .ok_or_else(|| format!("palette: bad property {item:?} in {raw:?}"))?;
                props.push((k.trim().to_string(), v.trim().to_string()));
            }
            (n.trim(), props)
        }
        None => (raw, Vec::new()),
    };
    let name = if name.contains(':') {
        name.to_string()
    } else {
        format!("minecraft:{name}")
    };
    props.sort();
    Ok(BlockDef { name, props })
}

impl Palette {
    /// The compiled table: 20 built-in blocks and ten materials.
    pub fn builtin() -> Palette {
        let mut blocks = Vec::with_capacity(BLOCK_COUNT + 8);
        for (name, props) in BLOCKS.iter() {
            blocks.push(BlockDef {
                name: (*name).to_string(),
                props: props
                    .iter()
                    .map(|(k, v)| (k.to_string(), v.to_string()))
                    .collect(),
            });
        }
        let mut materials = Vec::with_capacity(10);
        for (i, name) in DEFAULT_MATERIAL_NAMES.iter().enumerate() {
            let (top, sub) = profile(i as u8);
            materials.push(Material {
                name: (*name).to_string(),
                top,
                sub,
                bare: i as u8 == MAT_STONE,
                mesa: i as u8 == MAT_MESA,
                profile: default_profile(i as u8).to_string(),
            });
        }
        Palette {
            blocks,
            materials,
            custom: HashMap::new(),
        }
    }

    /// Resolve `meta.terrain` + `meta.palette` into a table.
    ///
    /// Unknown block names are appended; materials beyond the ten built-ins are
    /// appended in palette order. More than 64 distinct blocks cannot be encoded
    /// in one section palette, so that is rejected with a clear message.
    pub fn from_meta(meta: &SceneMeta) -> Result<Palette, String> {
        let mut pal = Palette::builtin();
        // Custom blocks painted in the editor: `custom:<name>` stands in for the chosen base.
        for t in &meta.textures {
            let name = t.name.trim();
            if name.is_empty() {
                continue;
            }
            let base = if t.base.trim().is_empty() {
                "minecraft:stone"
            } else {
                t.base.trim()
            };
            let def = parse_block(base).unwrap_or(BlockDef {
                name: "minecraft:stone".into(),
                props: Vec::new(),
            });
            pal.custom
                .insert(format!("custom:{}", name.to_ascii_lowercase()), def);
        }
        let mut index: HashMap<String, usize> = pal
            .materials
            .iter()
            .enumerate()
            .map(|(i, m)| (norm(&m.name), i))
            .collect();

        // `terrain` renames / extends the material list.
        for (i, name) in meta.terrain.iter().enumerate() {
            if i < DEFAULT_MATERIAL_NAMES.len() {
                if !name.trim().is_empty() {
                    pal.materials[i].name = name.clone();
                }
            } else if !name.trim().is_empty() {
                // A name without a palette definition still has to resolve to a block.
                let key = norm(name);
                if !index.contains_key(&key) {
                    let (top, sub) = (B_STONE, B_STONE);
                    pal.materials.push(Material {
                        name: name.clone(),
                        top,
                        sub,
                        bare: true,
                        mesa: false,
                        profile: "bare".to_string(),
                    });
                    index.insert(key, pal.materials.len() - 1);
                }
            }
        }
        // The palette overrides by name; unknown names become new materials.
        for entry in &meta.palette {
            let key = norm(&entry.name);
            let idx = match index.get(&key) {
                Some(&i) => i,
                None => {
                    pal.materials.push(Material {
                        name: entry.name.clone(),
                        top: B_STONE,
                        sub: B_STONE,
                        bare: false,
                        mesa: false,
                        profile: String::new(),
                    });
                    index.insert(key, pal.materials.len() - 1);
                    pal.materials.len() - 1
                }
            };
            // Intern the blocks first: `intern` borrows the whole palette.
            let new_top = if entry.top.trim().is_empty() {
                None
            } else {
                Some(pal.intern(&entry.top)?)
            };
            let new_sub = match entry.sub.as_ref().filter(|s| !s.trim().is_empty()) {
                Some(s) => Some(pal.intern(s)?),
                None => None,
            };
            let m = &mut pal.materials[idx];
            if let Some(top) = new_top {
                m.top = top;
                m.sub = new_sub.unwrap_or(top);
                if idx == MAT_MESA as usize && norm(&entry.top) != "terracotta" {
                    m.mesa = false;
                }
            } else if let Some(sub) = new_sub {
                m.sub = sub;
            }
            if let Some(profile) = entry.profile.as_ref().filter(|p| !p.trim().is_empty()) {
                let p = profile.trim().to_ascii_lowercase();
                m.bare = matches!(p.as_str(), "bare" | "stone");
                m.mesa = p == "mesa";
                m.profile = p;
            }
        }
        if pal.blocks.len() > 63 {
            return Err(format!(
                "meta.palette: {} distinct blocks; one chunk section can index at most 63",
                pal.blocks.len()
            ));
        }
        Ok(pal)
    }

    fn intern(&mut self, raw: &str) -> Result<u16, String> {
        self.add(parse_block(raw)?)
    }

    /// Add a block state to the table (or return its existing id). The table may hold
    /// [`MAX_BLOCKS`] entries; trees and structures intern their blocks through this.
    /// Custom block names (`custom:<name>` from `meta.textures`) resolve to their base block.
    pub fn add(&mut self, mut def: BlockDef) -> Result<u16, String> {
        if def.props.is_empty() {
            if let Some(base) = self.custom.get(&def.name.to_ascii_lowercase()) {
                def = base.clone();
            }
        }
        if let Some(i) = self.blocks.iter().position(|b| *b == def) {
            return Ok(i as u16);
        }
        if self.blocks.len() >= MAX_BLOCKS {
            return Err(format!(
                "cannot add {}; the block table is full ({MAX_BLOCKS} entries)",
                def.name
            ));
        }
        self.blocks.push(def);
        Ok((self.blocks.len() - 1) as u16)
    }

    #[inline]
    pub fn block(&self, id: u16) -> &BlockDef {
        // Clamp instead of panicking: a stray id must never corrupt a world silently.
        &self.blocks[(id as usize).min(self.blocks.len() - 1)]
    }

    #[inline]
    pub fn name(&self, id: u16) -> &str {
        &self.block(id).name
    }

    #[inline]
    pub fn material(&self, mat: u8) -> Option<&Material> {
        self.materials.get(mat as usize)
    }

    #[inline]
    pub fn profile(&self, mat: u8) -> (u16, u16) {
        match self.material(mat) {
            Some(m) => (m.top, m.sub),
            None => (B_STONE, B_STONE),
        }
    }

    #[inline]
    pub fn is_bare(&self, mat: u8) -> bool {
        self.material(mat).map(|m| m.bare).unwrap_or(true)
    }

    #[inline]
    pub fn is_mesa(&self, mat: u8) -> bool {
        self.material(mat).map(|m| m.mesa).unwrap_or(false)
    }

    /// Top-layer depth in blocks, keeping WorldPainter's 3D-noise rule for soil.
    #[inline]
    pub fn layer_depth(&self, mat: u8, wx: i32, wz: i32, h: i32) -> i32 {
        if self.is_bare(mat) {
            0
        } else {
            top_layer_depth(wx, wz, h)
        }
    }
}

fn default_profile(mat: u8) -> &'static str {
    match mat {
        MAT_GRASS => "grass",
        MAT_PODZOL => "podzol",
        MAT_STONE => "bare",
        MAT_SAND => "sand",
        MAT_DEEP_SNOW => "snow",
        MAT_GRAVEL => "gravel",
        MAT_MUD => "mud",
        MAT_DESERT => "sand",
        MAT_MESA => "mesa",
        MAT_RED_SAND => "sand",
        _ => "bare",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(terrain: &[&str], palette: &str) -> SceneMeta {
        let json = format!(
            r#"{{"id":"t","width":16,"height":16,"hoff":16,"terrain":{},"palette":{}}}"#,
            serde_json::to_string(terrain).unwrap(),
            palette
        );
        SceneMeta::parse(&json).unwrap()
    }

    #[test]
    fn builtin_is_stable() {
        let p = Palette::builtin();
        assert_eq!(p.materials.len(), 10);
        assert_eq!(p.profile(MAT_GRASS), (B_GRASS_BLOCK, B_DIRT));
        assert_eq!(p.block(B_GRASS_BLOCK).name, "minecraft:grass_block");
        assert_eq!(
            p.block(B_GRASS_BLOCK).props,
            vec![("snowy".to_string(), "false".to_string())]
        );
    }

    #[test]
    fn overrides_grass_and_appends_moss() {
        let m = meta(
            &[
                "GRASS",
                "PODZOL",
                "STONE",
                "SAND",
                "DEEP_SNOW",
                "GRAVEL",
                "MUD",
                "DESERT",
                "MESA",
                "RED_SAND",
                "MOSS",
            ],
            r#"[
                {"name":"GRASS","top":"minecraft:moss_block","sub":"minecraft:dirt","profile":"grass"},
                {"name":"MOSS","top":"minecraft:moss_block","profile":"bare"}
            ]"#,
        );
        let p = Palette::from_meta(&m).unwrap();
        assert_eq!(p.materials.len(), 11);
        assert_eq!(p.name(p.profile(MAT_GRASS).0), "minecraft:moss_block");
        assert!(p.is_bare(10));
        assert_eq!(p.materials[10].name, "MOSS");
    }

    #[test]
    fn block_parsing_keeps_properties() {
        let b = parse_block("grass_block[snowy=false]").unwrap();
        assert_eq!(b.name, "minecraft:grass_block");
        assert_eq!(b.props, vec![("snowy".to_string(), "false".to_string())]);
    }

    #[test]
    fn custom_texture_blocks_resolve_to_their_base() {
        let json = r#"{"id":"t","width":16,"height":16,"hoff":16,
            "textures":[{"name":"mossy_rock","file":"textures/mossy_rock.png","color":[90,120,70],"base":"minecraft:moss_block"}]}"#;
        let m = SceneMeta::parse(json).unwrap();
        let mut p = Palette::from_meta(&m).unwrap();
        let id = p.add(parse_block("custom:mossy_rock").unwrap()).unwrap();
        assert_eq!(p.name(id), "minecraft:moss_block");
        // Case-insensitive, matching the pixel editor's slugged names.
        let id2 = p.add(parse_block("custom:Mossy_Rock").unwrap()).unwrap();
        assert_eq!(id, id2);
        // A custom name with no texture definition stays as written.
        let raw = p.add(parse_block("custom:unknown").unwrap()).unwrap();
        assert_eq!(p.name(raw), "custom:unknown");
    }
}
