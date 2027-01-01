use super::*;

pub(super) struct DecoModel {
    pub(super) bp: Blueprint,
    pub(super) ids: Vec<u16>,
}

#[inline]
pub(super) fn set_decoration(cols: &mut ChunkColumns, ci: usize, y: i32, id: u16) {
    if id == 0 {
        return;
    }
    let surface = cols.h[ci].max(cols.w[ci]);
    let d = y - surface - 1;
    if (0..DECO_DY as i32).contains(&d) {
        cols.deco[ci * DECO_DY + d as usize] = id;
        cols.deco_top = cols.deco_top.max(y);
    } else if y <= surface {
        let sd = surface - y;
        if (0..SUB_DY as i32).contains(&sd) {
            cols.sub[ci * SUB_DY + sd as usize] = id;
            cols.sub_bottom = cols.sub_bottom.min(y);
        }
    }
}

impl DecoModel {
    pub(super) fn stamp(
        &self,
        cols: &mut ChunkColumns,
        x0: i32,
        z0: i32,
        x: i32,
        base: i32,
        z: i32,
    ) {
        schem::place(&self.bp, x, base, z, |bx, by, bz, local| {
            let tx = bx - x0;
            let tz = bz - z0;
            if !(0..16).contains(&tx) || !(0..16).contains(&tz) {
                return;
            }
            let ci = (tz * 16 + tx) as usize;
            set_decoration(cols, ci, by, self.ids[local as usize]);
        });
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn stamp_xf(
        &self,
        cols: &mut ChunkColumns,
        x0: i32,
        z0: i32,
        x: i32,
        base: i32,
        z: i32,
        rot: u8,
        mirror: bool,
    ) {
        let w = self.bp.size[0];
        let l = self.bp.size[2];
        for b in &self.bp.blocks {
            let mut lx = b.x as i32;
            let lz = b.z as i32;
            if mirror {
                lx = w - 1 - lx;
            }
            let (px, pz, nw, nl) = match rot & 3 {
                0 => (lx, lz, w, l),
                1 => (l - 1 - lz, lx, l, w),
                2 => (w - 1 - lx, l - 1 - lz, w, l),
                _ => (lz, w - 1 - lx, l, w),
            };
            let tx = x + px - nw / 2 - x0;
            let tz = z + pz - nl / 2 - z0;
            if !(0..16).contains(&tx) || !(0..16).contains(&tz) {
                continue;
            }
            let ci = (tz * 16 + tx) as usize;
            set_decoration(cols, ci, base + b.y as i32, self.ids[b.block as usize]);
        }
    }
}

pub(super) struct FeatureModel {
    pub(super) model: DecoModel,
}

pub(super) struct ActiveFeature {
    pub(super) def: FeatureDef,
    pub(super) density: u8,
    pub(super) spacing: u8,
    pub(super) offset: i32,
    pub(super) weight: u16,
    pub(super) salt: u32,
    pub(super) reach: i32,
    pub(super) patch: Vec<(u16, u32)>,
    pub(super) models: Vec<(usize, u32)>,
    pub(super) tree_kind: TreeKind,
    pub(super) trunk: u8,
    pub(super) canopy: u8,
}

pub(super) struct Deco {
    pub(super) trees: Vec<Option<DecoModel>>,
    pub(super) schematic_keys: Vec<String>,
    pub(super) tree_presets: Vec<crate::meta::TreePreset>,
    pub(super) structures: Vec<(SchematicDef, DecoModel)>,
    pub(super) placements: Vec<StructureDef>,
    pub(super) radius: i32,
    pub(super) feature_models: Vec<FeatureModel>,
    pub(super) biome_features: Vec<Vec<ActiveFeature>>,
}

impl Deco {
    pub(super) fn structure(&self, key: &str) -> Option<&DecoModel> {
        self.structures
            .iter()
            .find(|(def, _)| def.key == key || def.label() == key)
            .map(|(_, model)| model)
    }

    pub(super) fn preset(&self, code: u8) -> Option<&crate::meta::TreePreset> {
        self.tree_presets.iter().find(|p| p.code == code)
    }

    pub(super) fn tree_model(&self, key: &str) -> Option<&DecoModel> {
        let i = self
            .schematic_keys
            .iter()
            .position(|k| k.eq_ignore_ascii_case(key))?;
        self.trees.get(i).and_then(|m| m.as_ref())
    }
}

pub(super) fn load_model(
    def: &SchematicDef,
    dir: &Path,
    pal: &mut Palette,
) -> Result<DecoModel, String> {
    let path = def.resolve(dir)?;
    let bp = schem::load(&path)?;
    let mut ids = Vec::with_capacity(bp.palette.len());
    for block in &bp.palette {
        let id = pal
            .add(block.clone())
            .map_err(|e| format!("{}: {e}", def.label()))?;
        ids.push(id);
    }
    Ok(DecoModel { bp, ids })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_feature(
    def: &FeatureDef,
    use_: &FeatureUse,
    schematics: &[SchematicDef],
    dir: &Path,
    pal: &mut Palette,
    feature_models: &mut Vec<FeatureModel>,
    loaded: &mut Vec<(String, usize)>,
) -> Result<ActiveFeature, String> {
    let mut patch = Vec::new();
    let mut models = Vec::new();
    let mut reach = 0i32;
    let mut tree_kind = TreeKind::Oak;
    match def.kind {
        FeatureKind::Patch => {
            for b in &def.blocks {
                if b.name.trim().is_empty() || b.weight == 0 {
                    continue;
                }
                let parsed =
                    parse_block(&b.name).map_err(|e| format!("feature {:?}: {e}", def.label()))?;
                let id = pal
                    .add(parsed)
                    .map_err(|e| format!("feature {:?}: {e}", def.label()))?;
                patch.push((id, b.weight as u32));
            }
        }
        FeatureKind::Model => {
            for m in &def.models {
                if m.name.trim().is_empty() || m.weight == 0 {
                    continue;
                }
                let idx = if let Some(&(_, i)) =
                    loaded.iter().find(|(k, _)| k.eq_ignore_ascii_case(&m.name))
                {
                    i
                } else {
                    let sd = schematics
                        .iter()
                        .find(|s| {
                            s.key.eq_ignore_ascii_case(&m.name)
                                || s.label().eq_ignore_ascii_case(&m.name)
                        })
                        .ok_or_else(|| {
                            format!(
                                "feature {:?}: model {:?} is not in `schematics`",
                                def.label(),
                                m.name
                            )
                        })?;
                    let model = load_model(sd, dir, pal)?;
                    feature_models.push(FeatureModel { model });
                    let i = feature_models.len() - 1;
                    loaded.push((m.name.clone(), i));
                    i
                };
                let bp = &feature_models[idx].model.bp;
                reach = reach.max(bp.size[0] / 2 + 1).max(bp.size[2] / 2 + 1);
                models.push((idx, m.weight as u32));
            }
        }
        FeatureKind::Tree => {
            tree_kind = tree::parse(&def.tree)
                .ok()
                .flatten()
                .map(|s| s.kind)
                .unwrap_or(TreeKind::Oak);
            reach = tree::TREE_RADIUS;
        }
    }
    Ok(ActiveFeature {
        def: def.clone(),
        density: def.density_for(use_),
        spacing: def.spacing_for(use_),
        offset: def.offset_for(use_),
        weight: def.weight_for(use_),
        salt: feature::feature_salt(def),
        reach,
        patch,
        models,
        tree_kind,
        trunk: def.trunk,
        canopy: def.canopy,
    })
}

pub(super) fn load_deco(meta: &SceneMeta, dir: &Path, pal: &mut Palette) -> Result<Deco, String> {
    let mut trees = Vec::with_capacity(meta.schematics.len());
    let mut schematic_keys = Vec::with_capacity(meta.schematics.len());
    let mut structures = Vec::new();
    let mut radius = 0i32;
    for def in &meta.schematics {
        let model = load_model(def, dir, pal)?;
        radius = radius
            .max(model.bp.size[0] / 2 + 1)
            .max(model.bp.size[2] / 2 + 1);
        schematic_keys.push(def.key.clone());
        if def.kind.eq_ignore_ascii_case("structure") {
            trees.push(None);
            structures.push((def.clone(), model));
        } else {
            trees.push(Some(model));
        }
    }

    let mut feature_models: Vec<FeatureModel> = Vec::new();
    let mut loaded: Vec<(String, usize)> = Vec::new();
    let mut biome_features: Vec<Vec<ActiveFeature>> =
        (0..meta.biomes.len()).map(|_| Vec::new()).collect();
    for (bi, biome) in meta.biomes.iter().enumerate() {
        let uses = biome
            .style
            .as_ref()
            .map(|s| s.features.as_slice())
            .unwrap_or(&[]);
        for use_ in uses {
            let def = meta
                .features
                .iter()
                .find(|d| d.id == use_.feature || d.label() == use_.feature)
                .ok_or_else(|| {
                    format!(
                        "biome {:?}: feature {:?} is not in `features`",
                        biome.key, use_.feature
                    )
                })?;
            let active = resolve_feature(
                def,
                use_,
                &meta.schematics,
                dir,
                pal,
                &mut feature_models,
                &mut loaded,
            )?;
            biome_features[bi].push(active);
        }
        biome_features[bi].sort_by_key(|f| f.weight);
    }

    Ok(Deco {
        trees,
        schematic_keys,
        tree_presets: meta.tree_presets.clone(),
        structures,
        placements: meta.structures.clone(),
        radius,
        feature_models,
        biome_features,
    })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fill_trees(
    cols: &mut ChunkColumns,
    cx: i32,
    cz: i32,
    band: &Band,
    hoff: i32,
    seed: u64,
    spec: Option<TreeSpec>,
    style: TreeStyle,
    deco: &Deco,
) {
    cols.deco = [0; 256 * DECO_DY];
    cols.deco_top = i32::MIN;
    cols.sub = [0; 256 * SUB_DY];
    cols.sub_bottom = i32::MAX;
    let width = band.width as i32;
    let height = band.height as i32;
    let band_z0 = band.row0 as i32;
    let band_z1 = band_z0 + band.rows as i32 - 1;
    let x0 = cx * 16;
    let z0 = cz * 16;
    let read = |wx: i32, wz: i32| -> Option<(i32, i32, u8, u8)> {
        if wx < 0 || wz < 0 || wx >= width || wz >= height {
            return None;
        }
        let wz = wz.clamp(band_z0, band_z1);
        let i = (wz - band_z0) as usize * band.width as usize + wx as usize;
        Some((
            band.h[i] as i32 - hoff,
            band.w[i] as i32 - hoff,
            band.m[i],
            band.t[i],
        ))
    };
    let r = tree::TREE_RADIUS.max(deco.radius);
    for rz in z0 - r..=z0 + 15 + r {
        for rx in x0 - r..=x0 + 15 + r {
            let Some((h, w, mat, painted)) = read(rx, rz) else {
                continue;
            };
            let mut slope = 0;
            let mut open = true;
            for (nx, nz) in [(rx - 1, rz), (rx + 1, rz), (rx, rz - 1), (rx, rz + 1)] {
                match read(nx, nz) {
                    Some((nh, ..)) => slope = slope.max((nh - h).abs()),
                    None => {
                        open = false;
                        break;
                    }
                }
            }
            if !open {
                continue;
            }
            let tree = if let Some(preset) = deco.preset(painted) {
                if w <= h
                    && !preset.entries.is_empty()
                    && tree::scatter_hits(
                        seed ^ (painted as u64),
                        rx,
                        rz,
                        preset.spacing,
                        preset.density,
                    )
                {
                    let total_w: u64 = preset.entries.iter().map(|e| e.weight.max(1) as u64).sum();
                    let pick = tree::hash_at(seed ^ 0x9E37_79B9_7F4A_7C15, rx, rz) % total_w;
                    let mut acc = 0u64;
                    let mut chosen = &preset.entries[0];
                    for e in &preset.entries {
                        acc += e.weight.max(1) as u64;
                        if pick < acc {
                            chosen = e;
                            break;
                        }
                    }
                    let pstyle = TreeStyle {
                        trunk: if preset.trunk > 0 {
                            preset.trunk
                        } else {
                            style.trunk
                        },
                        canopy: if preset.canopy > 0 {
                            preset.canopy
                        } else {
                            style.canopy
                        },
                    };
                    match chosen.kind.to_ascii_lowercase().as_str() {
                        "oak" => Some(tree::painted(TreeKind::Oak, seed, rx, rz, pstyle)),
                        "birch" => Some(tree::painted(TreeKind::Birch, seed, rx, rz, pstyle)),
                        "spruce" => Some(tree::painted(TreeKind::Spruce, seed, rx, rz, pstyle)),
                        "mixed" => Some(tree::painted(TreeKind::Mixed, seed, rx, rz, pstyle)),
                        other => {
                            if let Some(model) = deco.tree_model(other) {
                                model.stamp(cols, x0, z0, rx, h + 1, rz);
                            }
                            None
                        }
                    }
                } else {
                    None
                }
            } else if let Some(kind) = TreeKind::from_code(painted) {
                Some(tree::painted(kind, seed, rx, rz, style))
            } else if painted >= 5 {
                // Painted schematic tree: code 5 + index into `meta.schematics`.
                if let Some(model) = deco
                    .trees
                    .get((painted - 5) as usize)
                    .and_then(|m| m.as_ref())
                {
                    model.stamp(cols, x0, z0, rx, h + 1, rz);
                }
                None
            } else {
                spec.and_then(|s| s.tree_at(seed, rx, rz, h, mat, w > h, slope))
            };
            let Some(tree) = tree else {
                continue;
            };
            tree.blocks(rx, h, rz, |bx, by, bz, id| {
                let tx = bx - x0;
                let tz = bz - z0;
                if !(0..16).contains(&tx) || !(0..16).contains(&tz) {
                    return;
                }
                let ci = (tz * 16 + tx) as usize;
                let surface = cols.h[ci].max(cols.w[ci]);
                let d = by - surface - 1;
                if (0..DECO_DY as i32).contains(&d) {
                    cols.deco[ci * DECO_DY + d as usize] = id;
                    cols.deco_top = cols.deco_top.max(by);
                }
            });
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fill_features(
    cols: &mut ChunkColumns,
    cx: i32,
    cz: i32,
    band: &Band,
    hoff: i32,
    seed: u64,
    style: TreeStyle,
    deco: &Deco,
    pal: &Palette,
) {
    if deco.biome_features.iter().all(|v| v.is_empty()) {
        return;
    }
    let width = band.width as i32;
    let height = band.height as i32;
    let band_z0 = band.row0 as i32;
    let band_z1 = band_z0 + band.rows as i32 - 1;
    let x0 = cx * 16;
    let z0 = cz * 16;

    let mut occupied = [false; 256];
    for ci in 0..256usize {
        occupied[ci] = cols.deco[ci * DECO_DY] != 0;
    }

    let read = |wx: i32, wz: i32| -> Option<(i32, i32, u8, u8)> {
        if wx < 0 || wz < 0 || wx >= width || wz >= height {
            return None;
        }
        let wz = wz.clamp(band_z0, band_z1);
        let i = (wz - band_z0) as usize * band.width as usize + wx as usize;
        Some((
            band.h[i] as i32 - hoff,
            band.w[i] as i32 - hoff,
            band.m[i],
            band.b[i],
        ))
    };

    for bi in 0..deco.biome_features.len() {
        for rf in &deco.biome_features[bi] {
            let reach = rf.reach.max(0);
            feature::each_candidate(
                seed,
                rf.salt,
                rf.spacing,
                x0 - reach,
                z0 - reach,
                x0 + 15 + reach,
                z0 + 15 + reach,
                |wx, wz, h| {
                    let Some((col_h, col_w, mat, cand_biome)) = read(wx, wz) else {
                        return;
                    };
                    if (cand_biome as usize).min(deco.biome_features.len() - 1) != bi {
                        return;
                    }
                    if !feature::accepted(feature::hash_bits(h, 1), rf.density) {
                        return;
                    }
                    let def = &rf.def;
                    if def.cluster_scale > 0 {
                        let gate = feature::value_noise(
                            wx,
                            wz,
                            def.cluster_scale as i32,
                            seed ^ rf.salt as u64,
                        );
                        if gate * 100.0 < def.cluster_threshold as f32 {
                            return;
                        }
                    }
                    let Some(mat_def) = pal.material(mat) else {
                        return;
                    };
                    if !feature::surface_matches(
                        &def.surfaces,
                        &mat_def.name,
                        &mat_def.profile,
                        mat_def.bare,
                        mat_def.mesa,
                    ) {
                        return;
                    }
                    let surface = col_h.max(col_w);
                    let wet = col_w > col_h;
                    if def.max_slope > 0 {
                        let mut slope = 0;
                        let mut open = true;
                        for (nx, nz) in [(wx - 1, wz), (wx + 1, wz), (wx, wz - 1), (wx, wz + 1)] {
                            match read(nx, nz) {
                                Some((nh, ..)) => slope = slope.max((nh - col_h).abs()),
                                None => {
                                    open = false;
                                    break;
                                }
                            }
                        }
                        if !open || slope > def.max_slope as i32 {
                            return;
                        }
                    }
                    if let Some(y0) = def.y_min {
                        if col_h < y0 {
                            return;
                        }
                    }
                    if let Some(y1) = def.y_max {
                        if col_h > y1 {
                            return;
                        }
                    }
                    match def.water {
                        WaterRule::Dry if wet => return,
                        WaterRule::Submerged if !wet => return,
                        _ => {}
                    }

                    let tx = wx - x0;
                    let tz = wz - z0;
                    let root_in_chunk = (0..16).contains(&tx) && (0..16).contains(&tz);
                    if root_in_chunk {
                        let ci = (tz * 16 + tx) as usize;
                        if occupied[ci] {
                            return;
                        }
                    }

                    match def.kind {
                        FeatureKind::Patch => {
                            // Single-column: the chunk owning the root writes it.
                            if !root_in_chunk {
                                return;
                            }
                            let ci = (tz * 16 + tx) as usize;
                            let Some((id, _)) = feature::pick_weighted(
                                &rf.patch,
                                |p| p.1,
                                feature::hash_bits(h, 2),
                            ) else {
                                return;
                            };
                            set_decoration(cols, ci, col_h + 1, *id);
                        }
                        FeatureKind::Model => {
                            let Some((mi, _)) = feature::pick_weighted(
                                &rf.models,
                                |p| p.1,
                                feature::hash_bits(h, 2),
                            ) else {
                                return;
                            };
                            let model = &deco.feature_models[*mi].model;
                            let rot = if def.rotate {
                                (feature::hash_bits(h, 3) & 3) as u8
                            } else {
                                0
                            };
                            let mirror = def.mirror && feature::hash_bits(h, 4) & 1 == 1;
                            model.stamp_xf(
                                cols,
                                x0,
                                z0,
                                wx,
                                surface + 1 + rf.offset,
                                wz,
                                rot,
                                mirror,
                            );
                        }
                        FeatureKind::Tree => {
                            let st = TreeStyle {
                                trunk: if rf.trunk > 0 { rf.trunk } else { style.trunk },
                                canopy: if rf.canopy > 0 {
                                    rf.canopy
                                } else {
                                    style.canopy
                                },
                            };
                            let tree = tree::painted(rf.tree_kind, seed, wx, wz, st);
                            tree.blocks(wx, col_h, wz, |bx, by, bz, id| {
                                let tx = bx - x0;
                                let tz = bz - z0;
                                if !(0..16).contains(&tx) || !(0..16).contains(&tz) {
                                    return;
                                }
                                let ci = (tz * 16 + tx) as usize;
                                set_decoration(cols, ci, by, id);
                            });
                        }
                    }
                },
            );
        }
    }
}

pub(super) fn fill_structures(
    cols: &mut ChunkColumns,
    cx: i32,
    cz: i32,
    band: &Band,
    hoff: i32,
    deco: &Deco,
) {
    if deco.structures.is_empty() || deco.placements.is_empty() {
        return;
    }
    let width = band.width as i32;
    let height = band.height as i32;
    let band_z0 = band.row0 as i32;
    let band_z1 = band_z0 + band.rows as i32 - 1;
    let read = |wx: i32, wz: i32| -> Option<(i32, i32)> {
        if wx < 0 || wz < 0 || wx >= width || wz >= height {
            return None;
        }
        let wz = wz.clamp(band_z0, band_z1);
        let i = (wz - band_z0) as usize * band.width as usize + wx as usize;
        Some((band.h[i] as i32 - hoff, band.w[i] as i32 - hoff))
    };
    let x0 = cx * 16;
    let z0 = cz * 16;
    for p in &deco.placements {
        let Some(model) = deco.structure(&p.key) else {
            continue;
        };
        let hw = model.bp.size[0] / 2 + 1;
        let hl = model.bp.size[2] / 2 + 1;
        if p.x + hw < x0 || p.x - hw > x0 + 15 || p.z + hl < z0 || p.z - hl > z0 + 15 {
            continue;
        }
        let Some((h, w)) = read(p.x, p.z) else {
            continue;
        };
        model.stamp(cols, x0, z0, p.x, h.max(w) + 1 + p.offset, p.z);
    }
}
