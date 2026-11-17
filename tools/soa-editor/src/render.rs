//! A small CPU rasterizer for previews: perspective camera, near-plane clipping, z-buffer,
//! perspective-correct texture coordinates, per-vertex lighting and a blended pass for strips with the
//! "use alpha" flag. It is a viewer, not an emulation of the GameCube's TEV. It also keeps, per pixel,
//! the object that pixel belongs to (for picking), tints a highlighted object, and draws a skeleton.

use crate::gvr::Texture;
use crate::ninja::pose::Tri;

#[derive(Clone, Copy)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    pub dist: f32,
    pub target: [f32; 3],
    pub fov_y: f32,
}

impl Camera {
    /// Frame axis-aligned bounds from a front three-quarter view.
    pub fn frame(lo: [f32; 3], hi: [f32; 3]) -> Camera {
        let target = [0, 1, 2].map(|k| (lo[k] + hi[k]) * 0.5);
        let radius = (0..3).map(|k| (hi[k] - lo[k]) * 0.5).map(|d| d * d).sum::<f32>().sqrt().max(1e-3);
        let fov_y = 40f32.to_radians();
        Camera { yaw: 0.6, pitch: 0.25, dist: radius / (fov_y * 0.5).sin() * 1.05, target, fov_y }
    }

    pub fn eye(&self) -> [f32; 3] {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        [self.target[0] + self.dist * cp * sy, self.target[1] + self.dist * sp, self.target[2] + self.dist * cp * cy]
    }
}

#[derive(Clone, Copy)]
pub struct Options {
    pub textures: bool,
    pub lighting: bool,
    /// Tint marked vertices (`Vert::mark`) and dim the rest.
    pub highlight: bool,
    /// The pick buffer holds the object that drew each triangle instead of the object that moves
    /// each vertex most.
    pub pick_drawn: bool,
}

impl Default for Options {
    fn default() -> Self {
        Options { textures: true, lighting: true, highlight: false, pick_drawn: false }
    }
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}
fn norm(a: [f32; 3]) -> [f32; 3] {
    let l = dot(a, a).sqrt();
    if l > 1e-12 { a.map(|c| c / l) } else { [0.0, 1.0, 0.0] }
}

/// A vertex in view space with its shaded colour and texture coordinates.
#[derive(Clone, Copy)]
struct VV {
    x: f32,
    y: f32,
    z: f32,
    u: f32,
    v: f32,
    c: [f32; 4],
    m: f32,
    node: u16,
}

fn lerp(a: &VV, b: &VV, t: f32) -> VV {
    let l = |x: f32, y: f32| x + (y - x) * t;
    VV {
        x: l(a.x, b.x),
        y: l(a.y, b.y),
        z: l(a.z, b.z),
        u: l(a.u, b.u),
        v: l(a.v, b.v),
        c: [0, 1, 2, 3].map(|k| l(a.c[k], b.c[k])),
        m: l(a.m, b.m),
        node: if t < 0.5 { a.node } else { b.node },
    }
}

/// Clip a polygon against z >= near (Sutherland-Hodgman).
fn clip(poly: &[VV], near: f32) -> Vec<VV> {
    let mut out = Vec::with_capacity(4);
    for i in 0..poly.len() {
        let (a, b) = (&poly[i], &poly[(i + 1) % poly.len()]);
        let (ina, inb) = (a.z >= near, b.z >= near);
        if ina {
            out.push(*a);
        }
        if ina != inb {
            out.push(lerp(a, b, (near - a.z) / (b.z - a.z)));
        }
    }
    out
}

fn wrap(t: f32, mode: u8) -> f32 {
    match mode {
        1 => t.clamp(0.0, 0.9999),
        2 => {
            let f = t.rem_euclid(2.0);
            if f > 1.0 { 2.0 - f } else { f }.min(0.9999)
        }
        _ => t.rem_euclid(1.0),
    }
}

fn sample(tex: &Texture, u: f32, v: f32, attr: u16) -> [f32; 4] {
    let ws = if attr & 0x2000 != 0 { 1 } else if attr & 0x8000 != 0 { 2 } else { 0 };
    let wt = if attr & 0x1000 != 0 { 1 } else if attr & 0x4000 != 0 { 2 } else { 0 };
    let x = ((wrap(u, ws) * tex.width as f32) as usize).min(tex.width - 1);
    let y = ((wrap(v, wt) * tex.height as f32) as usize).min(tex.height - 1);
    let o = (y * tex.width + x) * 4;
    [0, 1, 2, 3].map(|k| tex.rgba[o + k] as f32 / 255.0)
}

pub struct Frame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    /// Object per pixel (`NO_OBJECT` where only the background or a transparent pass shows).
    pub ids: Vec<u32>,
}

pub const NO_OBJECT: u32 = u32::MAX;

/// Colour of the selected object (tint and skeleton), chosen to stand out from the game's palette.
const HIGHLIGHT: [f32; 3] = [1.0, 0.2, 0.85];

/// The camera's view basis for one frame size.
struct View {
    eye: [f32; 3],
    f: [f32; 3],
    r: [f32; 3],
    u: [f32; 3],
    focal: f32,
    near: f32,
    width: usize,
    height: usize,
}

impl View {
    fn new(cam: &Camera, width: usize, height: usize) -> View {
        let eye = cam.eye();
        let f = norm(sub(cam.target, eye));
        let r = norm(cross(f, [0.0, 1.0, 0.0]));
        let u = cross(r, f);
        let focal = (height as f32 * 0.5) / (cam.fov_y * 0.5).tan();
        View { eye, f, r, u, focal, near: (cam.dist * 0.002).max(0.01), width, height }
    }

    fn to_view(&self, p: [f32; 3]) -> [f32; 3] {
        let d = sub(p, self.eye);
        [dot(d, self.r), dot(d, self.u), dot(d, self.f)]
    }

    fn screen(&self, v: [f32; 3]) -> (f32, f32) {
        (self.width as f32 * 0.5 + v[0] / v[2] * self.focal, self.height as f32 * 0.5 - v[1] / v[2] * self.focal)
    }
}

pub fn render(tris: &[Tri], textures: &[Option<std::sync::Arc<Texture>>], cam: &Camera, width: usize, height: usize, opt: Options) -> Frame {
    let mut color = vec![0f32; width * height * 3];
    for y in 0..height {
        let g = 0.11 + 0.06 * (1.0 - y as f32 / height as f32);
        for x in 0..width {
            let o = (y * width + x) * 3;
            color[o..o + 3].copy_from_slice(&[g, g + 0.01, g + 0.03]);
        }
    }
    let mut depth = vec![f32::INFINITY; width * height];
    let mut ids = vec![NO_OBJECT; width * height];
    let view = View::new(cam, width, height);
    let (eye, f, focal, near) = (view.eye, view.f, view.focal, view.near);
    let light = norm([0.35, 0.85, 0.4]);

    let shade = |t: &Tri, k: usize| -> VV {
        let v = &t.v[k];
        let p = view.to_view(v.pos);
        let base = v.color.unwrap_or(t.diffuse);
        let lit = if opt.lighting { 0.42 + 0.58 * dot(norm(v.nrm), light).abs() } else { 1.0 };
        VV {
            x: p[0],
            y: p[1],
            z: p[2],
            u: v.uv[0],
            v: v.uv[1],
            c: [base[0] as f32 / 255.0 * lit, base[1] as f32 / 255.0 * lit, base[2] as f32 / 255.0 * lit, base[3] as f32 / 255.0],
            m: v.mark,
            node: v.node,
        }
    };

    let draw = |t: &Tri, blend: bool, color: &mut Vec<f32>, depth: &mut Vec<f32>, ids: &mut Vec<u32>| {
        let tex = if opt.textures { t.tex.and_then(|i| textures.get(i as usize)).and_then(|o| o.as_deref()) } else { None };
        let poly = clip(&[shade(t, 0), shade(t, 1), shade(t, 2)], near);
        if poly.len() < 3 {
            return;
        }
        // project
        let pts: Vec<(f32, f32, VV)> = poly
            .iter()
            .map(|v| (width as f32 * 0.5 + v.x / v.z * focal, height as f32 * 0.5 - v.y / v.z * focal, *v))
            .collect();
        for k in 1..pts.len() - 1 {
            let (a, b, c) = (&pts[0], &pts[k], &pts[k + 1]);
            let area = (b.0 - a.0) * (c.1 - a.1) - (b.1 - a.1) * (c.0 - a.0);
            if area.abs() < 1e-8 {
                continue;
            }
            let minx = a.0.min(b.0).min(c.0).floor().max(0.0) as usize;
            let maxx = (a.0.max(b.0).max(c.0).ceil() as isize).min(width as isize - 1);
            let miny = a.1.min(b.1).min(c.1).floor().max(0.0) as usize;
            let maxy = (a.1.max(b.1).max(c.1).ceil() as isize).min(height as isize - 1);
            if maxx < 0 || maxy < 0 {
                continue;
            }
            let (iz0, iz1, iz2) = (1.0 / a.2.z, 1.0 / b.2.z, 1.0 / c.2.z);
            for py in miny..=maxy as usize {
                for px in minx..=maxx as usize {
                    let (x, y) = (px as f32 + 0.5, py as f32 + 0.5);
                    let w0 = ((b.0 - x) * (c.1 - y) - (b.1 - y) * (c.0 - x)) / area;
                    let w1 = ((c.0 - x) * (a.1 - y) - (c.1 - y) * (a.0 - x)) / area;
                    let w2 = 1.0 - w0 - w1;
                    if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                        continue;
                    }
                    let iz = w0 * iz0 + w1 * iz1 + w2 * iz2;
                    let z = 1.0 / iz;
                    let idx = py * width + px;
                    if z >= depth[idx] {
                        continue;
                    }
                    let pc = |f: &dyn Fn(&VV) -> f32| (w0 * f(&a.2) * iz0 + w1 * f(&b.2) * iz1 + w2 * f(&c.2) * iz2) * z;
                    let mut col = [pc(&|v| v.c[0]), pc(&|v| v.c[1]), pc(&|v| v.c[2]), pc(&|v| v.c[3])];
                    if let Some(tx) = tex {
                        let s = sample(tx, pc(&|v| v.u), pc(&|v| v.v), t.tex_attr);
                        for k in 0..4 {
                            col[k] *= s[k];
                        }
                    }
                    if opt.highlight {
                        // dim what is not marked, tint what is (magenta, by the mark's amount)
                        let m = pc(&|v| v.m).clamp(0.0, 1.0);
                        for k in 0..3 {
                            let c = col[k] * (0.3 + 0.7 * m);
                            col[k] = c + (HIGHLIGHT[k] - c) * 0.7 * m;
                        }
                    }
                    let o = idx * 3;
                    if blend {
                        let a = col[3].clamp(0.0, 1.0);
                        for k in 0..3 {
                            color[o + k] = color[o + k] * (1.0 - a) + col[k] * a;
                        }
                    } else {
                        if col[3] < 0.3 {
                            continue;
                        }
                        color[o..o + 3].copy_from_slice(&col[..3]);
                        depth[idx] = z;
                        ids[idx] = if opt.pick_drawn {
                            t.owner as u32
                        } else if w0 >= w1 && w0 >= w2 {
                            a.2.node as u32
                        } else if w1 >= w2 {
                            b.2.node as u32
                        } else {
                            c.2.node as u32
                        };
                    }
                }
            }
        }
    };

    for t in tris.iter().filter(|t| !t.alpha) {
        draw(t, false, &mut color, &mut depth, &mut ids);
    }
    let mut blended: Vec<(f32, &Tri)> = tris
        .iter()
        .filter(|t| t.alpha)
        .map(|t| (dot(sub(t.v[0].pos, eye), f) + dot(sub(t.v[1].pos, eye), f) + dot(sub(t.v[2].pos, eye), f), t))
        .collect();
    blended.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, t) in blended {
        draw(t, true, &mut color, &mut depth, &mut ids);
    }
    let rgba = color
        .chunks(3)
        .flat_map(|c| [(c[0].clamp(0.0, 1.0) * 255.0) as u8, (c[1].clamp(0.0, 1.0) * 255.0) as u8, (c[2].clamp(0.0, 1.0) * 255.0) as u8, 255])
        .collect();
    Frame { width, height, rgba, ids }
}

fn put(frame: &mut Frame, x: isize, y: isize, c: [u8; 3]) {
    if x >= 0 && y >= 0 && (x as usize) < frame.width && (y as usize) < frame.height {
        let o = (y as usize * frame.width + x as usize) * 4;
        frame.rgba[o..o + 3].copy_from_slice(&c);
    }
}

fn line(frame: &mut Frame, a: (f32, f32), b: (f32, f32), c: [u8; 3]) {
    let steps = (b.0 - a.0).abs().max((b.1 - a.1).abs()).ceil().min(8192.0) as usize + 1;
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let (x, y) = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1)] {
            put(frame, x as isize + dx, y as isize + dy, c);
        }
    }
}

fn dot_at(frame: &mut Frame, p: (f32, f32), radius: isize, c: [u8; 3]) {
    for dy in -radius..=radius {
        for dx in -radius..=radius {
            if dx * dx + dy * dy <= radius * radius {
                put(frame, p.0 as isize + dx, p.1 as isize + dy, c);
            }
        }
    }
}

/// Draw the object hierarchy over a rendered frame: a line from each object's origin to its parent's,
/// a dot at each origin; the selected object and the link to its parent in the highlight colour. Drawn on top of the
/// model (no depth test) so hidden joints stay visible.
pub fn skeleton(frame: &mut Frame, cam: &Camera, joints: &[Option<[f32; 3]>], parents: &[Option<usize>], selected: Option<usize>) {
    const BONE: [u8; 3] = [110, 215, 255];
    const SEL: [u8; 3] = [(HIGHLIGHT[0] * 255.0) as u8, (HIGHLIGHT[1] * 255.0) as u8, (HIGHLIGHT[2] * 255.0) as u8];
    let view = View::new(cam, frame.width, frame.height);
    let near = view.near;
    for (i, j) in joints.iter().enumerate() {
        let (Some(j), Some(Some(p))) = (j, parents.get(i)) else { continue };
        let Some(Some(pj)) = joints.get(*p) else { continue };
        let (mut a, mut b) = (view.to_view(*pj), view.to_view(*j));
        if a[2] < near && b[2] < near {
            continue;
        }
        // clip the segment to the near plane
        if a[2] < near || b[2] < near {
            let t = (near - a[2]) / (b[2] - a[2]);
            let m = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t, near];
            if a[2] < near { a = m } else { b = m }
        }
        line(frame, view.screen(a), view.screen(b), if selected == Some(i) { SEL } else { BONE });
    }
    for (i, j) in joints.iter().enumerate() {
        let Some(j) = j else { continue };
        let v = view.to_view(*j);
        if v[2] >= near && selected != Some(i) {
            dot_at(frame, view.screen(v), 2, BONE);
        }
    }
    if let Some(Some(j)) = selected.and_then(|s| joints.get(s)) {
        let v = view.to_view(*j);
        if v[2] >= near {
            dot_at(frame, view.screen(v), 4, SEL);
        }
    }
}
