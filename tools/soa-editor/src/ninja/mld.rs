//! MLD containers (docs/formats.md, "MLD and NMLD"; loader `0x801DAEB8`).
//!
//! Header: record count +0, record directory +4 (0x14, or 0x18 after an `NMLD` marker, on the disc), auxiliary
//! area +8, resource area +0x0C, embedded texture directory +0x10. Records are 0x68 bytes: seven
//! optional offsets at +8..+0x20 (+0x14 model list, +0x1C motion list), a 32-byte name at +0x24.
//! A model block: NJCM offset +0, block size +4, NJTL offset +8 (both relative to the block).
//! The texture directory: count, then 0x2C-byte records (name in the first bytes, byte length at
//! +0x28); the GCIX/GVRT payloads follow the records after zero padding.

use super::chunk;

pub struct Record {
    pub index: usize,
    /// File offset of the 0x68-byte record.
    pub offset: usize,
    pub name: String,
    /// File offsets of model blocks (None for null entries).
    pub models: Vec<Option<usize>>,
    /// File offsets of motion chunks (NMDM, NSSM, NCAM; None for null entries).
    pub motions: Vec<Option<usize>>,
}

pub struct ModelBlock {
    pub offset: usize,
    /// Byte length of the block (its offsets are block-relative, so equal bytes mean an equal model).
    pub size: usize,
    /// File offset of the NJCM chunk.
    pub njcm: usize,
    /// Texture names from the block's NJTL, in texture-id order.
    pub textures: Vec<String>,
}

pub struct TextureEntry {
    pub name: String,
    pub offset: usize,
    pub size: usize,
}

pub struct Mld {
    pub records: Vec<Record>,
    pub textures: Vec<TextureEntry>,
}

fn be32(d: &[u8], o: usize) -> Result<u32, String> {
    d.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| format!("read past the file at 0x{o:x}"))
}

fn cstr(b: &[u8]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    b[..n].iter().map(|&c| c as char).collect()
}

fn list(d: &[u8], off: usize) -> Result<Vec<Option<usize>>, String> {
    if off == 0 {
        return Ok(vec![]);
    }
    let n = be32(d, off)? as usize;
    if n > 100_000 {
        return Err("implausible list length".into());
    }
    (0..n)
        .map(|i| {
            let v = be32(d, off + 4 + 4 * i)? as usize;
            if v != 0 && v >= d.len() {
                return Err(format!("list entry 0x{v:x} outside file"));
            }
            Ok(if v == 0 { None } else { Some(v) })
        })
        .collect()
}

pub fn parse(d: &[u8]) -> Result<Mld, String> {
    let count = be32(d, 0)? as usize;
    let table = be32(d, 4)? as usize;
    // 0x14 or 0x18 on the disc; a map the editor added objects to has its table further on (map_file.rs)
    if table < 0x14 || count > 65535 || table + count * 0x68 > d.len() {
        return Err("not a supported MLD directory".into());
    }
    let mut records = Vec::new();
    for i in 0..count {
        let off = table + i * 0x68;
        d.get(off..off + 0x68).ok_or("record outside file")?;
        let name = cstr(&d[off + 0x24..off + 0x44]);
        let models = list(d, be32(d, off + 0x14)? as usize)?;
        let motions = list(d, be32(d, off + 0x1C)? as usize)?;
        records.push(Record { index: i, offset: off, name, models, motions });
    }
    let texoff = be32(d, 0x10)? as usize;
    let mut textures = Vec::new();
    if texoff != 0 && texoff < d.len() {
        let n = be32(d, texoff)? as usize;
        if n > 10_000 {
            return Err("implausible texture count".into());
        }
        let mut payload = texoff + 4 + n * 0x2C;
        while payload < d.len() && d[payload] == 0 {
            payload += 1;
        }
        for i in 0..n {
            let rec = texoff + 4 + i * 0x2C;
            let rec_bytes = d.get(rec..rec + 0x2C).ok_or("texture record outside file")?;
            let size = be32(d, rec + 0x28)? as usize;
            textures.push(TextureEntry { name: cstr(&rec_bytes[..0x1C]), offset: payload, size });
            payload += size;
        }
    }
    Ok(Mld { records, textures })
}

pub fn model_block(d: &[u8], off: usize) -> Result<ModelBlock, String> {
    let model = be32(d, off)? as usize;
    let size = be32(d, off + 4)? as usize;
    let tex = be32(d, off + 8)? as usize;
    if size < 24 || !(16..=size - 8).contains(&model) || (tex != 0 && !(16..=size - 8).contains(&tex)) {
        return Err("invalid model block".into());
    }
    if off.checked_add(size).is_none_or(|end| end > d.len()) {
        return Err("model block extends past the file".into());
    }
    let njcm = off + model;
    let (tag, _) = chunk(d, njcm)?;
    if tag != b"NJCM" {
        return Err(format!("model block holds {} instead of NJCM", String::from_utf8_lossy(tag)));
    }
    let mut textures = Vec::new();
    if tex != 0 {
        let (tag, res) = chunk(d, off + tex)?;
        if tag != b"NJTL" {
            return Err("texture list is not NJTL".into());
        }
        let entries = res.u32(0)? as usize;
        let n = res.u32(4)? as usize;
        for i in 0..n {
            let name_off = res.u32(entries + 12 * i)? as usize;
            let bytes = res.d.get(name_off..).ok_or("NJTL name outside resource")?;
            textures.push(cstr(&bytes[..bytes.len().min(64)]));
        }
    }
    Ok(ModelBlock { offset: off, size, njcm, textures })
}
