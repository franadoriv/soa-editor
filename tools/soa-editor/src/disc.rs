//! A GameCube disc image with some of its files replaced or added, for an emulator or a console.
//!
//! The output is a copy of the image. New contents (a changed file or a new one) are written into the free
//! space after the disc's last file, and the file table points at them; the original files stay where they
//! were. A new file can also be an alias: another entry for the data of a file the disc has. The file table
//! is rebuilt in the order it had, with new entries at the end of their folder, and stays where it was; it
//! may grow into the gap before the first file. An image with nothing changed is the input, byte for byte.

use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;

/// The disc header's magic word (`boot.bin`, offset 0x1C).
const MAGIC: u32 = 0xC233_9F3D;
/// New files start on this boundary: a transfer block of the drive. Most of the disc's own files start on
/// only a 4-byte boundary.
const ALIGN: u64 = 32;

pub struct DiscFile {
    /// Path with `/`, spelled as on the disc (`field/me201a.sct`).
    pub path: String,
    pub offset: u32,
    pub size: u32,
}

/// The file table: where it is in the image, its bytes and its files.
pub struct Table {
    pub game_id: String,
    pub offset: u64,
    pub bytes: Vec<u8>,
    pub files: Vec<DiscFile>,
}

fn be32(b: &[u8], at: usize) -> u32 {
    u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

/// Read the header and the file table of an uncompressed image (ISO or GCM).
pub fn read_table(image: &mut File) -> Result<Table, String> {
    let mut head = [0u8; 0x440];
    image.seek(SeekFrom::Start(0)).and_then(|_| image.read_exact(&mut head)).map_err(|e| e.to_string())?;
    if be32(&head, 0x1C) != MAGIC {
        return Err("not an uncompressed GameCube disc image (convert an RVZ to ISO with DolphinTool first)".into());
    }
    let game_id = String::from_utf8_lossy(&head[..6]).into_owned();
    let (offset, size) = (be32(&head, 0x424) as u64, be32(&head, 0x428) as usize);
    let mut bytes = vec![0u8; size];
    image.seek(SeekFrom::Start(offset)).and_then(|_| image.read_exact(&mut bytes)).map_err(|e| e.to_string())?;
    let files = parse(&bytes)?;
    Ok(Table { game_id, offset, bytes, files })
}

/// The files of a file table, with their full paths.
pub fn parse(fst: &[u8]) -> Result<Vec<DiscFile>, String> {
    let mut files = Vec::new();
    walk(&tree(fst)?, "", &mut files);
    Ok(files)
}

fn walk(dir: &Node, prefix: &str, out: &mut Vec<DiscFile>) {
    for child in &dir.children {
        let path = if prefix.is_empty() { child.name() } else { format!("{prefix}/{}", child.name()) };
        if child.dir {
            walk(child, &path, out);
        } else {
            out.push(DiscFile { path, offset: child.offset, size: child.size });
        }
    }
}

/// An entry of the file table: a folder with its entries, or a file.
struct Node {
    name: Vec<u8>,
    dir: bool,
    offset: u32,
    size: u32,
    children: Vec<Node>,
}

impl Node {
    fn name(&self) -> String {
        String::from_utf8_lossy(&self.name).into_owned()
    }

    fn find(&mut self, path: &str) -> Option<&mut Node> {
        let mut node = self;
        for part in path.split('/') {
            node = node.children.iter_mut().find(|c| c.name().eq_ignore_ascii_case(part))?;
        }
        Some(node)
    }
}

/// The table as a tree, from its root.
fn tree(fst: &[u8]) -> Result<Node, String> {
    if fst.len() < 12 {
        return Err("file table too short".into());
    }
    let count = be32(fst, 8) as usize;
    if count == 0 || count * 12 > fst.len() {
        return Err("bad file table".into());
    }
    let strings = &fst[count * 12..];
    let name = |at: usize| -> Result<Vec<u8>, String> {
        let rest = strings.get(at..).ok_or("bad name offset")?;
        let end = rest.iter().position(|&c| c == 0).ok_or("unterminated name")?;
        Ok(rest[..end].to_vec())
    };
    // entries of the folder [first, end), and where it ends
    fn read(fst: &[u8], first: usize, end: usize, name: &dyn Fn(usize) -> Result<Vec<u8>, String>) -> Result<Vec<Node>, String> {
        let mut out = Vec::new();
        let mut index = first;
        while index < end {
            let at = index * 12;
            let (word, w1, w2) = (be32(fst, at), be32(fst, at + 4), be32(fst, at + 8));
            let n = name((word & 0x00FF_FFFF) as usize)?;
            if word >> 24 != 0 {
                let next = w2 as usize;
                if next <= index || next > end {
                    return Err(format!("bad folder entry {index}"));
                }
                let children = read(fst, index + 1, next, name)?;
                out.push(Node { name: n, dir: true, offset: 0, size: 0, children });
                index = next;
            } else {
                out.push(Node { name: n, dir: false, offset: w1, size: w2, children: Vec::new() });
                index += 1;
            }
        }
        Ok(out)
    }
    let children = read(fst, 1, count, &name)?;
    Ok(Node { name: Vec::new(), dir: true, offset: 0, size: 0, children })
}

/// The table's bytes: entries in the tree's order, names in the same order.
fn table_bytes(root: &Node) -> Vec<u8> {
    fn add(dir: &Node, parent: u32, entries: &mut Vec<[u32; 3]>, strings: &mut Vec<u8>) {
        for child in &dir.children {
            let index = entries.len();
            let name = strings.len() as u32;
            strings.extend_from_slice(&child.name);
            strings.push(0);
            if child.dir {
                entries.push([0x0100_0000 | name, parent, 0]);
                add(child, index as u32, entries, strings);
                entries[index][2] = entries.len() as u32;
            } else {
                entries.push([name, child.offset, child.size]);
            }
        }
    }
    let mut entries = vec![[0x0100_0000, 0, 0]];
    let mut strings = Vec::new();
    add(root, 0, &mut entries, &mut strings);
    entries[0][2] = entries.len() as u32;
    let mut out: Vec<u8> = entries.iter().flat_map(|e| e.iter().flat_map(|w| w.to_be_bytes())).collect();
    out.extend_from_slice(&strings);
    out
}

/// What to change on a disc; paths are the disc's, any case.
#[derive(Default)]
pub struct Changes {
    /// Files of the disc, with new contents.
    pub replace: Vec<(String, Vec<u8>)>,
    /// Files the disc does not have, in a folder it has, with their contents.
    pub add: Vec<(String, Vec<u8>)>,
    /// Files the disc does not have that are another file of it: (new path, existing path).
    pub alias: Vec<(String, String)>,
}

/// What [`patch`] did with one file.
pub struct Placed {
    pub path: String,
    /// Where the file was, for a replaced one.
    pub old: Option<(u32, u32)>,
    pub new: (u32, u32),
    /// The file it is, for an alias.
    pub alias_of: Option<String>,
}

pub struct Report {
    pub game_id: String,
    pub placed: Vec<Placed>,
    /// Bytes still free after the last new file.
    pub free: u64,
    /// The file table's size before and after.
    pub table: (usize, usize),
}

fn align(v: u64) -> u64 {
    (v + ALIGN - 1) & !(ALIGN - 1)
}

/// Copy `base` to `out` with `changes` made.
pub fn patch(base: &Path, out: &Path, changes: &Changes) -> Result<Report, String> {
    let mut input = File::open(base).map_err(|e| format!("{}: {e}", base.display()))?;
    let table = read_table(&mut input)?;
    let mut head = [0u8; 0x440];
    input.seek(SeekFrom::Start(0)).and_then(|_| input.read_exact(&mut head)).map_err(|e| e.to_string())?;
    let length = input.metadata().map_err(|e| e.to_string())?.len();
    drop(input);
    let end = table.files.iter().map(|f| f.offset as u64 + f.size as u64).max().unwrap_or(0);
    // the table may grow up to the first file after it
    let room = table.files.iter().map(|f| f.offset as u64).filter(|&o| o >= table.offset).min().unwrap_or(length) - table.offset;
    let mut cursor = align(end.max(table.offset + table.bytes.len() as u64));
    let mut root = tree(&table.bytes)?;
    let mut placed = Vec::new();
    let mut writes: Vec<(u64, &[u8])> = Vec::new();
    let mut place = |path: &str, data: &[u8]| -> Result<u32, String> {
        let at = cursor;
        if at + data.len() as u64 > length.min(u32::MAX as u64) {
            return Err(format!("{path}: the new files do not fit in the {} bytes free after the disc's last file", length.saturating_sub(align(end))));
        }
        cursor = align(at + data.len() as u64);
        Ok(at as u32)
    };
    for (path, data) in &changes.replace {
        let node = root.find(path).filter(|n| !n.dir).ok_or_else(|| format!("{path}: the disc has no such file"))?;
        let at = place(path, data)?;
        placed.push(Placed { path: path.clone(), old: Some((node.offset, node.size)), new: (at, data.len() as u32), alias_of: None });
        (node.offset, node.size) = (at, data.len() as u32);
        writes.push((at as u64, data));
    }
    let add = |root: &mut Node, path: &str, offset: u32, size: u32| -> Result<(), String> {
        if root.find(path).is_some() {
            return Err(format!("{path}: the disc has this file already"));
        }
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        let dir = if folder.is_empty() { Some(&mut *root) } else { root.find(folder) };
        let dir = dir.filter(|d| d.dir).ok_or_else(|| format!("{path}: the disc has no folder {folder}"))?;
        dir.children.push(Node { name: name.as_bytes().to_vec(), dir: false, offset, size, children: Vec::new() });
        Ok(())
    };
    for (path, data) in &changes.add {
        let at = place(path, data)?;
        add(&mut root, path, at, data.len() as u32)?;
        placed.push(Placed { path: path.clone(), old: None, new: (at, data.len() as u32), alias_of: None });
        writes.push((at as u64, data));
    }
    for (path, existing) in &changes.alias {
        let target = root.find(existing).filter(|n| !n.dir).ok_or_else(|| format!("{existing}: the disc has no such file"))?;
        let (offset, size) = (target.offset, target.size);
        add(&mut root, path, offset, size)?;
        placed.push(Placed { path: path.clone(), old: None, new: (offset, size), alias_of: Some(existing.clone()) });
    }
    let fst = table_bytes(&root);
    if fst.len() as u64 > room {
        return Err(format!("the file table would take {} bytes; there are {room} before the first file", fst.len()));
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::copy(base, out).map_err(|e| format!("{} -> {}: {e}", base.display(), out.display()))?;
    let mut image = OpenOptions::new().write(true).open(out).map_err(|e| format!("{}: {e}", out.display()))?;
    let mut put = |offset: u64, data: &[u8]| -> Result<(), String> {
        image.seek(SeekFrom::Start(offset)).and_then(|_| image.write_all(data)).map_err(|e| format!("{}: {e}", out.display()))
    };
    for (offset, data) in &writes {
        put(*offset, data)?;
    }
    if fst != table.bytes {
        put(table.offset, &fst)?;
        if fst.len() != table.bytes.len() {
            // the table's size, and the largest size the loader must make room for
            let max = (be32(&head, 0x42C) as usize).max(fst.len()) as u32;
            put(0x428, &(fst.len() as u32).to_be_bytes())?;
            put(0x42C, &max.to_be_bytes())?;
        }
    }
    image.sync_all().map_err(|e| e.to_string())?;
    Ok(Report { game_id: table.game_id, placed, free: length.saturating_sub(cursor), table: (table.bytes.len(), fst.len()) })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small image: header, a file table with `a.bin` and `dir/b.sct`, their data, free space.
    fn image() -> Vec<u8> {
        let mut disc = vec![0u8; 0x40000];
        disc[..6].copy_from_slice(b"GTST01");
        disc[0x1C..0x20].copy_from_slice(&MAGIC.to_be_bytes());
        let names = b"a.bin\0dir\0b.sct\0";
        let fst_offset = 0x2000usize;
        let entries: [(u32, u32, u32); 4] =
            [(0x0100_0000, 0, 4), (0, 0x8000, 5), (0x0100_0000 | 6, 0, 4), (10, 0x10000, 3)];
        let size = entries.len() * 12 + names.len();
        disc[0x424..0x428].copy_from_slice(&(fst_offset as u32).to_be_bytes());
        disc[0x428..0x42C].copy_from_slice(&(size as u32).to_be_bytes());
        disc[0x42C..0x430].copy_from_slice(&(size as u32).to_be_bytes());
        for (i, (w, o, s)) in entries.iter().enumerate() {
            let at = fst_offset + i * 12;
            disc[at..at + 4].copy_from_slice(&w.to_be_bytes());
            disc[at + 4..at + 8].copy_from_slice(&o.to_be_bytes());
            disc[at + 8..at + 12].copy_from_slice(&s.to_be_bytes());
        }
        disc[fst_offset + 48..fst_offset + size].copy_from_slice(names);
        disc[0x8000..0x8005].copy_from_slice(b"AAAAA");
        disc[0x10000..0x10003].copy_from_slice(b"BBB");
        disc
    }

    fn temp() -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("soa-editor-disc-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (base, out) = (dir.join("base.iso"), dir.join("out.iso"));
        std::fs::write(&base, image()).unwrap();
        (dir, base, out)
    }

    #[test]
    fn replaces_a_file_and_keeps_everything_else() {
        let (dir, base, out) = temp();
        let changes = Changes { replace: vec![("DIR/B.SCT".into(), b"new data".to_vec())], ..Default::default() };
        let report = patch(&base, &out, &changes).unwrap();
        assert_eq!(report.game_id, "GTST01");
        assert_eq!((report.placed[0].path.as_str(), report.placed[0].new), ("DIR/B.SCT", (0x10020, 8)));
        let (before, after) = (std::fs::read(&base).unwrap(), std::fs::read(&out).unwrap());
        assert_eq!(&after[0x10020..0x10028], b"new data");
        let table = read_table(&mut File::open(&out).unwrap()).unwrap();
        let b = table.files.iter().find(|f| f.path == "dir/b.sct").unwrap();
        assert_eq!((b.offset, b.size), (0x10020, 8));
        // outside the changed entry and the new data, the image is as it was
        let changed = |i: usize| (0x2000 + 36 + 4..0x2000 + 48).contains(&i) || (0x10020..0x10028).contains(&i);
        assert!(before.iter().zip(&after).enumerate().all(|(i, (a, b))| a == b || changed(i)));
        // nothing changed: the input, byte for byte; an unknown file is refused
        patch(&base, &out, &Changes::default()).unwrap();
        assert_eq!(std::fs::read(&out).unwrap(), before);
        let unknown = Changes { replace: vec![("c.sct".into(), vec![1])], ..Default::default() };
        assert!(patch(&base, &out, &unknown).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn adds_a_file_and_an_alias() {
        let (dir, base, out) = temp();
        let changes = Changes {
            add: vec![("dir/c.sct".into(), b"CC".to_vec())],
            alias: vec![("dir/d.bin".into(), "a.bin".into())],
            ..Default::default()
        };
        let report = patch(&base, &out, &changes).unwrap();
        assert_eq!(report.table, (64, 64 + 24 + 12));
        let after = std::fs::read(&out).unwrap();
        let table = read_table(&mut File::open(&out).unwrap()).unwrap();
        let files: Vec<(&str, u32, u32)> = table.files.iter().map(|f| (f.path.as_str(), f.offset, f.size)).collect();
        assert_eq!(files, [("a.bin", 0x8000, 5), ("dir/b.sct", 0x10000, 3), ("dir/c.sct", 0x10020, 2), ("dir/d.bin", 0x8000, 5)]);
        assert_eq!(&after[0x10020..0x10022], b"CC");
        assert_eq!(be32(&after, 0x428), 100);
        assert_eq!(be32(&after, 0x42C), 100);
        // an existing name, or a missing folder or target, is refused
        for bad in [
            Changes { add: vec![("a.bin".into(), vec![1])], ..Default::default() },
            Changes { add: vec![("nodir/x".into(), vec![1])], ..Default::default() },
            Changes { alias: vec![("dir/e".into(), "missing".into())], ..Default::default() },
        ] {
            assert!(patch(&base, &out, &bad).is_err());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
