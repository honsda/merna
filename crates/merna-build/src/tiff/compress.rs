use super::*;

pub fn decompress(code: u16, input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    match code {
        1 => Ok(input.to_vec()),
        5 => lzw_decode(input, expected),
        8 | 32946 => {
            use flate2::read::{DeflateDecoder, ZlibDecoder};
            let mut out = Vec::with_capacity(expected);
            if ZlibDecoder::new(input).read_to_end(&mut out).is_ok() && !out.is_empty() {
                return Ok(out);
            }
            out.clear();
            DeflateDecoder::new(input)
                .read_to_end(&mut out)
                .map_err(|e| format!("tiff: deflate error: {e}"))?;
            Ok(out)
        }
        32773 => packbits_decode(input),
        other => Err(format!(
            "tiff: compression {other} unsupported (supported: none, LZW, deflate, PackBits)"
        )),
    }
}

pub fn lzw_decode(input: &[u8], expected: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(expected.max(input.len() * 2));
    let mut prefix = [0u16; 4096];
    let mut suffix = [0u8; 4096];
    let mut first = [0u8; 4096];
    let mut len = [0u16; 4096];
    for i in 0..256usize {
        suffix[i] = i as u8;
        first[i] = i as u8;
        len[i] = 1;
    }
    let mut next = 258u16;
    let mut width = 9u32;
    let mut bit = 0usize;
    let total_bits = input.len() * 8;
    let mut prev: Option<u16> = None;
    let mut stack = [0u8; 4096];
    loop {
        if bit + width as usize > total_bits {
            break;
        }
        let mut code = 0u16;
        for _ in 0..width {
            let byte = input[bit >> 3];
            let b = (byte >> (7 - (bit & 7))) & 1;
            code = (code << 1) | b as u16;
            bit += 1;
        }
        if code == 256 {
            next = 258;
            width = 9;
            prev = None;
            continue;
        }
        if code == 257 {
            break;
        }
        if code < next {
            let n = len[code as usize] as usize;
            let mut c = code;
            for i in (0..n).rev() {
                stack[i] = suffix[c as usize];
                c = prefix[c as usize];
            }
            out.extend_from_slice(&stack[..n]);
            if let Some(p) = prev {
                if next < 4096 {
                    prefix[next as usize] = p;
                    suffix[next as usize] = first[code as usize];
                    first[next as usize] = first[p as usize];
                    len[next as usize] = len[p as usize] + 1;
                    next += 1;
                    if next == (1 << width) - 1 && width < 12 {
                        width += 1;
                    }
                }
            }
            prev = Some(code);
        } else if code == next {
            let p = prev.ok_or("tiff: LZW code out of range (no previous string)")?;
            let n = len[p as usize] as usize;
            let mut c = p;
            for i in (0..n).rev() {
                stack[i] = suffix[c as usize];
                c = prefix[c as usize];
            }
            stack[n] = first[p as usize];
            out.extend_from_slice(&stack[..n + 1]);
            if next < 4096 {
                prefix[next as usize] = p;
                suffix[next as usize] = first[p as usize];
                first[next as usize] = first[p as usize];
                len[next as usize] = len[p as usize] + 1;
                next += 1;
                if next == (1 << width) - 1 && width < 12 {
                    width += 1;
                }
            }
            prev = Some(code);
        } else {
            return Err(format!("tiff: invalid LZW code {code} at bit {bit}"));
        }
        if out.len() > expected.saturating_mul(8) + 65536 {
            return Err("tiff: LZW output longer than expected (corrupt stream?)".into());
        }
    }
    Ok(out)
}

pub fn packbits_decode(input: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::with_capacity(input.len() * 2);
    let mut i = 0usize;
    while i < input.len() {
        let n = input[i] as i8;
        i += 1;
        if n >= 0 {
            let count = n as usize + 1;
            if i + count > input.len() {
                return Err("tiff: PackBits literal overruns input".into());
            }
            out.extend_from_slice(&input[i..i + count]);
            i += count;
        } else if n != -128 {
            let count = (1 - n as i32) as usize;
            if i >= input.len() {
                return Err("tiff: PackBits repeat overruns input".into());
            }
            let b = input[i];
            i += 1;
            out.extend(std::iter::repeat(b).take(count));
        }
    }
    Ok(out)
}

pub fn undo_prediction(bytes: &mut [u8], row_bytes: usize, level: &Level) -> Result<(), String> {
    if level.predictor == 1 {
        return Ok(());
    }
    let spp = if level.planar == 1 {
        level.bands.max(1) as usize
    } else {
        1
    };
    let bps = level.bytes_per_sample();
    if level.predictor == 2 {
        match level.bits {
            8 => {
                for row in bytes.chunks_mut(row_bytes.max(1)) {
                    for i in spp..row.len() {
                        row[i] = row[i].wrapping_add(row[i - spp]);
                    }
                }
            }
            16 => {
                for row in bytes.chunks_mut(row_bytes.max(1)) {
                    let n = row.len() / 2;
                    let mut vals = vec![0u16; n];
                    for i in 0..n {
                        vals[i] = u16::from_le_bytes([row[i * 2], row[i * 2 + 1]]);
                    }
                    for i in spp..n {
                        vals[i] = vals[i].wrapping_add(vals[i - spp]);
                    }
                    for i in 0..n {
                        row[i * 2..i * 2 + 2].copy_from_slice(&vals[i].to_le_bytes());
                    }
                }
            }
            32 => {
                for row in bytes.chunks_mut(row_bytes.max(1)) {
                    let n = row.len() / 4;
                    let mut vals = vec![0u32; n];
                    for i in 0..n {
                        vals[i] = u32::from_le_bytes(row[i * 4..i * 4 + 4].try_into().unwrap());
                    }
                    for i in spp..n {
                        vals[i] = vals[i].wrapping_add(vals[i - spp]);
                    }
                    for i in 0..n {
                        row[i * 4..i * 4 + 4].copy_from_slice(&vals[i].to_le_bytes());
                    }
                }
            }
            64 => {
                for row in bytes.chunks_mut(row_bytes.max(1)) {
                    let n = row.len() / 8;
                    let mut vals = vec![0u64; n];
                    for i in 0..n {
                        vals[i] = u64::from_le_bytes(row[i * 8..i * 8 + 8].try_into().unwrap());
                    }
                    for i in spp..n {
                        vals[i] = vals[i].wrapping_add(vals[i - spp]);
                    }
                    for i in 0..n {
                        row[i * 8..i * 8 + 8].copy_from_slice(&vals[i].to_le_bytes());
                    }
                }
            }
            b => {
                return Err(format!(
                    "tiff: predictor 2 with {b}-bit samples unsupported"
                ))
            }
        }
        return Ok(());
    }
    if level.predictor == 3 {
        if !matches!(level.bits, 32 | 64) || level.sample_format != 3 {
            return Err(format!(
                "tiff: predictor 3 requires 32/64-bit floats (got {}-bit format {})",
                level.bits, level.sample_format
            ));
        }
        let row_bytes = row_bytes.max(1);
        let samples_per_row = row_bytes / bps.max(1);
        for row in bytes.chunks_mut(row_bytes) {
            let n = row.len().min(samples_per_row * bps);
            if n < spp * bps {
                continue;
            }
            for p in 0..bps {
                let base = p * samples_per_row;
                for i in spp..samples_per_row {
                    row[base + i] = row[base + i].wrapping_add(row[base + i - spp]);
                }
            }
            let mut tmp = row[..n].to_vec();
            for s in 0..samples_per_row {
                for p in 0..bps {
                    tmp[s * bps + (bps - 1 - p)] = row[p * samples_per_row + s];
                }
            }
            row[..n].copy_from_slice(&tmp);
        }
        return Ok(());
    }
    Err(format!("tiff: predictor {} unsupported", level.predictor))
}

pub fn convert_samples(bytes: &[u8], level: &Level, out: &mut Vec<f64>) -> Result<(), String> {
    let bits = level.bits;
    let fmt = level.sample_format;
    if bits == 1 || bits == 2 || bits == 4 {
        let per_byte = 8 / bits as usize;
        let mask = (1u16 << bits) - 1;
        for &b in bytes {
            for k in 0..per_byte {
                let shift = 8 - bits as usize * (k + 1);
                out.push(((b as u16 >> shift) & mask) as f64);
            }
        }
        return Ok(());
    }
    match (bits, fmt) {
        (8, 1) => out.extend(bytes.iter().map(|&b| b as f64)),
        (8, 2) => out.extend(bytes.iter().map(|&b| b as i8 as f64)),
        (16, 1) => {
            for c in bytes.chunks_exact(2) {
                out.push(u16::from_le_bytes([c[0], c[1]]) as f64);
            }
        }
        (16, 2) => {
            for c in bytes.chunks_exact(2) {
                out.push(i16::from_le_bytes([c[0], c[1]]) as f64);
            }
        }
        (32, 1) => {
            for c in bytes.chunks_exact(4) {
                out.push(u32::from_le_bytes(c.try_into().unwrap()) as f64);
            }
        }
        (32, 2) => {
            for c in bytes.chunks_exact(4) {
                out.push(i32::from_le_bytes(c.try_into().unwrap()) as f64);
            }
        }
        (32, 3) => {
            for c in bytes.chunks_exact(4) {
                out.push(f32::from_le_bytes(c.try_into().unwrap()) as f64);
            }
        }
        (64, 1) => {
            for c in bytes.chunks_exact(8) {
                out.push(u64::from_le_bytes(c.try_into().unwrap()) as f64);
            }
        }
        (64, 2) => {
            for c in bytes.chunks_exact(8) {
                out.push(i64::from_le_bytes(c.try_into().unwrap()) as f64);
            }
        }
        (64, 3) => {
            for c in bytes.chunks_exact(8) {
                out.push(f64::from_le_bytes(c.try_into().unwrap()));
            }
        }
        _ => return Err(format!("tiff: {bits}-bit sample format {fmt} unsupported")),
    }
    Ok(())
}
