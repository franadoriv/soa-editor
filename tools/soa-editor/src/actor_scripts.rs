//! Scene interaction sources. Each anchor expands in place so implicit fall-through and
//! cross-block jumps have the same meaning. The event label identifies a file after a rename.
use crate::script_edit::tokens;
use crate::sct::view::Style;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::{fs, io};

const START: &str = "-- @actor ";
const END: &str = "-- @endactor ";

pub fn actor_id(label: &str) -> Option<u32> {
    let digits = label.strip_prefix('M')?;
    (digits.len() == 5 && digits.bytes().all(|c| c.is_ascii_digit()))
        .then(|| digits.parse().ok())
        .flatten()
}

#[derive(Clone)]
pub struct Interaction {
    pub label: Range<usize>,
    pub body: Range<usize>,
    pub line: usize,
    pub external: bool,
    pub messages: Vec<String>,
}

#[derive(Default)]
pub struct Index {
    pub actors: BTreeMap<u32, Interaction>,
    pub uses: BTreeMap<u32, Vec<(usize, String)>>,
}

// Mask comments and strings while retaining byte positions and newlines.
fn code_mask(text: &str) -> String {
    let mut code = String::with_capacity(text.len());
    tokens(text, |word, style| {
        if matches!(style, Style::Text | Style::Dim | Style::Str) {
            code.extend(word.bytes().map(|b| if b == b'\n' { '\n' } else { ' ' }));
        } else {
            code.push_str(word);
        }
    });
    code
}

#[derive(Clone)]
struct Marker {
    id: u32,
    start: bool,
    line: usize,
    bytes: Range<usize>,
}

fn markers(text: &str) -> Result<Vec<Marker>, String> {
    let mut out = Vec::new();
    let mut byte = 0;
    let mut line = 1;
    let mut error = None;
    tokens(text, |token, style| {
        if style == Style::Dim && (byte == 0 || text.as_bytes()[byte - 1] == b'\n') {
            let token_trimmed = token.trim_end();
            if let Some((prefix, label)) = [START, END]
                .iter()
                .find_map(|p| token_trimmed.strip_prefix(p).map(|s| (*p, s)))
            {
                if let Some(id) = actor_id(label) {
                    let end = byte + token.len();
                    out.push(Marker {
                        id,
                        start: prefix == START,
                        line,
                        bytes: byte..end + usize::from(text.as_bytes().get(end) == Some(&b'\n')),
                    });
                } else {
                    error = Some(format!("line {line}: invalid actor marker {label}"));
                }
            }
        }
        byte += token.len();
        line += token.bytes().filter(|&b| b == b'\n').count();
    });
    error.map_or(Ok(out), Err)
}

// Expressions in earlier operands may contain nested function calls and commas.
fn operand(args: &str, slot: usize) -> Option<&str> {
    let mut depth = 0;
    let mut start = 0;
    let mut index = 0;
    for (p, c) in args.char_indices() {
        match c {
            ',' | ')' if depth == 0 => {
                if index == slot {
                    return Some(args[start..p].trim());
                }
                if c == ')' {
                    return None;
                }
                start = p + 1;
                index += 1;
            }
            '(' | '[' => depth += 1,
            ')' | ']' => depth -= 1,
            _ => {}
        }
    }
    None
}

impl Index {
    pub fn new(text: &str) -> Self {
        let code = code_mask(text);
        let markers = markers(text).unwrap_or_default();
        let boundaries: BTreeMap<_, _> = markers.iter().map(|m| (m.bytes.start, m)).collect();
        let mut result = Self::default();
        let mut active = None;
        let mut owner = String::from("scene");
        let mut byte = 0;
        let mut depth = 0i32;
        for (i, line) in code.split_inclusive('\n').enumerate() {
            let trimmed = line.trim();
            let name = trimmed
                .strip_prefix("::")
                .and_then(|s| s.split_once("::"))
                .filter(|(_, rest)| rest.trim().is_empty())
                .map(|(label, _)| label);
            let named = name.filter(|s| !s.starts_with('_'));
            let marker = boundaries.get(&byte);
            if marker.is_some()
                || ((depth == 0 || line.starts_with("::"))
                    && (named.is_some()
                        || trimmed == "entry"
                        || trimmed.starts_with("entry ")
                        || trimmed == "tail"
                        || trimmed.starts_with("tail ")))
            {
                depth = 0;
                if marker.is_some() {
                    owner = "scene".into();
                }
                if let Some(id) = active.take() {
                    result.actors.get_mut(&id).unwrap().body.end = byte;
                }
                if let Some(name) = named {
                    owner = name.to_owned();
                    if let Some(id) = actor_id(name) {
                        active = Some(id);
                        result.actors.insert(
                            id,
                            Interaction {
                                label: byte..byte + line.len(),
                                body: byte + line.len()..text.len(),
                                line: i + 1,
                                external: markers.iter().any(|m| m.start && m.id == id),
                                messages: Vec::new(),
                            },
                        );
                    }
                }
            }
            for word in trimmed.split(|c: char| !c.is_ascii_alphanumeric() && c != '_') {
                match word {
                    "if" | "function" | "do" | "repeat" => depth += 1,
                    "end" | "until" => depth = (depth - 1).max(0),
                    _ => {}
                }
            }
            // Only literal IDs in a known target operand identify an actor.
            for (offset, _) in line.match_indices('(') {
                let prefix = line[..offset].trim_end();
                let command = prefix
                    .rsplit(|c: char| !c.is_ascii_alphanumeric() && c != '_')
                    .next()
                    .unwrap_or("");
                let Some(op) = crate::script_help::op_index(command) else {
                    continue;
                };
                let definition = &crate::sct::ops::OPS[op];
                let args = &code[byte + offset + 1..];
                let target = match command {
                    "MV" | "MV2" | "MVR" | "MVJ" | "MV3" | "MVF" | "MVS" | "MVSF" | "PutP"
                    | "PutA" | "Enter" | "Ret" | "LetsTalk" | "Face" | "DefMO" | "PlayMO"
                    | "PlayMO2" | "PlayMO3" | "Scale" | "camera_track_actor" | "OP_TREASURE" => {
                        Some(0)
                    }
                    "camera_track_actor_from" => Some(3),
                    _ => None,
                };
                if let Some(literal) = target.and_then(|slot| operand(args, slot)) {
                    let id = literal
                        .strip_prefix("0x")
                        .and_then(|v| u32::from_str_radix(v, 16).ok())
                        .or_else(|| literal.parse().ok());
                    if let Some(id) = id.filter(|id| Some(*id) != active) {
                        result
                            .uses
                            .entry(id)
                            .or_default()
                            .push((i + 1, format!("{owner} · {command}")));
                    }
                }
                if let Some(actor) = active.and_then(|id| result.actors.get_mut(&id))
                    && matches!(definition.name, "PRINT_MES" | "SELECT" | "SELECT1")
                    && let Some(slot) = definition
                        .grammar
                        .split_whitespace()
                        .position(|arg| arg == "R")
                    && let Some(label) = operand(args, slot)
                    && crate::sct::lua::is_ident(label)
                    && !actor.messages.iter().any(|m| m == label)
                {
                    actor.messages.push(label.to_string());
                }
            }
            byte += line.len();
        }
        result
    }

    pub fn extract(&self, text: &mut String, id: u32) -> Result<(), String> {
        let actor = self.actors.get(&id).ok_or("No interaction to extract")?;
        if actor.external {
            return Ok(());
        }
        let newline = if text[..actor.body.end].ends_with('\n') {
            ""
        } else {
            "\n"
        };
        text.insert_str(actor.body.end, &format!("{newline}{END}M{id:05}\n"));
        text.insert_str(actor.label.start, &format!("{START}M{id:05}\n"));
        Ok(())
    }
}

// Discover only ordinary Lua files in the scene directory; never traverse symlinks.
pub fn files(dir: &Path) -> Result<BTreeMap<u32, PathBuf>, String> {
    let mut out = BTreeMap::new();
    if !dir.try_exists().map_err(|e| e.to_string())? {
        return Ok(out);
    }
    let mut todo = vec![dir.to_owned()];
    while let Some(folder) = todo.pop() {
        if fs::symlink_metadata(&folder)
            .map_err(|e| e.to_string())?
            .file_type()
            .is_symlink()
        {
            return Err(format!(
                "Actor directory is a symbolic link: {}",
                folder.display()
            ));
        }
        for item in fs::read_dir(&folder).map_err(|e| format!("{}: {e}", folder.display()))? {
            let item = item.map_err(|e| e.to_string())?;
            let ty = item.file_type().map_err(|e| e.to_string())?;
            let path = item.path();
            if ty.is_dir() {
                todo.push(path);
                continue;
            }
            if !ty.is_file() || path.extension().and_then(|s| s.to_str()) != Some("lua") {
                continue;
            }
            let src = read(&path)?;
            let id = module_id(&src).ok_or_else(|| {
                format!(
                    "{}: expected an actor event label on the first line",
                    path.display()
                )
            })?;
            if let Some(other) = out.insert(id, path.clone()) {
                return Err(format!(
                    "Duplicate event M{id:05} in {} and {}",
                    other.display(),
                    path.display()
                ));
            }
        }
    }
    Ok(out)
}

fn module_id(text: &str) -> Option<u32> {
    actor_id(
        text.lines()
            .next()?
            .trim()
            .strip_prefix("::")?
            .strip_suffix("::")?,
    )
}

pub fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))
}

fn insert_before_init(text: &mut String, block: &str) -> Result<(), String> {
    let code = code_mask(text);
    let mut byte = 0;
    for line in code.split_inclusive('\n') {
        if line.trim() == "::init::" {
            text.insert_str(byte, &format!("goto init\n{block}"));
            return Ok(());
        }
        byte += line.len();
    }
    Err("The scene needs an ::init:: entry before adding an independent interaction.".into())
}

fn wrapped(id: u32, body: &str) -> String {
    let newline = if body.ends_with('\n') { "" } else { "\n" };
    format!("{START}M{id:05}\n{body}{newline}{END}M{id:05}\n")
}

pub fn expand(main: &str, files: &BTreeMap<u32, PathBuf>) -> Result<String, String> {
    let mut out = String::new();
    let mut seen = BTreeSet::new();
    let mut at = 0;
    for m in markers(main)? {
        if !m.start || !seen.insert(m.id) {
            return Err(format!(
                "line {}: unexpected or repeated actor marker",
                m.line
            ));
        }
        let path = files
            .get(&m.id)
            .ok_or_else(|| format!("line {}: missing actor file for M{:05}", m.line, m.id))?;
        let body = read(path)?;
        out.push_str(&main[at..m.bytes.start]);
        out.push_str(&wrapped(m.id, &body));
        at = m.bytes.end;
    }
    out.push_str(&main[at..]);
    if seen.len() != files.len() {
        let mut new_events = String::new();
        for (&id, path) in files.iter().filter(|(id, _)| !seen.contains(*id)) {
            new_events.push_str(&wrapped(id, &read(path)?));
            // Events created independently on disk terminate before the next independent entry.
            new_events.push_str("stop()\n");
        }
        insert_before_init(&mut out, &new_events)?;
    }
    unique_events(&out, files)?;
    Ok(out)
}

// A second definition can still be written inline or into another module's body.
fn unique_events<V>(text: &str, modules: &BTreeMap<u32, V>) -> Result<(), String> {
    if modules.is_empty() {
        return Ok(());
    }
    let mut seen = BTreeSet::new();
    for (index, line) in code_mask(text).lines().enumerate() {
        if let Some(id) = module_id(line)
            && modules.contains_key(&id)
            && !seen.insert(id)
        {
            return Err(format!("line {}: repeated event label M{id:05}", index + 1));
        }
    }
    Ok(())
}

pub fn partition(text: &str) -> Result<(String, BTreeMap<u32, String>), String> {
    let mut main = String::new();
    let mut parts = BTreeMap::new();
    let markers = markers(text)?;
    let mut at = 0;
    for pair in markers.chunks(2) {
        let a = &pair[0];
        let Some(b) = pair.get(1).filter(|b| a.start && !b.start && a.id == b.id) else {
            return Err(format!(
                "line {}: unmatched actor marker for M{:05}",
                a.line, a.id
            ));
        };
        let body = &text[a.bytes.end..b.bytes.start];
        if module_id(body) != Some(a.id) || parts.insert(a.id, body.to_owned()).is_some() {
            return Err(format!(
                "line {}: missing or duplicate event label M{:05}",
                a.line + 1,
                a.id
            ));
        }
        main.push_str(&text[at..a.bytes.end]);
        at = b.bytes.end;
    }
    main.push_str(&text[at..]);
    unique_events(text, &parts)?;
    Ok((main, parts))
}

pub fn diagnostic(text: &str, error: &str, paths: &BTreeMap<u32, PathBuf>) -> String {
    let Some(line) = error
        .strip_prefix("line ")
        .and_then(|s| s.split_once(':'))
        .and_then(|(n, _)| n.parse::<usize>().ok())
    else {
        return error.into();
    };
    let mut open = None;
    for m in markers(text).unwrap_or_default() {
        if m.line >= line {
            break;
        }
        open = m.start.then_some((m.id, m.line));
    }
    if let Some((id, start)) = open
        && let Some(path) = paths.get(&id)
    {
        return format!("{error} ({}:{})", path.display(), line - start);
    }
    error.into()
}

// Roll back earlier writes if a later file cannot be replaced.
pub fn write_sources(updates: Vec<(PathBuf, Option<Vec<u8>>)>) -> Result<(), String> {
    let mut written = Vec::new();
    for (path, data) in updates {
        let prior = match fs::read(&path) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{}: {e}", path.display())),
        };
        let result = prior.and_then(|old| {
            if old != data {
                replace(&path, data.as_deref())?;
                written.push((path, old));
            }
            Ok(())
        });
        if let Err(err) = result {
            for (path, old) in written.into_iter().rev() {
                replace(&path, old.as_deref())?;
            }
            return Err(err);
        }
    }
    Ok(())
}

fn replace(path: &Path, bytes: Option<&[u8]>) -> Result<(), String> {
    match bytes {
        Some(bytes) => crate::assets::atomic_write(path, bytes),
        None => fs::remove_file(path).map_err(|e| format!("{}: {e}", path.display())),
    }
}

pub enum Jump {
    Message(usize),
    Line(usize),
}

#[derive(Default)]
pub struct ActorView {
    pub selected: Option<u32>,
    pub index: Index,
    source: String,
    new_id: Option<u32>,
    filter: String,
}

impl ActorView {
    fn refresh(&mut self, text: &str) {
        if self.source != text {
            self.index = Index::new(text);
            self.source = text.to_owned();
        }
        if self.selected.is_none() {
            self.selected = self.index.actors.keys().next().copied();
        }
    }

    pub fn editor(
        &mut self,
        ui: &mut eframe::egui::Ui,
        ed: &mut crate::script_edit::LuaEditor,
    ) -> Option<u32> {
        use eframe::egui;
        self.refresh(&ed.text);
        let mut extract = None;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt(("actor-selector", &ed.stem))
                .selected_text(
                    self.selected
                        .map_or_else(|| "Select actor".into(), |id| format!("Actor {id}")),
                )
                .show_ui(ui, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.filter)
                            .hint_text("Find by ID or dialogue"),
                    );
                    let query = self.filter.trim().to_lowercase();
                    for (id, actor) in &self.index.actors {
                        if !query.is_empty()
                            && !format!("m{id:05}").contains(&query)
                            && !actor.messages.iter().any(|label| {
                                label.to_lowercase().contains(&query)
                                    || ed.texts.messages.iter().any(|m| {
                                        m.id == *label && m.text.to_lowercase().contains(&query)
                                    })
                            })
                        {
                            continue;
                        }
                        ui.selectable_value(&mut self.selected, Some(*id), format!("Actor {id}"));
                    }
                });
            if ui.button("New interaction…").clicked() {
                self.new_id = (1..=99999).find(|id| !self.index.actors.contains_key(id));
            }
        });
        if let Some(mut id) = self.new_id {
            ui.horizontal(|ui| {
                ui.label("Actor ID");
                ui.add(egui::DragValue::new(&mut id).range(0..=99999));
                self.new_id = Some(id);
                if ui
                    .add_enabled(
                        !self.index.actors.contains_key(&id),
                        egui::Button::new("Add interaction"),
                    )
                    .clicked()
                {
                    match new_interaction(&mut ed.text, id) {
                        Ok(()) => {
                            self.selected = Some(id);
                            self.new_id = None;
                            self.refresh(&ed.text);
                        }
                        Err(e) => ed.status = Some((false, e)),
                    }
                }
                if ui.button("Cancel").clicked() {
                    self.new_id = None;
                }
            });
        }
        let Some((id, actor)) = self
            .selected
            .and_then(|id| self.index.actors.get(&id).map(|a| (id, a)))
        else {
            ui.weak("Add an interaction to give an actor an event block.");
            return None;
        };
        ui.horizontal_wrapped(|ui| {
            ui.monospace(format!("::M{id:05}::"));
            if actor.external {
                ui.label("Separate Lua file");
            } else if ui
                .button("Extract to actor file")
                .on_hover_text("Save this interaction in its own Lua file and compile the scene")
                .clicked()
            {
                extract = Some(id);
            }
            if ui.small_button("Open in scene Lua").clicked() {
                ed.goto_line = Some(actor.line);
            }
        });
        let range = actor.body.clone();
        let mut body = ed.text[range.clone()].to_owned();
        egui::ScrollArea::both()
            .id_salt(("actor-editor", &ed.stem, id))
            .auto_shrink(false)
            .show(ui, |ui| {
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _: f32| {
                    let job = crate::script_edit::highlight(
                        buf.as_str(),
                        egui::TextStyle::Monospace.resolve(ui.style()),
                    );
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                if egui::TextEdit::multiline(&mut body)
                    .id_salt(("interaction", &ed.stem, id))
                    .code_editor()
                    .desired_width(f32::INFINITY)
                    .desired_rows(16)
                    .layouter(&mut layouter)
                    .show(ui)
                    .response
                    .changed()
                {
                    if !body.is_empty() && !body.ends_with('\n') {
                        body.push('\n');
                    }
                    ed.text.replace_range(range.clone(), &body);
                    self.refresh(&ed.text);
                    // An unfinished long string or a new label must not grow the focused
                    // text field into the following event while the author is typing.
                    if let Some(a) = self.index.actors.get_mut(&id) {
                        a.body = range.start..range.start + body.len();
                    }
                }
            });
        extract
    }

    /// Whether the text has an event block for this actor.
    pub fn has(&mut self, text: &str, id: u32) -> bool {
        self.refresh(text);
        self.index.actors.contains_key(&id)
    }

    /// The Inspector's rows for an actor's interaction: the dialogue it shows and the commands
    /// elsewhere in the scene that name it. A click asks to go there.
    pub fn links(
        &mut self,
        ui: &mut eframe::egui::Ui,
        ed: &crate::script_edit::LuaEditor,
        id: u32,
    ) -> Option<Jump> {
        self.refresh(&ed.text);
        let actor = self.index.actors.get(&id)?;
        let mut jump = None;
        crate::workspace::section(ui, "Dialogue");
        let mut found = false;
        for label in &actor.messages {
            if let Some((k, msg)) = ed
                .texts
                .messages
                .iter()
                .enumerate()
                .find(|(_, m)| &m.id == label)
            {
                found = true;
                if ui
                    .link(format!(
                        "{label} · {}",
                        crate::script_help::message_preview(msg)
                    ))
                    .clicked()
                {
                    jump = Some(Jump::Message(k));
                }
            } else if let Some(line) = crate::script_help::label_line(&ed.text, label) {
                found = true;
                if ui.link(label).clicked() {
                    jump = Some(Jump::Line(line));
                }
            }
        }
        if !found {
            ui.weak("No direct dialogue references.");
        }
        crate::workspace::section(ui, "Referenced by");
        if let Some(uses) = self.index.uses.get(&id) {
            for (line, call) in uses {
                if ui.link(format!("{call} · line {line}")).clicked() {
                    jump = Some(Jump::Line(*line));
                }
            }
        } else {
            ui.weak("No direct actor commands elsewhere in this scene.");
        }
        jump
    }
}

/// Add an empty event block for actor `id` to the scene's text.
pub fn new_interaction(text: &mut String, id: u32) -> Result<(), String> {
    insert_before_init(text, &format!("::M{id:05}::\nskip(1)\nstop()\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Origin, Project, Saved};
    use crate::sct::messages::Texts;

    #[test]
    fn dialogue_commands_and_actor_operands_resolve_to_source_lines() {
        let scene = "::cut::\n-- Enter(3003)\nparallel.MV(\n 3003, 0)\nPutP(9, 3003)\nEnter(byte[3003])\n::M03003::\nLetsTalk(3003)\nPRINT_MES(BARK, default2)\nSELECT(band(1, 2), CHOICE, default2)\ntext([[::M00001::\nEnter(3003)]])\nif byte[2] then\n::M03004::\nstop()\ntail \"00\"\n";
        let index = Index::new(scene);
        let pow = &index.actors[&3003];
        assert_eq!(index.actors.len(), 2);
        assert_eq!(pow.messages, ["BARK", "CHOICE"]);
        assert_eq!(index.uses[&3003], [(3, "cut · MV".to_owned())]);
        assert!(scene[pow.body.clone()].ends_with("then\n"));
        assert_eq!(&scene[index.actors[&3004].body.clone()], "stop()\n");
    }

    #[test]
    fn extracted_event_survives_rename_build_and_conflicting_edits() {
        let root = tempfile::tempdir().unwrap();
        let project = Project::new(root.path());
        let stem = "me002a";
        let mut scene = crate::project::template(stem);
        scene.push_str("::M03003::\nskip(1)\nLetsTalk(3003)\nPRINT_MES(BARK, default2)\n::M03004::\nskip(1)\nstop()\n");
        let texts = Texts::from_json(r#"{"messages":[{"id":"BARK","text":"Woof!"}]}"#).unwrap();
        let expected = crate::sct::messages::compile(&scene, &texts).unwrap();
        Index::new(&scene).extract(&mut scene, 3003).unwrap();
        assert!(matches!(
            project.save(stem, &scene, &texts),
            Ok(Saved::Compiled(_))
        ));
        let entry = project.library(&[]).pop().unwrap();
        let compiled = project.sct_path(stem);
        assert_eq!(fs::read(&compiled).unwrap(), expected); // Includes fall-through into M03004.
        let dir = project.actors_dir(stem);
        fs::create_dir(dir.join("npcs")).unwrap();
        let path = dir.join("npcs/Pow.lua");
        fs::rename(dir.join("M03003.lua"), &path).unwrap();
        assert_eq!(project.source(&entry).unwrap(), scene);
        let main = read(&project.lua_path(stem)).unwrap();
        assert!(main.contains("-- @actor M03003\n::M03004::"));
        assert!(!main.contains("LetsTalk"));
        let hidden = format!("--[[\n{scene}]]\n");
        assert!(project.save(stem, &hidden, &texts).is_err());
        assert!(path.is_file());
        assert_eq!(read(&project.lua_path(stem)).unwrap(), main);
        let copy = crate::script_help::copy_object_block(&scene, 3003, 4001, None).unwrap();
        assert!(partition(&copy).is_ok());
        let added = dir.join("npcs/Cat.lua");
        fs::write(&added, "::M04000::\nskip(1)\nstop()\n").unwrap();
        let expanded = project.source(&entry).unwrap();
        assert!(expanded.contains("::M04000::"));
        assert!(matches!(&project.build()[0].1, Ok(Saved::Compiled(_))));
        assert!(
            project
                .save_checked(stem, &scene, &texts, Some((Origin::New, &scene, &texts)))
                .is_err()
        );
        assert!(matches!(
            project.save(stem, &expanded, &texts),
            Ok(Saved::Compiled(_))
        ));
        assert_eq!(project.source(&entry).unwrap(), expanded);
        let good = fs::read(&compiled).unwrap();
        fs::write(&path, "::M03003::\nskip(1)\nnot_a_command()\n").unwrap();
        let results = project.build();
        let Ok(Saved::NotCompiled(error)) = &results[0].1 else {
            panic!("invalid command compiled")
        };
        assert!(error.contains("Pow.lua:3"), "{error}");
        assert_eq!(fs::read(&compiled).unwrap(), good);
        fs::copy(&path, dir.join("duplicate.lua")).unwrap();
        assert!(project.source(&entry).unwrap_err().contains("Duplicate"));
        fs::remove_file(dir.join("duplicate.lua")).unwrap();
        fs::remove_file(path).unwrap();
        assert!(
            project
                .source(&entry)
                .unwrap_err()
                .contains("missing actor file")
        );
        assert_eq!(fs::read(&compiled).unwrap(), good);
    }
}
