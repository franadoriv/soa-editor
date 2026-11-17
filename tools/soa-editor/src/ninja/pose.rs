//! Posing a chunk model and turning its strips into triangles.
//!
//! The walks follow fn_80288DE4 (no motion) and MOTION_WALK with fn_802954EC (with a motion); each
//! object multiplies translate, rotate (njRotateEx: Z, Y, X, or Y, X, Z with eval flag 0x20) and scale
//! onto its parent's matrix. Models run in walk order through one shared vertex buffer
//! (VtxChunksR1a): 0x29/0x2A chunks overwrite entries, weighted 0x2C chunks overwrite when their flags
//! are 0 and add otherwise, with weight = (nf >> 16) / 255 (fn_802A5F2C, main.c sets 1/255). Polygon
//! chunks then read the buffer (fn_80287610); triangles keep a copy of their vertices.

use super::motion::{Keys, Motion, Rot};
use super::njcm::{Node, Poly, Tree};

pub type Mat = [[f32; 4]; 3];

pub const IDENTITY: Mat = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]];

pub fn mul(a: &Mat, b: &Mat) -> Mat {
    let mut m = [[0.0; 4]; 3];
    for (r, row) in m.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c] + if c == 3 { a[r][3] } else { 0.0 };
        }
    }
    m
}

pub fn point(m: &Mat, p: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2] + m[r][3])
}

pub fn vector(m: &Mat, p: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|r| m[r][0] * p[0] + m[r][1] * p[1] + m[r][2] * p[2])
}

const ANG: f32 = std::f32::consts::TAU / 65536.0;

fn rot(axis: usize, a: i32) -> Mat {
    let (s, c) = (a as f32 * ANG).sin_cos();
    match axis {
        0 => [[1.0, 0.0, 0.0, 0.0], [0.0, c, -s, 0.0], [0.0, s, c, 0.0]],
        1 => [[c, 0.0, s, 0.0], [0.0, 1.0, 0.0, 0.0], [-s, 0.0, c, 0.0]],
        _ => [[c, -s, 0.0, 0.0], [s, c, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
    }
}

fn translate(m: &Mat, v: [f32; 3]) -> Mat {
    mul(m, &[[1.0, 0.0, 0.0, v[0]], [0.0, 1.0, 0.0, v[1]], [0.0, 0.0, 1.0, v[2]]])
}

fn scale(m: &Mat, v: [f32; 3]) -> Mat {
    mul(m, &[[v[0], 0.0, 0.0, 0.0], [0.0, v[1], 0.0, 0.0], [0.0, 0.0, v[2], 0.0]])
}

/// njRotateEx: XYZ order multiplies Z, Y, X; ZXY order (eval flag 0x20) multiplies Y, X, Z.
fn rotate(m: &Mat, a: [i32; 3], zxy: bool) -> Mat {
    let mut m = *m;
    if !zxy && a[2] != 0 {
        m = mul(&m, &rot(2, a[2]));
    }
    if a[1] != 0 {
        m = mul(&m, &rot(1, a[1]));
    }
    if a[0] != 0 {
        m = mul(&m, &rot(0, a[0]));
    }
    if zxy && a[2] != 0 {
        m = mul(&m, &rot(2, a[2]));
    }
    m
}

/// Inverse of an affine matrix (None when singular).
pub fn inverse(m: &Mat) -> Option<Mat> {
    let a = |r: usize, c: usize| m[r][c] as f64;
    let c00 = a(1, 1) * a(2, 2) - a(1, 2) * a(2, 1);
    let c01 = a(1, 2) * a(2, 0) - a(1, 0) * a(2, 2);
    let c02 = a(1, 0) * a(2, 1) - a(1, 1) * a(2, 0);
    let det = a(0, 0) * c00 + a(0, 1) * c01 + a(0, 2) * c02;
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = [
        [c00, a(0, 2) * a(2, 1) - a(0, 1) * a(2, 2), a(0, 1) * a(1, 2) - a(0, 2) * a(1, 1)],
        [c01, a(0, 0) * a(2, 2) - a(0, 2) * a(2, 0), a(0, 2) * a(1, 0) - a(0, 0) * a(1, 2)],
        [c02, a(0, 1) * a(2, 0) - a(0, 0) * a(2, 1), a(0, 0) * a(1, 1) - a(0, 1) * a(1, 0)],
    ];
    let mut out = [[0.0f32; 4]; 3];
    for r in 0..3 {
        for c in 0..3 {
            out[r][c] = (inv[r][c] / det) as f32;
        }
        out[r][3] = (-(inv[r][0] * a(0, 3) + inv[r][1] * a(1, 3) + inv[r][2] * a(2, 3)) / det) as f32;
    }
    Some(out)
}

/// An object's local transform: translate, rotate (angles in the object's order, or a quaternion),
/// scale.
#[derive(Clone, Copy, Debug)]
pub struct Local {
    pub pos: [f32; 3],
    pub rot: Rot,
    pub scl: [f32; 3],
    /// Eval flag 0x20: angles apply Z, X, Y instead of X, Y, Z.
    pub zxy: bool,
}

impl Local {
    pub fn matrix(&self) -> Mat {
        let m = translate(&IDENTITY, self.pos);
        let m = match self.rot {
            Rot::Angles(a) => rotate(&m, a, self.zxy),
            Rot::Quat(q) => quat(&m, q),
        };
        scale(&m, self.scl)
    }
}

/// The transform of the walk without a motion (fn_80288DE4): eval flags 1, 2 and 4 leave out the
/// position, rotation and scale.
pub fn rest_local(n: &Node) -> Local {
    let f = n.flags;
    let none = f & 7 == 7;
    let rot = if none || f & 2 != 0 {
        Rot::Angles([0; 3])
    } else if f & 0x400 != 0 {
        Rot::Quat(n.quat)
    } else {
        Rot::Angles(n.ang)
    };
    Local {
        pos: if none || f & 1 != 0 { [0.0; 3] } else { n.pos },
        rot,
        scl: if none || f & 4 != 0 { [1.0; 3] } else { n.scl },
        zxy: f & 0x20 != 0,
    }
}

/// The transform of the motion walk (fn_802954EC): keys where the motion has them, the object's own
/// values elsewhere, eval flags 1, 2 and 4 not consulted.
pub fn motion_local(n: &Node, keys: &Keys) -> Local {
    let rot = match keys.rot {
        Some(r) => r,
        None if n.flags & 0x400 != 0 => Rot::Quat(n.quat),
        None => Rot::Angles(n.ang),
    };
    Local { pos: keys.pos.unwrap_or(n.pos), rot, scl: keys.scl.unwrap_or(n.scl), zxy: n.flags & 0x20 != 0 }
}

/// World matrices from local transforms (objects are in pre-order, so a parent comes first).
pub fn globals(tree: &Tree, locals: &[Local]) -> Vec<Mat> {
    let parents = tree.parents();
    let mut out: Vec<Mat> = Vec::with_capacity(locals.len());
    for (i, l) in locals.iter().enumerate() {
        let m = l.matrix();
        out.push(match parents[i] {
            Some(p) => mul(&out[p], &m),
            None => m,
        });
    }
    out
}

fn quat(m: &Mat, q: [f32; 4]) -> Mat {
    let [x, y, z, w] = q;
    let r = [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y), 0.0],
        [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x), 0.0],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y), 0.0],
    ];
    mul(m, &r)
}

#[derive(Clone, Copy, Default)]
pub struct Vert {
    pub pos: [f32; 3],
    pub nrm: [f32; 3],
    pub uv: [f32; 2],
    pub color: Option<[u8; 4]>,
    /// Highlight amount for the selected object (0..1), see [`Mark`].
    pub mark: f32,
    /// The object with the largest weight on this vertex (the one that moves it most).
    pub node: u16,
}

#[derive(Clone, Copy)]
pub struct Tri {
    pub v: [Vert; 3],
    /// Texture id in the model block's texture list.
    pub tex: Option<u16>,
    /// Tiny-chunk attributes (wrap: 0x2000/0x8000 S clamp/mirror, 0x1000/0x4000 T clamp/mirror).
    pub tex_attr: u16,
    pub diffuse: [u8; 4],
    /// Strip flag 8 ("use alpha").
    pub alpha: bool,
    /// The object whose polygon chunks drew this triangle.
    pub owner: u16,
}

/// What to highlight for a selected object: the vertices it moves (weighted by its share of each
/// vertex) or the triangles its own polygon chunks draw.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mark {
    None,
    Moved(usize),
    Drawn(usize),
}

#[derive(Clone, Copy, Default)]
struct BufV {
    pos: [f32; 3],
    nrm: [f32; 3],
    color: Option<[u8; 4]>,
    mark: f32,
    node: u16,
    node_w: f32,
}

/// A posed tree.
pub struct Pose {
    pub tris: Vec<Tri>,
    /// World position of each object's origin (None for objects the walk did not reach).
    pub joints: Vec<Option<[f32; 3]>>,
}

/// One object's share of a buffer vertex: its weight and the vertex position (and normal) in its space.
#[derive(Clone, Copy, Debug)]
pub struct Influence {
    pub node: u16,
    pub weight: f32,
    pub pos: [f32; 3],
    pub nrm: Option<[f32; 3]>,
}

/// A vertex as polygon chunks read it: the objects whose vertex chunks wrote it.
#[derive(Clone, Debug)]
pub struct SkinVert {
    pub infl: Vec<Influence>,
    drawn: bool,
}

/// A corner that reads a buffer entry no vertex chunk wrote.
pub const UNWRITTEN: u32 = u32::MAX;

/// The static pose with the source of each triangle corner: `corners[t][k]` indexes `verts`.
pub struct Bind {
    pub tris: Vec<Tri>,
    pub corners: Vec<[u32; 3]>,
    pub verts: Vec<SkinVert>,
    /// Weighted chunks that added to an entry nothing had written (the sum starts from zero).
    pub stray_adds: usize,
}

struct Capture {
    /// Buffer entry -> the vertex it holds now.
    slot: Vec<u32>,
    verts: Vec<SkinVert>,
    corners: Vec<[u32; 3]>,
    stray_adds: usize,
}

/// Record a vertex chunk's write to buffer entry `slot`: a new vertex, or one more influence on the
/// vertex there. Once triangles have read a vertex, an addition makes a new one, since those triangles
/// keep the earlier sum.
fn capture(cap: &mut Option<Capture>, slot: usize, start: bool, infl: Influence) {
    let Some(cap) = cap else { return };
    let cur = cap.slot[slot];
    if start || cur == UNWRITTEN {
        if !start {
            cap.stray_adds += 1;
        }
        cap.slot[slot] = cap.verts.len() as u32;
        cap.verts.push(SkinVert { infl: vec![infl], drawn: false });
    } else if cap.verts[cur as usize].drawn {
        let mut copy = cap.verts[cur as usize].clone();
        copy.drawn = false;
        copy.infl.push(infl);
        cap.slot[slot] = cap.verts.len() as u32;
        cap.verts.push(copy);
    } else {
        cap.verts[cur as usize].infl.push(infl);
    }
}

struct Ctx<'a, 'b> {
    tree: &'a Tree,
    motion: Option<(&'a Motion<'b>, f32)>,
    record: usize,
    buf: Vec<BufV>,
    tris: Vec<Tri>,
    joints: Vec<Option<[f32; 3]>>,
    mark: Mark,
    /// The object being walked.
    node: usize,
    // GX state that survives across models
    tex: Option<u16>,
    tex_attr: u16,
    cache: Vec<Option<Vec<Poly>>>,
    cap: Option<Capture>,
}

fn argb(c: u32) -> [u8; 4] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8, (c >> 24) as u8]
}

impl Ctx<'_, '_> {
    fn model(&mut self, index: usize, m: &Mat) {
        let model = &self.tree.models[index];
        for chunk in &model.vertex {
            let base = chunk.index as usize;
            for (i, v) in chunk.verts.iter().enumerate() {
                let p = point(m, v.pos);
                let n = v.nrm.map(|n| vector(m, n)).unwrap_or([0.0, 1.0, 0.0]);
                let mine = self.mark == Mark::Moved(self.node);
                let node = self.node as u16;
                match v.nf {
                    Some(nf) if chunk.kind == 0x2C || chunk.kind == 0x25 => {
                        let slot = base + (nf & 0xFFFF) as usize;
                        let w = (nf >> 16) as f32 / 255.0;
                        if let Some(e) = self.buf.get_mut(slot) {
                            capture(&mut self.cap, slot, chunk.flags == 0, Influence { node, weight: w, pos: v.pos, nrm: v.nrm });
                            let mark = if mine { w } else { 0.0 };
                            if chunk.flags == 0 {
                                *e = BufV { pos: p.map(|c| c * w), nrm: n.map(|c| c * w), color: None, mark, node, node_w: w };
                            } else {
                                for k in 0..3 {
                                    e.pos[k] += p[k] * w;
                                    e.nrm[k] += n[k] * w;
                                }
                                e.mark += mark;
                                if w > e.node_w {
                                    e.node = node;
                                    e.node_w = w;
                                }
                            }
                        }
                    }
                    _ => {
                        if let Some(e) = self.buf.get_mut(base + i) {
                            capture(&mut self.cap, base + i, true, Influence { node, weight: 1.0, pos: v.pos, nrm: v.nrm });
                            let mark = if mine { 1.0 } else { 0.0 };
                            *e = BufV { pos: p, nrm: n, color: v.color.map(argb), mark, node, node_w: 1.0 };
                        }
                    }
                }
            }
        }
        let poly = model.poly.clone();
        self.polys(&poly);
    }

    fn polys(&mut self, list: &[Poly]) {
        let mut diffuse = [255u8; 4];
        for (i, chunk) in list.iter().enumerate() {
            match chunk {
                Poly::CacheStore(id) => {
                    let id = *id as usize;
                    if self.cache.len() <= id {
                        self.cache.resize(id + 1, None);
                    }
                    self.cache[id] = Some(list[i + 1..].to_vec());
                    return;
                }
                Poly::CacheDraw(id) => {
                    if let Some(Some(stored)) = self.cache.get(*id as usize).cloned() {
                        self.polys(&stored);
                    }
                }
                Poly::Tiny { attr, tex } => {
                    self.tex = Some(tex & 0x1FFF);
                    self.tex_attr = *attr;
                }
                Poly::Material { diffuse: Some(d), .. } => diffuse = *d,
                Poly::Strip { kind, flags, strips } => {
                    let scale = if *kind == 0x42 { 1024.0 } else { 256.0 };
                    let textured = *kind != 0x40;
                    // with Mark::Drawn the whole triangle is marked or not; with Moved each vertex
                    let drawn = match self.mark {
                        Mark::Drawn(n) => Some(if n == self.node { 1.0 } else { 0.0 }),
                        _ => None,
                    };
                    for s in strips {
                        let ids: Vec<u32> = match self.cap.as_mut() {
                            Some(cap) => s
                                .verts
                                .iter()
                                .map(|&(idx, _, _)| {
                                    let id = cap.slot.get(idx as usize).copied().unwrap_or(UNWRITTEN);
                                    if id != UNWRITTEN {
                                        cap.verts[id as usize].drawn = true;
                                    }
                                    id
                                })
                                .collect(),
                            None => Vec::new(),
                        };
                        let verts: Vec<Vert> = s
                            .verts
                            .iter()
                            .map(|&(idx, u, v)| {
                                let b = self.buf.get(idx as usize).copied().unwrap_or_default();
                                let mark = drawn.unwrap_or(b.mark).clamp(0.0, 1.0);
                                Vert { pos: b.pos, nrm: b.nrm, uv: [u as f32 / scale, v as f32 / scale], color: b.color, mark, node: b.node }
                            })
                            .collect();
                        for k in 2..verts.len() {
                            let (a, b) = if (k % 2 == 0) != s.reversed { (k - 2, k - 1) } else { (k - 1, k - 2) };
                            if let Some(cap) = self.cap.as_mut() {
                                cap.corners.push([ids[a], ids[b], ids[k]]);
                            }
                            self.tris.push(Tri {
                                v: [verts[a], verts[b], verts[k]],
                                tex: if textured { self.tex } else { None },
                                tex_attr: self.tex_attr,
                                diffuse,
                                alpha: flags & 8 != 0,
                                owner: self.node as u16,
                            });
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// fn_80288DE4
    fn walk_static(&mut self, start: usize, m: &Mat) {
        let mut cur = Some(start);
        while let Some(i) = cur {
            let n = &self.tree.nodes[i];
            let f = n.flags;
            let mut mm = *m;
            if f & 7 != 7 {
                if f & 1 == 0 {
                    mm = translate(&mm, n.pos);
                }
                if f & 2 == 0 {
                    mm = if f & 0x400 != 0 { quat(&mm, n.quat) } else { rotate(&mm, n.ang, f & 0x20 != 0) };
                }
                if f & 4 == 0 {
                    mm = scale(&mm, n.scl);
                }
            }
            self.joints[i] = Some(point(&mm, [0.0; 3]));
            self.node = i;
            if f & 8 == 0
                && let Some(model) = n.model {
                    self.model(model, &mm);
                }
            if f & 0x10 == 0
                && let Some(c) = n.child {
                    self.walk_static(c, &mm);
                }
            cur = n.sibling;
        }
    }

    /// MOTION_WALK with fn_802954EC / fn_802951D4
    fn walk_motion(&mut self, start: usize, m: &Mat) -> Result<(), String> {
        let (motion, frame) = self.motion.unwrap();
        let mut cur = Some(start);
        while let Some(i) = cur {
            let n = &self.tree.nodes[i];
            let f = n.flags;
            let keys = if f & 0x40 == 0 {
                let k = motion.sample(self.record, frame)?;
                self.record += 1;
                k
            } else {
                Keys::default()
            };
            let mut mm = translate(m, keys.pos.unwrap_or(n.pos));
            mm = match keys.rot {
                Some(Rot::Angles(a)) => rotate(&mm, a, f & 0x20 != 0),
                Some(Rot::Quat(q)) => quat(&mm, q),
                None if f & 0x400 != 0 => quat(&mm, n.quat),
                None => rotate(&mm, n.ang, f & 0x20 != 0),
            };
            mm = scale(&mm, keys.scl.unwrap_or(n.scl));
            self.joints[i] = Some(point(&mm, [0.0; 3]));
            self.node = i;
            if f & 8 == 0
                && let Some(model) = n.model {
                    self.model(model, &mm);
                }
            if let Some(c) = n.child {
                self.walk_motion(c, &mm)?;
            }
            cur = n.sibling;
        }
        Ok(())
    }
}

/// Number of motion records the tree consumes (objects without eval flag 0x40).
pub fn motion_records(tree: &Tree) -> usize {
    tree.nodes.iter().filter(|n| n.flags & 0x40 == 0).count()
}

/// The motion record each object reads (None for objects with eval flag 0x40), in walk order.
pub fn record_of(tree: &Tree) -> Vec<Option<usize>> {
    let mut next = 0;
    tree.nodes
        .iter()
        .map(|n| {
            (n.flags & 0x40 == 0).then(|| {
                next += 1;
                next - 1
            })
        })
        .collect()
}

fn run<'a, 'b>(tree: &'a Tree, motion: Option<(&'a Motion<'b>, f32)>, mark: Mark, cap: Option<Capture>) -> Result<Ctx<'a, 'b>, String> {
    let mut ctx = Ctx {
        tree,
        motion,
        record: 0,
        buf: vec![BufV::default(); 0x10000],
        tris: Vec::new(),
        joints: vec![None; tree.nodes.len()],
        mark,
        node: 0,
        tex: None,
        tex_attr: 0,
        cache: Vec::new(),
        cap,
    };
    if !tree.nodes.is_empty() {
        if motion.is_some() {
            ctx.walk_motion(0, &IDENTITY)?;
        } else {
            ctx.walk_static(0, &IDENTITY);
        }
    }
    Ok(ctx)
}

/// Pose the tree (optionally with a motion at a frame): its triangles and object positions.
pub fn build(tree: &Tree, motion: Option<(&Motion, f32)>, mark: Mark) -> Result<Pose, String> {
    let ctx = run(tree, motion, mark, None)?;
    Ok(Pose { tris: ctx.tris, joints: ctx.joints })
}

/// The static pose with each corner traced to the vertex chunks that wrote it (for skinning).
pub fn bind(tree: &Tree) -> Result<Bind, String> {
    let cap = Capture { slot: vec![UNWRITTEN; 0x10000], verts: Vec::new(), corners: Vec::new(), stray_adds: 0 };
    let ctx = run(tree, None, Mark::None, Some(cap))?;
    let cap = ctx.cap.unwrap();
    Ok(Bind { tris: ctx.tris, corners: cap.corners, verts: cap.verts, stray_adds: cap.stray_adds })
}

/// Axis-aligned bounds of the triangles.
pub fn bounds(tris: &[Tri]) -> Option<([f32; 3], [f32; 3])> {
    let mut it = tris.iter().flat_map(|t| t.v.iter().map(|v| v.pos)).filter(|p| p.iter().all(|c| c.is_finite()));
    let first = it.next()?;
    let (mut lo, mut hi) = (first, first);
    for p in it {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    Some((lo, hi))
}
