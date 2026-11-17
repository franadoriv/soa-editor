//! Skies of Arcadia Legends editor: a native viewer for the game's data, starting with the field scripts.
//!
//! It reads an extracted disc at run time and shows its contents on screen; it never writes game content
//! to disk. Headless modes (`--check`, `--dump`) give tests and scripts the same view without a window.

mod aklz;
mod app;
mod fbx;
mod fbx_export;
mod gvr;
mod models_cli;
mod models_view;
mod ninja;
mod paths;
mod render;
mod scene;
mod sct;

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: soa-editor [--root DIR] [--open FILE [--goto WORD]]   open the editor
       soa-editor [--root DIR] --check            decode every script; print totals; exit 1 on problems
       soa-editor [--root DIR] --dump FILE        print the readable listing of one script
       soa-editor [--root DIR] --models-check     decode every MLD model, texture and motion; exit 1 on problems
       soa-editor [--root DIR] --objects FILE.mld [--record N] [--model N]
                                                  print a model's object tree: flags, motion record,
                                                  vertex chunks and triangles each object draws
       soa-editor [--root DIR] --render FILE.mld [--record N] [--model N] [--motion N] [--frame F]
                  [--yaw DEG] [--pitch DEG] [--size WxH] [--node N [--drawn]] [--skeleton] --out NAME.png
                                                  render a model to extracted/assets-output/NAME.png;
                                                  --node highlights what object N moves (--drawn: what
                                                  it draws), --skeleton draws the object hierarchy
       soa-editor [--root DIR] --fbx FILE.mld [--record N] [--model N] [--motion N] [--out NAME.fbx]
                  [--reference F,F,...]
                                                  export a model with its skeleton, skin, textures and
                                                  its record's motions (or motion N) as one FBX file
                                                  under extracted/assets-output/ (default
                                                  fbx/FILE_rN_mN.fbx); --reference also writes the
                                                  game's vertex positions at those frames of the first
                                                  motion (NAME.reference.json), for importer checks
       soa-editor [--root DIR] --fbx-check        export every model in memory, read each file back and
                                                  measure the skinning against the game's walk

DIR: extracted/, extracted/GEAE8P or its files/ folder (default: extracted/ two levels above this crate,
or beside the working directory). FILE: a script name such as me002a.sct or field/me002a.sct.";

fn main() -> ExitCode {
    let mut root: Option<PathBuf> = None;
    let mut check = false;
    let mut dump: Option<String> = None;
    let mut open: Option<String> = None;
    let mut goto: Option<usize> = None;
    let mut models_check = false;
    let mut render: Option<models_cli::RenderArgs> = None;
    let mut objects = false;
    let mut fbx = false;
    let mut fbx_check = false;
    let mut args = std::env::args().skip(1);
    let num = |v: Option<String>| v.and_then(|s| s.parse::<f32>().ok());
    while let Some(a) = args.next() {
        match a.as_str() {
            "--root" => root = args.next().map(PathBuf::from),
            "--check" => check = true,
            "--dump" => dump = args.next(),
            "--open" => open = args.next(),
            "--goto" => goto = args.next().and_then(|w| w.parse().ok()),
            "--models-check" => models_check = true,
            "--fbx-check" => fbx_check = true,
            "--render" | "--objects" | "--fbx" => {
                objects = a == "--objects";
                fbx = a == "--fbx";
                render = Some(models_cli::RenderArgs {
                    file: args.next().unwrap_or_default(),
                    record: 0,
                    model: 0,
                    motion: None,
                    reference: Vec::new(),
                    frame: 0.0,
                    yaw: None,
                    pitch: None,
                    size: (800, 600),
                    out: String::new(),
                    node: None,
                    drawn: false,
                    skeleton: false,
                })
            }
            "--drawn" | "--skeleton" => {
                let Some(r) = render.as_mut() else {
                    eprintln!("{a} needs --render or --objects first\n{USAGE}");
                    return ExitCode::from(2);
                };
                if a == "--drawn" { r.drawn = true } else { r.skeleton = true }
            }
            "--record" | "--model" | "--motion" | "--frame" | "--yaw" | "--pitch" | "--size" | "--node" | "--out" | "--reference" => {
                let value = args.next();
                let Some(r) = render.as_mut() else {
                    eprintln!("{a} needs --render, --objects or --fbx first\n{USAGE}");
                    return ExitCode::from(2);
                };
                match a.as_str() {
                    "--reference" => {
                        r.reference = value.unwrap_or_default().split(',').filter_map(|f| f.trim().parse().ok()).collect();
                    }
                    "--record" => r.record = num(value).unwrap_or(0.0) as usize,
                    "--model" => r.model = num(value).unwrap_or(0.0) as usize,
                    "--motion" => r.motion = num(value).map(|v| v as usize),
                    "--frame" => r.frame = num(value).unwrap_or(0.0),
                    "--yaw" => r.yaw = num(value),
                    "--pitch" => r.pitch = num(value),
                    "--node" => r.node = num(value).map(|v| v as usize),
                    "--size" => {
                        if let Some((w, h)) = value.as_deref().and_then(|s| s.split_once('x')) {
                            r.size = (w.parse().unwrap_or(800), h.parse().unwrap_or(600));
                        }
                    }
                    _ => r.out = value.unwrap_or_default(),
                }
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            _ => {
                eprintln!("{USAGE}");
                return ExitCode::from(2);
            }
        }
    }
    let located = paths::locate(root.as_deref());
    if models_check || fbx_check || render.is_some() {
        let files = match located {
            Ok(f) => f,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        if models_check {
            return models_cli::check(&files);
        }
        if fbx_check {
            return models_cli::fbx_check(&files);
        }
        let r = render.unwrap();
        if fbx {
            return match models_cli::fbx_file(&files, &r) {
                Ok(msg) => {
                    println!("{msg}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::from(1)
                }
            };
        }
        if objects {
            return match models_cli::objects(&files, &r) {
                Ok(text) => {
                    print!("{text}");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("error: {e}");
                    ExitCode::from(1)
                }
            };
        }
        if r.out.is_empty() {
            eprintln!("--render needs --out NAME.png\n{USAGE}");
            return ExitCode::from(2);
        }
        return match models_cli::render_png(&files, &r) {
            Ok(msg) => {
                println!("{msg}");
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::from(1)
            }
        };
    }
    if check || dump.is_some() {
        let files = match located {
            Ok(f) => f,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        return match dump {
            Some(name) => dump_one(&files, &name),
            None => check_all(&files),
        };
    }
    app::run(located, open, goto)
}

pub fn script_path(files: &Path, name: &str) -> PathBuf {
    let direct = files.join(name);
    if direct.is_file() { direct } else { files.join("field").join(name) }
}

fn check_all(files: &Path) -> ExitCode {
    let list = paths::scripts(files);
    let mut totals: BTreeMap<String, u64> = BTreeMap::new();
    let mut used = [0u64; sct::ops::COUNT];
    let (mut labels, mut words, mut problems) = (0usize, 0usize, 0usize);
    for path in &list {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let script = match paths::load(path).and_then(|d| sct::parse(&d)) {
            Ok(s) => s,
            Err(e) => {
                println!("{name}: {e}");
                problems += 1;
                continue;
            }
        };
        let an = sct::walk(&script);
        labels += script.labels.len();
        words += script.words.len();
        for (k, v) in &an.stats {
            *totals.entry(k.clone()).or_default() += v;
        }
        for ins in an.instrs.values() {
            used[ins.op] += 1;
        }
        for (k, msg) in an.problems.iter().take(5) {
            println!("{name} word {k}: {msg}");
        }
        problems += an.problems.len();
    }
    println!("files: {}\nlabels: {labels}\nwords: {words}", list.len());
    for (k, v) in &totals {
        println!("{k}: {v}");
    }
    let unused = used.iter().filter(|&&n| n == 0).count();
    println!("opcodes used: {} of {}", sct::ops::COUNT - unused, sct::ops::COUNT);
    println!("problems: {problems}");
    if problems == 0 && !list.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

fn dump_one(files: &Path, name: &str) -> ExitCode {
    let path = script_path(files, name);
    let script = match paths::load(&path).and_then(|d| sct::parse(&d)) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("error: {e}");
            return ExitCode::from(2);
        }
    };
    let an = sct::walk(&script);
    let listing = sct::view::build(&script, &an);
    let mut out = std::io::stdout().lock();
    for row in &listing.rows {
        if writeln!(out, "{}", sct::view::plain(row)).is_err() {
            break; // closed pipe
        }
    }
    ExitCode::SUCCESS
}
