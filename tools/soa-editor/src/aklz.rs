//! AKLZ decompression, ported from `tools/recon/aklz.py` (format in docs/recon.md, section 6).
//!
//! Header: "AKLZ", 8 constant bytes, big-endian decoded size at 0x0C. Then an LZSS stream: a flag byte read
//! LSB first before every 8 items; 1 = literal byte, 0 = 2-byte reference into a 4096-byte window
//! (offset = b0 | (b1 & 0xF0) << 4, length = (b1 & 0x0F) + 3) that starts zero-filled with the write
//! position at 0xFEE.

pub const MAGIC: &[u8; 4] = b"AKLZ";
const MAX_SIZE: usize = 256 * 1024 * 1024;

pub fn is_aklz(data: &[u8]) -> bool {
    data.starts_with(MAGIC)
}

pub fn decompress(src: &[u8]) -> Result<Vec<u8>, String> {
    if !is_aklz(src) {
        return Err("not an AKLZ file".into());
    }
    if src.len() < 16 {
        return Err("truncated AKLZ header".into());
    }
    let size = u32::from_be_bytes([src[12], src[13], src[14], src[15]]) as usize;
    if size > MAX_SIZE {
        return Err("AKLZ output exceeds size limit".into());
    }
    let mut window = [0u8; 4096];
    let mut wp = 0xFEEusize;
    let mut out = Vec::with_capacity(size + 18);
    let mut i = 16;
    let mut flags = 0u8;
    let mut bits = 0;
    while out.len() < size {
        if bits == 0 {
            flags = *src.get(i).ok_or("truncated AKLZ flags")?;
            i += 1;
            bits = 8;
        }
        if flags & 1 != 0 {
            let c = *src.get(i).ok_or("truncated AKLZ literal")?;
            i += 1;
            out.push(c);
            window[wp] = c;
            wp = (wp + 1) & 0xFFF;
        } else {
            if i + 2 > src.len() {
                return Err("truncated AKLZ reference".into());
            }
            let (b0, b1) = (src[i] as usize, src[i + 1] as usize);
            i += 2;
            let off = b0 | ((b1 & 0xF0) << 4);
            for k in 0..(b1 & 0x0F) + 3 {
                let c = window[(off + k) & 0xFFF];
                out.push(c);
                window[wp] = c;
                wp = (wp + 1) & 0xFFF;
            }
        }
        flags >>= 1;
        bits -= 1;
    }
    out.truncate(size);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn header(size: u32) -> Vec<u8> {
        let mut v = b"AKLZ".to_vec();
        v.extend([0u8; 8]);
        v.extend(size.to_be_bytes());
        v
    }

    #[test]
    fn literals() {
        let mut src = header(3);
        src.extend([0x07, b'a', b'b', b'c']);
        assert_eq!(decompress(&src).unwrap(), b"abc");
    }

    #[test]
    fn window_copy_overlaps_output() {
        // literal 'x' at 0xFEE, then a reference to 0xFEE of length 4: "xxxxx"
        let mut src = header(5);
        src.extend([0x01, b'x', 0xEE, 0xF1]);
        assert_eq!(decompress(&src).unwrap(), b"xxxxx");
    }

    #[test]
    fn truncation() {
        let mut src = header(4);
        src.extend([0x0F, b'a']);
        assert!(decompress(&src).is_err());
    }
}
