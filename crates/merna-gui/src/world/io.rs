use super::*;
use merna_core::feature::builtin_features;
use merna_core::meta::{BiomeDef, BiomeStyle, CaveSettings, TreePreset};
use merna_core::png::{read_rgba_png, write_gray_png, write_rgba_png, RowReader};
use merna_core::schem::{self, Blueprint};
use merna_core::tree::TreeStyle;
use merna_core::SceneMeta;
use serde_json::json;
use std::path::{Path, PathBuf};

impl WorldMap {
    pub fn load(dir: &Path) -> Result<WorldMap, String> {
        let mut rh = RowReader::open(&dir.join("height.png"))?;
        let mut rw = RowReader::open(&dir.join("water.png"))?;
        let mut rm = RowReader::open(&dir.join("materials.png"))?;
        let mut rb = RowReader::open(&dir.join("biomes.png"))?;
        // Optional painted-tree layer; scenes without one simply have no trees.
        let mut rt = if dir.join("trees.png").is_file() {
            Some(RowReader::open(&dir.join("trees.png"))?)
        } else {
            None
        };
        let width = rh.width();
        let height = rh.height();
        if width == 0 || height == 0 {
            return Err("height.png is empty".into());
        }
        for (name, w, h) in [
            ("water.png", rw.width(), rw.height()),
            ("materials.png", rm.width(), rm.height()),
            ("biomes.png", rb.width(), rb.height()),
        ] {
            if (w, h) != (width, height) {
                return Err(format!(
                    "{name} is {w}x{h} but height.png is {width}x{height} - all four maps must be the same size"
                ));
            }
        }

        let meta = match SceneMeta::load(dir) {
            Ok(m) => m,
            Err(_) => {
                // A bare folder of four PNGs is still editable: synthesize defaults.
                let id = dir
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| "scene".into());
                SceneMeta {
                    id,
                    title: String::new(),
                    width,
                    height,
                    hoff: 0,
                    hmin: 0,
                    hmax: 0,
                    terrain: DEFAULT_TERRAIN.iter().map(|s| s.to_string()).collect(),
                    biomes: Vec::new(),
                    palette: Vec::new(),
                    tree_style: TreeStyle::default(),
                    tree_presets: Vec::new(),
                    schematics: Vec::new(),
                    structures: Vec::new(),
                    features: Vec::new(),
                    textures: Vec::new(),
                    caves: CaveSettings::default(),
                    extra: serde_json::Value::Null,
                }
            }
        };

        let n = width as usize * height as usize;
        let w = width as usize;
        let hoff = meta.hoff;
        let mut heights = vec![0f32; n];
        let mut water = vec![0f32; n];
        let mut mat = vec![0u8; n];
        let mut biome = vec![0u8; n];
        let mut tree = vec![0u8; n];
        let mut row_h = vec![0u8; w];
        let mut row_w = vec![0u8; w];
        let mut row_m = vec![0u8; w];
        let mut row_b = vec![0u8; w];
        let mut row_t = vec![0u8; w];
        for z in 0..height as usize {
            let o = z * w;
            if !rh.read_row_into(&mut row_h)? {
                return Err("height.png ended early".into());
            }
            if !rw.read_row_into(&mut row_w)? {
                return Err("water.png ended early".into());
            }
            if !rm.read_row_into(&mut row_m)? {
                return Err("materials.png ended early".into());
            }
            if !rb.read_row_into(&mut row_b)? {
                return Err("biomes.png ended early".into());
            }
            if let Some(rt) = rt.as_mut() {
                if !rt.read_row_into(&mut row_t)? {
                    return Err("trees.png ended early".into());
                }
            }
            for x in 0..w {
                heights[o + x] = row_h[x] as f32 - hoff as f32;
                water[o + x] = row_w[x] as f32 - hoff as f32;
                mat[o + x] = row_m[x];
                biome[o + x] = row_b[x];
                tree[o + x] = row_t[x];
            }
        }

        let terrain = if meta.terrain.is_empty() {
            DEFAULT_TERRAIN.iter().map(|s| s.to_string()).collect()
        } else {
            meta.terrain
        };
        let biomes: Vec<BiomeRow> = if meta.biomes.is_empty() {
            DEFAULT_BIOMES
                .iter()
                .map(|&(key, id, name)| BiomeRow {
                    key: key.to_string(),
                    id,
                    name: name.to_string(),
                    style: BiomeStyle::for_key(key),
                })
                .collect()
        } else {
            meta.biomes
                .into_iter()
                .map(|b| {
                    let name = if b.name.is_empty() {
                        b.key.replace('_', " ")
                    } else {
                        b.name
                    };
                    BiomeRow {
                        key: b.key.clone(),
                        id: b.id,
                        name,
                        style: b.style.unwrap_or_else(|| BiomeStyle::for_key(&b.key)),
                    }
                })
                .collect()
        };
        // Keep biome indices in range so previews and exports are always valid.
        let max_b = biomes.len().saturating_sub(1) as u8;
        if biomes.len() < 256 {
            for b in biome.iter_mut() {
                if *b > max_b {
                    *b = 0;
                }
            }
        }

        let mut schematics = Vec::with_capacity(meta.schematics.len());
        for def in &meta.schematics {
            let bp = match def.resolve(dir) {
                Ok(path) => schem::load(&path).unwrap_or_default(),
                Err(_) => Blueprint::default(),
            };
            schematics.push(SchematicEntry {
                def: def.clone(),
                bp,
            });
        }

        let mut textures = Vec::new();
        for def in &meta.textures {
            if def.name.trim().is_empty() {
                continue;
            }
            let loaded = resolve_relative(&dir, &def.file)
                .and_then(|p| read_rgba_png(&p, TEXTURE_SIZE as u32, TEXTURE_SIZE as u32));
            let pixels = match loaded {
                Ok(Some(px)) if px.len() == TEXTURE_SIZE * TEXTURE_SIZE * 4 => px,
                _ => TextureEntry::blank(&def.name, [128, 128, 128]).pixels,
            };
            let mut entry = TextureEntry {
                def: def.clone(),
                pixels,
            };
            entry.refresh_color();
            textures.push(entry);
        }

        Ok(WorldMap {
            id: meta.id,
            title: meta.title,
            width,
            height,
            hoff,
            terrain,
            biomes,
            heights,
            water,
            mat,
            biome,
            tree,
            tree_style: meta.tree_style,
            tree_presets: if meta.tree_presets.is_empty() {
                TreePreset::default_presets()
            } else {
                meta.tree_presets
            },
            schematics,
            structures: meta.structures,
            features: if meta.features.is_empty() {
                builtin_features()
            } else {
                meta.features
            },
            textures,
            caves: meta.caves,
            layers: None,
            source_dir: Some(dir.to_path_buf()),
        })
    }

    pub fn save(&self, dir: &Path) -> Result<(), String> {
        std::fs::create_dir_all(dir)
            .map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        let (w, h) = (self.width as usize, self.height as usize);
        let n = w * h;
        let mut hbuf = vec![0u8; n];
        let mut wbuf = vec![0u8; n];
        let mut mbuf = vec![0u8; n];
        let mut bbuf = vec![0u8; n];
        let mut tbuf = vec![0u8; n];
        let max_b = self.biomes.len().saturating_sub(1) as u8;
        let mut hmin = i32::MAX;
        let mut hmax = i32::MIN;
        for i in 0..n {
            let hy = self.heights[i].round() as i32;
            hmin = hmin.min(hy);
            hmax = hmax.max(hy);
            hbuf[i] = (hy + self.hoff).clamp(0, 255) as u8;
            wbuf[i] = (self.water[i].round() as i32 + self.hoff).clamp(0, 255) as u8;
            mbuf[i] = self.mat[i];
            tbuf[i] = self.tree.get(i).copied().unwrap_or(0);
            bbuf[i] = if self.biomes.is_empty() {
                0
            } else {
                self.biome[i].min(max_b)
            };
        }
        if hmin > hmax {
            hmin = 0;
            hmax = 0;
        }

        for (name, buf) in [
            ("height.png", &hbuf),
            ("water.png", &wbuf),
            ("materials.png", &mbuf),
            ("biomes.png", &bbuf),
        ] {
            let path = dir.join(name);
            if same_bytes(&path, buf) {
                continue;
            }
            write_gray_png(&path, self.width.max(1), self.height.max(1), buf)?;
        }
        let tree_path = dir.join("trees.png");
        if tbuf.iter().any(|&t| t != 0) || tree_path.is_file() {
            if !same_bytes(&tree_path, &tbuf) {
                write_gray_png(&tree_path, self.width.max(1), self.height.max(1), &tbuf)?;
            }
        }

        let size = if self.width == self.height {
            json!(self.width)
        } else {
            json!([self.width, self.height])
        };
        let terrain: Vec<String> = if self.terrain.is_empty() {
            DEFAULT_TERRAIN.iter().map(|s| s.to_string()).collect()
        } else {
            self.terrain.clone()
        };
        let mats: Vec<String> = terrain
            .iter()
            .enumerate()
            .map(|(i, key)| terrain_label(i, key))
            .collect();
        let biomes: Vec<serde_json::Value> = self
            .biomes
            .iter()
            .map(|b| json!({"key": b.key, "id": b.id, "name": b.name, "style": &b.style}))
            .collect();
        let schematics = self.write_schematics(dir)?;
        let textures = self.write_textures(dir)?;
        let structures: Vec<serde_json::Value> = self
            .structures
            .iter()
            .map(|s| json!({"key": s.key, "x": s.x, "z": s.z, "offset": s.offset}))
            .collect();
        let features = self.features.clone();
        let meta = json!({
            "id": self.id,
            "title": self.title,
            "size": size,
            "hoff": self.hoff,
            "hmin": hmin,
            "hmax": hmax,
            "terrain": terrain,
            "mats": mats,
            "biomes": biomes,
            "tree_style": {"trunk": self.tree_style.trunk, "canopy": self.tree_style.canopy},
            "tree_presets": self.tree_presets,
            "schematics": schematics,
            "structures": structures,
            "features": features,
            "textures": textures,
            "caves": self.caves,
        });
        let text = serde_json::to_string_pretty(&meta).map_err(|e| e.to_string())?;
        std::fs::write(dir.join("meta.json"), text)
            .map_err(|e| format!("cannot write {}: {e}", dir.join("meta.json").display()))?;
        Ok(())
    }

    pub fn to_scene_meta(&self) -> SceneMeta {
        let heights = &self.heights;
        let mut hmin = i32::MAX;
        let mut hmax = i32::MIN;
        for &h in heights {
            let hy = h.round() as i32;
            hmin = hmin.min(hy);
            hmax = hmax.max(hy);
        }
        if heights.is_empty() {
            hmin = 0;
            hmax = 0;
        }
        let terrain = if self.terrain.is_empty() {
            DEFAULT_TERRAIN.iter().map(|s| s.to_string()).collect()
        } else {
            self.terrain.clone()
        };
        SceneMeta {
            id: self.id.clone(),
            title: self.title.clone(),
            width: self.width,
            height: self.height,
            hoff: self.hoff,
            hmin,
            hmax,
            terrain,
            biomes: self
                .biomes
                .iter()
                .map(|b| BiomeDef {
                    key: b.key.clone(),
                    id: b.id,
                    name: b.name.clone(),
                    style: Some(b.style.clone()),
                })
                .collect(),
            palette: Vec::new(),
            tree_style: self.tree_style,
            tree_presets: self.tree_presets.clone(),
            schematics: self.schematics.iter().map(|s| s.def.clone()).collect(),
            structures: self.structures.clone(),
            features: self.features.clone(),
            textures: self.textures.iter().map(|t| t.def.clone()).collect(),
            caves: self.caves,
            extra: serde_json::Value::Null,
        }
    }

    pub fn fidelity(&self) -> merna_core::Fidelity {
        let meta = self.to_scene_meta();
        let palette = match merna_core::Palette::from_meta(&meta) {
            Ok(p) => p,
            Err(_) => {
                return merna_core::Fidelity {
                    sea_level: 63,
                    biomes: Default::default(),
                }
            }
        };
        let width = self.width;
        merna_core::fidelity::sample_fidelity(&meta, &palette, width, self.height, |x, z| {
            let i = z as usize * width as usize + x as usize;
            let h = self.heights[i].round() as i32;
            let w = self.water[i];
            merna_core::ColumnSample {
                mat: self.mat[i],
                biome: self.biome[i],
                height: h,
                water: if w > self.heights[i] + 0.5 {
                    Some(w.round() as i32)
                } else {
                    None
                },
            }
        })
    }

    pub fn texture_pixels(&self) -> std::collections::HashMap<String, Vec<u8>> {
        self.textures
            .iter()
            .map(|t| (t.def.name.trim().to_ascii_lowercase(), t.pixels.clone()))
            .collect()
    }

    fn write_textures(&self, dir: &Path) -> Result<Vec<serde_json::Value>, String> {
        let mut used = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(self.textures.len());
        for (i, entry) in self.textures.iter().enumerate() {
            let name = entry.def.name.trim();
            if name.is_empty() {
                continue;
            }
            let rel = if !entry.def.file.trim().is_empty()
                && resolve_relative(dir, &entry.def.file).is_ok()
            {
                entry.def.file.clone()
            } else {
                format!("textures/{}.png", unique_slug(name, i, &mut used))
            };
            let path = dir.join(&rel);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            write_rgba_png(
                &path,
                TEXTURE_SIZE as u32,
                TEXTURE_SIZE as u32,
                &entry.pixels,
            )?;
            out.push(json!({
                "name": name,
                "file": rel,
                "color": entry.def.color,
                "base": entry.def.base,
            }));
        }
        Ok(out)
    }

    pub fn custom_color(&self, block_name: &str) -> Option<[f32; 3]> {
        let name = block_name
            .trim()
            .strip_prefix("custom:")
            .or_else(|| block_name.trim().strip_prefix("minecraft:custom:"))?;
        self.textures
            .iter()
            .find(|t| t.def.name.eq_ignore_ascii_case(name))
            .map(|t| t.color_f32())
    }

    fn write_schematics(&self, dir: &Path) -> Result<Vec<serde_json::Value>, String> {
        let same_dir = self.source_dir.as_deref() == Some(dir);
        let mut used = std::collections::HashSet::new();
        let mut out = Vec::with_capacity(self.schematics.len());
        for (i, entry) in self.schematics.iter().enumerate() {
            let mut def = entry.def.clone();
            let rel = def.file.clone();
            let target = dir.join(&rel);
            let present = !rel.is_empty() && target.is_file();
            if !same_dir || !present {
                let stem = unique_slug(&def.label(), i, &mut used);
                let rel = format!("schematics/{stem}.schem");
                let path = dir.join(&rel);
                if entry.bp.size.iter().all(|&s| s > 0) && !entry.bp.blocks.is_empty() {
                    schem::write_sponge(&path, &entry.bp)?;
                    def.file = rel;
                } else if let Some(src) = &self.source_dir {
                    // Unparseable model: carry the original bytes instead of an empty file.
                    let from = def.resolve(src)?;
                    if from.is_file() {
                        if let Some(parent) = path.parent() {
                            std::fs::create_dir_all(parent)
                                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
                        }
                        std::fs::copy(&from, &path).map_err(|e| {
                            format!("cannot copy {} to {}: {e}", from.display(), path.display())
                        })?;
                        def.file = rel;
                    }
                }
            }
            out.push(json!({"key": def.key, "file": def.file, "kind": def.kind}));
        }
        Ok(out)
    }
}

fn unique_slug(label: &str, index: usize, used: &mut std::collections::HashSet<String>) -> String {
    let mut slug: String = label
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '_'
            }
        })
        .collect();
    while slug.starts_with('_') {
        slug.remove(0);
    }
    while slug.ends_with('_') {
        slug.pop();
    }
    if slug.is_empty() {
        slug = format!("model-{index}");
    }
    let mut name = slug.clone();
    let mut n = 2;
    while !used.insert(name.clone()) {
        name = format!("{slug}-{n}");
        n += 1;
    }
    name
}

fn resolve_relative(dir: &Path, rel: &str) -> Result<PathBuf, String> {
    let rel = rel.trim();
    if rel.is_empty() {
        return Err("empty relative path".into());
    }
    let p = Path::new(rel);
    if p.is_absolute()
        || p.components().any(|c| {
            matches!(
                c,
                std::path::Component::ParentDir | std::path::Component::Prefix(_)
            )
        })
    {
        return Err(format!("relative path {rel:?} escapes the scene folder"));
    }
    Ok(dir.join(p))
}

fn same_bytes(path: &Path, want: &[u8]) -> bool {
    let Ok(mut r) = RowReader::open(path) else {
        return false;
    };
    let w = r.width() as usize;
    let h = r.height() as usize;
    if w == 0 || h == 0 || w * h != want.len() {
        return false;
    }
    let mut row = vec![0u8; w];
    for z in 0..h {
        if !matches!(r.read_row_into(&mut row), Ok(true)) {
            return false;
        }
        if &row[..] != &want[z * w..(z + 1) * w] {
            return false;
        }
    }
    true
}
