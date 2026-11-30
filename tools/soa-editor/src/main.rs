//! Skies of Arcadia Legends editor: a native viewer for the game's data, starting with the field scripts.
//!
//! It reads an extracted disc at run time and shows its contents on screen; it never writes game content
//! to disk. Headless modes (`--check`, `--dump`) give tests and scripts the same view without a window.

mod actor_scripts;
mod dialogues;
mod aklz;
mod assets;
mod app;
mod file_browser;
mod library;
mod disc;
mod dol;
mod export;
mod fbx;
mod fbx_export;
mod gpu;
mod gvr;
mod inspector;
mod map_file;
mod models_cli;
mod models_view;
mod monaco;
mod ninja;
mod paths;
mod play;
mod project;
mod project_manager;
mod render;
mod scene;
mod scene_view;
mod settings;
mod script_edit;
mod script_help;
mod sct;
mod theme;
mod workspace;

use std::collections::BTreeMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "usage: soa-editor [--root DIR] [--project DIR] [--open FILE [--goto WORD] [--edit|--texts] [--run]]
                                                  open the editor; --project chooses the mod project
                                                  (default mods/main), --edit opens FILE's Lua source,
                                                  --texts its messages, --run also starts its scene in
                                                  the PC port (Play)
       soa-editor [--root DIR] [--project DIR] --scene SCENE [--object ID]
                                                  open the editor on a scene's map (me101b) with every
                                                  object in place; --object selects one (4113)
       soa-editor --project-build DIR             compile every Lua script of a project to DIR/build
       soa-editor [--root DIR] [--project DIR] --play SCENE
                                                  compile the project and start the PC port in SCENE
                                                  (me201a): no title, no menus; log in build/editor-play
       soa-editor --project-disc DIR --image ISO [--disc-out FILE]
                                                  compile the project, then copy the uncompressed disc
                                                  image ISO with the project's scripts in place of the
                                                  disc's, its new scripts and the maps of its new scenes
                                                  (scenes.txt) added (default FILE: DIR/build/<id>.iso)
       soa-editor [--root DIR] --check            decode every script; print totals; exit 1 on problems
       soa-editor [--root DIR] --dump FILE        print the readable listing of one script
       soa-editor [--root DIR] --lua FILE         print one script as Lua source (docs/lua-scripting.md)
       soa-editor [--root DIR] --lua-check [--lua-out DIR]
                                                  decompile every script to Lua, compile the text back and
                                                  check that it gives the original bytes; --lua-out also
                                                  writes the .lua files under extracted/assets-output/DIR
       soa-editor --lua-compile FILE.lua NAME.sct compile a Lua script to extracted/assets-output/NAME.sct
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
    let mut lua: Option<String> = None;
    let mut lua_check = false;
    let mut lua_out: Option<String> = None;
    let mut project: Option<PathBuf> = None;
    let mut edit = false;
    let mut run = false;
    let mut scene: Option<String> = None;
    let mut object: Option<u32> = None;
    let mut texts = false;
    let mut play_scene: Option<String> = None;
    let mut args = std::env::args().skip(1);
    let num = |v: Option<String>| v.and_then(|s| s.parse::<f32>().ok());
    while let Some(a) = args.next() {
        match a.as_str() {
            "--root" => root = args.next().map(PathBuf::from),
            "--check" => check = true,
            "--dump" => dump = args.next(),
            "--lua" => lua = args.next(),
            "--lua-check" => lua_check = true,
            "--lua-out" => lua_out = args.next(),
            "--project" => project = args.next().map(PathBuf::from),
            "--edit" => edit = true,
            "--scene" => scene = args.next(),
            "--object" => object = args.next().and_then(|v| v.parse().ok()),
            "--texts" => {
                edit = true;
                texts = true;
            }
            "--run" => {
                edit = true;
                run = true;
            }
            "--play" => {
                let Some(scene) = args.next() else {
                    eprintln!("--play needs a scene name\n{USAGE}");
                    return ExitCode::from(2);
                };
                play_scene = Some(scene);
            }
            "--project-build" => {
                let Some(dir) = args.next() else {
                    eprintln!("--project-build needs DIR\n{USAGE}");
                    return ExitCode::from(2);
                };
                return project_build(Path::new(&dir), paths::locate(root.as_deref()).ok().as_deref());
            }
            "--project-disc" => {
                let dir = args.next();
                let (mut image, mut out) = (None, None);
                while let Some(o) = args.next() {
                    match o.as_str() {
                        "--image" => image = args.next().map(PathBuf::from),
                        "--disc-out" => out = args.next().map(PathBuf::from),
                        _ => {
                            eprintln!("unknown option {o}
{USAGE}");
                            return ExitCode::from(2);
                        }
                    }
                }
                let (Some(dir), Some(image)) = (dir, image) else {
                    eprintln!("--project-disc needs DIR and --image ISO
{USAGE}");
                    return ExitCode::from(2);
                };
                return project_disc(Path::new(&dir), &image, out, paths::locate(root.as_deref()).ok().as_deref());
            }
            "--lua-compile" => {
                let (Some(input), Some(output)) = (args.next(), args.next()) else {
                    eprintln!("--lua-compile needs FILE.lua NAME.sct\n{USAGE}");
                    return ExitCode::from(2);
                };
                return lua_compile(&input, &output);
            }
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
    if let Some(scene) = play_scene {
        let files = match located {
            Ok(f) => f,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        let dir = project.clone().unwrap_or_else(project::Project::default_root);
        if project_build(&dir, Some(&files)) != ExitCode::SUCCESS {
            return ExitCode::from(1);
        }
        return match play::launch(&scene, &project::Project::new(&dir), &files) {
            Ok(child) => {
                println!("the PC port runs scene {scene} (process {}); its log: build/editor-play/run.log", child.id());
                ExitCode::SUCCESS
            }
            Err(e) => {
                println!("{e}");
                ExitCode::from(1)
            }
        };
    }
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
    if lua.is_some() || lua_check {
        let files = match located {
            Ok(f) => f,
            Err(e) => {
                eprintln!("error: {e}");
                return ExitCode::from(2);
            }
        };
        return match lua {
            Some(name) => lua_one(&files, &name),
            None => lua_all(&files, lua_out.as_deref()),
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
    app::run(located, root.is_some(), open, goto, project, edit, run, scene.map(|s| (s, object)), texts)
}

/// Compile a project's scripts and, with the disc's files folder, write its changed maps.
fn project_build(dir: &Path, files: Option<&Path>) -> ExitCode {
    let p = project::Project::new(dir);
    let results = p.build();
    let mut failed = 0;
    for (stem, r) in &results {
        match r {
            Ok(project::Saved::Compiled(n)) => println!("{stem}.sct: {n} bytes"),
            Ok(project::Saved::NotCompiled(e)) | Err(e) => {
                failed += 1;
                println!("{stem}.lua: {e}");
            }
        }
    }
    let maps = match files {
        Some(files) => p.build_maps(files),
        None if !p.edited_maps().is_empty() => {
            println!("the project changes maps; give the disc with --root (before --project-build) to write them");
            failed += 1;
            Vec::new()
        }
        None => Vec::new(),
    };
    for (map, r) in &maps {
        match r {
            Ok(project::Saved::Compiled(n)) => println!("{map}: {n} bytes"),
            Ok(project::Saved::NotCompiled(e)) | Err(e) => {
                failed += 1;
                println!("{map}: {e}");
            }
        }
    }
    println!("{} scripts, {} maps, {failed} failed; SOAL_SCT_DIR={}", results.len(), maps.len(), p.sct_dir().display());
    if failed == 0 { ExitCode::SUCCESS } else { ExitCode::from(1) }
}

/// Compile a project and write a disc image that carries its scripts and the aliases of its new scenes
/// (`disc.rs`).
fn project_disc(dir: &Path, image: &Path, out: Option<PathBuf>, files: Option<&Path>) -> ExitCode {
    if project_build(dir, files) != ExitCode::SUCCESS {
        println!("no disc image: the project does not build");
        return ExitCode::from(1);
    }
    let p = project::Project::new(dir);
    let table = match File::open(image).map_err(|e| format!("{}: {e}", image.display())).and_then(|mut f| disc::read_table(&mut f)) {
        Ok(t) => t,
        Err(e) => {
            println!("{e}");
            return ExitCode::from(1);
        }
    };
    let mut changes = disc::Changes::default();
    for stem in p.sources() {
        let path = format!("field/{stem}.sct");
        let data = match std::fs::read(p.sct_path(&stem)) {
            Ok(data) => data,
            Err(e) => {
                println!("{}: {e}", p.sct_path(&stem).display());
                return ExitCode::from(1);
            }
        };
        if table.files.iter().any(|f| f.path.eq_ignore_ascii_case(&path)) {
            changes.replace.push((path, data));
        } else {
            changes.add.push((path, data));
        }
    }
    for map in p.edited_maps() {
        match std::fs::read(p.map_output(&map)) {
            Ok(data) => changes.replace.push((format!("field/{map}"), data)),
            Err(e) => {
                println!("{}: {e}", p.map_output(&map).display());
                return ExitCode::from(1);
            }
        }
    }
    changes.alias = p.aliases().unwrap_or_default();
    let out = out.unwrap_or_else(|| p.sct_dir().join(format!("{}.iso", table.game_id)));
    match disc::patch(image, &out, &changes) {
        Ok(report) => {
            for f in &report.placed {
                match (&f.old, &f.alias_of) {
                    (Some(old), _) => println!("{}: {} bytes at 0x{:x}, was {} bytes at 0x{:x}", f.path, f.new.1, f.new.0, old.1, old.0),
                    (None, Some(of)) => println!("{}: new, the data of {of}", f.path),
                    (None, None) => println!("{}: new, {} bytes at 0x{:x}", f.path, f.new.1, f.new.0),
                }
            }
            println!(
                "{} ({}): {} files replaced, {} added; file table {} -> {} bytes; {} bytes still free",
                out.display(),
                report.game_id,
                changes.replace.len(),
                changes.add.len() + changes.alias.len(),
                report.table.0,
                report.table.1,
                report.free
            );
            ExitCode::SUCCESS
        }
        Err(e) => {
            println!("{e}");
            ExitCode::from(1)
        }
    }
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

fn lua_one(files: &Path, name: &str) -> ExitCode {
    let path = script_path(files, name);
    let title = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    match paths::load(&path).and_then(|d| sct::lua::decompile(&d)) {
        Ok((doc, _)) => {
            let _ = std::io::stdout().lock().write_all(sct::lua::render(&doc, &title).as_bytes());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

fn lua_compile(input: &str, output: &str) -> ExitCode {
    let result = std::fs::read_to_string(input)
        .map_err(|e| format!("{input}: {e}"))
        .and_then(|src| {
            let path = Path::new(input);
            let dir = path.with_extension("actors");
            let modules = actor_scripts::files(&dir)?;
            let text = actor_scripts::expand(&src, &modules)?;
            let texts_path = path.with_extension("texts.json");
            let texts = match std::fs::read_to_string(&texts_path) {
                Ok(json) => sct::messages::Texts::from_json(&json)?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Default::default(),
                Err(e) => return Err(format!("{}: {e}", texts_path.display())),
            };
            sct::messages::compile(&text, &texts)
                .map_err(|e| actor_scripts::diagnostic(&text, &e, &modules))
        })
        .and_then(|bytes| {
            let path = paths::output_path(output)?;
            std::fs::write(&path, &bytes).map_err(|e| e.to_string())?;
            Ok(format!("{} ({} bytes)", path.display(), bytes.len()))
        });
    match result {
        Ok(msg) => {
            println!("{msg}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::from(1)
        }
    }
}

/// Labels named after word addresses (`_120`) renumbered by first appearance, so that two texts whose code
/// moved compare equal.
fn renumber_labels(text: &str) -> String {
    let mut map: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    let mut out = String::with_capacity(text.len());
    let mut chars = text.char_indices().peekable();
    let mut prev_ident = false;
    while let Some((i, c)) = chars.next() {
        if c == '_' && !prev_ident {
            let mut end = i + 1;
            while let Some(&(j, d)) = chars.peek() {
                if !(d.is_ascii_alphanumeric() || d == '_') {
                    break;
                }
                end = j + d.len_utf8();
                chars.next();
            }
            let word = &text[i..end];
            if word.len() > 1 && word[1..].bytes().all(|b| b.is_ascii_digit()) {
                let n = map.len();
                out.push_str(&format!("_L{}", map.entry(word.to_string()).or_insert(n)));
            } else {
                out.push_str(word);
            }
            prev_ident = true;
            continue;
        }
        prev_ident = c.is_ascii_alphanumeric() || c == '_';
        out.push(c);
    }
    out
}

/// Insert `wait(12345)` after the first `skip` and after the one nearest the middle of the text, compile,
/// decompile, take the lines out again: true when the text is the same, i.e. every jump, text pointer and
/// name followed the code that moved, across both insertions.
fn edit_survives(text: &str) -> Result<bool, String> {
    const MARK: &str = "\nwait(12345)";
    if text.contains(MARK) {
        return Err("the text already holds the marker".into());
    }
    let skips: Vec<usize> = text.match_indices("\nskip(").map(|(i, _)| i).collect();
    let first = *skips.first().ok_or("no skip")?;
    let middle = *skips.iter().min_by_key(|&&i| i.abs_diff(text.len() / 2)).unwrap_or(&first);
    let mut edited = text.to_string();
    let mut points = vec![first, middle];
    points.dedup();
    for &at in points.iter().rev() {
        let line_end = at + 1 + edited[at + 1..].find('\n').ok_or("no line end")?;
        edited.insert_str(line_end, MARK);
    }
    let bytes = sct::lua::assemble(&sct::lua_compile::compile(&edited)?)?;
    let (doc, _) = sct::lua::decompile(&bytes)?;
    let again = sct::lua::render(&doc, "");
    if again.matches(MARK).count() != points.len() {
        return Err("an inserted wait is missing".into());
    }
    let without = again.replace(&format!("{MARK}\n"), "\n");
    let body = |t: &str| renumber_labels(&t[t.find('\n').unwrap_or(0)..]);
    Ok(body(&without) == body(text))
}

fn lua_all(files: &Path, out: Option<&str>) -> ExitCode {
    let list = paths::scripts(files);
    let (mut ok, mut failed, mut edit_ok) = (0usize, 0usize, 0usize);
    let mut edit_differs: Vec<String> = Vec::new();
    // the editor's split form: the Lua text without its messages, and the texts file
    let (mut split_ok, mut split_out, mut split_kept, mut split_text_ok) = (0usize, 0usize, 0usize, 0usize);
    let mut split_differs: Vec<String> = Vec::new();
    let mut total = sct::lua::Report::default();
    for path in &list {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let result = paths::load(path).and_then(|d| {
            let (doc, report) = sct::lua::decompile(&d)?;
            if sct::lua::assemble(&doc)? != d {
                return Err("the document does not assemble to the original".into());
            }
            // the text, read back and compiled, must give the same file
            let text = sct::lua::render(&doc, &name);
            let (lines_doc, lines) = sct::lua_compile::compile_lines(&text)?;
            let (again, placed) = sct::lua::assemble_lines(&lines_doc)?;
            // the editor's execution highlight pairs these: one line for every placed statement
            if lines.len() != placed.len() || lines.windows(2).any(|w| w[0] > w[1]) {
                return Err(format!("{} statement lines for {} placed statements", lines.len(), placed.len()));
            }
            if again != d {
                let at = again.iter().zip(&d).position(|(a, b)| a != b).unwrap_or(again.len().min(d.len()));
                return Err(format!("the Lua text compiles to different bytes (first difference at byte {at})"));
            }
            Ok((doc, report, edit_survives(&text), d))
        });
        match result {
            Ok((doc, report, edit, original)) => {
                ok += 1;
                let (code, texts) = sct::messages::split(&doc);
                split_out += texts.messages.len();
                split_kept += code.body.iter().filter(|s| matches!(s, sct::lua::Stmt::Text { .. })).count();
                let code_text = sct::lua::render(&code, &name);
                match sct::messages::Texts::from_json(&texts.to_json()).and_then(|t| sct::messages::compile(&code_text, &t)) {
                    Ok(bytes) if bytes == original => split_ok += 1,
                    Ok(_) => split_differs.push(format!("{name} (different bytes)")),
                    Err(e) => split_differs.push(format!("{name} ({e})")),
                }
                // the same, taken out of the whole Lua text by its lines (the editor's "move the messages")
                let (by_lines, texts_by_lines) = sct::messages::split_text(&sct::lua::render(&doc, &name));
                match sct::messages::compile(&by_lines, &texts_by_lines) {
                    Ok(bytes) if bytes == original && texts_by_lines == texts => split_text_ok += 1,
                    Ok(_) => split_differs.push(format!("{name} (by its lines: different bytes or messages)")),
                    Err(e) => split_differs.push(format!("{name} (by its lines: {e})")),
                }
                match edit {
                    Ok(true) => edit_ok += 1,
                    Ok(false) => edit_differs.push(name.clone()),
                    Err(e) => edit_differs.push(format!("{name} ({e})")),
                }
                total.instructions += report.instructions;
                total.ifs += report.ifs;
                total.structured_ifs += report.structured_ifs;
                for (k, v) in report.raw {
                    *total.raw.entry(k).or_default() += v;
                }
                if let Some(dir) = out {
                    let stem = name.rsplit_once('.').map_or(name.as_str(), |p| p.0);
                    let written = paths::output_path(&format!("{dir}/{stem}.lua"))
                        .and_then(|p| std::fs::write(&p, sct::lua::render(&doc, &name)).map_err(|e| e.to_string()));
                    if let Err(e) = written {
                        eprintln!("{name}: {e}");
                        return ExitCode::from(2);
                    }
                }
            }
            Err(e) => {
                failed += 1;
                println!("{name}: {e}");
            }
        }
    }
    let raw: usize = total.raw.values().sum();
    println!("files: {} ({ok} come back byte for byte through the Lua text, {failed} fail)", list.len());
    println!(
        "instructions: {} ({} readable, {raw} kept as raw words)",
        total.instructions,
        total.instructions - raw
    );
    for (k, v) in &total.raw {
        println!("  raw, {k}: {v}");
    }
    println!("if: {} ({} as if/else blocks)", total.ifs, total.structured_ifs);
    println!(
        "edit test (two waits inserted, at the start and in the middle, compiled, decompiled, taken out): \
         {edit_ok} of {ok} unchanged"
    );
    for name in edit_differs.iter().take(20) {
        println!("  edit test differs: {name}");
    }
    println!(
        "messages apart (the editor's .lua and .texts.json, merged back): {split_ok} of {ok} byte for byte; \
         {split_out} message blocks in the texts files, {split_kept} left in the Lua text; taken out of the Lua \
         text by its lines, the same messages and bytes: {split_text_ok} of {ok}"
    );
    for name in split_differs.iter().take(20) {
        println!("  apart differs: {name}");
    }
    if failed == 0 && split_differs.is_empty() && !list.is_empty() { ExitCode::SUCCESS } else { ExitCode::from(1) }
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
