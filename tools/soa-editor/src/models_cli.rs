//! Headless model commands: `--models-check` (decode every MLD on the disc) and `--render` (a PNG).

use crate::fbx_export;
use crate::ninja::pose::{self, Mark};
use crate::ninja::motion;
use crate::render::{self, Camera, Options};
use crate::scene::ModelFile;
use crate::{paths, script_path};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::process::ExitCode;

fn bump(m: &mut BTreeMap<String, u64>, k: impl Into<String>, by: u64) {
    *m.entry(k.into()).or_default() += by;
}

pub fn check(files: &Path) -> ExitCode {
    let list = paths::files_with_extension(files, "mld");
    let mut t: BTreeMap<String, u64> = BTreeMap::new();
    let mut problems: Vec<String> = Vec::new();
    // model blocks by content: hash of the block's bytes -> (copies on the disc, byte length)
    let mut by_content: HashMap<u64, (u64, u64)> = HashMap::new();
    for path in &list {
        let name = path.strip_prefix(files).unwrap_or(path).to_string_lossy().replace('\\', "/");
        let mut file = match ModelFile::open(path) {
            Ok(f) => f,
            Err(e) => {
                problems.push(format!("{name}: {e}"));
                continue;
            }
        };
        bump(&mut t, "files", 1);
        let mut seen = HashSet::new();
        type Lists = (Vec<Option<usize>>, Vec<Option<usize>>);
        let records: Vec<Lists> = file.mld.records.iter().map(|r| (r.models.clone(), r.motions.clone())).collect();
        bump(&mut t, "records", records.len() as u64);
        for (ri, (models, motions)) in records.iter().enumerate() {
            let mut trees = Vec::new();
            for &m in models.iter().flatten() {
                bump(&mut t, "model block references", 1);
                if !seen.insert(m) {
                    if let Ok(model) = file.model(m) {
                        trees.push(model);
                    }
                    continue;
                }
                match file.model(m) {
                    Ok(model) => {
                        bump(&mut t, "model blocks", 1);
                        if name.starts_with("field/") {
                            bump(&mut t, "model blocks under field/", 1);
                        }
                        let b = &model.block;
                        let mut h = DefaultHasher::new();
                        file.data[b.offset..b.offset + b.size].hash(&mut h);
                        by_content.entry(h.finish()).or_insert((0, b.size as u64)).0 += 1;
                        bump(&mut t, "objects", model.tree.nodes.len() as u64);
                        // the Objects panel folds subtrees as index ranges: a parent precedes its objects
                        let parents = model.tree.parents();
                        if parents.iter().enumerate().any(|(i, p)| p.is_some_and(|p| p >= i)) {
                            problems.push(format!("{name} model @0x{m:x}: objects are not in pre-order"));
                        }
                        bump(&mut t, "objects at the top level", parents.iter().filter(|p| p.is_none()).count() as u64);
                        bump(&mut t, "textures referenced", model.textures.len() as u64);
                        bump(&mut t, "textures resolved in the same file", model.textures.iter().filter(|x| x.is_some()).count() as u64);
                        for md in &model.tree.models {
                            for v in &md.vertex {
                                bump(&mut t, format!("vertex chunks 0x{:02x}", v.kind), 1);
                            }
                            for p in &md.poly {
                                match p {
                                    crate::ninja::njcm::Poly::Strip { kind, .. } => bump(&mut t, format!("strip chunks 0x{kind:02x}"), 1),
                                    crate::ninja::njcm::Poly::OtherStrip(kind) => bump(&mut t, format!("strip chunks 0x{kind:02x} (not drawn)"), 1),
                                    _ => {}
                                }
                            }
                        }
                        match pose::build(&model.tree, None, Mark::None) {
                            Ok(p) => bump(&mut t, "triangles (static pose)", p.tris.len() as u64),
                            Err(e) => problems.push(format!("{name} model @0x{m:x}: pose: {e}")),
                        }
                        trees.push(model);
                    }
                    Err(e) => problems.push(format!("{name} record {ri} model @0x{m:x}: {e}")),
                }
            }
            for &mo in motions.iter().flatten() {
                match file.motion(mo) {
                    Ok((tag, parsed)) => {
                        bump(&mut t, format!("motions {tag}"), 1);
                        let Some(mot) = parsed else { continue };
                        bump(&mut t, format!("NMDM type 0x{:04x}", mot.kind), 1);
                        if mot.spline {
                            bump(&mut t, "NMDM spline", 1);
                        }
                        if trees.is_empty() {
                            bump(&mut t, "NMDM in records without models", 1);
                            continue;
                        }
                        // a motion drives the first model of its record whose object count it fits
                        let fit = trees.iter().find(|m| mot.validate(pose::motion_records(&m.tree)).is_ok());
                        match fit {
                            Some(model) => match pose::build(&model.tree, Some((&mot, mot.frames as f32 * 0.5)), Mark::None) {
                                Ok(_) => bump(&mut t, "NMDM posed on a model of its record", 1),
                                Err(e) => problems.push(format!("{name} motion @0x{mo:x}: pose: {e}")),
                            },
                            None => {
                                bump(&mut t, "NMDM fitting no model of its record", 1);
                                if t.get("NMDM fitting no model of its record").copied().unwrap_or(0) <= 8 {
                                    let needs: Vec<usize> = trees.iter().map(|m| pose::motion_records(&m.tree)).collect();
                                    println!("  no fit: {name} record {ri} motion @0x{mo:x}, models need {needs:?} records");
                                }
                            }
                        }
                    }
                    Err(e) => problems.push(format!("{name} motion @0x{mo:x}: {e}")),
                }
            }
        }
    }
    // A map file carries its own copy of every model it shows, so many blocks repeat across files.
    bump(&mut t, "model blocks distinct by content", by_content.len() as u64);
    bump(&mut t, "model blocks distinct, found once", by_content.values().filter(|c| c.0 == 1).count() as u64);
    bump(&mut t, "model block copies, most of one block", by_content.values().map(|c| c.0).max().unwrap_or(0));
    bump(&mut t, "model block bytes", by_content.values().map(|c| c.0 * c.1).sum());
    bump(&mut t, "model block bytes, distinct", by_content.values().map(|c| c.1).sum());
    for (k, v) in &t {
        println!("{k}: {v}");
    }
    println!("problems: {}", problems.len());
    for p in problems.iter().take(40) {
        println!("  {p}");
    }
    if problems.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

/// `--objects`: the object tree of one model as text, one object per line (the Objects panel for
/// terminals and scripts): eval flags, model, motion record, vertex chunks and triangles drawn.
pub fn objects(files: &Path, a: &RenderArgs) -> Result<String, String> {
    let path = script_path(files, &a.file);
    let mut file = ModelFile::open(&path)?;
    let rec = file.mld.records.get(a.record).ok_or("no such record")?;
    let block = rec.models.get(a.model).copied().flatten().ok_or("no such model")?;
    let model = file.model(block)?;
    let tree = &model.tree;
    let posed = pose::build(tree, None, Mark::None)?;
    let mut drawn = vec![0usize; tree.nodes.len()];
    for t in &posed.tris {
        drawn[t.owner as usize] += 1;
    }
    let parents = tree.parents();
    let records = pose::record_of(tree);
    let mut depth = vec![0usize; tree.nodes.len()];
    let mut out = format!("{} objects, {} models, {} triangles\n", tree.nodes.len(), tree.models.len(), posed.tris.len());
    for (i, n) in tree.nodes.iter().enumerate() {
        if let Some(p) = parents[i] {
            depth[i] = depth[p] + 1;
        }
        let mut line = format!("{}#{i} flags 0x{:x}", "  ".repeat(depth[i]), n.flags);
        match records[i] {
            Some(r) => line += &format!(" record {r}"),
            None => line += " no-record",
        }
        if posed.joints[i].is_none() {
            line += " not-walked";
        }
        if let Some(m) = n.model {
            let md = &tree.models[m];
            let mut kinds: BTreeMap<u8, (usize, usize)> = BTreeMap::new();
            for c in &md.vertex {
                let e = kinds.entry(c.kind).or_default();
                e.0 += 1;
                e.1 += c.verts.len();
            }
            let kinds: Vec<String> = kinds.iter().map(|(k, (c, v))| format!("0x{k:02x}x{c}/{v}v")).collect();
            line += &format!(" model {m} vtx [{}] drawn {} tris", kinds.join(" "), drawn[i]);
        }
        out += &line;
        out.push('\n');
    }
    Ok(out)
}

/// `--fbx`: one model with its record's motions (or `--motion N` alone) as a binary FBX file under
/// extracted/assets-output/ (default `fbx/<file>_r<record>_m<model>.fbx`).
pub fn fbx_file(files: &Path, a: &RenderArgs) -> Result<String, String> {
    let path = script_path(files, &a.file);
    let mut file = ModelFile::open(&path)?;
    let rec = file.mld.records.get(a.record).ok_or("no such record")?;
    let block = rec.models.get(a.model).copied().flatten().ok_or("no such model")?;
    let model = file.model(block)?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = format!("{stem}_r{}_m{}", a.record, a.model);
    let out_name = if a.out.is_empty() { format!("fbx/{name}.fbx") } else { a.out.clone() };
    let ex = fbx_export::export(&file, &model, a.record, &name, a.motion, &a.reference)?;
    let out = paths::output_path(&out_name)?;
    std::fs::write(&out, &ex.bytes).map_err(|e| format!("{}: {e}", out.display()))?;
    let st = &ex.stats;
    let mut msg = format!(
        "{} ({} KB): {} objects, {} vertices, {} triangles, {} materials, {} textures embedded",
        out.display(),
        ex.bytes.len().div_ceil(1024),
        st.bones,
        st.points,
        st.triangles,
        st.materials,
        st.textures
    );
    if st.missing_textures > 0 {
        msg += &format!(" ({} not in this file)", st.missing_textures);
    }
    msg += &format!(
        ", {} motions\nskinning: {} vertices on several objects, their contributions apart by {:.3e} at most without motion",
        st.stacks, st.multi_influence, st.static_spread
    );
    if st.bind_refit > 0 {
        msg += &format!(", {:.3e} after refitting the bind pose of {} objects", st.bind_spread, st.bind_refit);
    }
    msg += &format!("; largest error {:.3e} (radius {:.3})", ex.error, st.radius);
    for (stack, e) in &ex.errors {
        if *e > 1e-3 * st.radius {
            msg += &format!("\n{stack}: skinning error {e:.3e}");
        }
    }
    for s in &ex.skipped {
        msg += &format!("\nleft out: {s}");
    }
    if let Some(json) = ex.reference {
        let rp = out.with_extension("reference.json");
        std::fs::write(&rp, json).map_err(|e| format!("{}: {e}", rp.display()))?;
        msg += &format!("\nreference positions: {}", rp.display());
    }
    Ok(msg)
}

/// `--fbx-check`: export every model with its record's motions in memory, read each file back, and
/// measure the skinning against the game's walk.
pub fn fbx_check(files: &Path) -> ExitCode {
    let list = paths::files_with_extension(files, "mld");
    let mut t: BTreeMap<String, u64> = BTreeMap::new();
    let mut problems: Vec<String> = Vec::new();
    let (mut worst, mut worst_at) = (0.0f64, String::new());
    let (mut spread, mut spread_at) = (0.0f64, String::new());
    let mut over: Vec<(f64, String)> = Vec::new();
    for path in &list {
        let name = path.strip_prefix(files).unwrap_or(path).to_string_lossy().replace('\\', "/");
        let mut file = match ModelFile::open(path) {
            Ok(f) => f,
            Err(e) => {
                problems.push(format!("{name}: {e}"));
                continue;
            }
        };
        let records: Vec<Vec<Option<usize>>> = file.mld.records.iter().map(|r| r.models.clone()).collect();
        for (ri, models) in records.iter().enumerate() {
            let mut seen = HashSet::new();
            for (mi, &m) in models.iter().enumerate() {
                let Some(m) = m else { continue };
                if !seen.insert(m) {
                    continue;
                }
                let model = match file.model(m) {
                    Ok(x) => x,
                    Err(e) => {
                        problems.push(format!("{name} record {ri} model {mi}: {e}"));
                        continue;
                    }
                };
                let at = format!("{name} record {ri} model {mi}");
                let ex = match fbx_export::export(&file, &model, ri, "check", None, &[]) {
                    Ok(x) => x,
                    Err(e) => {
                        problems.push(format!("{at}: {e}"));
                        continue;
                    }
                };
                if let Err(e) = crate::fbx::decode(&ex.bytes) {
                    problems.push(format!("{at}: the file does not read back: {e}"));
                }
                let st = &ex.stats;
                bump(&mut t, "models exported", 1);
                bump(&mut t, "motions exported", st.stacks as u64);
                bump(&mut t, "motions left out", ex.skipped.len() as u64);
                bump(&mut t, "objects (bones)", st.bones as u64);
                bump(&mut t, "control points", st.points as u64);
                bump(&mut t, "control points on several objects", st.multi_influence as u64);
                bump(&mut t, "control points whose weights do not sum to 1", st.weight_sums_off as u64);
                bump(&mut t, "triangles", st.triangles as u64);
                bump(&mut t, "triangles left out (degenerate)", st.degenerate as u64);
                bump(&mut t, "weighted adds to unwritten entries", st.stray_adds as u64);
                if st.bind_refit > 0 {
                    bump(&mut t, "models with a refitted bind pose", 1);
                    bump(&mut t, "objects with a refitted bind matrix", st.bind_refit as u64);
                }
                if st.static_spread > 1e-3 * st.radius.max(1e-6) {
                    bump(&mut t, "models whose shared vertices do not meet without motion", 1);
                }
                bump(&mut t, "textures missing from their file", st.missing_textures as u64);
                bump(&mut t, "bytes", ex.bytes.len() as u64);
                let radius = st.radius.max(1e-6);
                if st.bind_spread / radius > spread {
                    spread = st.bind_spread / radius;
                    spread_at = at.clone();
                }
                let rel = ex.error / radius;
                if rel > worst {
                    worst = rel;
                    worst_at = at.clone();
                }
                if rel > 1e-3 {
                    over.push((rel, at));
                }
            }
        }
    }
    for (k, v) in &t {
        println!("{k}: {v}");
    }
    println!("largest spread of one vertex's contributions in the bind pose: {spread:.3e} of the radius ({spread_at})");
    println!("largest skinning error: {worst:.3e} of the radius ({worst_at})");
    over.sort_by(|a, b| b.0.total_cmp(&a.0));
    println!("models with a skinning error over 1e-3 of the radius: {}", over.len());
    for (e, at) in over.iter().take(20) {
        println!("  {e:.3e} {at}");
    }
    println!("problems: {}", problems.len());
    for p in problems.iter().take(40) {
        println!("  {p}");
    }
    if problems.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

pub struct RenderArgs {
    pub file: String,
    pub record: usize,
    pub model: usize,
    pub motion: Option<usize>,
    /// `--fbx --reference F,F,...`: frames for the reference positions file.
    pub reference: Vec<usize>,
    pub frame: f32,
    pub yaw: Option<f32>,
    pub pitch: Option<f32>,
    pub size: (usize, usize),
    pub out: String,
    /// Highlight this object: the vertices it moves, or with `drawn` the triangles it draws.
    pub node: Option<usize>,
    pub drawn: bool,
    pub skeleton: bool,
}

pub fn render_png(files: &Path, a: &RenderArgs) -> Result<String, String> {
    let path = script_path(files, &a.file);
    let mut file = ModelFile::open(&path)?;
    let rec = file.mld.records.get(a.record).ok_or("no such record")?;
    let block = rec.models.get(a.model).copied().flatten().ok_or("no such model")?;
    let motion_off = match a.motion {
        Some(i) => Some(rec.motions.get(i).copied().flatten().ok_or("no such motion")?),
        None => None,
    };
    let model = file.model(block)?;
    let parsed;
    let mot = match motion_off {
        Some(off) => {
            parsed = file.motion(off)?;
            match &parsed.1 {
                Some(m) => Some((m, a.frame)),
                None => return Err(format!("motion is {}, not NMDM", parsed.0)),
            }
        }
        None => None,
    };
    if let Some(n) = a.node
        && n >= model.tree.nodes.len()
    {
        return Err(format!("no object {n}: the model has {}", model.tree.nodes.len()));
    }
    let mark = match a.node {
        Some(n) if a.drawn => Mark::Drawn(n),
        Some(n) => Mark::Moved(n),
        None => Mark::None,
    };
    let posed = pose::build(&model.tree, mot.map(|(m, f)| (m as &motion::Motion, f)), mark)?;
    let tris = posed.tris;
    let marked = tris.iter().filter(|t| t.v.iter().any(|v| v.mark > 0.0)).count();
    let (lo, hi) = pose::bounds(&tris).ok_or("model has no triangles")?;
    let mut cam = Camera::frame(lo, hi);
    if let Some(y) = a.yaw {
        cam.yaw = y.to_radians();
    }
    if let Some(p) = a.pitch {
        cam.pitch = p.to_radians();
    }
    let opts = Options { highlight: a.node.is_some(), pick_drawn: a.drawn, ..Options::default() };
    let mut frame = render::render(&tris, &model.textures, &cam, a.size.0, a.size.1, opts);
    if a.skeleton {
        render::skeleton(&mut frame, &cam, &posed.joints, &model.tree.parents(), a.node);
    }
    let out = paths::output_path(&a.out)?;
    let f = std::fs::File::create(&out).map_err(|e| e.to_string())?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), frame.width as u32, frame.height as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().and_then(|mut w| w.write_image_data(&frame.rgba)).map_err(|e| e.to_string())?;
    let mut msg = format!("{} ({} triangles, {} objects)", out.display(), tris.len(), model.tree.nodes.len());
    if let Some(n) = a.node {
        msg += &format!("; object {n} {} {marked} triangles", if a.drawn { "draws" } else { "moves vertices of" });
    }
    Ok(msg)
}
