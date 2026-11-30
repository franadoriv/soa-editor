//! A small CPU rasterizer for previews: perspective camera, near-plane clipping, z-buffer,
//! perspective-correct texture coordinates, per-vertex lighting and a blended pass for strips with the
//! "use alpha" flag. It is a viewer, not an emulation of the GameCube's TEV. It also keeps, per pixel,
//! the object that pixel belongs to (for picking), tints a highlighted object, and draws a skeleton.
//! The editor's window draws the same on the graphics card (`gpu.rs`) with the camera's matrix, the
//! picking ray and the skeleton's lines given here; the command line (`--render`) and the tests use this one.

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

    /// Pixel location of a world point in front of the near plane.
    pub fn screen_point(&self, position: [f32; 3], width: usize, height: usize) -> Option<(f32, f32)> {
        let view = View::new(self, width, height);
        let point = view.to_view(position);
        (point[2] >= view.near).then(|| view.screen(point))
    }

    /// The direction the camera looks in.
    pub fn forward(&self) -> [f32; 3] {
        norm(sub(self.target, self.eye()))
    }

    /// The projection the CPU renderer makes, as a matrix (column major) for a picture of `w` x `h`:
    /// x and y as `View::screen` places them, depth reversed (1 at the near plane, 0 at infinity).
    pub fn view_proj(&self, w: f32, h: f32) -> [[f32; 4]; 4] {
        let v = View::new(self, w.max(1.0) as usize, h.max(1.0) as usize);
        let (sx, sy) = (v.focal / (w * 0.5), v.focal / (h * 0.5));
        let row = |a: [f32; 3], k: f32| [a[0] * k, a[1] * k, a[2] * k, -dot(a, v.eye) * k];
        let rows = [row(v.r, sx), row(v.u, sy), [0.0, 0.0, 0.0, v.near], row(v.f, 1.0)];
        [0, 1, 2, 3].map(|c| [rows[0][c], rows[1][c], rows[2][c], rows[3][c]])
    }
}

/// The direction of the light (the same for every picture).
pub fn light() -> [f32; 3] {
    norm([0.35, 0.85, 0.4])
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
pub const HIGHLIGHT: [f32; 3] = [1.0, 0.2, 0.85];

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
    let light = light();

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

/// The object hierarchy as a picture of `w` x `h` shows it: a line from each object's origin to its
/// parent's (true: the selected object's), a dot at each origin (true: the selected one).
pub struct Skeleton {
    pub lines: Vec<((f32, f32), (f32, f32), bool)>,
    pub dots: Vec<((f32, f32), bool)>,
}

pub fn skeleton_lines(cam: &Camera, w: usize, h: usize, joints: &[Option<[f32; 3]>], parents: &[Option<usize>], selected: Option<usize>) -> Skeleton {
    let view = View::new(cam, w, h);
    let near = view.near;
    let mut out = Skeleton { lines: Vec::new(), dots: Vec::new() };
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
        out.lines.push((view.screen(a), view.screen(b), selected == Some(i)));
    }
    for (i, j) in joints.iter().enumerate() {
        let Some(j) = j else { continue };
        let v = view.to_view(*j);
        if v[2] >= near && selected != Some(i) {
            out.dots.push((view.screen(v), false));
        }
    }
    if let Some(Some(j)) = selected.and_then(|s| joints.get(s)) {
        let v = view.to_view(*j);
        if v[2] >= near {
            out.dots.push((view.screen(v), true));
        }
    }
    out
}

/// Draw the object hierarchy over a rendered frame (`skeleton_lines`); the selected object and the link
/// to its parent in the highlight colour. Drawn on top of the model (no depth test) so hidden joints stay
/// visible.
pub fn skeleton(frame: &mut Frame, cam: &Camera, joints: &[Option<[f32; 3]>], parents: &[Option<usize>], selected: Option<usize>) {
    const BONE: [u8; 3] = [110, 215, 255];
    const SEL: [u8; 3] = [(HIGHLIGHT[0] * 255.0) as u8, (HIGHLIGHT[1] * 255.0) as u8, (HIGHLIGHT[2] * 255.0) as u8];
    let sk = skeleton_lines(cam, frame.width, frame.height, joints, parents, selected);
    for (a, b, sel) in sk.lines {
        line(frame, a, b, if sel { SEL } else { BONE });
    }
    for (p, sel) in sk.dots {
        dot_at(frame, p, if sel { 4 } else { 2 }, if sel { SEL } else { BONE });
    }
}

/// The object under pixel (`x`, `y`) of a picture of `w` x `h`, as `render` would write it in `Frame::ids`:
/// the nearest triangle drawn without blending whose colour is opaque enough there, found by a ray through
/// the pixel's centre.
#[allow(clippy::too_many_arguments)]
pub fn pick(tris: &[Tri], textures: &[Option<std::sync::Arc<Texture>>], cam: &Camera, w: usize, h: usize, x: usize, y: usize, opt: Options) -> Option<u32> {
    let view = View::new(cam, w, h);
    let (dx, dy) = ((x as f32 + 0.5 - w as f32 * 0.5) / view.focal, -(y as f32 + 0.5 - h as f32 * 0.5) / view.focal);
    // a ray whose length along the view direction is 1, so that its parameter is the view depth
    let dir = [0, 1, 2].map(|k| view.r[k] * dx + view.u[k] * dy + view.f[k]);
    let mut best: Option<(f32, u32)> = None;
    for t in tris.iter().filter(|t| !t.alpha) {
        let (p0, p1, p2) = (t.v[0].pos, t.v[1].pos, t.v[2].pos);
        let (e1, e2) = (sub(p1, p0), sub(p2, p0));
        let pv = cross(dir, e2);
        let det = dot(e1, pv);
        if det.abs() < 1e-12 {
            continue;
        }
        let inv = 1.0 / det;
        let tv = sub(view.eye, p0);
        let b1 = dot(tv, pv) * inv;
        if !(0.0..=1.0).contains(&b1) {
            continue;
        }
        let qv = cross(tv, e1);
        let b2 = dot(dir, qv) * inv;
        if b2 < 0.0 || b1 + b2 > 1.0 {
            continue;
        }
        let depth = dot(e2, qv) * inv;
        if depth < view.near || best.is_some_and(|(d, _)| depth >= d) {
            continue;
        }
        let b0 = 1.0 - b1 - b2;
        let w3 = [b0, b1, b2];
        let alpha = |k: usize| t.v[k].color.unwrap_or(t.diffuse)[3] as f32 / 255.0;
        let mut a = w3[0] * alpha(0) + w3[1] * alpha(1) + w3[2] * alpha(2);
        if opt.textures
            && let Some(tex) = t.tex.and_then(|i| textures.get(i as usize)).and_then(|o| o.as_deref())
        {
            let uv = |c: usize| w3[0] * t.v[0].uv[c] + w3[1] * t.v[1].uv[c] + w3[2] * t.v[2].uv[c];
            a *= sample(tex, uv(0), uv(1), t.tex_attr)[3];
        }
        if a < 0.3 {
            continue;
        }
        let id = if opt.pick_drawn {
            t.owner as u32
        } else {
            let k = if b0 >= b1 && b0 >= b2 { 0 } else if b1 >= b2 { 1 } else { 2 };
            t.v[k].node as u32
        };
        best = Some((depth, id));
    }
    best.map(|(_, id)| id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ninja::pose::Vert;

    fn tri(p: [[f32; 3]; 3], owner: u16) -> Tri {
        let v = |pos: [f32; 3]| Vert { pos, nrm: [0.0, 0.0, 1.0], uv: [0.0, 0.0], color: None, mark: 0.0, node: owner };
        Tri { v: [v(p[0]), v(p[1]), v(p[2])], tex: None, tex_attr: 0, diffuse: [200, 200, 200, 255], alpha: false, owner }
    }

    /// The ray picks what the CPU renderer writes into its id buffer, and the matrix places points where
    /// the renderer does.
    #[test]
    fn pick_and_matrix_agree_with_the_renderer() {
        // two squares, one in front of the other, and one off to the side
        let mut tris = Vec::new();
        for (z, x, owner) in [(0.0, 0.0, 1u16), (-20.0, 0.0, 2), (0.0, 40.0, 3)] {
            let (a, b, c, d) = ([x - 10.0, -10.0, z], [x + 10.0, -10.0, z], [x + 10.0, 10.0, z], [x - 10.0, 10.0, z]);
            tris.push(tri([a, b, c], owner));
            tris.push(tri([a, c, d], owner));
        }
        let cam = Camera { yaw: 0.3, pitch: 0.2, dist: 90.0, target: [10.0, 0.0, 0.0], fov_y: 40f32.to_radians() };
        let (w, h) = (96, 64);
        let opt = Options { pick_drawn: true, ..Options::default() };
        let frame = render(&tris, &[], &cam, w, h, opt);
        let mut differ = 0;
        for y in 0..h {
            for x in 0..w {
                let ids = frame.ids[y * w + x];
                let ray = pick(&tris, &[], &cam, w, h, x, y, opt).unwrap_or(NO_OBJECT);
                differ += (ids != ray) as usize;
            }
        }
        // only pixels on an edge may disagree
        assert!(differ < w * h / 50, "{differ} pixels differ");
        let m = cam.view_proj(w as f32, h as f32);
        let view = View::new(&cam, w, h);
        for p in [[0.0, 0.0, 0.0], [40.0, 10.0, -20.0]] {
            let c = [0, 1, 2, 3].map(|r| m[0][r] * p[0] + m[1][r] * p[1] + m[2][r] * p[2] + m[3][r]);
            let (sx, sy) = view.screen(view.to_view(p));
            let (nx, ny) = ((c[0] / c[3] + 1.0) * 0.5 * w as f32, (1.0 - c[1] / c[3]) * 0.5 * h as f32);
            assert!((sx - nx).abs() < 1e-3 && (sy - ny).abs() < 1e-3);
            assert!(c[2] / c[3] > 0.0 && c[2] / c[3] <= 1.0);
        }
    }
}
