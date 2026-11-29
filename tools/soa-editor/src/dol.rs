//! The game's executable (`sys/main.dol`), read at run time for data the scripts refer to by number: the
//! treasure table and the item names. Nothing of it is stored; the addresses are those of GEAE8P.

use std::path::Path;

pub struct Dol {
    data: Vec<u8>,
    /// (file offset, address, size) of each section.
    sections: Vec<(u32, u32, u32)>,
}

/// The US executable's size: the addresses below are only right for it.
const GEAE8P_SIZE: usize = 3_166_656;

impl Dol {
    pub fn open(path: &Path) -> Result<Dol, String> {
        let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        if data.len() != GEAE8P_SIZE {
            return Err(format!("{}: not the GEAE8P executable", path.display()));
        }
        let word = |at: usize| u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
        let sections = (0..18).map(|i| (word(i * 4), word(72 + i * 4), word(144 + i * 4))).filter(|s| s.2 > 0).collect();
        Ok(Dol { data, sections })
    }

    /// `len` bytes at a memory address, when one section holds them all.
    pub fn bytes(&self, address: u32, len: usize) -> Option<&[u8]> {
        let (offset, base, _) = self.sections.iter().find(|(_, a, s)| address >= *a && address as u64 + len as u64 <= *a as u64 + *s as u64)?;
        let at = (*offset + (address - base)) as usize;
        self.data.get(at..at + len)
    }

    pub fn be32(&self, address: u32) -> Option<u32> {
        self.bytes(address, 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]))
    }

    /// A NUL-terminated Shift-JIS string of at most `max` bytes.
    pub fn text(&self, address: u32, max: usize) -> Option<String> {
        let b = self.bytes(address, max)?;
        let end = b.iter().position(|&c| c == 0).unwrap_or(max);
        let (s, _, _) = encoding_rs::SHIFT_JIS.decode(&b[..end]);
        Some(s.into_owned())
    }
}
