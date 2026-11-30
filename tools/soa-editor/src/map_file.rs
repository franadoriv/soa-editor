//! Changing a map file (an MLD whose records are a scene's objects): fields of a record, words of its value
//! list, and new records copied from existing ones.
//!
//! How the game reads the file decides how it can grow (src/game/model/mld_loader.c):
//! - mldRelocateContainer takes the record table from the header (+4) and the count from +0, and turns the
//!   seven offsets of each record (+8..+0x20), and the entries of its lists, into pointers in place;
//! - once the textures are loaded, the loaders cut the file in memory at the end of the embedded texture
//!   directory's records (memRealloc to header +0x10, +4, +0x2C each), so what lies after it is lost.
//!
//! So a copy goes before the texture directory: a new record table (the old records as they are, then the
//! copies) and, for each copy, its own copy of the small block its template's offsets point into (two short
//! structures, the value list, and the model, secondary, motion and texture lists).
//!
//! An object is drawn only when it is visible from where the player stands: a record's +0xC is its list of
//! visible records (fldEnvMapRecord.visibleRecords, field/fld_environment.c), each a record index, or an id
//! when negative (its low 16 bits), and fldEnvStampVisibleRecords marks those of the record the player is on
//! (in `a101b.mld`, the floor's `ground` records list the chests). A copy is added to every list that names
//! its template: such a record gets a new, longer list among the inserted data. The texture directory and
//! the textures after it move by a multiple of 32, keeping their alignment, and the header follows. What the
//! lists point to (model blocks, motions) stays shared with the template, as the game's own files share
//! them between records (the chests of `a101b.mld`).

use std::collections::HashSet;

fn be32(d: &[u8], o: usize) -> Result<u32, String> {
    d.get(o..o + 4).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).ok_or_else(|| format!("read past the map at 0x{o:x}"))
}

fn put32(d: &mut [u8], o: usize, v: u32) -> Result<(), String> {
    d.get_mut(o..o + 4).ok_or_else(|| format!("write past the map at 0x{o:x}"))?.copy_from_slice(&v.to_be_bytes());
    Ok(())
}

const RECORD: usize = 0x68;
/// The record's offsets: +8, +0xC, the value list +0x10, the model list +0x14, secondary +0x18, motions
/// +0x1C, textures +0x20.
const POINTERS: [usize; 7] = [0x08, 0x0C, 0x10, 0x14, 0x18, 0x1C, 0x20];
const LISTS: [usize; 3] = [0x14, 0x18, 0x1C];

pub struct Map {
    pub count: usize,
    pub table: usize,
    pub textures: usize,
}

pub fn header(d: &[u8]) -> Result<Map, String> {
    let (count, table, textures) = (be32(d, 0)? as usize, be32(d, 4)? as usize, be32(d, 0x10)? as usize);
    if count > 65535 || table < 0x14 || table + count * RECORD > d.len() || (textures != 0 && textures > d.len()) {
        return Err("not a map file (MLD)".into());
    }
    Ok(Map { count, table, textures })
}

/// The file offset of the record of object `id`.
pub fn record_of(d: &[u8], id: u32) -> Result<usize, String> {
    let m = header(d)?;
    (0..m.count)
        .map(|i| m.table + i * RECORD)
        .find(|&o| be32(d, o + 4) == Ok(id))
        .ok_or_else(|| format!("the map has no object {id}"))
}

/// Set three floats of object `id` at a record offset (position +0x44, rotation +0x50, scale +0x5C).
pub fn set_floats(d: &mut [u8], id: u32, field: usize, value: [f32; 3]) -> Result<(), String> {
    let r = record_of(d, id)?;
    for (k, v) in value.iter().enumerate() {
        put32(d, r + field + 4 * k, v.to_bits())?;
    }
    Ok(())
}

/// Set word `index` of object `id`'s value list (it must have that many).
pub fn set_value(d: &mut [u8], id: u32, index: usize, value: i32) -> Result<(), String> {
    let r = record_of(d, id)?;
    let list = be32(d, r + 0x10)? as usize;
    if list == 0 || index >= be32(d, list)? as usize {
        return Err(format!("object {id} has no value {index}"));
    }
    put32(d, list + 4 + 4 * index, value as u32)
}

/// The block a record's offsets point into: from the lowest offset to the end of the last structure.
fn block(d: &[u8], rec: usize) -> Result<(usize, usize), String> {
    let ptrs: Vec<usize> = POINTERS.iter().map(|&k| be32(d, rec + k).map(|v| v as usize)).collect::<Result<_, _>>()?;
    let set: Vec<usize> = ptrs.iter().copied().filter(|&p| p != 0).collect();
    let start = *set.iter().min().ok_or("the object has no data to copy")?;
    let mut end = set.iter().map(|p| p + 4).max().unwrap();
    for (k, &p) in POINTERS.iter().zip(&ptrs) {
        if p == 0 {
            continue;
        }
        end = end.max(match k {
            0x10 | 0x14 | 0x18 | 0x1C => p + 4 + 4 * be32(d, p)? as usize,
            0x20 => {
                let (entries, n) = (be32(d, p)? as usize, be32(d, p + 4)? as usize);
                (p + 8).max(if entries != 0 && entries >= start && entries < p + 0x100 { entries + 12 * n } else { 0 })
            }
            _ => p + 4,
        });
    }
    if end - start > 0x1000 {
        return Err("the object's data is not one small block: it cannot be copied".into());
    }
    Ok((start, end))
}

/// A new map with objects added: each (new id, id it is a copy of), placed where its template is.
pub fn add_copies(d: &[u8], copies: &[(u32, u32)]) -> Result<Vec<u8>, String> {
    if copies.is_empty() {
        return Ok(d.to_vec());
    }
    let m = header(d)?;
    if m.textures == 0 {
        return Err("the map has no texture directory to place new objects before".into());
    }
    let ids: HashSet<u32> = (0..m.count).map(|i| be32(d, m.table + i * RECORD + 4)).collect::<Result<_, _>>()?;
    // first the sizes: the new table, each copied block (4-aligned), the longer visibility lists, all of it
    // 32-aligned
    let mut extents = Vec::new();
    for (k, &(id, from)) in copies.iter().enumerate() {
        if ids.contains(&id) || copies[..k].iter().any(|c| c.0 == id) {
            return Err(format!("object {id} exists already"));
        }
        let rec = record_of(d, from)?;
        let (start, end) = block(d, rec)?;
        extents.push((rec, start, end));
    }
    let mut visible: Vec<(usize, Vec<i32>)> = Vec::new(); // (record index, its new list)
    for i in 0..m.count {
        let p = be32(d, m.table + i * RECORD + 0xC)? as usize;
        if p == 0 {
            continue;
        }
        let n = be32(d, p)? as usize;
        let list: Vec<i32> = (0..n.min(4096)).map(|j| be32(d, p + 4 + 4 * j).map(|v| v as i32)).collect::<Result<_, _>>()?;
        let mut grown = list.clone();
        for (k, (&(id, from), &(rec, _, _))) in copies.iter().zip(&extents).enumerate() {
            let index = ((rec - m.table) / RECORD) as i32;
            if list.contains(&index) {
                grown.push((m.count + k) as i32);
            } else if let Some(&x) = list.iter().find(|&&x| x < 0 && (x as u32 & 0xFFFF) == from) {
                grown.push(((x as u32 & 0xFFFF_0000) | (id & 0xFFFF)) as i32);
            }
        }
        if grown.len() > list.len() {
            visible.push((i, grown));
        }
    }
    let at = m.textures; // where the new table and blocks go
    let total = m.count + copies.len();
    let table_len = total * RECORD;
    let blocks_len: usize = extents.iter().map(|(_, s, e)| (e - s).div_ceil(4) * 4).sum();
    let lists_len: usize = visible.iter().map(|(_, l)| 4 + 4 * l.len()).sum();
    let delta = (table_len + blocks_len + lists_len).div_ceil(32) * 32;
    // an offset into what moves (the texture directory and after it) moves with it
    let shift = |v: u32| if v != 0 && v as usize >= at { v + delta as u32 } else { v };
    let mut inserted = vec![0u8; delta];
    // the old records, as they are but for offsets past the insertion
    inserted[..m.count * RECORD].copy_from_slice(&d[m.table..m.table + m.count * RECORD]);
    for i in 0..m.count {
        for &f in &POINTERS {
            let v = be32(&inserted, i * RECORD + f)?;
            put32(&mut inserted, i * RECORD + f, shift(v))?;
        }
    }
    // the copies and their blocks
    let mut cursor = table_len;
    for (k, (&(id, _), &(rec, start, end))) in copies.iter().zip(&extents).enumerate() {
        let new_start = at + cursor;
        let move_ptr = |p: u32| {
            if p as usize >= start && (p as usize) < end { (p as usize - start + new_start) as u32 } else { shift(p) }
        };
        let r = (m.count + k) * RECORD;
        inserted[r..r + RECORD].copy_from_slice(&d[rec..rec + RECORD]);
        put32(&mut inserted, r, (m.count + k) as u32)?;
        put32(&mut inserted, r + 4, id)?;
        for &f in &POINTERS {
            let p = be32(d, rec + f)?;
            if p != 0 {
                put32(&mut inserted, r + f, move_ptr(p))?;
            }
        }
        inserted[cursor..cursor + (end - start)].copy_from_slice(&d[start..end]);
        let mut fix = |o: usize| -> Result<(), String> {
            let v = be32(d, o)?;
            put32(&mut inserted, cursor + (o - start), move_ptr(v))
        };
        // inside the block: the lists' entries and the texture list's offsets
        for &f in &LISTS {
            let p = be32(d, rec + f)? as usize;
            if p != 0 {
                for i in 0..be32(d, p)? as usize {
                    fix(p + 4 + 4 * i)?;
                }
            }
        }
        let tl = be32(d, rec + 0x20)? as usize;
        if tl != 0 {
            let (entries, n) = (be32(d, tl)? as usize, be32(d, tl + 4)? as usize);
            fix(tl)?;
            if entries >= start && entries < end {
                for i in 0..n {
                    fix(entries + 12 * i)?;
                }
            }
        }
        cursor += (end - start).div_ceil(4) * 4;
    }
    // the longer visibility lists, and the records that use them
    for (i, list) in &visible {
        put32(&mut inserted, cursor, list.len() as u32)?;
        for (j, v) in list.iter().enumerate() {
            put32(&mut inserted, cursor + 4 + 4 * j, *v as u32)?;
        }
        put32(&mut inserted, i * RECORD + 0xC, (at + cursor) as u32)?;
        cursor += 4 + 4 * list.len();
    }
    let mut out = Vec::with_capacity(d.len() + delta);
    out.extend_from_slice(&d[..at]);
    out.extend_from_slice(&inserted);
    out.extend_from_slice(&d[at..]);
    // the old records' list entries and texture names that point past the insertion
    for i in 0..m.count {
        let rec = m.table + i * RECORD; // their lists are where they were, before the insertion
        for &f in &LISTS {
            let p = be32(d, rec + f)? as usize;
            if p != 0 {
                for j in 0..be32(d, p)? as usize {
                    let v = be32(&out, p + 4 + 4 * j)?;
                    put32(&mut out, p + 4 + 4 * j, shift(v))?;
                }
            }
        }
        let tl = be32(d, rec + 0x20)? as usize;
        if tl != 0 {
            let (entries, n) = (be32(d, tl)? as usize, be32(d, tl + 4)? as usize);
            for j in 0..n {
                let v = be32(&out, entries + 12 * j)?;
                put32(&mut out, entries + 12 * j, shift(v))?;
            }
        }
    }
    put32(&mut out, 0, total as u32)?;
    put32(&mut out, 4, at as u32)?;
    put32(&mut out, 0x10, (m.textures + delta) as u32)?;
    for o in [8usize, 0xC] {
        let v = be32(&out, o)?;
        put32(&mut out, o, shift(v))?;
    }
    Ok(out)
}

/// Bind imported textures to slots on the first (viewport) model of each edited object.
/// Model blocks and model lists may be shared. Give only the edited record a private list and
/// block, with its own NJTL names. The NJTL relocation table still addresses the same fields.
pub fn bind_textures(
    data: &[u8],
    bindings: &std::collections::BTreeMap<(u32, usize), String>,
    project: &std::path::Path,
) -> Result<Vec<u8>, String> {
    use crate::ninja::{chunk, mld};
    use std::collections::BTreeMap;
    let dir = header(data)?.textures;
    let mld = mld::parse(data)?;
    let payload = mld.textures.first().ok_or("map has no embedded texture directory")?.offset;
    let directory_end = dir + 4 + 44 * mld.textures.len();
    let payloads = data.get(payload..).ok_or("missing texture payload")?;
    let original_end = mld.textures.last().map(|t| t.offset + t.size).unwrap();
    if original_end > data.len() {
        return Err("truncated map texture data".into());
    }
    let mut out = data.get(..payload).ok_or("texture directory outside map")?.to_vec();
    let mut assets = BTreeMap::new();
    let mut objects = BTreeMap::new();
    for (&(object, slot), asset) in bindings {
        if !assets.contains_key(asset) {
            if mld.textures.iter().any(|t| t.name.eq_ignore_ascii_case(asset)) {
                return Err(format!("texture name {asset} already in map"));
            }
            assets.insert(asset.clone(), crate::assets::game_texture(project, asset)?);
        }
        objects.entry(object).or_insert_with(Vec::new).push((slot, asset));
    }
    for (object, slots) in objects {
        let rec = record_of(data, object)?;
        let list = be32(data, rec + 0x14)? as usize;
        if list == 0 || be32(data, list)? == 0 {
            return Err(format!("object {object} has no model"));
        }
        let list_size = 4 + 4 * be32(data, list)? as usize;
        let block = mld::model_block(data, be32(data, list + 4)? as usize)?;
        let off = block.offset;
        let tex = off + be32(data, off + 8)? as usize;
        let (_, res) = chunk(data, tex)?;
        let names = res.u32(0)? as usize;
        let mut njtl = res.d.to_vec();
        for (slot, id) in slots {
            if slot >= block.textures.len() {
                return Err(format!("object {object} has no material slot {slot}"));
            }
            let ptr = njtl.len() as u32;
            put32(&mut njtl, names + slot * 12, ptr)?;
            njtl.extend_from_slice(id.as_bytes());
            njtl.push(0);
        }
        njtl.resize(njtl.len().next_multiple_of(4), 0);
        let reloc = tex + 8 + res.d.len();
        let (tag, pof) = chunk(data, reloc)?;
        if tag != b"POF0" {
            return Err("missing NJTL relocation table".into());
        }
        let new_list = out.len();
        out.extend_from_slice(data.get(list..list + list_size).ok_or("invalid model list")?);
        out.resize(out.len().next_multiple_of(32), 0);
        let new_block = out.len();
        put32(&mut out, rec + 0x14, new_list as u32)?;
        put32(&mut out, new_list + 4, new_block as u32)?;
        out.extend_from_slice(&data[off..off + block.size]);
        out.resize(out.len().next_multiple_of(4), 0);
        let new_tex = (out.len() - new_block) as u32;
        put32(&mut out, new_block + 8, new_tex)?;
        out.extend_from_slice(b"NJTL");
        out.extend_from_slice(&(njtl.len() as u32).to_be_bytes());
        out.extend_from_slice(&njtl);
        out.extend_from_slice(&data[reloc..reloc + 8 + pof.d.len()]);
        out.resize(out.len().next_multiple_of(32), 0);
        let size = (out.len() - new_block) as u32;
        put32(&mut out, new_block + 4, size)?;
    }
    // Original file-relative pointers to directory entries still address the original records.
    // The loader finds the active directory at header +0x10 and walks its payloads by byte length.
    let new_dir = out.len() as u32;
    put32(&mut out, 0x10, new_dir)?;
    out.extend_from_slice(&((mld.textures.len() + assets.len()) as u32).to_be_bytes());
    out.extend_from_slice(&data[dir + 4..directory_end]);
    for (name, bytes) in &assets {
        let mut rec = [0; 44];
        rec[..name.len()].copy_from_slice(name.as_bytes());
        rec[0x24..0x28].copy_from_slice(&0x00800000u32.to_be_bytes());
        rec[0x28..].copy_from_slice(&(bytes.len() as u32).to_be_bytes());
        out.extend_from_slice(&rec);
    }
    out.resize(out.len().next_multiple_of(32), 0);
    out.extend_from_slice(&payloads[..original_end - payload]);
    for bytes in assets.values() {
        out.extend_from_slice(bytes);
    }
    out.extend_from_slice(&data[original_end..]);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the user's extracted disc only: a copy of chest 4113 in a101b.mld.
    #[test]
    fn copy_a_chest() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/disc-extract/files/field/a101b.mld");
        if !path.is_file() {
            return;
        }
        let d = crate::paths::load(&path).unwrap();
        let mut out = add_copies(&d, &[(4114, 4113)]).unwrap();
        let (m, n) = (header(&d).unwrap(), header(&out).unwrap());
        assert_eq!(n.count, m.count + 1);
        assert_eq!((n.table, (n.textures - m.textures) % 32), (m.textures, 0));
        // the textures are the same bytes, moved
        assert_eq!(&out[n.textures..], &d[m.textures..]);
        // the old records, as they were but for the visibility lists (+0xC) that grew
        for i in 0..m.count {
            let (o, r) = (&out[n.table + i * RECORD..][..RECORD], &d[m.table + i * RECORD..][..RECORD]);
            assert_eq!((&o[..0xC], &o[0x10..]), (&r[..0xC], &r[0x10..]), "record {i}");
        }
        // the copy: its own value list (same words), the same model and motion as 4113
        let (a, b) = (record_of(&out, 4113).unwrap(), record_of(&out, 4114).unwrap());
        let list = |d: &[u8], r: usize, f: usize| be32(d, r + f).unwrap() as usize;
        assert_ne!(list(&out, a, 0x10), list(&out, b, 0x10));
        assert_eq!(be32(&out, list(&out, b, 0x10) + 4 + 32).unwrap(), 34);
        for f in [0x14, 0x1C] {
            assert_ne!(list(&out, a, f), list(&out, b, f));
            assert_eq!(be32(&out, list(&out, a, f) + 4).unwrap(), be32(&out, list(&out, b, f) + 4).unwrap());
        }
        set_value(&mut out, 4114, 8, 35).unwrap();
        set_floats(&mut out, 4114, 0x44, [0.0, 16.0, -125.0]).unwrap();
        assert_eq!(be32(&out, list(&out, a, 0x10) + 4 + 32).unwrap(), 34);
        assert_eq!(be32(&out, list(&out, b, 0x10) + 4 + 32).unwrap(), 35);
        // every visibility list that named 4113 (index 22) names the copy (index 107) too
        let lists = |d: &[u8]| -> Vec<Vec<u32>> {
            let h = header(d).unwrap();
            (0..h.count)
                .filter_map(|i| {
                    let p = be32(d, h.table + i * RECORD + 0xC).unwrap() as usize;
                    (p != 0).then(|| (0..be32(d, p).unwrap() as usize).map(|j| be32(d, p + 4 + 4 * j).unwrap()).collect())
                })
                .collect()
        };
        let (before, after) = (lists(&d), lists(&out));
        let named = before.iter().filter(|l| l.contains(&22)).count();
        assert!(named >= 8);
        assert_eq!(after.iter().filter(|l| l.contains(&22) && l.contains(&(m.count as u32))).count(), named);
        // the editor's reader still reads it
        let parsed = crate::ninja::mld::parse(&out).unwrap();
        assert_eq!(parsed.records.len(), m.count + 1);
        assert!(add_copies(&out, &[(4113, 4110)]).is_err());
    }
}
