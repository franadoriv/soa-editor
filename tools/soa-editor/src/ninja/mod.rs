//! Sega Ninja resources as Skies of Arcadia Legends stores them: MLD containers, NJCM chunk models,
//! NJTL texture lists and NMDM motions. Every rule here follows the library code in `extern/ninja`;
//! docs/models.md lists the functions and the evidence.

pub mod mld;
pub mod motion;
pub mod njcm;
pub mod pose;

/// A Ninja resource payload (the bytes after the 8-byte tag and length). Pointers inside it are offsets
/// from its start; 0 is null.
#[derive(Clone, Copy)]
pub struct Res<'a> {
    pub d: &'a [u8],
}

impl<'a> Res<'a> {
    pub fn u32(&self, o: usize) -> Result<u32, String> {
        self.d.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| format!("read past resource end at 0x{o:x}"))
    }
    pub fn i32(&self, o: usize) -> Result<i32, String> {
        self.u32(o).map(|v| v as i32)
    }
    pub fn f32(&self, o: usize) -> Result<f32, String> {
        self.u32(o).map(f32::from_bits)
    }
    pub fn u16(&self, o: usize) -> Result<u16, String> {
        self.d.get(o..o + 2).map(|b| u16::from_be_bytes([b[0], b[1]])).ok_or_else(|| format!("read past resource end at 0x{o:x}"))
    }
    pub fn i16(&self, o: usize) -> Result<i16, String> {
        self.u16(o).map(|v| v as i16)
    }
    /// A pointer field: None for 0, else the target offset (checked to lie inside the payload).
    pub fn ptr(&self, o: usize) -> Result<Option<usize>, String> {
        let v = self.u32(o)? as usize;
        if v == 0 {
            Ok(None)
        } else if v < self.d.len() {
            Ok(Some(v))
        } else {
            Err(format!("pointer 0x{v:x} at 0x{o:x} outside resource"))
        }
    }
    pub fn vec3(&self, o: usize) -> Result<[f32; 3], String> {
        Ok([self.f32(o)?, self.f32(o + 4)?, self.f32(o + 8)?])
    }
}

/// A framed Ninja chunk at `off`: tag, big-endian payload length, payload.
pub fn chunk(data: &[u8], off: usize) -> Result<(&[u8; 4], Res<'_>), String> {
    let head = data.get(off..off + 8).ok_or_else(|| format!("chunk header outside file at 0x{off:x}"))?;
    let tag: &[u8; 4] = head[0..4].try_into().unwrap();
    let len = u32::from_be_bytes([head[4], head[5], head[6], head[7]]) as usize;
    let d = data.get(off + 8..off + 8 + len).ok_or_else(|| format!("chunk {} at 0x{off:x} runs past the file", String::from_utf8_lossy(tag)))?;
    Ok((tag, Res { d }))
}
