//! A binary FBX 7.4 writer.
//!
//! The file is a header, a list of node records and a footer. A record is its end offset, property
//! count and property bytes (three u32), its name, typed properties and nested records; a 13-byte null
//! record closes a nested list. Layout, property codes, the null-record rule and the footer follow
//! Blender's exporter (`io_scene_fbx/encode_bin.py`), whose files Autodesk's FBX SDK (Unity, Unreal,
//! Maya) and Blender read. Arrays longer than 128 bytes are zlib-compressed, as there.

use miniz_oxide::deflate::compress_to_vec_zlib;

pub const VERSION: u32 = 7400;
const MAGIC: &[u8; 23] = b"Kaydara FBX Binary  \x00\x1a\x00";
const FOOT_ID: [u8; 16] = [0xfa, 0xbc, 0xab, 0x09, 0xd0, 0xc8, 0xd4, 0x66, 0xb1, 0x76, 0xfb, 0x83, 0x1c, 0xf7, 0x26, 0x7e];
const FOOT_MAGIC: [u8; 16] = [0xf8, 0x5a, 0x8c, 0x6a, 0xde, 0xf5, 0xd9, 0x7e, 0xec, 0xe9, 0x0c, 0xe3, 0x75, 0x8f, 0x29, 0x0b];
const NULL_RECORD: [u8; 13] = [0; 13];

#[derive(Clone, Debug, PartialEq)]
pub enum Prop {
    Bool(bool),
    I32(i32),
    I64(i64),
    F64(f64),
    Str(Vec<u8>),
    Raw(Vec<u8>),
    I32s(Vec<i32>),
    I64s(Vec<i64>),
    F32s(Vec<f32>),
    F64s(Vec<f64>),
}

/// A string property.
pub fn s(text: &str) -> Prop {
    Prop::Str(text.as_bytes().to_vec())
}

/// An object name as FBX stores it: `name`, 0x00 0x01, then the class (`Model`, `Geometry`, ...).
pub fn name_class(name: &str, class: &str) -> Prop {
    let mut v = name.as_bytes().to_vec();
    v.extend_from_slice(b"\x00\x01");
    v.extend_from_slice(class.as_bytes());
    Prop::Str(v)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub name: String,
    pub props: Vec<Prop>,
    pub children: Vec<Node>,
}

impl Node {
    pub fn new(name: &str, props: Vec<Prop>) -> Node {
        Node { name: name.to_string(), props, children: Vec::new() }
    }

    /// Add a child and return it.
    pub fn add(&mut self, child: Node) -> &mut Node {
        self.children.push(child);
        self.children.last_mut().unwrap()
    }

    /// A child holding one property (`Version: 100`, `Vertices: *n {...}`).
    pub fn value(&mut self, name: &str, value: Prop) -> &mut Node {
        self.add(Node::new(name, vec![value]))
    }
}

/// One `P` entry of a `Properties70` list: name, type, label, flags ("A" animatable), then values.
pub fn p(name: &str, ty: &str, label: &str, flags: &str, values: Vec<Prop>) -> Node {
    let mut props = vec![s(name), s(ty), s(label), s(flags)];
    props.extend(values);
    Node::new("P", props)
}

fn array(out: &mut Vec<u8>, code: u8, count: usize, raw: Vec<u8>) {
    out.push(code);
    out.extend_from_slice(&(count as u32).to_le_bytes());
    if raw.len() > 128 {
        let packed = compress_to_vec_zlib(&raw, 1);
        out.extend_from_slice(&1u32.to_le_bytes());
        out.extend_from_slice(&(packed.len() as u32).to_le_bytes());
        out.extend_from_slice(&packed);
    } else {
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&(raw.len() as u32).to_le_bytes());
        out.extend_from_slice(&raw);
    }
}

fn prop(out: &mut Vec<u8>, p: &Prop) {
    match p {
        Prop::Bool(b) => out.extend_from_slice(&[b'C', *b as u8]),
        Prop::I32(v) => {
            out.push(b'I');
            out.extend_from_slice(&v.to_le_bytes());
        }
        Prop::I64(v) => {
            out.push(b'L');
            out.extend_from_slice(&v.to_le_bytes());
        }
        Prop::F64(v) => {
            out.push(b'D');
            out.extend_from_slice(&v.to_le_bytes());
        }
        Prop::Str(v) | Prop::Raw(v) => {
            out.push(if matches!(p, Prop::Str(_)) { b'S' } else { b'R' });
            out.extend_from_slice(&(v.len() as u32).to_le_bytes());
            out.extend_from_slice(v);
        }
        Prop::I32s(v) => array(out, b'i', v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect()),
        Prop::I64s(v) => array(out, b'l', v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect()),
        Prop::F32s(v) => array(out, b'f', v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect()),
        Prop::F64s(v) => array(out, b'd', v.len(), v.iter().flat_map(|x| x.to_le_bytes()).collect()),
    }
}

fn record(out: &mut Vec<u8>, n: &Node, is_last: bool) -> Result<(), String> {
    let start = out.len();
    out.extend_from_slice(&[0; 12]);
    let name = n.name.as_bytes();
    if name.len() > 255 {
        return Err(format!("FBX node name too long: {}", n.name));
    }
    out.push(name.len() as u8);
    out.extend_from_slice(name);
    let props_start = out.len();
    for p in &n.props {
        prop(out, p);
    }
    let props_len = out.len() - props_start;
    if !n.children.is_empty() {
        let last = n.children.len() - 1;
        for (i, c) in n.children.iter().enumerate() {
            record(out, c, i == last)?;
        }
        out.extend_from_slice(&NULL_RECORD);
    } else if n.props.is_empty() && !is_last {
        out.extend_from_slice(&NULL_RECORD);
    }
    // FBX 7.4 offsets are 32-bit
    let end = u32::try_from(out.len()).map_err(|_| "FBX file over 4 GB (FBX 7.4 offsets are 32-bit)".to_string())?;
    out[start..start + 4].copy_from_slice(&end.to_le_bytes());
    out[start + 4..start + 8].copy_from_slice(&(n.props.len() as u32).to_le_bytes());
    out[start + 8..start + 12].copy_from_slice(&(props_len as u32).to_le_bytes());
    Ok(())
}

/// The whole file: header, the top-level nodes, a null record, footer.
pub fn encode(top: &[Node]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    for (i, n) in top.iter().enumerate() {
        record(&mut out, n, i + 1 == top.len())?;
    }
    out.extend_from_slice(&NULL_RECORD);
    out.extend_from_slice(&FOOT_ID);
    out.extend_from_slice(&[0; 4]);
    let pad = match out.len() % 16 {
        0 => 16,
        r => 16 - r,
    };
    out.resize(out.len() + pad, 0);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&[0; 120]);
    out.extend_from_slice(&FOOT_MAGIC);
    Ok(out)
}

/// A reader for the writer's own output (tests and `--fbx-check`): the top-level nodes, with every end
/// offset and property length checked.
pub fn decode(d: &[u8]) -> Result<Vec<Node>, String> {
    if d.len() < 27 || &d[..23] != MAGIC {
        return Err("not a binary FBX file".into());
    }
    let mut pos = 27;
    let mut top = Vec::new();
    while let Some(n) = read_record(d, &mut pos)? {
        top.push(n);
    }
    Ok(top)
}

fn take<'a>(d: &'a [u8], pos: &mut usize, n: usize) -> Result<&'a [u8], String> {
    let s = d.get(*pos..*pos + n).ok_or("FBX record runs past the end")?;
    *pos += n;
    Ok(s)
}

fn u32_at(d: &[u8], pos: &mut usize) -> Result<u32, String> {
    Ok(u32::from_le_bytes(take(d, pos, 4)?.try_into().unwrap()))
}

fn read_array<T>(d: &[u8], pos: &mut usize, size: usize, conv: impl Fn(&[u8]) -> T) -> Result<Vec<T>, String> {
    let count = u32_at(d, pos)? as usize;
    let enc = u32_at(d, pos)?;
    let len = u32_at(d, pos)? as usize;
    let raw = take(d, pos, len)?;
    let bytes = match enc {
        0 => raw.to_vec(),
        1 => miniz_oxide::inflate::decompress_to_vec_zlib(raw).map_err(|e| format!("FBX array: {e:?}"))?,
        e => return Err(format!("FBX array encoding {e}")),
    };
    if bytes.len() != count * size {
        return Err("FBX array length does not match its count".into());
    }
    Ok(bytes.chunks_exact(size).map(conv).collect())
}

fn read_record(d: &[u8], pos: &mut usize) -> Result<Option<Node>, String> {
    let start = *pos;
    let end = u32_at(d, pos)? as usize;
    let nprops = u32_at(d, pos)? as usize;
    let props_len = u32_at(d, pos)? as usize;
    let name_len = take(d, pos, 1)?[0] as usize;
    if end == 0 && nprops == 0 && props_len == 0 && name_len == 0 {
        return Ok(None);
    }
    if end <= start || end > d.len() {
        return Err(format!("FBX record at 0x{start:x}: bad end offset 0x{end:x}"));
    }
    let name = String::from_utf8_lossy(take(d, pos, name_len)?).into_owned();
    let props_start = *pos;
    let mut props = Vec::with_capacity(nprops);
    for _ in 0..nprops {
        let code = take(d, pos, 1)?[0];
        props.push(match code {
            b'C' => Prop::Bool(take(d, pos, 1)?[0] != 0),
            b'I' => Prop::I32(i32::from_le_bytes(take(d, pos, 4)?.try_into().unwrap())),
            b'L' => Prop::I64(i64::from_le_bytes(take(d, pos, 8)?.try_into().unwrap())),
            b'D' => Prop::F64(f64::from_le_bytes(take(d, pos, 8)?.try_into().unwrap())),
            b'S' | b'R' => {
                let n = u32_at(d, pos)? as usize;
                let v = take(d, pos, n)?.to_vec();
                if code == b'S' { Prop::Str(v) } else { Prop::Raw(v) }
            }
            b'i' => Prop::I32s(read_array(d, pos, 4, |b| i32::from_le_bytes(b.try_into().unwrap()))?),
            b'l' => Prop::I64s(read_array(d, pos, 8, |b| i64::from_le_bytes(b.try_into().unwrap()))?),
            b'f' => Prop::F32s(read_array(d, pos, 4, |b| f32::from_le_bytes(b.try_into().unwrap()))?),
            b'd' => Prop::F64s(read_array(d, pos, 8, |b| f64::from_le_bytes(b.try_into().unwrap()))?),
            c => return Err(format!("FBX property code {:?} in {name}", c as char)),
        });
    }
    if *pos - props_start != props_len {
        return Err(format!("FBX record {name}: property bytes do not match their length"));
    }
    let mut children = Vec::new();
    while *pos < end {
        match read_record(d, pos)? {
            Some(c) => children.push(c),
            None => break,
        }
    }
    if *pos != end {
        return Err(format!("FBX record {name}: children end at 0x{:x}, record ends at 0x{end:x}", *pos));
    }
    Ok(Some(Node { name, props, children }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_round_trip() {
        let mut objects = Node::new("Objects", vec![]);
        let geo = objects.add(Node::new("Geometry", vec![Prop::I64(42), name_class("mesh", "Geometry"), s("Mesh")]));
        geo.value("Vertices", Prop::F64s((0..300).map(|i| i as f64 * 0.5).collect()));
        geo.value("PolygonVertexIndex", Prop::I32s(vec![0, 1, -3]));
        geo.add(Node::new("Empty", vec![]));
        geo.value("Shading", Prop::Bool(true));
        let mut props = Node::new("Properties70", vec![]);
        props.add(p("Lcl Translation", "Lcl Translation", "", "A", vec![Prop::F64(1.0), Prop::F64(2.0), Prop::F64(3.0)]));
        let top = vec![Node::new("FileId", vec![Prop::Raw(vec![1, 2, 3])]), props, objects, Node::new("Takes", vec![])];
        let bytes = encode(&top).unwrap();
        assert_eq!(&bytes[..23], MAGIC);
        assert_eq!(bytes[bytes.len() - 16..], FOOT_MAGIC);
        assert_eq!(decode(&bytes).unwrap(), top);
        // the large array is compressed, the small one is not
        let raw: Vec<u8> = (0..300).flat_map(|i| (i as f64 * 0.5).to_le_bytes()).collect();
        assert!(bytes.windows(raw.len()).all(|w| w != raw.as_slice()));
    }
}
