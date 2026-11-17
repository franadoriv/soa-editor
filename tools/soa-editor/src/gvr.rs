//! GVR textures (GCIX/GVRT) decoded to RGBA, ported from `tools/assets/pixels.py` and `formats.py`.
//!
//! GVRT: little-endian chunk length at +4, flags +10 (8 = embedded palette, palette format in the high
//! nibble), GX texture format +11, big-endian width/height at +12/+14, then the palette (if any) and the
//! tiled pixels (docs/formats.md, "GVR textures").

pub struct Texture {
    pub width: usize,
    pub height: usize,
    /// RGBA8, row major.
    pub rgba: Vec<u8>,
}

fn rgb565(v: u16) -> [u8; 4] {
    let (r, g, b) = ((v >> 11) as u8, ((v >> 5) & 63) as u8, (v & 31) as u8);
    [r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2, 255]
}

fn rgb5a3(v: u16) -> [u8; 4] {
    if v & 0x8000 != 0 {
        let (r, g, b) = (((v >> 10) & 31) as u8, ((v >> 5) & 31) as u8, (v & 31) as u8);
        [r << 3 | r >> 2, g << 3 | g >> 2, b << 3 | b >> 2, 255]
    } else {
        let a = (v >> 12) as u8;
        [((v >> 8) & 15) as u8 * 17, ((v >> 4) & 15) as u8 * 17, (v & 15) as u8 * 17, a << 5 | a << 2 | a >> 1]
    }
}

fn ia8(v: u16) -> [u8; 4] {
    let i = (v & 255) as u8;
    [i, i, i, (v >> 8) as u8]
}

/// (block width, block height, block bytes) per GX format.
fn block(fmt: u8) -> Option<(usize, usize, usize)> {
    Some(match fmt {
        0 => (8, 8, 32),
        1 => (8, 4, 32),
        2 => (8, 4, 32),
        3 => (4, 4, 32),
        4 => (4, 4, 32),
        5 => (4, 4, 32),
        6 => (4, 4, 64),
        8 => (8, 8, 32),
        9 => (8, 4, 32),
        10 => (4, 4, 32),
        14 => (8, 8, 32),
        _ => return None,
    })
}

pub fn image_size(width: usize, height: usize, fmt: u8) -> Option<usize> {
    let (bw, bh, bs) = block(fmt)?;
    Some(width.div_ceil(bw) * height.div_ceil(bh) * bs)
}

fn be16(d: &[u8], o: usize) -> u16 {
    u16::from_be_bytes([d[o], d[o + 1]])
}

/// Decode the tiled pixels of one level.
pub fn decode(data: &[u8], width: usize, height: usize, fmt: u8, palette: Option<&[[u8; 4]]>) -> Result<Vec<u8>, String> {
    let (bw, bh, bs) = block(fmt).ok_or_else(|| format!("unsupported texture format {fmt}"))?;
    let need = image_size(width, height, fmt).unwrap();
    if data.len() < need || width * height > 1 << 24 {
        return Err("truncated or excessive texture".into());
    }
    let mut out = vec![0u8; width * height * 4];
    let mut put = |x: usize, y: usize, c: [u8; 4]| {
        if x < width && y < height {
            let o = (y * width + x) * 4;
            out[o..o + 4].copy_from_slice(&c);
        }
    };
    let pal = |i: usize| -> Result<[u8; 4], String> {
        palette.and_then(|p| p.get(i).copied()).ok_or_else(|| "missing or short texture palette".to_string())
    };
    let mut off = 0;
    for by in (0..height).step_by(bh) {
        for bx in (0..width).step_by(bw) {
            let b = &data[off..off + bs];
            off += bs;
            if fmt == 14 {
                for (sy, sx, sub) in [(0, 0, 0), (0, 4, 8), (4, 0, 16), (4, 4, 24)] {
                    let (a, c) = (be16(b, sub), be16(b, sub + 2));
                    let (ca, cb) = (rgb565(a), rgb565(c));
                    let colors = if a > c {
                        let mix = |w0: u16, w1: u16| {
                            let f = |i: usize| ((w0 * ca[i] as u16 + w1 * cb[i] as u16) >> 3) as u8;
                            [f(0), f(1), f(2), 255]
                        };
                        [ca, cb, mix(5, 3), mix(3, 5)]
                    } else {
                        let m = |i: usize| ((ca[i] as u16 + cb[i] as u16) / 2) as u8;
                        [ca, cb, [m(0), m(1), m(2), 255], [m(0), m(1), m(2), 0]]
                    };
                    for y in 0..4 {
                        let bits = b[sub + 4 + y];
                        for x in 0..4 {
                            put(bx + sx + x, by + sy + y, colors[((bits >> (6 - 2 * x)) & 3) as usize]);
                        }
                    }
                }
                continue;
            }
            for y in 0..bh {
                for x in 0..bw {
                    let i = y * bw + x;
                    let c = match fmt {
                        0 => {
                            let v = (b[i / 2] >> if i % 2 == 0 { 4 } else { 0 }) & 15;
                            [v * 17; 4]
                        }
                        8 => pal(((b[i / 2] >> if i % 2 == 0 { 4 } else { 0 }) & 15) as usize)?,
                        1 => [b[i]; 4],
                        2 => {
                            let v = b[i];
                            [(v & 15) * 17, (v & 15) * 17, (v & 15) * 17, (v >> 4) * 17]
                        }
                        9 => pal(b[i] as usize)?,
                        6 => [b[2 * i + 1], b[32 + 2 * i], b[33 + 2 * i], b[2 * i]],
                        3 => ia8(be16(b, 2 * i)),
                        4 => rgb565(be16(b, 2 * i)),
                        5 => rgb5a3(be16(b, 2 * i)),
                        10 => pal((be16(b, 2 * i) & 0x3FFF) as usize)?,
                        _ => unreachable!(),
                    };
                    put(bx + x, by + y, c);
                }
            }
        }
    }
    Ok(out)
}

/// Decode the first level of a GVRT texture that starts at `data[off..]` (after any GCIX prefix).
pub fn gvrt(data: &[u8], off: usize) -> Result<Texture, String> {
    let d = data.get(off..).ok_or("texture outside file")?;
    if d.len() < 16 || &d[0..4] != b"GVRT" {
        return Err("expected GVRT".into());
    }
    let flags = d[10];
    let fmt = d[11];
    let width = be16(d, 12) as usize;
    let height = be16(d, 14) as usize;
    let mut pos = 16;
    let mut palette = None;
    if flags & 8 != 0 {
        let count = match fmt {
            8 => 16,
            9 => 256,
            _ => return Err("embedded palette on a non-indexed texture".into()),
        };
        let pf = flags >> 4;
        let raw = d.get(pos..pos + count * 2).ok_or("truncated palette")?;
        let colors: Vec<[u8; 4]> = (0..count)
            .map(|i| {
                let v = be16(raw, 2 * i);
                match pf {
                    0 => ia8(v),
                    1 => rgb565(v),
                    _ => rgb5a3(v),
                }
            })
            .collect();
        palette = Some(colors);
        pos += count * 2;
    }
    let size = image_size(width, height, fmt).ok_or_else(|| format!("unsupported texture format {fmt}"))?;
    let pixels = d.get(pos..pos + size).ok_or("truncated texture pixels")?;
    let rgba = decode(pixels, width, height, fmt, palette.as_deref())?;
    Ok(Texture { width, height, rgba })
}

/// Find GVRT within a GCIX-prefixed texture record.
pub fn texture_record(data: &[u8], off: usize, size: usize) -> Result<Texture, String> {
    let rec = data.get(off..off + size).ok_or("texture record outside file")?;
    let start = (0..rec.len().saturating_sub(3)).find(|&i| &rec[i..i + 4] == b"GVRT").ok_or("no GVRT in texture")?;
    gvrt(data, off + start)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rgb5a3_both_forms() {
        assert_eq!(rgb5a3(0xFFFF), [255, 255, 255, 255]);
        assert_eq!(rgb5a3(0x0F00), [255, 0, 0, 0]);
    }

    #[test]
    fn cmpr_four_colour_block() {
        // one 8x8 CMPR block: four identical 4x4 sub-blocks, colour 0 = red, colour 1 = blue, all indices 0
        let mut block = Vec::new();
        for _ in 0..4 {
            block.extend([0xF8, 0x00, 0x00, 0x1F, 0, 0, 0, 0]);
        }
        let px = decode(&block, 8, 8, 14, None).unwrap();
        assert_eq!(&px[0..4], &[255, 0, 0, 255]);
    }
}
