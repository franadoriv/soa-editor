//! FBX export of a model: its objects as a skeleton, its triangles as one skinned mesh with materials
//! and embedded textures, and motions as animation stacks, in one binary FBX file (`fbx.rs`).
//!
//! Skinning. Polygon chunks read vertex-buffer entries that vertex chunks of one or more objects wrote
//! (`pose.rs`); each entry a triangle reads becomes a control point weighted to those objects. The bind
//! pose is the static walk: a control point sits where the game draws it there (the weighted sum of its
//! contributions) and each object's cluster binds at the object's static world matrix. Linear blend
//! skinning then reproduces the game's sum of weight x matrix x position whenever an entry's
//! contributions coincide in the static pose; `verify` measures how far they do.
//!
//! Motions are baked: each frame of each object's position, rotation (Euler angles in the object's
//! order, XYZ or ZXY, which FBX has as rotation orders) and scale, sampled with the game's
//! interpolation. Keys that a straight line between the kept keys reproduces are dropped, and channels
//! that stay at the bind value get no curve.

use crate::fbx::{self, Node, Prop, name_class, p, s};
use crate::gvr::Texture;
use crate::ninja::motion::{Keys, Motion, Rot};
use crate::ninja::njcm::Tree;
use crate::ninja::pose::{self, IDENTITY, Mark, Mat, UNWRITTEN};
use crate::scene::{LoadedModel, ModelFile};
use std::collections::HashMap;
use std::sync::Arc;

/// Frames per second given to exported motions. [I] The editor plays motions at 30; the game's motion
/// rate is not verified (docs/models.md, open questions).
pub const FPS: f64 = 30.0;
/// Centimetres per game unit declared in the file. [I] A convention, not a fact of the game: the
/// player's model is 17.1 units tall, so 10 cm per unit gives a person's height.
pub const UNIT_CM: f64 = 10.0;
const KTIME_PER_SECOND: f64 = 46_186_158_000.0;
const BAMS: f64 = 360.0 / 65536.0;
const CREATOR: &str = "soa-editor FBX export";

pub struct Input<'a> {
    /// Name of the root object (the skeleton's parent).
    pub name: String,
    pub tree: &'a Tree,
    pub texture_names: &'a [String],
    pub textures: &'a [Option<Arc<Texture>>],
    pub motions: Vec<(String, &'a Motion<'a>)>,
}

/// Position, Euler rotation in degrees (in the object's order) and scale.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs {
    pub pos: [f64; 3],
    pub rot: [f64; 3],
    pub scl: [f64; 3],
}

impl Trs {
    fn channel(&self, ch: usize) -> [f64; 3] {
        match ch {
            0 => self.pos,
            1 => self.rot,
            _ => self.scl,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct MatKey {
    tex: Option<u16>,
    /// Wrap bits of the tiny chunk (0x2000/0x8000 S clamp/mirror, 0x1000/0x4000 T clamp/mirror).
    wrap: u16,
    diffuse: [u8; 4],
    alpha: bool,
}

struct Tri3 {
    cp: [u32; 3],
    uv: [[f32; 2]; 3],
    color: [Option<[u8; 4]>; 3],
    material: u32,
    /// Index of the triangle in the static walk.
    source: usize,
}

pub struct Stack {
    pub name: String,
    pub frames: usize,
    /// [object][frame]
    trs: Vec<Vec<Trs>>,
}

#[derive(Default, Debug, Clone)]
pub struct Stats {
    pub bones: usize,
    pub points: usize,
    pub triangles: usize,
    /// Triangles left out: a corner reads an entry no chunk wrote, or two corners are one vertex.
    pub degenerate: usize,
    pub materials: usize,
    pub textures: usize,
    pub missing_textures: usize,
    /// Control points with more than one object's contribution.
    pub multi_influence: usize,
    /// Largest distance between one entry's contributions in the bind pose (0 when they coincide).
    pub bind_spread: f64,
    /// The same in the pose without motion (the static walk).
    pub static_spread: f64,
    /// Objects whose bind matrix was refitted because shared vertices do not meet in the static pose.
    pub bind_refit: usize,
    /// Control points whose weights do not sum to 1 (more than 0.5/255 off).
    pub weight_sums_off: usize,
    /// Weighted chunks that added to an entry nothing had written.
    pub stray_adds: usize,
    pub stacks: usize,
    /// Radius of the static pose around its bounding-box centre.
    pub radius: f64,
}

pub struct Scene {
    pub name: String,
    parents: Vec<Option<usize>>,
    /// Each object's world matrix in the bind pose (see `bind_matrices`).
    bind: Vec<Mat>,
    /// Each object's transform without motion (the bones' own values).
    rest_trs: Vec<Trs>,
    zxy: Vec<bool>,
    /// Control points and their normals in the bind pose.
    points: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    /// Per control point: (object, weight), weights normalised to sum 1.
    weights: Vec<Vec<(u16, f32)>>,
    /// Per control point: the weights' sum as stored.
    sums: Vec<f32>,
    tris: Vec<Tri3>,
    static_tris: usize,
    materials: Vec<MatKey>,
    pub stacks: Vec<Stack>,
    pub stats: Stats,
}

type M3 = [[f64; 3]; 3];

fn m3(a: &M3, b: &M3) -> M3 {
    let mut m = [[0.0; 3]; 3];
    for (r, row) in m.iter_mut().enumerate() {
        for (c, v) in row.iter_mut().enumerate() {
            *v = a[r][0] * b[0][c] + a[r][1] * b[1][c] + a[r][2] * b[2][c];
        }
    }
    m
}

fn axis(i: usize, deg: f64) -> M3 {
    let (s, c) = deg.to_radians().sin_cos();
    match i {
        0 => [[1.0, 0.0, 0.0], [0.0, c, -s], [0.0, s, c]],
        1 => [[c, 0.0, s], [0.0, 1.0, 0.0], [-s, 0.0, c]],
        _ => [[c, -s, 0.0], [s, c, 0.0], [0.0, 0.0, 1.0]],
    }
}

/// FBX Euler rotation (degrees): order XYZ turns about X, then Y, then Z (Rz·Ry·Rx); ZXY turns about
/// Z, then X, then Y (Ry·Rx·Rz).
fn euler_matrix(r: [f64; 3], zxy: bool) -> M3 {
    let [x, y, z] = [axis(0, r[0]), axis(1, r[1]), axis(2, r[2])];
    if zxy { m3(&m3(&y, &x), &z) } else { m3(&m3(&z, &y), &x) }
}

/// The game's quaternion matrix (pose.rs `quat`), normalised.
fn quat_matrix(q: [f32; 4]) -> M3 {
    let n = q.iter().map(|v| (*v as f64).powi(2)).sum::<f64>().sqrt();
    if n == 0.0 {
        return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    }
    let [x, y, z, w] = q.map(|v| v as f64 / n);
    [
        [1.0 - 2.0 * (y * y + z * z), 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), 1.0 - 2.0 * (x * x + z * z), 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), 1.0 - 2.0 * (x * x + y * y)],
    ]
}

/// Euler angles (degrees) of a rotation matrix in the given order.
fn euler_of(m: &M3, zxy: bool) -> [f64; 3] {
    let (x, y, z) = if zxy {
        let sx = (-m[1][2]).clamp(-1.0, 1.0);
        if sx.abs() < 0.999_999 {
            (sx.asin(), m[0][2].atan2(m[2][2]), m[1][0].atan2(m[1][1]))
        } else {
            (sx.asin(), (-m[2][0]).atan2(m[0][0]), 0.0)
        }
    } else {
        let sy = (-m[2][0]).clamp(-1.0, 1.0);
        if sy.abs() < 0.999_999 {
            (m[2][1].atan2(m[2][2]), sy.asin(), m[1][0].atan2(m[0][0]))
        } else {
            ((-m[1][2]).atan2(m[1][1]), sy.asin(), 0.0)
        }
    };
    [x.to_degrees(), y.to_degrees(), z.to_degrees()]
}

fn near(a: f64, to: f64) -> f64 {
    a + 360.0 * ((to - a) / 360.0).round()
}

/// The Euler triple for the same rotation closest to the previous frame's: the two solutions (the
/// middle angle mirrored) with whole turns added.
fn closest(e: [f64; 3], prev: Option<[f64; 3]>, zxy: bool) -> [f64; 3] {
    let Some(prev) = prev else { return e };
    let alt = if zxy { [180.0 - e[0], e[1] + 180.0, e[2] + 180.0] } else { [e[0] + 180.0, 180.0 - e[1], e[2] + 180.0] };
    let fit = |c: [f64; 3]| {
        let v = [near(c[0], prev[0]), near(c[1], prev[1]), near(c[2], prev[2])];
        let d: f64 = (0..3).map(|i| (v[i] - prev[i]).abs()).sum();
        (v, d)
    };
    let (a, da) = fit(e);
    let (b, db) = fit(alt);
    if db < da { b } else { a }
}

fn deg_norm(a: f64) -> f64 {
    let r = a - 360.0 * (a / 360.0).round();
    if r <= -180.0 { r + 360.0 } else { r }
}

/// An FBX local matrix: translate, rotate in the object's order, scale.
fn fbx_local(t: &Trs, zxy: bool) -> Mat {
    let r = euler_matrix(t.rot, zxy);
    let mut m = [[0.0f32; 4]; 3];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = (r[i][j] * t.scl[j]) as f32;
        }
        m[i][3] = t.pos[i] as f32;
    }
    m
}

fn rot_degrees(r: Rot, zxy: bool) -> [f64; 3] {
    match r {
        Rot::Angles(a) => a.map(|v| v as f64 * BAMS),
        Rot::Quat(q) => euler_of(&quat_matrix(q), zxy),
    }
}

/// Every frame of a motion, per object.
fn bake(tree: &Tree, motion: &Motion, frames: usize) -> Result<Vec<Vec<Trs>>, String> {
    let records = pose::record_of(tree);
    // 16-bit angle keys wrap at half a turn; interpolation takes the short way (fn_80294210)
    let wrap16 = motion.kind & 2 == 0 && motion.kind & 0x20 != 0;
    let mut out = vec![Vec::with_capacity(frames); tree.nodes.len()];
    let mut prev: Vec<Option<[f64; 3]>> = vec![None; tree.nodes.len()];
    for f in 0..frames {
        for (i, n) in tree.nodes.iter().enumerate() {
            let keys = match records[i] {
                Some(r) => motion.sample(r, f as f32)?,
                None => Keys::default(),
            };
            let l = pose::motion_local(n, &keys);
            let rot = match l.rot {
                Rot::Angles(_) => {
                    let d = rot_degrees(l.rot, l.zxy);
                    match prev[i] {
                        Some(p) if wrap16 => [near(d[0], p[0]), near(d[1], p[1]), near(d[2], p[2])],
                        _ => d,
                    }
                }
                Rot::Quat(_) => closest(rot_degrees(l.rot, l.zxy), prev[i], l.zxy),
            };
            prev[i] = Some(rot);
            out[i].push(Trs { pos: l.pos.map(f64::from), rot, scl: l.scl.map(f64::from) });
        }
    }
    // whole turns off each rotation curve so it starts within (-180, 180]
    for track in &mut out {
        for c in 0..3 {
            let shift = track[0].rot[c] - deg_norm(track[0].rot[c]);
            if shift != 0.0 {
                for t in track.iter_mut() {
                    t.rot[c] -= shift;
                }
            }
        }
    }
    Ok(out)
}

fn dist(a: [f32; 3], b: [f32; 3]) -> f64 {
    (0..3).map(|i| ((a[i] - b[i]) as f64).powi(2)).sum::<f64>().sqrt()
}

/// The largest distance between two contributions to one vertex under the given world matrices.
fn apart(m: &[Mat], contrib: &[Vec<pose::Influence>]) -> f64 {
    let mut worst = 0.0f64;
    for c in contrib {
        let first = pose::point(&m[c[0].node as usize], c[0].pos);
        for inf in &c[1..] {
            worst = worst.max(dist(pose::point(&m[inf.node as usize], inf.pos), first));
        }
    }
    worst
}

/// Eigenvector of the largest eigenvalue of a symmetric 4x4 matrix (cyclic Jacobi).
fn top_eigenvector(mut a: [[f64; 4]; 4]) -> [f64; 4] {
    let mut v = [[0.0; 4]; 4];
    for (i, row) in v.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for _ in 0..64 {
        let off: f64 = (0..4).flat_map(|p| (p + 1..4).map(move |q| (p, q))).map(|(p, q)| a[p][q] * a[p][q]).sum();
        if off < 1e-30 {
            break;
        }
        for p in 0..4 {
            for q in p + 1..4 {
                if a[p][q].abs() < 1e-300 {
                    continue;
                }
                let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
                let t = theta.signum() / (theta.abs() + (theta * theta + 1.0).sqrt());
                let c = 1.0 / (t * t + 1.0).sqrt();
                let s = t * c;
                for row in a.iter_mut() {
                    let (kp, kq) = (row[p], row[q]);
                    row[p] = c * kp - s * kq;
                    row[q] = s * kp + c * kq;
                }
                let (upper, lower) = a.split_at_mut(q);
                for (pk, qk) in upper[p].iter_mut().zip(lower[0].iter_mut()) {
                    let (x, y) = (*pk, *qk);
                    *pk = c * x - s * y;
                    *qk = s * x + c * y;
                }
                for row in v.iter_mut() {
                    let (kp, kq) = (row[p], row[q]);
                    row[p] = c * kp - s * kq;
                    row[q] = s * kp + c * kq;
                }
            }
        }
    }
    let best = (0..4).max_by(|&i, &j| a[i][i].total_cmp(&a[j][j])).unwrap();
    [v[0][best], v[1][best], v[2][best], v[3][best]]
}

/// The rotation and translation that best carry `src` onto `dst` (Horn's quaternion method).
fn horn(src: &[[f64; 3]], dst: &[[f64; 3]]) -> (M3, [f64; 3]) {
    let n = src.len() as f64;
    let mean = |pts: &[[f64; 3]]| [0, 1, 2].map(|a| pts.iter().map(|p| p[a]).sum::<f64>() / n);
    let (ca, cb) = (mean(src), mean(dst));
    let mut s = [[0.0; 3]; 3];
    for (a, b) in src.iter().zip(dst) {
        for x in 0..3 {
            for y in 0..3 {
                s[x][y] += (a[x] - ca[x]) * (b[y] - cb[y]);
            }
        }
    }
    let [[sxx, sxy, sxz], [syx, syy, syz], [szx, szy, szz]] = s;
    let q = top_eigenvector([
        [sxx + syy + szz, syz - szy, szx - sxz, sxy - syx],
        [syz - szy, sxx - syy - szz, sxy + syx, szx + sxz],
        [szx - sxz, sxy + syx, -sxx + syy - szz, syz + szy],
        [sxy - syx, szx + sxz, syz + szy, -sxx - syy + szz],
    ]);
    let [w, x, y, z] = q;
    let r = [
        [w * w + x * x - y * y - z * z, 2.0 * (x * y - w * z), 2.0 * (x * z + w * y)],
        [2.0 * (x * y + w * z), w * w - x * x + y * y - z * z, 2.0 * (y * z - w * x)],
        [2.0 * (x * z - w * y), 2.0 * (y * z + w * x), w * w - x * x - y * y + z * z],
    ];
    let t = [0, 1, 2].map(|i| cb[i] - (r[i][0] * ca[0] + r[i][1] * ca[1] + r[i][2] * ca[2]));
    (r, t)
}

/// Whether points span more than a line (a rotation can be fitted to them).
fn spans_plane(pts: &[[f64; 3]]) -> bool {
    let n = pts.len() as f64;
    let c = [0, 1, 2].map(|a| pts.iter().map(|p| p[a]).sum::<f64>() / n);
    let d: Vec<[f64; 3]> = pts.iter().map(|p| [p[0] - c[0], p[1] - c[1], p[2] - c[2]]).collect();
    let len2 = |v: &[f64; 3]| v[0] * v[0] + v[1] * v[1] + v[2] * v[2];
    let Some(far) = d.iter().copied().max_by(|a, b| len2(a).total_cmp(&len2(b))) else { return false };
    let l = len2(&far);
    l > 0.0
        && d.iter().any(|v| {
            let x = [v[1] * far[2] - v[2] * far[1], v[2] * far[0] - v[0] * far[2], v[0] * far[1] - v[1] * far[0]];
            len2(&x) > 1e-8 * l * l
        })
}

/// Object `base`'s matrix moved rigidly so that its vertices (`pairs`: position in the object's space,
/// target position in the world) land on their targets; its own scale is kept. With fewer than three
/// non-collinear vertices only the translation is fitted.
fn fit(base: &Mat, pairs: &[([f32; 3], [f64; 3])]) -> Mat {
    let col = |c: usize| (0..3).map(|r| (base[r][c] as f64).powi(2)).sum::<f64>().sqrt();
    let mut s = [col(0), col(1), col(2)];
    let det = base[0][0] * (base[1][1] * base[2][2] - base[1][2] * base[2][1]) - base[0][1] * (base[1][0] * base[2][2] - base[1][2] * base[2][0])
        + base[0][2] * (base[1][0] * base[2][1] - base[1][1] * base[2][0]);
    if det < 0.0 {
        s[0] = -s[0];
    }
    let src: Vec<[f64; 3]> = pairs.iter().map(|(p, _)| [p[0] as f64 * s[0], p[1] as f64 * s[1], p[2] as f64 * s[2]]).collect();
    let dst: Vec<[f64; 3]> = pairs.iter().map(|(_, q)| *q).collect();
    let (r, t) = if spans_plane(&src) {
        horn(&src, &dst)
    } else {
        let r: M3 = [0, 1, 2].map(|i| [0, 1, 2].map(|j| base[i][j] as f64 / s[j]));
        let n = src.len() as f64;
        let t = [0, 1, 2].map(|i| src.iter().zip(&dst).map(|(a, b)| b[i] - (r[i][0] * a[0] + r[i][1] * a[1] + r[i][2] * a[2])).sum::<f64>() / n);
        (r, t)
    };
    let mut m = [[0.0f32; 4]; 3];
    for i in 0..3 {
        for j in 0..3 {
            m[i][j] = (r[i][j] * s[j]) as f32;
        }
        m[i][3] = t[i] as f32;
    }
    m
}

/// World matrices for the bind pose, how many objects were refitted, and the contributions' spread in
/// the static pose.
///
/// The start is the static walk's matrices. An object whose vertices no other object shares can bind
/// at any invertible matrix, so where its scales are under 0.01 (effects that grow from almost nothing
/// have scales like 1e-5 without motion) they are taken as 1: a vertex bound at such a scale keeps too
/// few significant digits in 32-bit floats. Where contributions to a shared vertex do not meet in the
/// static pose (some battle models were bound in another pose), the objects are refitted: objects that
/// share vertices form groups; the first object of a group keeps its matrix, then each other object,
/// the one most tied to objects already placed first, gets the rigid motion that best carries its
/// shared vertices onto theirs. The refit is kept only when it brings them closer.
fn bind_matrices(tree: &Tree, rest_locals: &[pose::Local], contrib: &[Vec<pose::Influence>]) -> (Vec<Mat>, usize, f64) {
    let rest = pose::globals(tree, rest_locals);
    let static_spread = apart(&rest, contrib);
    let safe: Vec<pose::Local> = rest_locals
        .iter()
        .map(|l| {
            let mut l = *l;
            for s in &mut l.scl {
                if s.abs() < 1e-2 {
                    *s = 1.0;
                }
            }
            l
        })
        .collect();
    let safe = pose::globals(tree, &safe);
    let n = rest.len();
    // links[j]: (other object, position in j's space, position in the other's space) per shared vertex
    type Link = (usize, [f32; 3], [f32; 3]);
    let mut links: Vec<Vec<Link>> = vec![Vec::new(); n];
    for c in contrib {
        for a in c {
            for b in c {
                if a.node != b.node {
                    links[a.node as usize].push((b.node as usize, a.pos, b.pos));
                }
            }
        }
    }
    let det = |m: &Mat| {
        (m[0][0] * (m[1][1] * m[2][2] - m[1][2] * m[2][1]) - m[0][1] * (m[1][0] * m[2][2] - m[1][2] * m[2][0])
            + m[0][2] * (m[1][0] * m[2][1] - m[1][1] * m[2][0])) as f64
    };
    let base: Vec<Mat> = (0..n).map(|j| if !links[j].is_empty() && det(&rest[j]).abs() > 1e-6 { rest[j] } else { safe[j] }).collect();
    let size = contrib.iter().flatten().map(|i| dist(pose::point(&base[i.node as usize], i.pos), [0.0; 3])).fold(1.0, f64::max);
    let before = apart(&base, contrib);
    if before <= 1e-5 * size {
        return (base, 0, static_spread);
    }
    let mut placed: Vec<bool> = links.iter().map(Vec::is_empty).collect();
    let mut bind = base.clone();
    loop {
        let ties = |j: usize| links[j].iter().filter(|l| placed[l.0]).count();
        let Some(j) = (0..n).filter(|&j| !placed[j]).max_by_key(|&j| (ties(j), std::cmp::Reverse(j))) else { break };
        if ties(j) > 0 {
            let pairs: Vec<([f32; 3], [f64; 3])> =
                links[j].iter().filter(|l| placed[l.0]).map(|(i, pj, pi)| (*pj, pose::point(&bind[*i], *pi).map(f64::from))).collect();
            bind[j] = fit(&base[j], &pairs);
        }
        // with no ties, j starts a new group and keeps its matrix
        placed[j] = true;
    }
    // Placing objects one after another carries each fit's error down the chain; refit every object
    // against all of its neighbours a few times (the first object of each group stays).
    let anchors: Vec<bool> = {
        let mut seen = vec![false; n];
        let mut a = vec![false; n];
        for j in 0..n {
            if links[j].is_empty() || seen[j] {
                continue;
            }
            a[j] = true;
            let mut stack = vec![j];
            seen[j] = true;
            while let Some(k) = stack.pop() {
                for l in &links[k] {
                    if !seen[l.0] {
                        seen[l.0] = true;
                        stack.push(l.0);
                    }
                }
            }
        }
        a
    };
    let mut best = (apart(&bind, contrib), bind.clone());
    for _ in 0..8 {
        for j in 0..n {
            if links[j].is_empty() || anchors[j] {
                continue;
            }
            let pairs: Vec<([f32; 3], [f64; 3])> = links[j].iter().map(|(i, pj, pi)| (*pj, pose::point(&bind[*i], *pi).map(f64::from))).collect();
            bind[j] = fit(&base[j], &pairs);
        }
        let now = apart(&bind, contrib);
        if now < best.0 {
            best = (now, bind.clone());
        }
    }
    let bind = best.1;
    let after = best.0;
    if after < before {
        let moved = (0..n).filter(|&j| bind[j] != base[j]).count();
        (bind, moved, static_spread)
    } else {
        (base, 0, static_spread)
    }
}

pub fn build(input: &Input) -> Result<Scene, String> {
    let tree = input.tree;
    let rest_locals: Vec<pose::Local> = tree.nodes.iter().map(pose::rest_local).collect();
    let rest_trs: Vec<Trs> = rest_locals
        .iter()
        .map(|l| Trs { pos: l.pos.map(f64::from), rot: rot_degrees(l.rot, l.zxy).map(deg_norm), scl: l.scl.map(f64::from) })
        .collect();
    let zxy: Vec<bool> = tree.nodes.iter().map(|n| n.flags & 0x20 != 0).collect();
    let walk = pose::bind(tree)?;
    let mut stats = Stats { bones: tree.nodes.len(), stray_adds: walk.stray_adds, ..Default::default() };

    // control points: the buffer vertices that triangles read, each with its contributions
    let mut cp_of: HashMap<u32, u32> = HashMap::new();
    let mut contrib: Vec<Vec<pose::Influence>> = Vec::new();
    let mut tris = Vec::new();
    let mut materials: Vec<MatKey> = Vec::new();
    let mut mat_index: HashMap<MatKey, u32> = HashMap::new();
    for (t, (tri, c)) in walk.tris.iter().zip(&walk.corners).enumerate() {
        if c.contains(&UNWRITTEN) || c[0] == c[1] || c[1] == c[2] || c[0] == c[2] {
            stats.degenerate += 1;
            continue;
        }
        let mut cp = [0u32; 3];
        for k in 0..3 {
            cp[k] = *cp_of.entry(c[k]).or_insert_with(|| {
                contrib.push(walk.verts[c[k] as usize].infl.clone());
                (contrib.len() - 1) as u32
            });
        }
        let key = MatKey {
            tex: tri.tex,
            wrap: if tri.tex.is_some() { tri.tex_attr & 0xF000 } else { 0 },
            diffuse: tri.diffuse,
            alpha: tri.alpha,
        };
        let material = *mat_index.entry(key).or_insert_with(|| {
            materials.push(key);
            (materials.len() - 1) as u32
        });
        tris.push(Tri3 { cp, uv: tri.v.map(|v| [v.uv[0], 1.0 - v.uv[1]]), color: tri.v.map(|v| v.color), material, source: t });
    }

    let (bind, refit, static_spread) = bind_matrices(tree, &rest_locals, &contrib);
    stats.bind_refit = refit;
    stats.static_spread = static_spread;
    let mut points: Vec<[f32; 3]> = Vec::with_capacity(contrib.len());
    let mut normals: Vec<[f32; 3]> = Vec::with_capacity(contrib.len());
    let mut weights: Vec<Vec<(u16, f32)>> = Vec::with_capacity(contrib.len());
    let mut sums: Vec<f32> = Vec::with_capacity(contrib.len());
    for infl in &contrib {
        let mut by_node: Vec<(u16, f32)> = Vec::new();
        for inf in infl {
            match by_node.iter_mut().find(|e| e.0 == inf.node) {
                Some(e) => e.1 += inf.weight,
                None => by_node.push((inf.node, inf.weight)),
            }
        }
        if by_node.len() > 1 {
            stats.multi_influence += 1;
        }
        // Weights need not sum to 1 (two halves stored as 127/255 each, say): the game's buffer
        // keeps the plain sum, standard skinning normalises. The bind vertex is the normalised sum
        // and `verify` compares with the game's sum over the same total.
        let total: f32 = by_node.iter().map(|e| e.1).sum();
        if (total - 1.0).abs() > 0.5 / 255.0 {
            stats.weight_sums_off += 1;
        }
        let scale = if total > 0.0 { 1.0 / total as f64 } else { 1.0 };
        if total > 0.0 {
            for e in &mut by_node {
                e.1 /= total;
            }
        }
        let (mut p, mut nrm) = ([0.0f64; 3], [0.0f64; 3]);
        for inf in infl {
            let q = pose::point(&bind[inf.node as usize], inf.pos);
            let n = inf.nrm.map(|n| pose::vector(&bind[inf.node as usize], n)).unwrap_or([0.0, 1.0, 0.0]);
            for a in 0..3 {
                p[a] += inf.weight as f64 * q[a] as f64 * scale;
                nrm[a] += inf.weight as f64 * n[a] as f64;
            }
        }
        let l = (nrm[0] * nrm[0] + nrm[1] * nrm[1] + nrm[2] * nrm[2]).sqrt();
        normals.push(if l > 1e-12 { nrm.map(|c| (c / l) as f32) } else { [0.0, 1.0, 0.0] });
        points.push(p.map(|x| x as f32));
        weights.push(by_node);
        sums.push(total);
    }
    stats.bind_spread = apart(&bind, &contrib);
    if let Some(first) = points.first() {
        let (mut lo, mut hi) = (*first, *first);
        for q in &points {
            for a in 0..3 {
                lo[a] = lo[a].min(q[a]);
                hi[a] = hi[a].max(q[a]);
            }
        }
        let c = [0, 1, 2].map(|a| (lo[a] + hi[a]) as f64 / 2.0);
        stats.radius = points.iter().map(|q| (0..3).map(|a| (q[a] as f64 - c[a]).powi(2)).sum::<f64>().sqrt()).fold(0.0, f64::max);
    }
    stats.points = points.len();
    stats.triangles = tris.len();
    stats.materials = materials.len();
    let mut ids: Vec<u16> = materials.iter().filter_map(|m| m.tex).collect();
    ids.sort_unstable();
    ids.dedup();
    let present = |t: &u16| input.textures.get(*t as usize).is_some_and(|x| x.is_some());
    stats.textures = ids.iter().filter(|t| present(t)).count();
    stats.missing_textures = ids.len() - stats.textures;

    let mut stacks = Vec::new();
    for (name, motion) in &input.motions {
        let frames = (motion.frames as usize).max(1);
        stacks.push(Stack { name: name.clone(), frames, trs: bake(tree, motion, frames)? });
    }
    stats.stacks = stacks.len();
    Ok(Scene {
        name: input.name.clone(),
        parents: tree.parents(),
        bind,
        rest_trs,
        zxy,
        points,
        normals,
        weights,
        sums,
        tris,
        static_tris: walk.tris.len(),
        materials,
        stacks,
        stats,
    })
}

/// The values of one channel (0 position, 1 rotation, 2 scale) of one object over a stack, or None
/// when it stays at the bind value.
fn channel_curves(track: &[Trs], bind: &Trs, ch: usize) -> Option<[Vec<f64>; 3]> {
    let b = bind.channel(ch);
    let same = track.iter().all(|t| {
        let v = t.channel(ch);
        (0..3).all(|i| if ch == 1 { deg_norm(v[i] - b[i]).abs() <= 1e-5 } else { (v[i] - b[i]).abs() <= 1e-6 * b[i].abs().max(1.0) })
    });
    if same {
        return None;
    }
    Some([0, 1, 2].map(|i| track.iter().map(|t| t.channel(ch)[i]).collect()))
}

/// Indices of the keys to keep: a key goes when a straight line between its kept neighbours passes
/// within `eps` of it and of every key dropped between them.
fn reduce(v: &[f64], eps: f64) -> Vec<usize> {
    let n = v.len();
    if n <= 2 {
        return (0..n).collect();
    }
    let mut keep = vec![0];
    let mut a = 0;
    let mut j = 2;
    while j < n {
        let fits = (a + 1..j).all(|i| {
            let t = (i - a) as f64 / (j - a) as f64;
            (v[a] + t * (v[j] - v[a]) - v[i]).abs() <= eps
        });
        if fits {
            j += 1;
        } else {
            a = j - 1;
            keep.push(a);
            j = a + 2;
        }
    }
    keep.push(n - 1);
    keep
}

/// Indices of the keys to keep when only keys inside a run of equal values (within `eps`) may go.
fn reduce_flat(v: &[f64], eps: f64) -> Vec<usize> {
    let n = v.len();
    (0..n).filter(|&i| i == 0 || i + 1 == n || (v[i] - v[i - 1]).abs() > eps || (v[i + 1] - v[i]).abs() > eps).collect()
}

fn ktime(frame: usize) -> i64 {
    (frame as f64 * KTIME_PER_SECOND / FPS).round() as i64
}

fn mat16(m: &Mat) -> Prop {
    let mut v = Vec::with_capacity(16);
    for c in 0..4 {
        for row in m {
            v.push(row[c] as f64);
        }
        v.push(if c == 3 { 1.0 } else { 0.0 });
    }
    Prop::F64s(v)
}

fn png_bytes(t: &Texture) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, t.width as u32, t.height as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&t.rgba)).map_err(|e| e.to_string())?;
    Ok(out)
}

fn vec3(v: [f64; 3]) -> Vec<Prop> {
    v.iter().map(|&x| Prop::F64(x)).collect()
}

struct Out {
    next: i64,
    objects: Node,
    conns: Node,
}

impl Out {
    fn id(&mut self) -> i64 {
        self.next += 1;
        self.next
    }
    fn obj(&mut self, kind: &str, id: i64, name: &str, class: &str, sub: &str) -> &mut Node {
        self.objects.add(Node::new(kind, vec![Prop::I64(id), name_class(name, class), s(sub)]))
    }
    fn oo(&mut self, child: i64, parent: i64) {
        self.conns.add(Node::new("C", vec![s("OO"), Prop::I64(child), Prop::I64(parent)]));
    }
    fn op(&mut self, child: i64, parent: i64, prop: &str) {
        self.conns.add(Node::new("C", vec![s("OP"), Prop::I64(child), Prop::I64(parent), s(prop)]));
    }
}

const CHANNELS: [(&str, &str); 3] = [("T", "Lcl Translation"), ("R", "Lcl Rotation"), ("S", "Lcl Scaling")];

/// One object's curves in a stack: position, rotation and scale, each X, Y, Z (None: no curve).
type ObjectCurves = [Option<[Vec<f64>; 3]>; 3];

/// The third word of every key's attribute data, as Blender's exporter writes it.
#[allow(clippy::excessive_precision)]
const KEY_ATTR_WORD: f32 = 9.419963346924634e-30;

/// The FBX file. `file_name` goes into the document's URL properties.
pub fn encode(scene: &Scene, input: &Input, file_name: &str) -> Result<Vec<u8>, String> {
    let mut o = Out { next: 1_000_000, objects: Node::new("Objects", vec![]), conns: Node::new("Connections", vec![]) };
    let nodes = scene.rest_trs.len();

    // which channels some stack animates, to flag them animated ("A+")
    let mut curves: Vec<Vec<ObjectCurves>> = Vec::new();
    let mut animated = vec![[false; 3]; nodes];
    for st in &scene.stacks {
        let per: Vec<ObjectCurves> =
            (0..nodes).map(|i| [0, 1, 2].map(|ch| channel_curves(&st.trs[i], &scene.rest_trs[i], ch))).collect();
        for (i, c) in per.iter().enumerate() {
            for ch in 0..3 {
                animated[i][ch] |= c[ch].is_some();
            }
        }
        curves.push(per);
    }

    // skeleton: a root object, then one limb node per game object
    let root = o.id();
    {
        let attr = o.id();
        o.obj("NodeAttribute", attr, &scene.name, "NodeAttribute", "Null").value("TypeFlags", s("Null"));
        let m = o.obj("Model", root, &scene.name, "Model", "Null");
        m.value("Version", Prop::I32(232));
        m.add(Node::new("Properties70", vec![])).add(p("InheritType", "enum", "", "", vec![Prop::I32(1)]));
        m.value("Shading", Prop::Bool(true));
        m.value("Culling", s("CullingOff"));
        o.oo(root, 0);
        o.oo(attr, root);
    }
    let mut bone = Vec::with_capacity(nodes);
    for (i, anim) in animated.iter().enumerate() {
        let id = o.id();
        bone.push(id);
        let name = format!("obj_{i:03}");
        let attr = o.id();
        o.obj("NodeAttribute", attr, &name, "NodeAttribute", "LimbNode").value("TypeFlags", s("Skeleton"));
        let t = scene.rest_trs[i];
        let m = o.obj("Model", id, &name, "Model", "LimbNode");
        m.value("Version", Prop::I32(232));
        let props = m.add(Node::new("Properties70", vec![]));
        props.add(p("RotationOrder", "enum", "", "", vec![Prop::I32(if scene.zxy[i] { 4 } else { 0 })]));
        props.add(p("RotationActive", "bool", "", "", vec![Prop::I32(1)]));
        props.add(p("InheritType", "enum", "", "", vec![Prop::I32(1)]));
        props.add(p("DefaultAttributeIndex", "int", "Integer", "", vec![Prop::I32(0)]));
        for (ch, (_, prop)) in CHANNELS.iter().enumerate() {
            let flags = if anim[ch] { "A+" } else { "A" };
            props.add(p(prop, prop, "", flags, vec3(t.channel(ch))));
        }
        m.value("Shading", Prop::Bool(true));
        m.value("Culling", s("CullingOff"));
        o.oo(attr, id);
        o.oo(id, match scene.parents[i] {
            Some(pa) => bone[pa],
            None => root,
        });
    }

    // the mesh, its materials and textures, its skin
    let mut mesh_model = None;
    if !scene.tris.is_empty() {
        let mesh = o.id();
        mesh_model = Some(mesh);
        let geo = o.id();
        let mesh_name = format!("{}_mesh", scene.name);
        {
            let g = o.obj("Geometry", geo, &mesh_name, "Geometry", "Mesh");
            g.add(Node::new("Properties70", vec![]));
            g.value("GeometryVersion", Prop::I32(124));
            g.value("Vertices", Prop::F64s(scene.points.iter().flat_map(|q| q.map(f64::from)).collect()));
            let idx: Vec<i32> = scene.tris.iter().flat_map(|t| [t.cp[0] as i32, t.cp[1] as i32, !(t.cp[2] as i32)]).collect();
            g.value("PolygonVertexIndex", Prop::I32s(idx));
            let mut layer = Node::new("Layer", vec![Prop::I32(0)]);
            layer.value("Version", Prop::I32(100));
            let mut element = |kind: &str| {
                let e = layer.add(Node::new("LayerElement", vec![]));
                e.value("Type", s(kind));
                e.value("TypedIndex", Prop::I32(0));
            };
            let n = g.add(Node::new("LayerElementNormal", vec![Prop::I32(0)]));
            n.value("Version", Prop::I32(101));
            n.value("Name", s(""));
            n.value("MappingInformationType", s("ByPolygonVertex"));
            n.value("ReferenceInformationType", s("Direct"));
            n.value("Normals", Prop::F64s(scene.tris.iter().flat_map(|t| t.cp.iter().flat_map(|&c| scene.normals[c as usize].map(f64::from))).collect()));
            element("LayerElementNormal");
            // UVs and colours are shared through an index (many corners repeat them)
            let mut uv_index: HashMap<[u32; 2], i32> = HashMap::new();
            let (mut uvs, mut uvi) = (Vec::new(), Vec::new());
            for t in &scene.tris {
                for uv in &t.uv {
                    let k = uv.map(f32::to_bits);
                    let i = *uv_index.entry(k).or_insert_with(|| {
                        uvs.extend(uv.map(f64::from));
                        (uvs.len() / 2 - 1) as i32
                    });
                    uvi.push(i);
                }
            }
            let u = g.add(Node::new("LayerElementUV", vec![Prop::I32(0)]));
            u.value("Version", Prop::I32(101));
            u.value("Name", s("UVMap"));
            u.value("MappingInformationType", s("ByPolygonVertex"));
            u.value("ReferenceInformationType", s("IndexToDirect"));
            u.value("UV", Prop::F64s(uvs));
            u.value("UVIndex", Prop::I32s(uvi));
            element("LayerElementUV");
            if scene.tris.iter().any(|t| t.color.iter().any(Option::is_some)) {
                let mut col_index: HashMap<[u8; 4], i32> = HashMap::new();
                let (mut cols, mut coli) = (Vec::new(), Vec::new());
                for t in &scene.tris {
                    for c in &t.color {
                        let c = c.unwrap_or([255; 4]);
                        let i = *col_index.entry(c).or_insert_with(|| {
                            cols.extend(c.map(|x| x as f64 / 255.0));
                            (cols.len() / 4 - 1) as i32
                        });
                        coli.push(i);
                    }
                }
                let c = g.add(Node::new("LayerElementColor", vec![Prop::I32(0)]));
                c.value("Version", Prop::I32(101));
                c.value("Name", s("Color"));
                c.value("MappingInformationType", s("ByPolygonVertex"));
                c.value("ReferenceInformationType", s("IndexToDirect"));
                c.value("Colors", Prop::F64s(cols));
                c.value("ColorIndex", Prop::I32s(coli));
                element("LayerElementColor");
            }
            let mm = g.add(Node::new("LayerElementMaterial", vec![Prop::I32(0)]));
            mm.value("Version", Prop::I32(101));
            mm.value("Name", s(""));
            mm.value("MappingInformationType", s("ByPolygon"));
            mm.value("ReferenceInformationType", s("IndexToDirect"));
            mm.value("Materials", Prop::I32s(scene.tris.iter().map(|t| t.material as i32).collect()));
            element("LayerElementMaterial");
            g.add(layer);
        }
        {
            let m = o.obj("Model", mesh, &mesh_name, "Model", "Mesh");
            m.value("Version", Prop::I32(232));
            let props = m.add(Node::new("Properties70", vec![]));
            props.add(p("InheritType", "enum", "", "", vec![Prop::I32(1)]));
            props.add(p("DefaultAttributeIndex", "int", "Integer", "", vec![Prop::I32(0)]));
            m.value("Shading", Prop::Bool(true));
            m.value("Culling", s("CullingOff"));
        }
        o.oo(mesh, 0);
        o.oo(geo, mesh);

        // materials, connected in index order (the material layer indexes this order)
        let mut videos: HashMap<u16, i64> = HashMap::new();
        let mut textures: HashMap<(u16, u16), i64> = HashMap::new();
        let mut used_names: HashMap<String, u16> = HashMap::new();
        for (mi, key) in scene.materials.iter().enumerate() {
            let id = o.id();
            let tex_name = key.tex.map(|t| input.texture_names.get(t as usize).cloned().unwrap_or_else(|| format!("tex{t}")));
            let name = match &tex_name {
                Some(n) => format!("mat{mi:02}_{n}"),
                None => format!("mat{mi:02}"),
            };
            let d = key.diffuse.map(|c| c as f64 / 255.0);
            {
                let m = o.obj("Material", id, &name, "Material", "");
                m.value("Version", Prop::I32(102));
                m.value("ShadingModel", s("lambert"));
                m.value("MultiLayer", Prop::I32(0));
                let props = m.add(Node::new("Properties70", vec![]));
                props.add(p("DiffuseColor", "Color", "", "A", vec3([d[0], d[1], d[2]])));
                props.add(p("DiffuseFactor", "Number", "", "A", vec![Prop::F64(1.0)]));
                props.add(p("AmbientColor", "Color", "", "A", vec3([0.0; 3])));
                props.add(p("EmissiveColor", "Color", "", "A", vec3([0.0; 3])));
                props.add(p("TransparencyFactor", "Number", "", "A", vec![Prop::F64(1.0 - d[3])]));
                props.add(p("Opacity", "double", "Number", "", vec![Prop::F64(d[3])]));
            }
            o.oo(id, mesh);
            let Some(t) = key.tex else { continue };
            // a texture this file does not carry leaves the material untextured (counted in build)
            let Some(image) = input.textures.get(t as usize).and_then(|x| x.as_ref()) else { continue };
            let tid = match textures.get(&(t, key.wrap)) {
                Some(&tid) => tid,
                None => {
                    let base = tex_name.clone().unwrap_or_default();
                    // texture names give the embedded file names; keep them unique
                    let file = match used_names.get(&base) {
                        Some(&other) if other != t => format!("{base}_{t}.png"),
                        _ => format!("{base}.png"),
                    };
                    used_names.entry(base.clone()).or_insert(t);
                    let vid = match videos.get(&t) {
                        Some(&v) => v,
                        None => {
                            let v = o.id();
                            let content = png_bytes(image)?;
                            let vn = o.obj("Video", v, &base, "Video", "Clip");
                            vn.value("Type", s("Clip"));
                            vn.add(Node::new("Properties70", vec![])).add(p("Path", "KString", "XRefUrl", "", vec![s(&file)]));
                            vn.value("UseMipMap", Prop::I32(0));
                            vn.value("Filename", s(&file));
                            vn.value("RelativeFilename", s(&file));
                            vn.value("Content", Prop::Raw(content));
                            videos.insert(t, v);
                            v
                        }
                    };
                    let tid = o.id();
                    // FBX wraps repeat (0) or clamp (1); mirrored repeat is exported as repeat
                    let wrap_u = if key.wrap & 0x2000 != 0 { 1 } else { 0 };
                    let wrap_v = if key.wrap & 0x1000 != 0 { 1 } else { 0 };
                    let tn = o.obj("Texture", tid, &base, "Texture", "");
                    tn.value("Type", s("TextureVideoClip"));
                    tn.value("Version", Prop::I32(202));
                    tn.add(Node::new("TextureName", vec![name_class(&base, "Texture")]));
                    let props = tn.add(Node::new("Properties70", vec![]));
                    props.add(p("UseMaterial", "bool", "", "", vec![Prop::I32(1)]));
                    props.add(p("WrapModeU", "enum", "", "", vec![Prop::I32(wrap_u)]));
                    props.add(p("WrapModeV", "enum", "", "", vec![Prop::I32(wrap_v)]));
                    tn.add(Node::new("Media", vec![name_class(&base, "Video")]));
                    tn.value("FileName", s(&file));
                    tn.value("RelativeFilename", s(&file));
                    tn.add(Node::new("ModelUVTranslation", vec![Prop::F64(0.0), Prop::F64(0.0)]));
                    tn.add(Node::new("ModelUVScaling", vec![Prop::F64(1.0), Prop::F64(1.0)]));
                    tn.value("Texture_Alpha_Source", s(if key.alpha { "Alpha_Black" } else { "None" }));
                    tn.add(Node::new("Cropping", vec![Prop::I32(0), Prop::I32(0), Prop::I32(0), Prop::I32(0)]));
                    o.oo(vid, tid);
                    textures.insert((t, key.wrap), tid);
                    tid
                }
            };
            o.op(tid, id, "DiffuseColor");
            if key.alpha {
                o.op(tid, id, "TransparentColor");
            }
        }

        // skin: one cluster per object, bound at its static world matrix
        let skin = o.id();
        {
            let sk = o.obj("Deformer", skin, &scene.name, "Deformer", "Skin");
            sk.value("Version", Prop::I32(101));
            sk.value("Link_DeformAcuracy", Prop::F64(50.0));
        }
        o.oo(skin, geo);
        let mut per_bone: Vec<(Vec<i32>, Vec<f64>)> = vec![(Vec::new(), Vec::new()); nodes];
        for (cp, ws) in scene.weights.iter().enumerate() {
            for &(n, w) in ws {
                per_bone[n as usize].0.push(cp as i32);
                per_bone[n as usize].1.push(w as f64);
            }
        }
        for (i, (idx, ws)) in per_bone.into_iter().enumerate() {
            let cl = o.id();
            let inv = pose::inverse(&scene.bind[i]).unwrap_or(IDENTITY);
            let c = o.obj("Deformer", cl, &format!("obj_{i:03}"), "SubDeformer", "Cluster");
            c.value("Version", Prop::I32(100));
            c.add(Node::new("UserData", vec![s(""), s("")]));
            if !idx.is_empty() {
                c.value("Indexes", Prop::I32s(idx));
                c.value("Weights", Prop::F64s(ws));
            }
            // Transform is the mesh relative to the bone at bind time (the mesh sits at the origin)
            c.value("Transform", mat16(&inv));
            c.value("TransformLink", mat16(&scene.bind[i]));
            c.value("TransformAssociateModel", mat16(&IDENTITY));
            o.oo(cl, skin);
            o.oo(bone[i], cl);
        }
    }

    // bind pose
    {
        let pose_id = o.id();
        let count = nodes + 1 + usize::from(mesh_model.is_some());
        let mut entries: Vec<(i64, Mat)> = vec![(root, IDENTITY)];
        if let Some(m) = mesh_model {
            entries.push((m, IDENTITY));
        }
        entries.extend(bone.iter().zip(&scene.bind).map(|(&b, m)| (b, *m)));
        let pn = o.obj("Pose", pose_id, &scene.name, "Pose", "BindPose");
        pn.value("Type", s("BindPose"));
        pn.value("Version", Prop::I32(100));
        pn.value("NbPoseNodes", Prop::I32(count as i32));
        for (id, m) in entries {
            let e = pn.add(Node::new("PoseNode", vec![]));
            e.value("Node", Prop::I64(id));
            e.value("Matrix", mat16(&m));
        }
    }

    // motions
    let mut takes = Node::new("Takes", vec![]);
    takes.value("Current", s(""));
    let mut longest = 0;
    for (si, st) in scene.stacks.iter().enumerate() {
        let stack = o.id();
        let layer = o.id();
        let stop = ktime(st.frames - 1);
        longest = longest.max(stop);
        {
            let sn = o.obj("AnimationStack", stack, &st.name, "AnimStack", "");
            let props = sn.add(Node::new("Properties70", vec![]));
            for k in ["LocalStart", "ReferenceStart"] {
                props.add(p(k, "KTime", "Time", "", vec![Prop::I64(0)]));
            }
            for k in ["LocalStop", "ReferenceStop"] {
                props.add(p(k, "KTime", "Time", "", vec![Prop::I64(stop)]));
            }
        }
        o.obj("AnimationLayer", layer, "BaseLayer", "AnimLayer", "");
        o.oo(layer, stack);
        let times: Vec<i64> = (0..st.frames).map(ktime).collect();
        for (i, per) in curves[si].iter().enumerate() {
            for (ch, values) in per.iter().enumerate() {
                let Some(values) = values else { continue };
                let cn = o.id();
                {
                    let n = o.obj("AnimationCurveNode", cn, CHANNELS[ch].0, "AnimCurveNode", "");
                    let props = n.add(Node::new("Properties70", vec![]));
                    for (c, axis) in ["d|X", "d|Y", "d|Z"].iter().enumerate() {
                        props.add(p(axis, "Number", "", "A", vec![Prop::F64(values[c][0])]));
                    }
                }
                o.oo(cn, layer);
                o.op(cn, bone[i], CHANNELS[ch].1);
                for (c, axis) in ["d|X", "d|Y", "d|Z"].iter().enumerate() {
                    let v = &values[c];
                    let peak = v.iter().fold(1.0f64, |m, x| m.max(x.abs()));
                    // Importers that turn Euler keys into quaternions (Blender) interpolate those, so a
                    // rotation key goes only inside a run where the angle does not change.
                    let keep = if ch == 1 { reduce_flat(v, 1e-4) } else { reduce(v, 1e-5 * peak) };
                    let cv = o.id();
                    let n = o.obj("AnimationCurve", cv, "", "AnimCurve", "");
                    n.value("Default", Prop::F64(v[0]));
                    n.value("KeyVer", Prop::I32(4008));
                    n.value("KeyTime", Prop::I64s(keep.iter().map(|&k| times[k]).collect()));
                    n.value("KeyValueFloat", Prop::F32s(keep.iter().map(|&k| v[k] as f32).collect()));
                    // linear interpolation (Blender's exporter writes the same flags)
                    n.value("KeyAttrFlags", Prop::I32s(vec![0x4 | 0x100 | 0x2000 | 0x4000]));
                    n.value("KeyAttrDataFloat", Prop::F32s(vec![0.0, 0.0, KEY_ATTR_WORD, 0.0]));
                    n.value("KeyAttrRefCount", Prop::I32s(vec![keep.len() as i32]));
                    o.op(cv, cn, axis);
                }
            }
        }
        let take = takes.add(Node::new("Take", vec![s(&st.name)]));
        take.value("FileName", s(&format!("{}.tak", st.name)));
        take.add(Node::new("LocalTime", vec![Prop::I64(0), Prop::I64(stop)]));
        take.add(Node::new("ReferenceTime", vec![Prop::I64(0), Prop::I64(stop)]));
    }

    // header, settings, document, definitions
    let mut header = Node::new("FBXHeaderExtension", vec![]);
    header.value("FBXHeaderVersion", Prop::I32(1003));
    header.value("FBXVersion", Prop::I32(fbx::VERSION as i32));
    header.value("EncryptionType", Prop::I32(0));
    {
        let ts = header.add(Node::new("CreationTimeStamp", vec![]));
        for (k, v) in [("Version", 1000), ("Year", 1970), ("Month", 1), ("Day", 1), ("Hour", 0), ("Minute", 0), ("Second", 0), ("Millisecond", 0)] {
            ts.value(k, Prop::I32(v));
        }
    }
    header.value("Creator", s(CREATOR));
    {
        let si = header.add(Node::new("SceneInfo", vec![name_class("GlobalInfo", "SceneInfo"), s("UserData")]));
        si.value("Type", s("UserData"));
        si.value("Version", Prop::I32(100));
        let md = si.add(Node::new("MetaData", vec![]));
        md.value("Version", Prop::I32(100));
        for k in ["Title", "Subject", "Author", "Keywords", "Revision", "Comment"] {
            md.value(k, s(""));
        }
        let props = si.add(Node::new("Properties70", vec![]));
        props.add(p("DocumentUrl", "KString", "Url", "", vec![s(file_name)]));
        props.add(p("SrcDocumentUrl", "KString", "Url", "", vec![s(file_name)]));
        props.add(p("Original", "Compound", "", "", vec![]));
        props.add(p("Original|ApplicationName", "KString", "", "", vec![s(CREATOR)]));
        props.add(p("LastSaved", "Compound", "", "", vec![]));
        props.add(p("LastSaved|ApplicationName", "KString", "", "", vec![s(CREATOR)]));
    }
    let mut settings = Node::new("GlobalSettings", vec![]);
    settings.value("Version", Prop::I32(1000));
    {
        let props = settings.add(Node::new("Properties70", vec![]));
        // Y up, right-handed, as the game's matrices
        for (k, v) in [("UpAxis", 1), ("UpAxisSign", 1), ("FrontAxis", 2), ("FrontAxisSign", 1), ("CoordAxis", 0), ("CoordAxisSign", 1), ("OriginalUpAxis", 1), ("OriginalUpAxisSign", 1)] {
            props.add(p(k, "int", "Integer", "", vec![Prop::I32(v)]));
        }
        // centimetres per unit: [I] 10, which makes the player's model (17.1 units tall) 1.7 m
        props.add(p("UnitScaleFactor", "double", "Number", "", vec![Prop::F64(UNIT_CM)]));
        props.add(p("OriginalUnitScaleFactor", "double", "Number", "", vec![Prop::F64(UNIT_CM)]));
        props.add(p("TimeMode", "enum", "", "", vec![Prop::I32(6)])); // 30 frames per second
        props.add(p("TimeSpanStart", "KTime", "Time", "", vec![Prop::I64(0)]));
        props.add(p("TimeSpanStop", "KTime", "Time", "", vec![Prop::I64(longest)]));
        props.add(p("CustomFrameRate", "double", "Number", "", vec![Prop::F64(FPS)]));
    }
    let doc_id = o.id();
    let mut documents = Node::new("Documents", vec![]);
    documents.value("Count", Prop::I32(1));
    {
        let d = documents.add(Node::new("Document", vec![Prop::I64(doc_id), s("Scene"), s("Scene")]));
        let props = d.add(Node::new("Properties70", vec![]));
        props.add(p("SourceObject", "object", "", "", vec![]));
        let active = scene.stacks.first().map(|st| st.name.as_str()).unwrap_or("");
        props.add(p("ActiveAnimStackName", "KString", "", "", vec![s(active)]));
        d.value("RootNode", Prop::I64(0));
    }
    let mut definitions = Node::new("Definitions", vec![]);
    definitions.value("Version", Prop::I32(100));
    let mut counts: Vec<(String, i32)> = vec![("GlobalSettings".into(), 1)];
    for n in &o.objects.children {
        match counts.iter_mut().find(|c| c.0 == n.name) {
            Some(c) => c.1 += 1,
            None => counts.push((n.name.clone(), 1)),
        }
    }
    definitions.value("Count", Prop::I32(counts.iter().map(|c| c.1).sum()));
    for (name, n) in counts {
        definitions.add(Node::new("ObjectType", vec![s(&name)])).value("Count", Prop::I32(n));
    }

    let top = vec![
        header,
        Node::new("FileId", vec![Prop::Raw(b"soa-editor-fbx".to_vec())]),
        Node::new("CreationTime", vec![s("1970-01-01 00:00:00:000")]),
        Node::new("Creator", vec![s(CREATOR)]),
        settings,
        documents,
        Node::new("References", vec![]),
        definitions,
        o.objects,
        o.conns,
        takes,
    ];
    fbx::encode(&top)
}

/// The game's buffer vertex over its weights' sum: what normalised skinning gives. [I] The game sums in
/// the space of the matrix its walk starts from, the camera's, where scaling a point toward the origin
/// does not move it on screen.
fn game_point(p: &[f32; 3], sum: f32) -> [f64; 3] {
    let s = if sum > 0.0 { 1.0 / sum as f64 } else { 1.0 };
    p.map(|c| c as f64 * s)
}

/// Pose the exported data with linear blend skinning (normalised weights, the bind matrices, locals
/// rebuilt from the baked Euler angles in FBX's rotation orders) at some frames of a stack, and compare
/// with the game's motion walk: the largest distance over all corners.
pub fn verify(scene: &Scene, input: &Input, stack: usize, frames: &[usize]) -> Result<f64, String> {
    let (_, motion) = input.motions.get(stack).ok_or("no such stack")?;
    let st = &scene.stacks[stack];
    let n = scene.bind.len();
    let inv: Vec<Mat> = scene.bind.iter().map(|m| pose::inverse(m).unwrap_or(IDENTITY)).collect();
    let mut worst = 0.0f64;
    for &f in frames {
        let f = f.min(st.frames - 1);
        let mut global: Vec<Mat> = Vec::with_capacity(n);
        for i in 0..n {
            let l = fbx_local(&st.trs[i][f], scene.zxy[i]);
            global.push(match scene.parents[i] {
                Some(pa) => pose::mul(&global[pa], &l),
                None => l,
            });
        }
        let skin: Vec<Mat> = (0..n).map(|i| pose::mul(&global[i], &inv[i])).collect();
        let game = pose::build(input.tree, Some((motion, f as f32)), Mark::None)?;
        if game.tris.len() != scene.static_tris {
            return Err(format!("the motion walk draws {} triangles, the static walk {}", game.tris.len(), scene.static_tris));
        }
        let posed: Vec<[f64; 3]> = scene
            .points
            .iter()
            .zip(&scene.weights)
            .map(|(q, ws)| {
                let mut v = [0.0f64; 3];
                for &(node, w) in ws {
                    let r = pose::point(&skin[node as usize], *q);
                    for a in 0..3 {
                        v[a] += w as f64 * r[a] as f64;
                    }
                }
                v
            })
            .collect();
        for t in &scene.tris {
            for k in 0..3 {
                let want = game_point(&game.tris[t.source].v[k].pos, scene.sums[t.cp[k] as usize]);
                let got = posed[t.cp[k] as usize];
                let d = (0..3).map(|a| (got[a] - want[a]).powi(2)).sum::<f64>().sqrt();
                if d.is_finite() {
                    // SOA_FBX_DEBUG=1 prints each new worst corner, for investigating a model's error
                    if d > worst && std::env::var_os("SOA_FBX_DEBUG").is_some() {
                        eprintln!("{} frame {f} cp {} tri {} corner {k}: got {got:?} want {want:?} weights {:?}", st.name, t.cp[k], t.source, scene.weights[t.cp[k] as usize]);
                    }
                    worst = worst.max(d);
                }
            }
        }
    }
    Ok(worst)
}

/// The game walk's position of every control point at some frames of a stack, as JSON, for checking
/// an importer's result (tools/soa-editor/tests/blender_fbx.py).
pub fn reference(scene: &Scene, input: &Input, stack: usize, frames: &[usize]) -> Result<String, String> {
    let (name, motion) = input.motions.get(stack).ok_or("no such stack")?;
    let st = &scene.stacks[stack];
    let mut source = vec![(0usize, 0usize); scene.points.len()];
    for t in &scene.tris {
        for k in 0..3 {
            source[t.cp[k] as usize] = (t.source, k);
        }
    }
    let list = |pts: &mut dyn Iterator<Item = [f64; 3]>| -> String {
        pts.map(|q| format!("[{},{},{}]", q[0], q[1], q[2])).collect::<Vec<_>>().join(",")
    };
    let mut out = format!(
        "{{\"stack\":\"{name}\",\"fps\":{FPS},\"frames_in_stack\":{},\"radius\":{},\"bind\":[{}],\"frames\":{{",
        st.frames,
        scene.stats.radius,
        list(&mut scene.points.iter().map(|q| q.map(f64::from)))
    );
    for (i, &f) in frames.iter().enumerate() {
        let f = f.min(st.frames - 1);
        let game = pose::build(input.tree, Some((motion, f as f32)), Mark::None)?;
        if game.tris.len() != scene.static_tris {
            return Err("the motion walk draws other triangles than the static walk".into());
        }
        let pts = list(&mut source.iter().enumerate().map(|(cp, &(t, k))| game_point(&game.tris[t].v[k].pos, scene.sums[cp])));
        out += &format!("{}\"{f}\":[{pts}]", if i > 0 { "," } else { "" });
    }
    out += "}}";
    Ok(out)
}

/// What `export` made.
pub struct Exported {
    pub bytes: Vec<u8>,
    pub stats: Stats,
    /// Motions of the record left out, with why.
    pub skipped: Vec<String>,
    /// Largest skinning error over the first, middle and last frame of every stack (see `verify`).
    pub error: f64,
    /// That error per stack.
    pub errors: Vec<(String, f64)>,
    /// `reference` for the first stack, when frames were asked for.
    pub reference: Option<String>,
}

/// Name of the stack for a record's motion `i` (matches the editor's motion list).
pub fn stack_name(i: usize) -> String {
    format!("motion_{i:02}")
}

/// Motions to export (index in the record, motion) and the record's other motions with why they are not.
pub type RecordMotions<'a> = (Vec<(usize, Motion<'a>)>, Vec<String>);

/// The NMDM motions of a record that fit a model (all of them, or only `only`), with the others listed.
pub fn record_motions<'a>(file: &'a ModelFile, record: usize, tree: &Tree, only: Option<usize>) -> Result<RecordMotions<'a>, String> {
    let rec = file.mld.records.get(record).ok_or("no such record")?;
    let need = pose::motion_records(tree);
    let (mut out, mut skipped) = (Vec::new(), Vec::new());
    for (i, off) in rec.motions.iter().enumerate() {
        let Some(off) = off else { continue };
        if only.is_some_and(|o| o != i) {
            continue;
        }
        match file.motion(*off) {
            Ok((_, Some(m))) => match m.validate(need) {
                Ok(()) => out.push((i, m)),
                Err(_) => skipped.push(format!("motion {i}: drives another model")),
            },
            Ok((tag, None)) => skipped.push(format!("motion {i}: {tag} motions are not exported")),
            Err(e) => skipped.push(format!("motion {i}: {e}")),
        }
    }
    if let Some(o) = only
        && out.is_empty()
        && skipped.is_empty()
    {
        return Err(format!("record {record} has no motion {o}"));
    }
    Ok((out, skipped))
}

/// Export one model of an opened file with its record's motions (or one of them); with
/// `reference_frames`, also the game walk's vertex positions at those frames of the first motion.
pub fn export(file: &ModelFile, model: &LoadedModel, record: usize, name: &str, only: Option<usize>, reference_frames: &[usize]) -> Result<Exported, String> {
    let (motions, skipped) = record_motions(file, record, &model.tree, only)?;
    let input = Input {
        name: name.to_string(),
        tree: &model.tree,
        texture_names: &model.block.textures,
        textures: &model.textures,
        motions: motions.iter().map(|(i, m)| (stack_name(*i), m)).collect(),
    };
    let scene = build(&input)?;
    let mut errors = Vec::new();
    for (si, st) in scene.stacks.iter().enumerate() {
        errors.push((st.name.clone(), verify(&scene, &input, si, &[0, st.frames / 2, st.frames - 1])?));
    }
    let error = errors.iter().map(|e| e.1).fold(0.0, f64::max);
    let reference = match (reference_frames.is_empty(), scene.stacks.is_empty()) {
        (false, false) => Some(reference(&scene, &input, 0, reference_frames)?),
        _ => None,
    };
    let bytes = encode(&scene, &input, &format!("{name}.fbx"))?;
    Ok(Exported { bytes, stats: scene.stats, skipped, error, errors, reference })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: &Mat, b: &Mat) -> bool {
        (0..3).all(|r| (0..4).all(|c| (a[r][c] - b[r][c]).abs() < 1e-4))
    }

    #[test]
    fn euler_orders_match_the_game_rotations() {
        // the game's angle matrices (pose.rs) equal FBX's XYZ and ZXY orders with the same angles
        for zxy in [false, true] {
            for a in [[0x1234, -0x2345, 0x3456], [0x4000, 0x0100, -0x7000], [-0x0800, 0x3FF0, 0x1000]] {
                let game = pose::Local { pos: [1.0, 2.0, 3.0], rot: Rot::Angles(a), scl: [1.0, 2.0, 0.5], zxy }.matrix();
                let t = Trs { pos: [1.0, 2.0, 3.0], rot: a.map(|v| v as f64 * BAMS), scl: [1.0, 2.0, 0.5] };
                assert!(close(&game, &fbx_local(&t, zxy)), "order zxy={zxy} angles {a:?}");
            }
        }
    }

    #[test]
    fn quaternions_become_euler_angles() {
        for zxy in [false, true] {
            for q in [[0.1f32, 0.7, -0.2, 0.68], [0.0, 0.0, 0.0, 1.0], [0.5, 0.5, 0.5, 0.5], [0.0, 0.70710677, 0.0, 0.70710677]] {
                // the game uses the stored quaternion; the export normalises it first
                let n = q.iter().map(|v| v * v).sum::<f32>().sqrt();
                let unit = pose::Local { pos: [0.0; 3], rot: Rot::Quat(q.map(|v| v / n)), scl: [1.0; 3], zxy }.matrix();
                let t = Trs { pos: [0.0; 3], rot: euler_of(&quat_matrix(q), zxy), scl: [1.0; 3] };
                assert!(close(&unit, &fbx_local(&t, zxy)), "quat {q:?} zxy={zxy}");
            }
        }
    }

    #[test]
    fn closest_keeps_angles_continuous() {
        let e = closest([170.0, 10.0, -175.0], Some([-185.0, 12.0, 182.0]), false);
        assert!((e[0] - -190.0).abs() < 1e-9 && (e[2] - 185.0).abs() < 1e-9, "{e:?}");
        // the mirrored solution of the same rotation is found when it is nearer
        let r = [30.0, 100.0, 40.0];
        let m = euler_matrix(r, false);
        let back = closest(euler_of(&m, false), Some(r), false);
        assert!((0..3).all(|i| (back[i] - r[i]).abs() < 1e-6), "{back:?}");
    }

    #[test]
    fn horn_recovers_a_rigid_motion() {
        let r = euler_matrix([25.0, -70.0, 130.0], false);
        let t = [3.0, -1.5, 8.0];
        let src = [[1.0, 0.0, 0.0], [0.0, 2.0, 0.5], [-1.0, 0.3, 4.0], [0.2, -3.0, 1.0]];
        let dst: Vec<[f64; 3]> = src.iter().map(|p| [0, 1, 2].map(|i| r[i][0] * p[0] + r[i][1] * p[1] + r[i][2] * p[2] + t[i])).collect();
        let (r2, t2) = horn(&src, &dst);
        for i in 0..3 {
            assert!((t2[i] - t[i]).abs() < 1e-9, "{t2:?}");
            for j in 0..3 {
                assert!((r2[i][j] - r[i][j]).abs() < 1e-9, "{r2:?}");
            }
        }
        assert!(!spans_plane(&[[0.0; 3], [1.0, 1.0, 1.0], [2.0, 2.0, 2.0]]));
        assert!(spans_plane(&src));
    }

    #[test]
    fn reduce_keeps_corners_only() {
        let v: Vec<f64> = (0..10).map(|i| if i < 5 { i as f64 } else { 4.0 }).collect();
        assert_eq!(reduce(&v, 1e-9), vec![0, 4, 9]);
        assert_eq!(reduce(&[1.0, 1.0, 1.0, 1.0], 1e-9), vec![0, 3]);
        assert_eq!(reduce_flat(&v, 1e-9), vec![0, 1, 2, 3, 4, 9]);
    }

    #[test]
    fn exports_a_skinned_tree() {
        // the sample tree has no models: a skeleton only, which must still encode and decode
        let tree = crate::ninja::njcm::tests::sample();
        let input = Input { name: "sample".into(), tree: &tree, texture_names: &[], textures: &[], motions: vec![] };
        let scene = build(&input).unwrap();
        let bytes = encode(&scene, &input, "sample.fbx").unwrap();
        let top = fbx::decode(&bytes).unwrap();
        let objects = top.iter().find(|n| n.name == "Objects").unwrap();
        assert_eq!(objects.children.iter().filter(|n| n.name == "Model").count(), 6);
        assert_eq!(objects.children.iter().filter(|n| n.name == "Pose").count(), 1);
    }
}
