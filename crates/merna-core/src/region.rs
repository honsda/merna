//! Anvil region files (`.mca`): writing and reading.

use std::fs;
use std::io::Write;
use std::path::Path;

pub const SECTOR: usize = 4096;

/// Build the bytes of a region file from compressed chunk payloads `(local_index, zlib_bytes)`.
/// `local_index = (chunk_x & 31) + (chunk_z & 31) * 32` (0..1023).
pub fn build_region_bytes(chunks: &[(u16, Vec<u8>)], now_secs: u32) -> Result<Vec<u8>, String> {
    let mut sorted: Vec<&(u16, Vec<u8>)> = chunks.iter().collect();
    sorted.sort_by_key(|(idx, _)| *idx);

    let mut buf: Vec<u8> = vec![0u8; 2 * SECTOR];
    let mut sector: u32 = 2;
    for entry in sorted {
        let idx = entry.0 as usize;
        let payload = &entry.1;
        if idx >= 1024 {
            return Err(format!("chunk index {idx} out of range"));
        }
        let len = payload.len() + 1; // + compression type byte
        let sectors = (len + SECTOR - 1) / SECTOR;
        if sectors > 255 {
            return Err(format!(
                "chunk {} too large for one region entry ({} bytes)",
                idx, len
            ));
        }
        if sector + sectors as u32 > 0x00FF_FFFF {
            return Err("region file exceeds the 24-bit sector limit".into());
        }
        let loc = (sector << 8) | sectors as u32;
        buf[idx * 4..idx * 4 + 4].copy_from_slice(&loc.to_be_bytes());
        buf[SECTOR + idx * 4..SECTOR + idx * 4 + 4].copy_from_slice(&now_secs.to_be_bytes());
        buf.extend_from_slice(&(len as u32).to_be_bytes());
        buf.push(2u8); // compression: zlib
        buf.extend_from_slice(payload);
        let target = (buf.len() + SECTOR - 1) / SECTOR * SECTOR;
        buf.resize(target, 0);
        sector += sectors as u32;
    }
    Ok(buf)
}

/// Write a region file atomically (temp file + rename).
pub fn write_region(path: &Path, chunks: &[(u16, Vec<u8>)], now_secs: u32) -> Result<u64, String> {
    let bytes = build_region_bytes(chunks, now_secs)?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let tmp = path.with_extension("mca.tmp");
    {
        let mut f =
            fs::File::create(&tmp).map_err(|e| format!("cannot create {}: {e}", tmp.display()))?;
        f.write_all(&bytes)
            .map_err(|e| format!("cannot write {}: {e}", tmp.display()))?;
        f.flush()
            .map_err(|e| format!("cannot flush {}: {e}", tmp.display()))?;
    }
    fs::rename(&tmp, path)
        .map_err(|e| format!("cannot rename {} -> {}: {e}", tmp.display(), path.display()))?;
    Ok(bytes.len() as u64)
}

/// One raw chunk entry from a region file.
pub struct RawChunk {
    pub local_index: u16,
    pub compression: u8,
    pub payload: Vec<u8>,
}

/// Read all chunk entries (compressed payloads) from a region file.
pub fn read_region_raw(path: &Path) -> Result<Vec<RawChunk>, String> {
    let data = fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if data.len() < 2 * SECTOR {
        return Err(format!("{}: not a region file (too short)", path.display()));
    }
    let mut out = Vec::new();
    for i in 0..1024usize {
        let loc = u32::from_be_bytes(data[i * 4..i * 4 + 4].try_into().unwrap());
        let off = ((loc >> 8) as usize) * SECTOR;
        let cnt = (loc & 0xFF) as usize;
        if off == 0 || cnt == 0 {
            continue;
        }
        if off + 5 > data.len() {
            return Err(format!("{}: chunk {i} offset out of range", path.display()));
        }
        let len = u32::from_be_bytes(data[off..off + 4].try_into().unwrap()) as usize;
        let compression = data[off + 4];
        let end = (off + 4 + len).min(data.len());
        out.push(RawChunk {
            local_index: i as u16,
            compression,
            payload: data[off + 5..end].to_vec(),
        });
    }
    Ok(out)
}
