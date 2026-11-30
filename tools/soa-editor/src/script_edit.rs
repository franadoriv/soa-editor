//! The text of the Script workspace: a script's source with line numbers and colours, saved and compiled
//! into the project (`project.rs`).

use crate::app::color;
use crate::project::Origin;
use crate::script_help::{self, Item};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use crate::sct::view::Style;
use eframe::egui::{self, text::LayoutJob, Color32, FontId, RichText, TextFormat};
use std::hash::{Hash, Hasher};
use std::sync::Arc;

const KEYWORDS: [&str; 10] = ["if", "then", "else", "end", "goto", "not", "and", "or", "function", "elseif"];
const FORMS: [&str; 13] =
    ["version", "entry", "words", "pad", "pool_name", "tail", "text", "parallel", "defer", "gosub", "switch", "skip", "stop"];
const VARIABLES: [&str; 4] = ["byte", "flag", "f", "sys"];
const LITERALS: [&str; 7] = ["fx", "band", "bor", "default", "default2", "default3", "min_float"];

/// Lua source in colours, by a small lexer for the forms the text uses.
pub fn highlight(text: &str, font: FontId) -> LayoutJob {
    let mut job = LayoutJob::default();
    tokens(text, |token, style| job.append(token, 0.0, TextFormat::simple(font.clone(), color(style))));
    job
}

pub(crate) fn tokens(text: &str, mut visit: impl FnMut(&str, Style)) {
    let b = text.as_bytes();
    let long_close = |i: usize| -> Option<usize> {
        // `[`, `=`…, `[` at i: the end of the long bracket, or the end of the text
        let level = b[i + 1..].iter().take_while(|&&c| c == b'=').count();
        if b.get(i + 1 + level) != Some(&b'[') {
            return None;
        }
        let close = format!("]{}]", "=".repeat(level));
        Some(text[i..].find(&close).map_or(text.len(), |p| i + p + close.len()))
    };
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        let style = if text[i..].starts_with("--") {
            i = if b.get(i + 2) == Some(&b'[') { long_close(i + 2) } else { None }
                .unwrap_or_else(|| text[i..].find('\n').map_or(text.len(), |p| i + p));
            Style::Dim
        } else if c == b'[' && long_close(i).is_some() {
            i = long_close(i).unwrap();
            Style::Text
        } else if c == b'"' || c == b'\'' {
            i += 1;
            while i < b.len() && b[i] != c && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
            Style::Str
        } else if text[i..].starts_with("::") {
            i += 2;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            if text[i..].starts_with("::") {
                i += 2;
            }
            Style::Label
        } else if c.is_ascii_digit() {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'.') {
                i += 1;
            }
            Style::Number
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            let word = &text[start..i];
            if KEYWORDS.contains(&word) || FORMS.contains(&word) {
                Style::Keyword
            } else if VARIABLES.contains(&word) {
                Style::Var
            } else if LITERALS.contains(&word) {
                Style::Number
            } else if matches!(b.get(i), Some(b'(' | b'"')) {
                Style::Command
            } else {
                Style::Jump
            }
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
            while i < b.len() && !b[i].is_ascii_alphanumeric() && !matches!(b[i], b'_' | b'"' | b'\'' | b'[' | b'-' | b':') {
                i += text[i..].chars().next().map_or(1, char::len_utf8);
            }
            Style::Plain
        };
        i = i.max(start + 1).min(b.len());
        while !text.is_char_boundary(i) {
            i += 1;
        }
        visit(&text[start..i], style);
    }
}

/// Inclusive source line ranges (zero based). Generated jump targets belong to their enclosing event.
pub fn fold_ranges(text: &str) -> BTreeMap<usize, usize> {
    let mut ranges = BTreeMap::new();
    let mut blocks = Vec::new();
    let mut delimiters = Vec::new();
    let mut section = None;
    let mut line: usize = 0;
    let mut add = |start: usize, end: usize| {
        if start < end {
            let last = ranges.entry(start).or_insert(end);
            *last = end.max(*last);
        }
    };
    tokens(text, |token, style| {
        let last = line + token.bytes().filter(|&c| c == b'\n').count();
        if matches!(style, Style::Text | Style::Dim) {
            add(line, last);
        } else if style == Style::Plain {
            for byte in token.bytes() {
                match byte {
                    b'(' | b'{' => delimiters.push(line),
                    b')' | b'}' => {
                        if let Some(start) = delimiters.pop() { add(start, line); }
                    }
                    b'\n' => line += 1,
                    _ => {}
                }
            }
        } else if style == Style::Label && blocks.is_empty()
            && let Some(name) = token.strip_prefix("::").and_then(|s| s.strip_suffix("::"))
            && !name.strip_prefix('_').is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        {
            if let Some(start) = section.replace(line) { add(start, line.saturating_sub(1)); }
        } else {
            match token {
                "if" | "function" | "do" | "repeat" => blocks.push(line),
                "end" | "until" => { if let Some(start) = blocks.pop() { add(start, line); } }
                _ => {}
            }
        }
        line = last;
    });
    if let Some(start) = section { add(start, text.lines().count().saturating_sub(1)); }
    ranges
}

#[derive(Default)]
struct Folds {
    source: String,
    ranges: BTreeMap<usize, usize>,
    closed: BTreeSet<usize>,
}

impl Folds {
    fn sync(&mut self, source: &str) {
        if self.source == source { return; }
        let ranges = fold_ranges(source);
        if !self.closed.is_empty() {
            // Anchor untouched headers across insertions/deletions above or below them.
            let old: Vec<_> = self.source.split('\n').collect();
            let new: Vec<_> = source.split('\n').collect();
            let front = old.iter().zip(&new).take_while(|(a,b)| a == b).count();
            let back = old[front..].iter().rev().zip(new[front..].iter().rev()).take_while(|(a,b)| a == b).count();
            self.closed = self.closed.iter().filter_map(|&line| {
                if line < front { Some(line) }
                else if line >= old.len() - back { Some(new.len() - (old.len() - line)) }
                else { None }
            }).filter(|line| ranges.contains_key(line)).collect();
        }
        self.source = source.to_owned();
        self.ranges = ranges;
    }

    fn reveal(&mut self, line: usize) {
        self.closed.retain(|start| !(*start < line && line <= self.ranges[start]));
    }

    fn hidden(&self, lines: usize) -> Vec<bool> {
        let mut hidden = vec![false; lines];
        for &start in &self.closed {
            if !hidden[start] { hidden[start+1..=self.ranges[&start]].fill(true); }
        }
        hidden
    }
}

struct FoldedLayout {
    original: Arc<egui::Galley>,
    hidden: Vec<bool>,
    visible: Arc<egui::Galley>,
}

// Keep every original character in the TextEdit, including for selection, undo and saving.
// Only collapse the height and the painted glyphs of hidden rows.
fn fold_layout(mut galley: Arc<egui::Galley>, hidden: &[bool]) -> Arc<egui::Galley> {
    let layout = Arc::make_mut(&mut galley);
    let mut removed = 0.;
    layout.mesh_bounds = egui::Rect::NOTHING;
    for (i, row) in layout.rows.iter_mut().enumerate() {
        row.pos.y -= removed;
        if hidden.get(i) == Some(&true) {
            removed += row.size.y;
            let data = Arc::make_mut(&mut row.row);
            layout.num_vertices -= data.visuals.mesh.vertices.len();
            layout.num_indices -= data.visuals.mesh.indices.len();
            data.size.y = 0.;
            data.visuals = Default::default();
        } else {
            layout.mesh_bounds = layout.mesh_bounds.union(row.visuals.mesh_bounds.translate(row.pos.to_vec2()));
        }
    }
    layout.rect.max.y -= removed;
    galley
}

pub enum Action {
    None,
    Save,
    /// Ask whether to restore the script to the disc's version (or delete a new one).
    Remove,
    /// Show the scene's map, with this object selected.
    Scene(Option<u32>),
}

/// The search bar (Ctrl+F): the text sought and the match shown.
struct Find {
    query: String,
    index: usize,
    focus: bool,
}

/// Lines of the running script to colour: those that ran, the one the main thread is on (1-based).
pub struct Exec {
    pub ran: HashSet<usize>,
    pub current: Option<usize>,
}

const RAN: Color32 = Color32::from_rgba_premultiplied(40, 34, 8, 40);
const RUNNING: Color32 = Color32::from_rgba_premultiplied(20, 70, 28, 90);
const FOUND: Color32 = Color32::from_rgba_premultiplied(60, 36, 0, 60);
const FOUND_NOW: Color32 = Color32::from_rgba_premultiplied(120, 72, 0, 120);

/// The completion list shown under the cursor: where the typed word starts and ends (characters), the
/// choices and the one selected.
struct Popup {
    start: usize,
    end: usize,
    items: Vec<Item>,
    selected: usize,
}

pub struct LuaEditor {
    pub stem: String,
    pub origin: Origin,
    pub text: String,
    /// The text as last loaded or saved, to tell unsaved changes.
    pub saved: String,
    /// The script's messages, apart from the text (`sct::messages`), and as last loaded or saved.
    pub texts: crate::sct::messages::Texts,
    pub saved_texts: crate::sct::messages::Texts,
    /// The outcome of the last save: (compiled, message).
    pub status: Option<(bool, String)>,
    /// Line to show and put the cursor on (1-based), from a compile error.
    pub goto_line: Option<usize>,
    /// For a new scene: the scene whose map it uses, or what is missing.
    pub scene_map: Option<Result<String, String>>,
    cache: Option<(u64, LayoutJob)>,
    folds: Folds,
    folded_layout: Option<FoldedLayout>,
    popup: Option<Popup>,
    /// Escape closed the list for this word (its start and text); it stays closed until the word changes.
    dismissed: Option<(usize, String)>,
    /// Word position to line, for the text of this hash (the execution highlight).
    exec_map: Option<(u64, Result<BTreeMap<usize, usize>, String>)>,
    /// Scroll to the line the script runs, and the line last scrolled to.
    pub follow: bool,
    followed: Option<usize>,
    find: Option<Find>,
    /// A match to select and scroll to (characters).
    reveal: Option<(usize, usize)>,
    /// Clear: the trace's script load and retrace when it was pressed, and what had run by then.
    cleared: Option<(u32, u32, HashSet<usize>)>,
    /// The object under the pointer when the context menu opened.
    menu_object: Option<u32>,
    /// An action chosen in the text (the context menu).
    chosen: Option<Action>,
}

fn error_line(message: &str) -> Option<usize> {
    message.strip_prefix("line ")?.split(':').next()?.parse().ok()
}

impl LuaEditor {
    pub fn new(stem: String, origin: Origin, text: String) -> Self {
        LuaEditor {
            stem,
            origin,
            saved: text.clone(),
            text,
            texts: Default::default(),
            saved_texts: Default::default(),
            status: None,
            goto_line: None,
            scene_map: None,
            cache: None,
            folds: Folds::default(),
            folded_layout: None,
            popup: None,
            dismissed: None,
            exec_map: None,
            follow: true,
            followed: None,
            find: None,
            reveal: None,
            cleared: None,
            menu_object: None,
            chosen: None,
        }
    }

    /// With these messages (the script's texts file).
    pub fn with_texts(mut self, texts: crate::sct::messages::Texts) -> Self {
        self.saved_texts = texts.clone();
        self.texts = texts;
        self
    }

    /// The lines to colour for a trace of this script, or why there are none.
    pub fn exec(&mut self, trace: &crate::play::Trace) -> Result<Exec, String> {
        if self.dirty() {
            return Err("unsaved changes: the highlight follows the saved text, save to see it".into());
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.text.hash(&mut h);
        self.texts.to_json().hash(&mut h);
        let key = h.finish();
        if self.exec_map.as_ref().is_none_or(|(k, _)| *k != key) {
            // the messages go back in, where the game has them, so that the words fall where they ran; their
            // own lines (not in the text) count as line 0
            let merged = crate::sct::messages::merge(&self.text, &self.texts);
            let map = crate::sct::lua_compile::compile_lines(&merged.text).and_then(|(doc, lines)| {
                let (_, placed) = crate::sct::lua::assemble_lines(&doc)?;
                let lines: Vec<usize> = lines.iter().map(|&l| merged.lua_line(l).unwrap_or(0)).collect();
                Ok(crate::sct::lua::line_map(&placed, &lines))
            });
            self.exec_map = Some((key, map));
        }
        let map = match &self.exec_map {
            Some((_, Ok(map))) => map,
            Some((_, Err(e))) => return Err(format!("the text does not compile ({e})")),
            None => unreachable!(),
        };
        let line = |w: usize| map.range(..=w).next_back().map(|(_, &l)| l).filter(|&l| l > 0);
        // after Clear, only what runs from then on (and no running line until the port writes again)
        let cleared = self.cleared.as_ref().filter(|(g, _, _)| *g == trace.generation);
        let ran = trace.ran.iter().filter(|w| cleared.is_none_or(|(_, _, old)| !old.contains(w)));
        let current = if cleared.is_some_and(|(_, f, _)| *f == trace.frame) { None } else { trace.current.and_then(line) };
        Ok(Exec { ran: ran.filter_map(|&w| line(w)).collect(), current })
    }

    /// Character ranges of `query` in the text, ignoring ASCII case.
    fn matches(&self, query: &str) -> Vec<(usize, usize)> {
        if query.is_empty() {
            return Vec::new();
        }
        let (hay, needle) = (self.text.to_ascii_lowercase(), query.to_ascii_lowercase());
        let len = needle.chars().count();
        let mut out = Vec::new();
        let mut chars = 0;
        let mut last = 0;
        for (b, _) in hay.match_indices(&needle) {
            chars += hay[last..b].chars().count();
            last = b;
            out.push((chars, chars + len));
        }
        out
    }

    pub fn dirty(&self) -> bool {
        self.text != self.saved || self.texts != self.saved_texts
    }

    /// The line and message of the last save's compile error.
    pub fn error(&self) -> Option<(usize, String)> {
        let (false, msg) = self.status.as_ref()? else { return None };
        let line = error_line(msg.split_once('(').map_or("", |p| p.1))?;
        Some((line, msg.clone()))
    }

    /// Open the find bar, or put the cursor in it (Ctrl+F, the Edit menu).
    pub fn open_find(&mut self) {
        match &mut self.find {
            Some(f) => f.focus = true,
            None => self.find = Some(Find { query: String::new(), index: 0, focus: true }),
        }
    }

    /// Compile the text without saving and show the error, if any (for a project script just opened);
    /// `built` tells whether an earlier version was compiled.
    pub fn check(&mut self, built: bool) {
        if let Err(e) = crate::sct::messages::compile(&self.text, &self.texts) {
            self.goto_line = error_line(&e);
            let sct = if built { "the .sct is the last version that compiled" } else { "there is no .sct yet" };
            self.status = Some((false, format!("It does not compile ({e}); {sct}")));
        }
    }

    /// Record the outcome of a save made by the caller.
    pub fn saved_as(&mut self, origin: Origin, compiled: Result<usize, String>) {
        self.saved = self.text.clone();
        self.saved_texts = self.texts.clone();
        self.origin = origin;
        self.status = Some(match compiled {
            Ok(n) => (true, format!("Saved and compiled: {}.sct, {n} bytes", self.stem)),
            Err(e) => {
                self.goto_line = error_line(&e);
                (false, format!("Saved, but it does not compile ({e}); the .sct, if any, is the last version that compiled"))
            }
        });
    }

    /// The script's text with its bar. `trace`: what the scene's script ran in the PC port; `port`: `None` while the port runs,
    /// else how its last run ended (it closed, it crashed).
    pub fn ui(&mut self, ui: &mut egui::Ui, trace: Option<&crate::play::Trace>, port: Option<&str>) -> Action {
        let (mut action, exec) = self.header(ui, trace, port);
        self.text_ui(ui, &mut action, exec);
        action
    }

    /// The bar above the script's text: the script's name and origin, Save and compile, the outcome of the last
    /// save, and what the running scene ran (`port`: None while the port runs, else how its last run ended).
    /// Also the lines to colour, which the text below shows.
    pub fn header(&mut self, ui: &mut egui::Ui, trace: Option<&crate::play::Trace>, port: Option<&str>) -> (Action, Option<Result<Exec, String>>) {
        let mut action = Action::None;
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::S)) {
            action = Action::Save;
        }
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::F)) {
            self.open_find();
        }
        ui.horizontal(|ui| {
            let what = match self.origin {
                Origin::Disc => "from the disc, not in the project yet",
                Origin::Modified => "changed in the project",
                Origin::New => "new in the project",
            };
            ui.label(RichText::new(format!("{}.sct", self.stem)).strong());
            ui.label(RichText::new(what).color(color(Style::Dim)));
            match &self.scene_map {
                Some(Ok(map)) => {
                    ui.label(RichText::new(format!("a scene, on the map of {map}")).color(color(Style::Dim)));
                }
                Some(Err(e)) => {
                    ui.colored_label(color(Style::Problem), e);
                }
                None => {}
            }
            if self.dirty() {
                ui.label(RichText::new("● unsaved").color(color(Style::Number)));
            }
            if ui.button("Save and compile (Ctrl+S)").clicked() {
                action = Action::Save;
            }
            let (label, tip) = match self.origin {
                Origin::New => ("🗑 Delete script…", "delete this new script from the project (asks first)"),
                _ => ("↺ Restore from the disc…", "put the disc's version back: the project's copy and any unsaved change go (asks first)"),
            };
            if (self.origin != Origin::Disc || self.dirty()) && ui.button(label).on_hover_text(tip).clicked() {
                action = Action::Remove;
            }
        });
        if let Some((ok, msg)) = &self.status {
            ui.horizontal(|ui| {
                ui.colored_label(if *ok { color(Style::Str) } else { color(Style::Problem) }, msg);
                if let Some(n) = error_line(msg.split_once('(').map_or("", |p| p.1))
                    && ui.small_button(format!("show line {n}")).clicked()
                {
                    self.goto_line = Some(n);
                }
            });
        }
        // the running script: which lines ran (yellow), which runs now (green, while the port runs)
        let mut exec = trace.filter(|t| t.is_of(&self.stem)).map(|t| self.exec(t));
        if port.is_some()
            && let Some(Ok(e)) = &mut exec
        {
            e.current = None;
        }
        if let Some(e) = &exec {
            ui.horizontal(|ui| {
                let swatch = |ui: &mut egui::Ui, fill: Color32, text: &str, tip: &str| {
                    ui.label(RichText::new(format!(" {text} ")).background_color(fill).color(Color32::WHITE).small()).on_hover_text(tip);
                };
                match port {
                    None => {
                        ui.label(RichText::new("▶ running in the PC port").color(color(Style::Str)).small());
                    }
                    Some(end) => {
                        ui.label(RichText::new(format!("■ last run: {end}")).color(color(Style::Dim)).small());
                    }
                }
                match e {
                    Ok(e) => {
                        let ran = format!("{} lines ran", e.ran.len());
                        swatch(ui, Color32::from_rgb(110, 92, 30), &ran, "lines coloured yellow ran in the port (since Play, or since Clear)");
                        if port.is_none() {
                            let now = e.current.map_or("no line now".to_string(), |l| format!("line {l} now"));
                            swatch(ui, Color32::from_rgb(40, 130, 60), &now, "the line coloured green is the one the scene's main thread runs now");
                        }
                    }
                    Err(msg) => {
                        ui.label(RichText::new(msg).color(color(Style::Dim)).small());
                    }
                }
                if port.is_none() {
                    ui.checkbox(&mut self.follow, "follow the running line");
                }
                if ui.small_button("Clear").on_hover_text("forget what ran so far: only what runs from now on is coloured").clicked()
                    && let Some(t) = trace
                {
                    self.cleared = Some((t.generation, t.frame, t.ran.iter().copied().collect()));
                }
            });
        }
        (action, exec)
    }

    /// The text: the editor's own, with line numbers, colours, completion, Ctrl+F and the lines that ran.
    fn text_ui(&mut self, ui: &mut egui::Ui, action: &mut Action, exec: Option<Result<Exec, String>>) {
        // Ctrl+F
        let mut matches = self.find.as_ref().map(|f| self.matches(&f.query)).unwrap_or_default();
        let mut changed_find = false;
        let mut close_find = false;
        if let Some(f) = &mut self.find {
            let mut step: i64 = 0;
            ui.horizontal(|ui| {
                ui.label("Find:");
                let field = ui.add(egui::TextEdit::singleline(&mut f.query).desired_width(260.0).hint_text("text in this script"));
                if f.focus {
                    field.request_focus();
                    f.focus = false;
                }
                if field.changed() {
                    f.index = 0;
                    step = 0;
                    changed_find = true;
                }
                if field.lost_focus() {
                    let (enter, shift, escape) = ui.input(|i| (i.key_pressed(egui::Key::Enter), i.modifiers.shift, i.key_pressed(egui::Key::Escape)));
                    if escape {
                        close_find = true;
                    } else if enter {
                        step = if shift { -1 } else { 1 };
                        f.focus = true;
                    }
                }
                if ui.input(|i| i.key_pressed(egui::Key::F3)) {
                    step = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                }
                ui.label(match matches.len() {
                    0 if f.query.is_empty() => String::new(),
                    0 => "no match".into(),
                    n => format!("{} of {n}", f.index.min(n - 1) + 1),
                });
                if ui.small_button("▲").on_hover_text("previous (Shift+Enter, Shift+F3)").clicked() {
                    step = -1;
                }
                if ui.small_button("▼").on_hover_text("next (Enter, F3)").clicked() {
                    step = 1;
                }
                if ui.small_button("✕").on_hover_text("close (Esc)").clicked() {
                    close_find = true;
                }
            });
            if step != 0 && !matches.is_empty() {
                let n = matches.len() as i64;
                f.index = ((f.index as i64 + step).rem_euclid(n)) as usize;
                self.reveal = Some(matches[f.index]);
            }
        }
        if changed_find && let Some(find) = &self.find {
            matches = self.matches(&find.query);
            self.reveal = matches.first().copied();
        }
        if close_find {
            self.find = None;
        }
        ui.separator();

        // keys for the completion list, taken before the text edit sees them
        let (mut up, mut down, mut accept, mut close) = (false, false, false, false);
        if self.popup.is_some() {
            ui.input_mut(|i| {
                up = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp);
                down = i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown);
                accept = i.consume_key(egui::Modifiers::NONE, egui::Key::Tab) || i.consume_key(egui::Modifiers::NONE, egui::Key::Enter);
                close = i.consume_key(egui::Modifiers::NONE, egui::Key::Escape);
            });
        }
        let font = egui::TextStyle::Monospace.resolve(ui.style());
        let row_h = ui.fonts_mut(|f| f.row_height(&font));
        let lines = self.text.matches('\n').count() + 1;
        self.folds.sync(&self.text);
        let id = ui.make_persistent_id(("lua-source", &self.stem));
        let mut area = egui::ScrollArea::both().id_salt(("lua-scroll", &self.stem)).auto_shrink(false);
        let current = exec.as_ref().and_then(|e| e.as_ref().ok()).and_then(|e| e.current);
        let follow = current.filter(|_| self.follow && current != self.followed);
        for line in [follow, self.goto_line].into_iter().flatten() {
            self.folds.reveal(line.saturating_sub(1));
        }
        if let Some((start, _)) = self.reveal {
            self.folds.reveal(self.text.chars().take(start).filter(|&c| c == '\n').count());
        }
        let hidden = self.folds.hidden(lines);
        let visible_index = |line: usize| hidden[..line.min(lines)].iter().filter(|&&hide| !hide).count() as f32;
        if let Some(line) = follow {
            area = area.vertical_scroll_offset((visible_index(line.saturating_sub(1)) - 9.).max(0.) * row_h);
        }
        self.followed = current;
        if let Some((start, end)) = self.reveal.take() {
            let line = self.text.chars().take(start).filter(|&c| c == '\n').count();
            area = area.vertical_scroll_offset((visible_index(line) - 8.0).max(0.0) * row_h);
            let mut state = egui::TextEdit::load_state(ui.ctx(), id).unwrap_or_default();
            state.cursor.set_char_range(Some(egui::text_selection::CCursorRange::two(
                egui::text::CCursor::new(start),
                egui::text::CCursor::new(end),
            )));
            state.store(ui.ctx(), id);
        }
        if let Some(line) = self.goto_line.take() {
            area = area.vertical_scroll_offset((visible_index(line.saturating_sub(1)) - 7.0).max(0.0) * row_h);
            let index: usize = self.text.split_inclusive('\n').take(line.saturating_sub(1)).map(|l| l.chars().count()).sum();
            if let Some(mut state) = egui::TextEdit::load_state(ui.ctx(), id) {
                let cursor = egui::text::CCursor::new(index);
                state.cursor.set_char_range(Some(egui::text_selection::CCursorRange::one(cursor)));
                state.store(ui.ctx(), id);
            }
            ui.memory_mut(|m| m.request_focus(id));
        }
        let cache = &mut self.cache;
        let folded = &mut self.folded_layout;
        let has_folds = !self.folds.closed.is_empty();
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, _wrap: f32| {
            let text = buf.as_str();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            text.hash(&mut h);
            let key = h.finish();
            if cache.as_ref().is_none_or(|c| c.0 != key) {
                *cache = Some((key, highlight(text, font.clone())));
            }
            let mut job = cache.as_ref().unwrap().1.clone();
            job.wrap.max_width = f32::INFINITY;
            let original = ui.fonts_mut(|f| f.layout_job(job));
            if !has_folds {
                *folded = None;
                return original;
            }
            if let Some(last) = folded && Arc::ptr_eq(&last.original, &original) && last.hidden == hidden {
                return last.visible.clone();
            }
            let visible = fold_layout(original.clone(), &hidden);
            *folded = Some(FoldedLayout { original, hidden: hidden.clone(), visible: visible.clone() });
            visible
        };
        let gutter_width = (lines.to_string().len() as f32 + 4.) * font.size * 0.65;
        let text = &mut self.text;
        let scroll = area
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.allocate_space(egui::vec2(gutter_width, row_h));
                    egui::TextEdit::multiline(text)
                        .id(id)
                        .code_editor()
                        .frame(egui::Frame::NONE)
                        .margin(egui::Margin::ZERO)
                        .desired_width(f32::INFINITY)
                        .layouter(&mut layouter)
                        .show(ui)
                })
                .inner
            });
        let (output, view) = (scroll.inner, scroll.inner_rect);
        let mut toggled = None;
        let gutter = ui.painter().with_clip_rect(view);
        for (i, row) in output.galley.rows.iter().enumerate() {
            let r = row.rect().translate(output.galley_pos.to_vec2());
            if r.height() == 0. || r.bottom() < view.top() { continue; }
            if r.top() > view.bottom() { break; }
            let right = output.galley_pos.x - 4.;
            gutter.text(egui::pos2(right-17., r.center().y), egui::Align2::RIGHT_CENTER,
                        (i+1).to_string(), font.clone(), color(Style::Dim));
            if let Some(&last) = self.folds.ranges.get(&i) {
                let rect = egui::Rect::from_x_y_ranges(right-16. ..= right, r.y_range());
                let resp = ui.interact(rect.intersect(view), id.with(("fold", i)), egui::Sense::click());
                let closed = self.folds.closed.contains(&i);
                gutter.text(rect.center(), egui::Align2::CENTER_CENTER, if closed { "▶" } else { "▼" },
                            font.clone(), if closed || resp.hovered() { Color32::WHITE } else { color(Style::Dim) });
                if resp.on_hover_text(format!("{} lines {}–{}", if closed { "Expand" } else { "Collapse" }, i+1, last+1)).clicked() {
                    toggled = Some(i);
                }
            }
        }
        if let Some(i) = toggled {
            if !self.folds.closed.remove(&i) {
                self.folds.closed.insert(i);
                // A cursor inside the newly collapsed block moves to its header.
                if let Some(c) = output.cursor_range {
                    let row = output.galley.layout_from_cursor(c.primary).row;
                    if row > i && row <= self.folds.ranges[&i] {
                        let at: usize = self.text.split_inclusive('\n').take(i).map(|s| s.chars().count()).sum();
                        let mut state = output.state.clone();
                        state.cursor.set_char_range(Some(egui::text_selection::CCursorRange::one(egui::text::CCursor::new(at))));
                        state.store(ui.ctx(), id);
                    }
                }
            }
            self.popup = None;
            ui.ctx().request_repaint();
        } else if output.response.has_focus() && let Some(c) = output.cursor_range {
            let row = output.galley.layout_from_cursor(c.primary).row;
            if hidden.get(row) == Some(&true) { self.folds.reveal(row); ui.ctx().request_repaint(); }
        }
        // the bands: lines that ran, the running line, the matches of Ctrl+F; only in the visible part
        let painter = ui.painter().with_clip_rect(view);
        let row = |line: usize| output.galley.rows.get(line.wrapping_sub(1)).filter(|r| r.size.y > 0.).map(|r| r.rect().translate(output.galley_pos.to_vec2()));
        let band = |r: egui::Rect| egui::Rect::from_x_y_ranges(view.x_range(), r.y_range());
        if let Some(Ok(e)) = &exec {
            for &l in &e.ran {
                if Some(l) != e.current
                    && let Some(r) = row(l)
                {
                    painter.rect_filled(band(r), 0.0, RAN);
                }
            }
            if let Some(r) = e.current.and_then(row) {
                painter.rect_filled(band(r), 0.0, RUNNING);
            }
        }
        if let Some(f) = &self.find {
            for (k, &(a, b)) in matches.iter().enumerate() {
                let p = |c: usize| output.galley.pos_from_cursor(egui::text::CCursor::new(c)).translate(output.galley_pos.to_vec2());
                let r = p(a).union(p(b));
                painter.rect_filled(r, 2.0, if k == f.index { FOUND_NOW } else { FOUND });
            }
        }
        self.assist(ui, id, output, (up, down, accept, close));
        if let Some(a) = self.chosen.take() {
            *action = a;
        }
    }

    /// Completion, the signature of the command being typed, tooltips and Ctrl+click on a label.
    fn assist(&mut self, ui: &egui::Ui, id: egui::Id, output: egui::text_edit::TextEditOutput, keys: (bool, bool, bool, bool)) {
        let (up, down, accept, close) = keys;
        let response = &output.response.response;
        let to_screen = |at: usize| output.galley_pos + output.galley.pos_from_cursor(egui::text::CCursor::new(at)).left_bottom().to_vec2();
        // right-click on an object's number or block: show it in the scene
        if response.secondary_clicked()
            && let Some(pos) = response.interact_pointer_pos()
        {
            let at = output.galley.cursor_from_pos(pos - output.galley_pos).index.0;
            self.menu_object = script_help::object_at(&self.text, at);
        }
        let menu_object = self.menu_object;
        let mut chosen = None;
        response.context_menu(|ui| {
            match menu_object {
                Some(o) => {
                    if ui.button(format!("Show object {o} in the scene")).clicked() {
                        chosen = Some(Action::Scene(Some(o)));
                        ui.close();
                    }
                }
                None => {
                    if ui.button("Show this scene's map").clicked() {
                        chosen = Some(Action::Scene(None));
                        ui.close();
                    }
                }
            }
        });
        if chosen.is_some() {
            self.chosen = chosen;
        }
        // pointer: a tooltip for the word under it, Ctrl+click on a label goes to it
        if let Some(pos) = response.hover_pos() {
            let at = output.galley.cursor_from_pos(pos - output.galley_pos).index.0;
            if script_help::word_at(&self.text, at).is_some() {
                let clicked = response.clicked() && ui.input(|i| i.modifiers.command);
                if clicked && let Some(line) = script_help::jump_at(&self.text, at) {
                    self.goto_line = Some(line);
                } else if let Some(lines) = script_help::word_at(&self.text, at)
                .and_then(|w| self.texts.get(&w).map(script_help::describe_message))
                .or_else(|| script_help::describe_at(&self.text, at))
            {
                    response.clone().on_hover_ui_at_pointer(|ui| {
                        ui.set_max_width(520.0);
                        ui.label(RichText::new(&lines[0]).monospace().strong());
                        for l in &lines[1..] {
                            ui.label(l);
                        }
                    });
                }
            }
        }
        let Some(cursor) = output.cursor_range.filter(|_| response.has_focus()) else {
            self.popup = None;
            return;
        };
        let at = cursor.primary.index.0;
        // a choice taken from the list shown last frame
        if let Some(p) = self.popup.as_mut() {
            let n = p.items.len();
            if up {
                p.selected = (p.selected + n - 1) % n;
            }
            if down {
                p.selected = (p.selected + 1) % n;
            }
        }
        if close && let Some(p) = self.popup.take() {
            self.dismissed = Some((p.start, self.text.chars().skip(p.start).take(p.end - p.start).collect()));
            return;
        }
        let mut chosen = None;
        if accept && let Some(p) = self.popup.take() {
            chosen = Some((p.start, p.end, p.items[p.selected].clone()));
        }
        // the list itself
        if let Some(p) = &self.popup {
            let mut clicked = None;
            egui::Area::new(id.with("complete")).order(egui::Order::Foreground).fixed_pos(to_screen(p.end)).show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    for (i, item) in p.items.iter().enumerate() {
                        let style = match item.kind {
                            script_help::Kind::Command => Style::Command,
                            script_help::Kind::Keyword => Style::Keyword,
                            script_help::Kind::Variable => Style::Var,
                            script_help::Kind::Label => Style::Label,
                        };
                        let mut job = LayoutJob::default();
                        job.append(&item.label, 0.0, TextFormat::simple(FontId::monospace(13.0), color(style)));
                        if item.detail != item.label && !item.detail.starts_with(&format!("{}(", item.label)) || item.kind == script_help::Kind::Command {
                            let detail = if item.kind == script_help::Kind::Command { &item.detail[item.label.len()..] } else { &item.detail };
                            job.append(detail, 12.0, TextFormat::simple(FontId::proportional(12.0), color(Style::Dim)));
                        }
                        if ui.selectable_label(i == p.selected, job).clicked() {
                            clicked = Some(i);
                        }
                    }
                    ui.label(RichText::new("Tab or Enter: insert · Esc: close").small().color(color(Style::Dim)));
                });
            });
            if let Some(i) = clicked {
                chosen = Some((p.start, p.end, p.items[i].clone()));
            }
        }
        if let Some((start, end, item)) = chosen {
            let byte = |c: usize| self.text.char_indices().nth(c).map_or(self.text.len(), |(b, _)| b);
            let (a, b) = (byte(start), byte(end));
            self.text.replace_range(a..b, &item.insert);
            let caret = start + item.insert.chars().count() - item.back;
            let mut state = output.state.clone();
            state.cursor.set_char_range(Some(egui::text_selection::CCursorRange::one(egui::text::CCursor::new(caret))));
            state.store(ui.ctx(), id);
            ui.memory_mut(|m| m.request_focus(id));
            self.popup = None;
            ui.ctx().request_repaint();
            return;
        }
        // the list for what is typed now: it opens only on typing, and stays while the same word is typed
        let typed = script_help::prefix_at(&self.text, at).filter(|(_, w)| !w.is_empty());
        let open = self.popup.as_ref().filter(|p| typed.as_ref().is_some_and(|(s, _)| *s == p.start));
        let selected = open.map_or(0, |p| p.selected);
        if !response.changed() && open.is_none() {
            self.popup = None;
        } else {
            self.popup = typed.and_then(|(start, word)| {
                if self.dismissed.as_ref().is_some_and(|d| d.0 == start && d.1 == word) {
                    return None;
                }
                let items: Vec<Item> = script_help::complete(&self.text, &word).into_iter().take(12).collect();
                (!items.is_empty()).then(|| Popup { start, end: at, selected: selected.min(items.len() - 1), items })
            });
        }
        // the signature of the command whose arguments are being typed
        if self.popup.is_none() && let Some((op, arg)) = script_help::call_at(&self.text, at) {
            let lines = script_help::describe(op);
            let line_top = output.galley_pos + output.galley.pos_from_cursor(egui::text::CCursor::new(at)).left_top().to_vec2();
            egui::Area::new(id.with("signature")).order(egui::Order::Foreground).pivot(egui::Align2::LEFT_BOTTOM).fixed_pos(line_top).show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style()).show(ui, |ui| {
                    ui.set_max_width(560.0);
                    ui.label(RichText::new(&lines[0]).monospace().color(color(Style::Command)));
                    let note = lines.last().filter(|_| lines.len() > 2).cloned().unwrap_or_default();
                    let short: String = note.chars().take(160).collect();
                    ui.label(RichText::new(format!("argument {}{}", arg + 1, if short.is_empty() { String::new() } else { format!(" · {short}") })).small().color(color(Style::Dim)));
                });
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlight_keeps_every_byte() {
        let src = "-- note\nversion(2002, 6, 14, 0)\n::init::\nif flag[0x5] == 0 then\n  text([[《Vyse》 a\nb]])\nend\nmodel_unload(\"a.mld\") --[[ x ]]\ngoto init\n";
        let job = highlight(src, FontId::monospace(12.0));
        assert_eq!(job.text, src);
        let at = |needle: &str| {
            job.sections.iter().find(|s| &src[s.byte_range.start.0..s.byte_range.end.0] == needle).map(|s| s.format.color)
        };
        assert_eq!(at("::init::"), Some(color(Style::Label)));
        assert_eq!(at("model_unload"), Some(color(Style::Command)));
        assert_eq!(at("flag"), Some(color(Style::Var)));
    }

    #[test]
    fn folds_follow_source_headers_and_ignore_dialogue_and_comments() {
        let source = "::M03000::\nif flag[1] then\n  if flag[2] then\n    wait(2)\n  end\nend\n::_123::\n--[[\n::fake::\nend\n]]\ntext([=[if\n::fake2::]=])\nstop()\n::M04000::\nstop()\n";
        let mut folds = Folds::default();
        folds.sync(source);
        assert_eq!(folds.ranges, BTreeMap::from([(0,13),(1,5),(2,4),(7,10),(11,12),(14,15)]));
        folds.closed.extend([0,2]);
        folds.sync(&format!("-- added above\n{source}"));
        assert_eq!(folds.closed, BTreeSet::from([1,3]));
        folds.reveal(6);
        assert_eq!(folds.closed, BTreeSet::from([3]));
    }

    #[test]
    fn gutter_folds_without_modifying_text_and_goto_reveals_hidden_lines() {
        let source = "::M03000::\nwait(1)\nstop()\n::M04000::\nstop()\n";
        let mut ed = LuaEditor::new("fold-test".into(), Origin::New, source.into());
        let ctx = egui::Context::default();
        let mut time = 0.0;
        let mut draw = |ed: &mut LuaEditor, events| {
            time += 0.12;
            let input = egui::RawInput { time: Some(time), events,
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(900., 600.))),
                ..Default::default() };
            ctx.run_ui(input, |ui| { ed.ui(ui, None, None); }).shapes
        };
        draw(&mut ed, vec![]);
        let triangles = draw(&mut ed, vec![]).into_iter().filter_map(|s| match s.shape {
            egui::Shape::Text(t) if t.galley.text() == "▼" => Some(t.visual_bounding_rect().center()),
            _ => None,
        }).collect::<Vec<_>>();
        assert_eq!(triangles.len(), 2);
        let pos = triangles[0];
        for pressed in [true, false] {
            draw(&mut ed, vec![egui::Event::PointerMoved(pos), egui::Event::PointerButton {
                pos, pressed, button: egui::PointerButton::Primary, modifiers: egui::Modifiers::NONE,
            }]);
        }
        let layout = draw(&mut ed, vec![]).into_iter().find_map(|s| match s.shape {
            egui::Shape::Text(t) if t.galley.text() == source => Some(t.galley),
            _ => None,
        }).unwrap();
        assert_eq!(layout.rows[1].size.y, 0.);
        assert!(layout.rows[1].visuals.mesh.is_empty());
        assert!(layout.rows[3].size.y > 0.);
        assert!(!ed.dirty());
        ed.goto_line = Some(5);
        draw(&mut ed, vec![]);
        draw(&mut ed, vec![egui::Event::Text("-- note ".into())]);
        assert_eq!(ed.text, source.replace("::M04000::\nstop()", "::M04000::\n-- note stop()"));
        assert!(ed.folds.closed.contains(&0));
        ed.goto_line = Some(2);
        draw(&mut ed, vec![]);
        assert!(ed.folds.closed.is_empty());
    }

    #[test]
    fn error_lines() {
        assert_eq!(error_line("line 12: unknown command `x`"), Some(12));
        assert_eq!(error_line("no line"), None);
    }
}
