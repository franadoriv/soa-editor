//! NJCM chunk models: the object tree and pre-decoded vertex and polygon chunks.
//!
//! Object (0x34 bytes): eval flags +0, model +4, position +8, angles (or quaternion x,y,z) +0x14,
//! scale +0x20, child +0x2C, sibling +0x30; the quaternion w follows at +0x34 when flags & 0x400
//! (`NjObj` in extern/ninja/include/ninja_lib.h). Model: vertex list +0, polygon list +4, centre +8,
//! radius +0x14. Chunk streams follow `VtxChunksR1a` and `fn_80287610` in extern/ninja/src/ninja/ninja.c.

use super::Res;
use std::collections::HashMap;

pub struct Node {
    pub flags: u32,
    pub model: Option<usize>,
    pub pos: [f32; 3],
    pub ang: [i32; 3],
    /// x, y, z from the angle fields read as floats and w from +0x34 (used when flags & 0x400).
    pub quat: [f32; 4],
    pub scl: [f32; 3],
    pub child: Option<usize>,
    pub sibling: Option<usize>,
}

#[derive(Clone, Copy, Default)]
pub struct Vtx {
    pub pos: [f32; 3],
    pub nrm: Option<[f32; 3]>,
    /// Diffuse colour (ARGB8888) of 0x23 and 0x2A chunks.
    pub color: Option<u32>,
    /// Ninja flags word of 0x25 and 0x2C chunks: weight << 16 | index offset.
    pub nf: Option<u32>,
}

pub struct VertexChunk {
    pub kind: u8,
    /// Chunk flags (bits 8..14 of the header word); for weighted chunks 0 means "start".
    pub flags: u8,
    pub index: u16,
    pub verts: Vec<Vtx>,
}

#[derive(Clone)]
pub struct Strip {
    pub reversed: bool,
    /// Buffer index, U, V (U and V are 0 for strips without texture coordinates).
    pub verts: Vec<(u16, i16, i16)>,
}

/// Decoded polygon chunks (the inspector shows every field; the renderer uses some).
#[derive(Clone)]
pub enum Poly {
    /// Bits chunk 1: blend mode in the high byte.
    Blend(u16),
    /// Bits chunk 4: the rest of this list is stored under an id and not drawn now.
    CacheStore(u8),
    /// Bits chunk 5: draw the list stored under an id.
    CacheDraw(u8),
    /// Tiny chunk (8..15): texture id (low 13 bits) and wrap/filter attributes.
    Tiny { attr: u16, tex: u16 },
    /// Material chunk (0x10..0x3F): optional diffuse, ambient and specular colours (RGBA).
    Material { attr: u16, diffuse: Option<[u8; 4]>, ambient: Option<[u8; 4]>, specular: Option<[u8; 4]> },
    /// Strip chunk 0x40 (no UV), 0x41 (UV / 256) or 0x42 (UV / 1024).
    Strip { kind: u8, flags: u8, strips: Vec<Strip> },
    /// Strip kinds this renderer path does not draw (0x43 and up); skipped by size.
    OtherStrip(u8),
}

/// A model; centre and radius are the culling sphere (fn_80288C68), shown but not used for drawing.
pub struct Model {
    pub vertex: Vec<VertexChunk>,
    pub poly: Vec<Poly>,
    pub center: [f32; 3],
    pub radius: f32,
}

pub struct Tree {
    /// Objects in pre-order (an object, its child's subtree, then its sibling), the walks' order.
    pub nodes: Vec<Node>,
    pub models: Vec<Model>,
}

impl Tree {
    /// Parent of each object (None for the root and its siblings).
    pub fn parents(&self) -> Vec<Option<usize>> {
        let mut parent = vec![None; self.nodes.len()];
        // pre-order: a node's parent and earlier siblings come before it
        for (i, n) in self.nodes.iter().enumerate() {
            if let Some(c) = n.child {
                parent[c] = Some(i);
            }
            if let Some(s) = n.sibling {
                parent[s] = parent[i];
            }
        }
        parent
    }
}

/// Words per vertex for each vertex chunk kind (Ninja chunk numbering).
fn vertex_words(kind: u8) -> Option<usize> {
    Some(match kind {
        0x20 => 4,
        0x21 => 8,
        0x22 => 3,
        0x23..=0x28 => 4,
        0x29 => 6,
        0x2A..=0x2F => 7,
        0x30 => 4,
        0x31 | 0x32 => 5,
        _ => return None,
    })
}

fn vertex_list(r: Res, mut o: usize) -> Result<Vec<VertexChunk>, String> {
    let mut out = Vec::new();
    loop {
        let w = r.u32(o)?;
        if w & 0xFF == 0xFF {
            return Ok(out);
        }
        let h = r.u32(o + 4)?;
        let kind = (w & 0xFF) as u8;
        let size = (w >> 16) as usize;
        let count = (h >> 16) as usize;
        let index = (h & 0xFFFF) as u16;
        let flags = ((w >> 8) & 0x7F) as u8;
        let per = vertex_words(kind).ok_or_else(|| format!("unknown vertex chunk 0x{kind:02x} at 0x{o:x}"))?;
        if size == 0 || size - 1 != count * per {
            return Err(format!("vertex chunk 0x{kind:02x} at 0x{o:x}: size {size} does not fit {count} vertices"));
        }
        let mut verts = Vec::with_capacity(count);
        for i in 0..count {
            let b = o + 8 + i * per * 4;
            let mut v = Vtx { pos: r.vec3(b)?, ..Default::default() };
            match kind {
                0x21 => v.nrm = Some(r.vec3(b + 16)?),
                0x23 => v.color = Some(r.u32(b + 12)?),
                0x25 => v.nf = Some(r.u32(b + 12)?),
                0x29 => v.nrm = Some(r.vec3(b + 12)?),
                0x2A => {
                    v.nrm = Some(r.vec3(b + 12)?);
                    v.color = Some(r.u32(b + 24)?);
                }
                0x2C => {
                    v.nrm = Some(r.vec3(b + 12)?);
                    v.nf = Some(r.u32(b + 24)?);
                }
                0x2B | 0x2D..=0x2F => v.nrm = Some(r.vec3(b + 12)?),
                _ => {}
            }
            verts.push(v);
        }
        out.push(VertexChunk { kind, flags, index, verts });
        o += 4 * (size + 1);
    }
}

fn color(a: u16, b: u16) -> [u8; 4] {
    // fn_8029D698: c[0] = b >> 8, c[1] = a, c[2] = a >> 8, c[3] = b (as GXColor r, g, b, a)
    [(b >> 8) as u8, a as u8, (a >> 8) as u8, b as u8]
}

fn poly_list(r: Res, mut o: usize) -> Result<Vec<Poly>, String> {
    let mut out = Vec::new();
    loop {
        let c = r.u16(o)?;
        o += 2;
        if c == 0xFF {
            return Ok(out);
        }
        let kind = (c & 0xFF) as u8;
        if kind < 8 {
            match kind {
                1 => out.push(Poly::Blend(c)),
                4 => out.push(Poly::CacheStore((c >> 8) as u8)),
                5 => out.push(Poly::CacheDraw((c >> 8) as u8)),
                _ => {}
            }
        } else if kind < 0x10 {
            let tex = r.u16(o)?;
            o += 2;
            out.push(Poly::Tiny { attr: c, tex });
            // fn_80287610 skips 8 halfwords when the following halfword has bits 0x18 set
            if r.u16(o)? & 0x18 != 0 {
                o += 16;
            }
        } else if kind < 0x40 {
            let len = r.i16(o)? as usize;
            o += 2;
            let flags = kind - 0x10;
            let mut p = o;
            let mut next = || -> Result<[u8; 4], String> {
                let (a, b) = (r.u16(p)?, r.u16(p + 2)?);
                p += 4;
                Ok(color(a, b))
            };
            let diffuse = if flags & 1 != 0 { Some(next()?) } else { None };
            let ambient = if flags & 2 != 0 { Some(next()?) } else { None };
            let specular = if flags & 4 != 0 { Some(next()?) } else { None };
            out.push(Poly::Material { attr: c, diffuse, ambient, specular });
            o += 2 * len;
        } else {
            let size = r.u16(o)? as usize;
            let head = r.u16(o + 2)?;
            let end = o + 2 * (size + 1);
            r.d.get(o..end).ok_or_else(|| format!("strip chunk at 0x{o:x} runs past the resource"))?;
            if kind > 0x42 {
                out.push(Poly::OtherStrip(kind));
                o = end;
                continue;
            }
            let nuv = (head >> 14) as usize;
            let nstrip = (head & 0x3FFF) as usize;
            let per = if kind == 0x40 { 1 } else { 3 } + nuv;
            let mut p = o + 4;
            let mut strips = Vec::with_capacity(nstrip);
            for _ in 0..nstrip {
                let len = r.i16(p)?;
                p += 2;
                let n = len.unsigned_abs() as usize;
                let mut verts = Vec::with_capacity(n);
                for _ in 0..n {
                    let idx = r.u16(p)?;
                    let (u, v) = if kind == 0x40 { (0, 0) } else { (r.i16(p + 2)?, r.i16(p + 4)?) };
                    verts.push((idx, u, v));
                    p += 2 * per;
                }
                strips.push(Strip { reversed: len < 0, verts });
            }
            if p > end {
                return Err(format!("strip chunk at 0x{o:x}: strips overrun the chunk"));
            }
            out.push(Poly::Strip { kind, flags: (c >> 8) as u8, strips });
            o = end;
        }
    }
}

pub fn parse(r: Res) -> Result<Tree, String> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut models: Vec<Model> = Vec::new();
    let mut node_at: HashMap<usize, usize> = HashMap::new();
    let mut model_at: HashMap<usize, usize> = HashMap::new();
    // iterative pre-order walk; links are patched once both ends exist
    let mut work = vec![(0usize, None::<(usize, bool)>)];
    while let Some((off, parent)) = work.pop() {
        if node_at.contains_key(&off) {
            return Err(format!("object 0x{off:x} reached twice"));
        }
        if nodes.len() > 20_000 {
            return Err("too many objects".into());
        }
        let flags = r.u32(off)?;
        let model = match r.ptr(off + 4)? {
            None => None,
            Some(m) => Some(match model_at.get(&m) {
                Some(&i) => i,
                None => {
                    let vertex = match r.ptr(m)? {
                        Some(v) => vertex_list(r, v)?,
                        None => vec![],
                    };
                    let poly = match r.ptr(m + 4)? {
                        Some(p) => poly_list(r, p)?,
                        None => vec![],
                    };
                    models.push(Model { vertex, poly, center: r.vec3(m + 8)?, radius: r.f32(m + 0x14)? });
                    model_at.insert(m, models.len() - 1);
                    models.len() - 1
                }
            }),
        };
        let ang = [r.i32(off + 0x14)?, r.i32(off + 0x18)?, r.i32(off + 0x1C)?];
        let w = if flags & 0x400 != 0 { r.f32(off + 0x34)? } else { 1.0 };
        let index = nodes.len();
        nodes.push(Node {
            flags,
            model,
            pos: r.vec3(off + 8)?,
            ang,
            quat: [f32::from_bits(ang[0] as u32), f32::from_bits(ang[1] as u32), f32::from_bits(ang[2] as u32), w],
            scl: r.vec3(off + 0x20)?,
            child: None,
            sibling: None,
        });
        node_at.insert(off, index);
        if let Some((p, is_child)) = parent {
            if is_child { nodes[p].child = Some(index) } else { nodes[p].sibling = Some(index) }
        }
        // push sibling first so the child is visited first (pre-order)
        if let Some(s) = r.ptr(off + 0x30)? {
            work.push((s, Some((index, false))));
        }
        if let Some(c) = r.ptr(off + 0x2C)? {
            work.push((c, Some((index, true))));
        }
    }
    Ok(Tree { nodes, models })
}

#[cfg(test)]
pub mod tests {
    use super::*;

    fn node(flags: u32, child: Option<usize>, sibling: Option<usize>) -> Node {
        Node { flags, model: None, pos: [0.0; 3], ang: [0; 3], quat: [0.0, 0.0, 0.0, 1.0], scl: [1.0; 3], child, sibling }
    }

    /// 0 { 1 { 2 }, 3 { 4 } } in pre-order; object 2 has eval flag 0x40 (no motion record).
    pub fn sample() -> Tree {
        Tree {
            nodes: vec![node(0, Some(1), None), node(0, Some(2), Some(3)), node(0x40, None, None), node(0, Some(4), None), node(0, None, None)],
            models: vec![],
        }
    }

    #[test]
    fn parents_follow_child_and_sibling_links() {
        assert_eq!(sample().parents(), vec![None, Some(0), Some(1), Some(0), Some(3)]);
    }

    #[test]
    fn motion_records_skip_flag_0x40() {
        assert_eq!(crate::ninja::pose::record_of(&sample()), vec![Some(0), Some(1), None, Some(2), Some(3)]);
    }
}
