//! Scene-local dialogue groups and message editing. The game still addresses each message by its label.
use crate::script_edit::{LuaEditor, tokens};
use crate::sct::messages::{self, Message, Texts};
use crate::sct::view::Style;
use eframe::egui::{self, RichText};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

// M0004|0000, MQ016|0000 and Ms013a|000. Keep unfamiliar names individually addressable.
fn group(id: &str) -> &str {
    let b = id.as_bytes();
    if b.len() == 9 && b[0] == b'M' {
        if b[2..].iter().all(u8::is_ascii_digit) && b[1].is_ascii_alphanumeric() {
            return &id[..5];
        }
        if b[1].is_ascii_alphabetic()
            && b[2..5].iter().all(u8::is_ascii_digit)
            && b[5].is_ascii_alphabetic()
            && b[6..].iter().all(u8::is_ascii_digit)
        {
            return &id[..6];
        }
    }
    ""
}

fn title(texts: &Texts, prefix: &str) -> String {
    if prefix.is_empty() {
        return "Other messages".into();
    }
    match texts.group_names.get(prefix) {
        Some(name) => format!("{name} · {prefix}"),
        None => {
            let preview = texts
                .messages
                .iter()
                .find(|m| group(&m.id) == prefix)
                .map(crate::script_help::message_preview)
                .unwrap_or_default();
            format!("{prefix} · {}", preview.chars().take(44).collect::<String>())
        }
    }
}

// Restrict new names to ordinary operands the script reader can resolve as labels.
fn is_message_id(name: &str) -> bool {
    let mut usable = false;
    tokens(name, |token, style| usable = token == name && style == Style::Jump);
    usable && crate::sct::lua::is_ident(name)
}

#[derive(Clone)]
struct Use {
    bytes: Range<usize>,
    line: usize,
    owner: String,
}

#[derive(Default)]
struct Source {
    text: String,
    uses: BTreeMap<String, Vec<Use>>,
    labels: BTreeSet<String>,
    lines: Vec<usize>,
    inline: BTreeSet<usize>,
}

impl Source {
    fn update(&mut self, text: &str) {
        if text == self.text {
            return;
        }
        self.text = text.to_owned();
        self.uses.clear();
        self.labels.clear();
        self.inline.clear();
        self.lines = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(p, _)| p + 1))
            .collect();
        let (mut byte, mut line) = (0, 1);
        let mut owner = "scene".to_owned();
        tokens(text, |token, style| {
            if style == Style::Label
                && let Some(label) = token.strip_prefix("::").and_then(|t| t.strip_suffix("::"))
            {
                self.labels.insert(label.to_owned());
                if !label.starts_with('_') {
                    if self
                        .lines
                        .get(line)
                        .is_some_and(|&p| text[p..].trim_start_matches([' ', '\t']).starts_with("text("))
                    {
                        self.inline.insert(line);
                    }
                    owner = label.to_owned();
                }
            } else if style == Style::Jump && !text[byte + token.len()..].trim_start().starts_with('(') {
                self.uses.entry(token.to_owned()).or_default().push(Use {
                    bytes: byte..byte + token.len(),
                    line,
                    owner: owner.to_owned(),
                });
            }
            byte += token.len();
            line += token.bytes().filter(|&b| b == b'\n').count();
        });
    }

    fn references(&self, id: &str) -> &[Use] {
        self.uses.get(id).map(Vec::as_slice).unwrap_or_default()
    }

    fn retarget(&self, lua: &mut String, ids: &BTreeSet<String>, to: &str) {
        let mut spans: Vec<_> = ids
            .iter()
            .flat_map(|id| self.references(id))
            .map(|u| &u.bytes)
            .collect();
        spans.sort_by_key(|r| std::cmp::Reverse(r.start));
        for r in spans {
            lua.replace_range(r.clone(), to);
        }
    }

    fn line(&self, n: usize) -> &str {
        &self.text[self.lines[n - 1]..self.lines.get(n).copied().unwrap_or(self.text.len())]
    }

    // Only a complete print statement has a safe, unambiguous place for an immediate reply.
    fn reply_after(&self, at: &Use) -> Option<(usize, String)> {
        let line = self.line(at.line);
        let code = line.trim();
        let (call, args) = code.split_once('(')?;
        if call.trim_end() != "PRINT_MES" {
            return None;
        }
        let args = args.strip_suffix(')')?;
        let offset = at.bytes.start - self.lines[at.line - 1];
        if offset != line.find('(')? + 1 + (args.len() - args.trim_start().len()) {
            return None;
        }
        let mut depth = 0;
        for c in args.chars() {
            match c {
                '(' => depth += 1,
                ')' if depth == 0 => return None,
                ')' => depth -= 1,
                _ => {}
            }
        }
        if depth != 0 {
            return None;
        }
        Some((
            self.lines[at.line - 1] + line.trim_end_matches(['\r', '\n']).len(),
            line[..line.len() - line.trim_start().len()].to_owned(),
        ))
    }
}

fn next_prefix(texts: &Texts, source: &Source) -> Result<String, String> {
    let taken: BTreeSet<_> = texts
        .messages
        .iter()
        .map(|m| group(&m.id))
        .chain(source.labels.iter().map(|s| group(s)))
        .collect();
    (1..=9999)
        .map(|n| format!("M{n:04}"))
        .find(|p| !taken.contains(p.as_str()))
        .ok_or_else(|| "All numeric dialogue IDs are in use.".into())
}

fn next_message(texts: &Texts, source: &Source, prefix: &str, base: Option<&Message>) -> Result<String, String> {
    let free = |id: &str| texts.get(id).is_none() && !source.labels.contains(id);
    if prefix.is_empty() {
        let suggestion = texts.next_id(base.map(|m| m.id.as_str()));
        if group(&suggestion).is_empty() && free(&suggestion) {
            return Ok(suggestion);
        }
        return (1..=99999)
            .map(|n| format!("MSG{n:04}"))
            .find(|s| free(s))
            .ok_or_else(|| "No free message ID.".into());
    }
    let width = 9 - prefix.len();
    let limit = 10usize.pow(width as u32);
    let start = base
        .and_then(|m| m.id.strip_prefix(prefix)?.parse::<usize>().ok())
        .map_or(0, |i| i + 1);
    (0..limit)
        .map(|n| format!("{prefix}{:0width$}", (start + n) % limit))
        .find(|id| free(id))
        .ok_or_else(|| format!("All message IDs in {prefix} are in use."))
}

// Retain the original header spelling, brackets and final control when editing ordinary text.
struct Fields<'a> {
    speaker: &'a str,
    body: &'a str,
    ending: &'a str,
    brackets: (&'a str, &'a str),
    header: &'a str,
}
impl<'a> Fields<'a> {
    fn parse(raw: &'a str) -> Self {
        let (header, body, speaker) = match raw.strip_prefix("\\h(").and_then(|s| s.split_once(')')) {
            Some((name, body)) => (&raw[..raw.len() - body.len()], body, name),
            None => ("", raw, ""),
        };
        let (speaker, brackets) = [("《", "》"), ("【", "】"), ("「", "」")]
            .into_iter()
            .find_map(|(a, b)| Some((speaker.strip_prefix(a)?.strip_suffix(b)?, (a, b))))
            .unwrap_or((speaker, if header.is_empty() { ("《", "》") } else { ("", "") }));
        let ending = ["\\e", "\\c"].into_iter().find(|x| body.ends_with(x)).unwrap_or("");
        Self {
            speaker,
            body: &body[..body.len() - ending.len()],
            ending,
            brackets,
            header,
        }
    }
    fn compose(&self, speaker: &str, body: &str) -> String {
        let header = if speaker == self.speaker {
            self.header.to_owned()
        } else if speaker.is_empty() {
            String::new()
        } else {
            format!("\\h({}{}{})", self.brackets.0, speaker, self.brackets.1)
        };
        format!("{header}{body}{}", self.ending)
    }
}

enum Dialog {
    Create(String),
    Rename {
        prefix: String,
        name: String,
    },
    Delete {
        ids: BTreeSet<String>,
        replacement: String,
        label: String,
        remove_calls: bool,
    },
}

#[derive(Default)]
pub struct DialogueEditor {
    pub selected: String,
    filter: String,
    id_edit: String,
    scroll: bool,
    focus_message: bool,
    source: Source,
    dialog: Option<Dialog>,
    error: Option<String>,
}

impl DialogueEditor {
    pub fn select(&mut self, id: &str) {
        self.selected = id.to_owned();
        self.id_edit = id.to_owned();
        self.scroll = true;
        self.filter.clear();
        self.error = None;
    }

    fn add(
        &mut self,
        ed: &mut LuaEditor,
        prefix: &str,
        duplicate: bool,
        reply: Option<(usize, String)>,
    ) -> Result<(), String> {
        let base = ed
            .texts
            .messages
            .iter()
            .position(|m| m.id == self.selected && group(&m.id) == prefix);
        let original = base.map(|k| &ed.texts.messages[k]);
        let id = next_message(&ed.texts, &self.source, prefix, original)?;
        let mut message = original.cloned().unwrap_or(Message {
            id: String::new(),
            text: String::new(),
            header: Some("1".into()),
            before: None,
        });
        message.id = id.clone();
        if !duplicate {
            message.text = format!("{}\\e", Fields::parse(&message.text).header);
        }
        if let Some((p, indent)) = reply {
            ed.text.insert_str(p, &format!("\n{indent}PRINT_MES({id}, default2)"));
        }
        ed.texts
            .messages
            .insert(base.map_or(ed.texts.messages.len(), |i| i + 1), message);
        self.select(&id);
        self.focus_message = true;
        Ok(())
    }

    fn delete(
        &mut self,
        ed: &mut LuaEditor,
        ids: &BTreeSet<String>,
        replacement: &str,
        remove_calls: bool,
    ) -> Result<(), String> {
        self.source.update(&ed.text);
        if ids.iter().any(|id| ed.texts.get(id).is_none()) {
            return Err("The selected messages changed. Select them again.".into());
        }
        let mut lua = ed.text.clone();
        if ids.iter().any(|id| !self.source.references(id).is_empty()) {
            if remove_calls {
                let mut lines = BTreeSet::new();
                for u in ids.iter().flat_map(|id| self.source.references(id)) {
                    if self.source.reply_after(u).is_none() {
                        return Err("This reference needs a replacement message.".into());
                    }
                    lines.insert(u.line);
                }
                for n in lines.into_iter().rev() {
                    let start = self.source.lines[n - 1];
                    lua.replace_range(start..start + self.source.line(n).len(), "");
                }
            } else {
                if ids.contains(replacement) || ed.texts.get(replacement).is_none() {
                    return Err("Choose a replacement for the script references.".into());
                }
                self.source.retarget(&mut lua, ids, replacement);
            }
        }
        let k = ed
            .texts
            .messages
            .iter()
            .position(|m| m.id == self.selected)
            .unwrap_or(0);
        let prefix = group(&self.selected).to_owned();
        let mut texts = ed.texts.clone();
        texts.messages.retain(|m| !ids.contains(&m.id));
        // Also catch references in hand-written Lua that the source navigator cannot classify.
        if let Err(e) = messages::compile(&lua, &texts)
            && messages::compile(&ed.text, &ed.texts).is_ok()
        {
            return Err(format!("This deletion would break the script: {e}"));
        }
        ed.text = lua;
        ed.texts = texts;
        let remaining = &ed.texts.messages;
        ed.texts
            .group_names
            .retain(|prefix, _| remaining.iter().any(|m| group(&m.id) == prefix));
        let next = remaining
            .iter()
            .skip(k)
            .find(|m| group(&m.id) == prefix)
            .or_else(|| remaining.iter().rev().find(|m| group(&m.id) == prefix))
            .or_else(|| ed.texts.get(replacement))
            .or_else(|| remaining.first());
        self.select(next.map_or("", |m| &m.id));
        Ok(())
    }

    fn list(&mut self, ui: &mut egui::Ui, ed: &mut LuaEditor, list_height: f32) {
        if !self.source.inline.is_empty() && ui.button("Import messages from scene Lua").clicked() {
            let (lua, mut imported) = messages::import_inline(&ed.text, &self.source.inline);
            if imported.is_empty() {
                self.error = Some("No editable inline message blocks were found.".into());
            } else if let Some(m) = imported.messages.iter().find(|m| ed.texts.get(&m.id).is_some()) {
                self.error = Some(format!("{} already exists in Texts.", m.id));
            } else {
                let first = imported.messages[0].id.clone();
                let mut merged = ed.texts.clone();
                for old in &mut merged.messages {
                    if let Some(anchor) = old.before.as_ref().and_then(|id| imported.get(id)) {
                        old.before = anchor.before.clone();
                    }
                }
                merged.messages.append(&mut imported.messages);
                // Comparing builds here also protects source with hand-written layout or nested blocks.
                let before = messages::compile(&ed.text, &ed.texts);
                if before.is_ok() && messages::compile(&lua, &merged) != before {
                    self.error = Some("These inline blocks share a placement that cannot be moved together.".into());
                } else {
                    ed.text = lua;
                    ed.texts = merged;
                    self.source.update(&ed.text);
                    self.select(&first);
                }
            }
        }
        let groups: BTreeSet<_> = ed.texts.messages.iter().map(|m| group(&m.id)).collect();
        let prefix = group(&self.selected).to_string();
        if ui.button("New dialogue…").clicked() {
            self.error = None;
            self.dialog = Some(Dialog::Create(String::new()));
        }
        if !groups.is_empty() {
            egui::ComboBox::from_id_salt("dialogue-groups")
                .selected_text(title(&ed.texts, &prefix))
                .show_ui(ui, |ui| {
                    for p in groups {
                        if ui.selectable_label(p == prefix, title(&ed.texts, p)).clicked()
                            && let Some(m) = ed.texts.messages.iter().find(|m| group(&m.id) == p)
                        {
                            self.select(&m.id);
                        }
                    }
                });
        }
        let prefix = group(&self.selected).to_owned();
        ui.horizontal_wrapped(|ui| {
            if !self.selected.is_empty() && ui.button("New message").clicked() {
                if let Err(e) = self.add(ed, &prefix, false, None) {
                    self.error = Some(e);
                }
            }
            if !prefix.is_empty() && ui.button("Edit dialogue…").clicked() {
                self.dialog = Some(Dialog::Rename {
                    prefix: prefix.clone(),
                    name: ed.texts.group_names.get(&prefix).cloned().unwrap_or_default(),
                });
            }
        });
        ui.add(
            egui::TextEdit::singleline(&mut self.filter)
                .hint_text("Search all dialogues")
                .desired_width(f32::INFINITY),
        );
        let query = self.filter.trim().to_lowercase();
        let shown: Vec<_> = ed
            .texts
            .messages
            .iter()
            .filter(|m| {
                let p = group(&m.id);
                if query.is_empty() {
                    p == prefix
                } else {
                    m.id.to_lowercase().contains(&query)
                        || m.text.to_lowercase().contains(&query)
                        || ed
                            .texts
                            .group_names
                            .get(p)
                            .is_some_and(|n| n.to_lowercase().contains(&query))
                }
            })
            .collect();
        if shown.is_empty() {
            ui.weak(if query.is_empty() {
                "No messages yet."
            } else {
                "No matching messages."
            });
        }
        let row_h = ui.spacing().interact_size.y;
        let mut area = egui::ScrollArea::vertical()
            .id_salt("dialogue-messages")
            .max_height(list_height)
            .auto_shrink(false);
        if self.scroll
            && let Some(k) = shown.iter().position(|m| m.id == self.selected)
        {
            area = area.vertical_scroll_offset((k as f32 - 2.).max(0.) * (row_h + ui.spacing().item_spacing.y));
        }
        self.scroll = false;
        area.show_rows(ui, row_h, shown.len(), |ui, range| {
            for m in &shown[range] {
                let label = format!("{}  {}", m.id, crate::script_help::message_preview(m));
                if ui
                    .add_sized(
                        [ui.available_width(), row_h],
                        egui::Button::selectable(self.selected == m.id, egui::RichText::new(label)).truncate(),
                    )
                    .clicked()
                {
                    self.select(&m.id);
                }
            }
        });
    }

    fn detail(&mut self, ui: &mut egui::Ui, ed: &mut LuaEditor) {
        let Some(k) = ed.texts.messages.iter().position(|m| m.id == self.selected) else {
            return;
        };
        let id = self.selected.clone();
        let prefix = group(&id);
        let mut duplicate = false;
        let mut rename = false;
        ui.push_id(("message-fields", &id), |ui| {
            let m = &mut ed.texts.messages[k];
            ui.heading(format!("Message {id}"));
            ui.horizontal_wrapped(|ui| {
                duplicate = ui.button("Duplicate").clicked();
                if ui.button("Delete message…").clicked() {
                    self.dialog = Some(Dialog::Delete {
                        ids: BTreeSet::from([id.clone()]),
                        replacement: String::new(),
                        label: id.clone(),
                        remove_calls: false,
                    });
                }
                if ui.button("Copy Lua call").clicked() {
                    ui.ctx().copy_text(format!("PRINT_MES({id}, default2)"));
                }
            });
            let fields = Fields::parse(&m.text);
            let (mut speaker, mut body) = (fields.speaker.to_string(), fields.body.to_string());
            ui.label("Speaker");
            let speaker_changed = ui
                .add(
                    egui::TextEdit::singleline(&mut speaker)
                        .hint_text("No speaker")
                        .desired_width(f32::INFINITY),
                )
                .changed();
            ui.label("Message");
            let body_field = ui.add(
                egui::TextEdit::multiline(&mut body)
                    .hint_text("Write the message…")
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            if std::mem::take(&mut self.focus_message) {
                body_field.request_focus();
            }
            if speaker_changed || body_field.changed() {
                if speaker.contains([')', '\n']) {
                    self.error = Some("The speaker name cannot contain a closing parenthesis or line break.".into());
                } else {
                    m.text = fields.compose(&speaker, &body);
                }
            }
            if crate::sct::lua::lua_to_text(&m.text).is_none() {
                ui.colored_label(
                    crate::theme::RED,
                    "This text contains characters outside the game's Shift-JIS character set.",
                );
            }
            let preview = crate::sct::text::dialogue(&m.text.replace('\n', "\\n"));
            crate::workspace::section(ui, "Game preview");
            egui::Frame::new()
                .fill(egui::Color32::from_rgb(22, 30, 54))
                .corner_radius(4)
                .inner_margin(10.)
                .show(ui, |ui| {
                    ui.set_width(ui.available_width().min(560.));
                    if let Some(who) = preview.speaker {
                        ui.label(
                            RichText::new(who)
                                .strong()
                                .color(egui::Color32::from_rgb(255, 214, 120)),
                        );
                    }
                    for line in preview.lines {
                        ui.label(RichText::new(line).color(egui::Color32::WHITE));
                    }
                });
            ui.collapsing("Advanced", |ui| {
                ui.label("Message ID");
                ui.horizontal_wrapped(|ui| {
                    ui.text_edit_singleline(&mut self.id_edit);
                    rename = ui
                        .add_enabled(self.id_edit.trim() != id, egui::Button::new("Rename ID"))
                        .clicked();
                });
                ui.label("Game text and control codes");
                ui.add(
                    egui::TextEdit::multiline(&mut m.text)
                        .code_editor()
                        .desired_width(f32::INFINITY),
                );
                ui.label(format!("Placement: {}", m.before.as_deref().unwrap_or("end of script")));
                ui.horizontal(|ui| {
                    ui.label("Skip header");
                    let mut h = m.header.clone().unwrap_or_default();
                    if ui.add(egui::TextEdit::singleline(&mut h).desired_width(80.)).changed() {
                        m.header = (!h.trim().is_empty()).then_some(h);
                    }
                });
            });
        });
        if rename {
            let name = self.id_edit.trim().to_owned();
            if let Err(e) = messages::check_id(&name) {
                self.error = Some(e);
            } else if !is_message_id(&name) || self.source.labels.contains(&name) || ed.texts.get(&name).is_some() {
                self.error = Some(format!("Choose an unused Lua label for {name}."));
            } else {
                self.source.retarget(&mut ed.text, &BTreeSet::from([id.clone()]), &name);
                ed.texts.messages[k].id = name.clone();
                if !ed.texts.messages.iter().any(|m| group(&m.id) == prefix) {
                    ed.texts.group_names.remove(prefix);
                }
                self.select(&name);
            }
        } else if duplicate && let Err(e) = self.add(ed, prefix, true, None) {
            self.error = Some(e);
        }
    }

    pub fn outline(&mut self, ui: &mut egui::Ui, texts: &Texts) {
        let mut groups = BTreeMap::new();
        for m in &texts.messages {
            groups.entry(group(&m.id)).or_insert(&m.id);
        }
        crate::workspace::section(ui, &format!("Dialogues ({})", groups.len()));
        egui::ScrollArea::vertical().id_salt("dialogue-outline").show(ui, |ui| {
            for (prefix, first) in groups {
                let name = title(texts, prefix);
                if ui
                    .add(egui::Button::selectable(group(&self.selected) == prefix, &name).truncate())
                    .on_hover_text(name)
                    .clicked()
                {
                    self.select(first);
                }
            }
        });
    }

    fn references_ui(&mut self, ui: &mut egui::Ui, ed: &mut LuaEditor) -> Option<usize> {
        self.source.update(&ed.text);
        let id = self.selected.clone();
        let mut jump = None;
        let mut reply = None;
        crate::workspace::section(ui, "Used in scene");
        let uses = self.source.references(&id);
        if uses.is_empty() {
            ui.weak("No script references yet. Copy the Lua call to use this message.");
        }
        for u in uses {
            ui.horizontal_wrapped(|ui| {
                let call = self.source.line(u.line).trim();
                if ui
                    .link(format!("{} · line {}", u.owner, u.line))
                    .on_hover_text(call)
                    .clicked()
                {
                    jump = Some(u.line);
                }
                if let Some(at) = self.source.reply_after(u)
                    && ui
                        .small_button("Add reply here")
                        .on_hover_text("Create a message and show it after this call in this branch")
                        .clicked()
                {
                    reply = Some(at);
                }
            });
        }
        if let Some(at) = reply
            && let Err(e) = self.add(ed, group(&id), false, Some(at))
        {
            self.error = Some(e);
        }
        jump
    }

    pub fn inspector(&mut self, ui: &mut egui::Ui, ed: &mut LuaEditor) -> Option<usize> {
        let Some(m) = ed.texts.get(&self.selected) else {
            crate::inspector::empty(ui, "Select a message to see where the scene uses it.");
            return None;
        };
        let speaker = crate::sct::text::dialogue(&m.text).speaker;
        let note = speaker.map_or_else(|| "No speaker".to_owned(), |s| format!("Speaker · {s}"));
        crate::inspector::header(ui, "💬", &m.id, "Message", &note, crate::theme::TEXT_DIM);
        egui::ScrollArea::vertical()
            .id_salt("message-references")
            .show(ui, |ui| self.references_ui(ui, ed))
            .inner
    }

    fn modal(&mut self, ctx: &egui::Context, ed: &mut LuaEditor) {
        let Some(mut dialog) = self.dialog.take() else {
            return;
        };
        let mut close = false;
        let mut next = None;
        let result = egui::Modal::new(egui::Id::unique(("dialogue-action", &ed.stem))).show(ctx, |ui| {
            ui.set_width(ui.available_width().min(440.));
            match &mut dialog {
                Dialog::Create(name) => {
                    ui.heading("New dialogue");
                    ui.label("Dialogue name");
                    let field = ui.add(egui::TextEdit::singleline(name).hint_text("e.g. Pow at the docks"));
                    let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    match next_prefix(&ed.texts, &self.source) {
                        Ok(p) => {
                            ui.weak(format!("First message: {p}0000"));
                            let ready = !name.trim().is_empty();
                            if ui.add_enabled(ready, egui::Button::new("Create dialogue")).clicked()
                                || (ready && entered)
                            {
                                match self.add(ed, &p, false, None) {
                                    Ok(()) => {
                                        ed.texts.group_names.insert(p, name.trim().into());
                                        close = true;
                                    }
                                    Err(e) => self.error = Some(e),
                                }
                            }
                        }
                        Err(e) => {
                            ui.label(e);
                        }
                    }
                }
                Dialog::Rename { prefix, name } => {
                    ui.heading(format!("Edit dialogue {prefix}"));
                    ui.label("Dialogue name");
                    ui.text_edit_singleline(name);
                    ui.horizontal_wrapped(|ui| {
                        if ui.button("Apply name").clicked() {
                            if name.trim().is_empty() {
                                ed.texts.group_names.remove(prefix);
                            } else {
                                ed.texts.group_names.insert(prefix.clone(), name.trim().into());
                            }
                            close = true;
                        }
                        if ui.button("Delete dialogue…").clicked() {
                            let ids = ed
                                .texts
                                .messages
                                .iter()
                                .filter(|m| group(&m.id) == prefix)
                                .map(|m| m.id.clone())
                                .collect();
                            next = Some(Dialog::Delete {
                                ids,
                                replacement: String::new(),
                                label: title(&ed.texts, prefix),
                                remove_calls: false,
                            });
                        }
                    });
                }
                Dialog::Delete {
                    ids,
                    label,
                    replacement,
                    remove_calls,
                } => {
                    ui.heading(format!("Delete {label}?"));
                    let refs: Vec<_> = ids
                        .iter()
                        .flat_map(|id| self.source.references(id).iter().map(move |u| (id, u)))
                        .collect();
                    ui.label(format!("{} message(s) · {} script reference(s)", ids.len(), refs.len()));
                    if !refs.is_empty() {
                        egui::ScrollArea::vertical().max_height(100.).show(ui, |ui| {
                            for (id, u) in &refs {
                                ui.label(format!("{id} · {} · line {}", u.owner, u.line));
                            }
                        });
                        if refs.iter().all(|(_, u)| self.source.reply_after(u).is_some()) {
                            ui.checkbox(remove_calls, "Remove these PRINT_MES calls from the script");
                        }
                        if !*remove_calls {
                            ui.label("Redirect references to");
                            egui::ComboBox::from_id_salt("redirect-message")
                                .selected_text(if replacement.is_empty() {
                                    "Choose a message"
                                } else {
                                    replacement.as_str()
                                })
                                .show_ui(ui, |ui| {
                                    for m in ed.texts.messages.iter().filter(|m| !ids.contains(&m.id)) {
                                        ui.selectable_value(
                                            replacement,
                                            m.id.clone(),
                                            format!("{} · {}", m.id, crate::script_help::message_preview(m)),
                                        );
                                    }
                                });
                        }
                    }
                    let ready = refs.is_empty() || *remove_calls || !replacement.is_empty();
                    if ui.add_enabled(ready, egui::Button::new("Confirm deletion")).clicked() {
                        match self.delete(ed, ids, replacement, *remove_calls) {
                            Ok(()) => close = true,
                            Err(e) => self.error = Some(e),
                        }
                    }
                }
            }
            if let Some(err) = &self.error {
                ui.colored_label(crate::theme::RED, err);
            }
            if ui.button("Cancel").clicked() {
                close = true;
            }
        });
        if !close && !result.should_close() {
            self.dialog = next.or(Some(dialog));
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, ed: &mut LuaEditor, inline_references: bool) -> Option<usize> {
        self.source.update(&ed.text);
        if ed.texts.get(&self.selected).is_none()
            && let Some(m) = ed.texts.messages.first()
        {
            self.select(&m.id);
        }
        let mut jump = None;
        ui.push_id(("dialogue-library", ed.stem.clone()), |ui| {
            if ui.available_width() < 620. {
                self.list(ui, ed, 92.);
                ui.separator();
            } else {
                egui::Panel::left(("dialogue-list", &ed.stem))
                    .resizable(true)
                    .default_size(265.)
                    .min_size(170.)
                    .show(ui, |ui| self.list(ui, ed, f32::INFINITY));
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.inner_margin(6.))
                .show(ui, |ui| {
                    egui::ScrollArea::vertical().id_salt("dialogue-detail").show(ui, |ui| {
                        self.detail(ui, ed);
                        if inline_references && !self.selected.is_empty() {
                            jump = self.references_ui(ui, ed);
                        }
                        if let Some(err) = &self.error {
                            ui.colored_label(crate::theme::RED, err);
                        }
                    });
                });
        });
        self.modal(ui.ctx(), ed);
        jump
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{Origin, Project, Saved};

    #[test]
    fn field_families_and_game_controls_round_trip() {
        for (id, p) in [
            ("M00040002", "M0004"),
            ("MQ0160000", "MQ016"),
            ("Ms013a000", "Ms013a"),
            ("custom", ""),
            ("漢字", ""),
        ] {
            assert_eq!(group(id), p);
        }
        for raw in [
            "\\h(《Pow》)Pow!\\c",
            "\\h(【Fina】)Oh!\nHello\\e",
            "\\h(Vyse)Yo!",
            "\\qYes\\nNo\\e",
            "\\h(「A」)\\e",
            "",
        ] {
            let fields = Fields::parse(raw);
            assert_eq!(fields.compose(fields.speaker, fields.body), raw);
        }
        assert_eq!(
            Fields::parse("\\h(【Dog】)hello\\c").compose("Pow", "Woof!"),
            "\\h(【Pow】)Woof!\\c"
        );
    }

    #[test]
    fn pow_reply_follows_one_call_and_deletion_preserves_other_branches() {
        let files =
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/disc-extract/files/field/me002a.sct");
        if !files.exists() {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let project = Project::new(dir.path());
        let entry = project.library(&[files.clone()]).pop().unwrap();
        let (lua, texts) = project.source_and_texts(&entry).unwrap();
        let mut ed = LuaEditor::new(entry.stem.clone(), Origin::Disc, lua).with_texts(texts);
        let baseline = messages::compile(&ed.text, &ed.texts).unwrap();
        let mut view = DialogueEditor::default();
        view.select("M00040014");
        view.source.update(&ed.text);
        assert!(view.source.references(&view.selected).len() >= 2);
        let at = view
            .source
            .reply_after(&view.source.references(&view.selected)[0])
            .unwrap();
        view.add(&mut ed, "M0004", false, Some(at)).unwrap();
        let new = view.selected.clone();
        assert_eq!(new, "M00040015");
        view.source.update(&ed.text);
        assert_eq!(view.source.references(&new).len(), 1);
        let original = ed.texts.get(&new).unwrap();
        assert_eq!(Fields::parse(&original.text).speaker, "Pow");
        ed.texts.messages.iter_mut().find(|m| m.id == new).unwrap().text = "\\h(《Pow》)Woof again!\\e".into();
        ed.texts.group_names.insert("M0004".into(), "Pow at the docks".into());
        assert!(matches!(
            project.save("me002a", &ed.text, &ed.texts),
            Ok(Saved::Compiled(_))
        ));
        let saved = project.library(&[files]).pop().unwrap();
        assert_eq!(
            project.source_and_texts(&saved).unwrap(),
            (ed.text.clone(), ed.texts.clone())
        );
        assert_ne!(std::fs::read(project.sct_path("me002a")).unwrap(), baseline);
        let ids = BTreeSet::from([new]);
        let before = (ed.text.clone(), ed.texts.clone());
        assert!(view.delete(&mut ed, &ids, "", false).is_err());
        assert_eq!(before, (ed.text.clone(), ed.texts.clone()));
        view.delete(&mut ed, &ids, "", true).unwrap();
        assert_eq!(messages::compile(&ed.text, &ed.texts).unwrap(), baseline);
    }

    fn example() -> LuaEditor {
        let lua = "version(2002, 6, 14, 0)\n::init::\nskip(1)\n-- M00040000 is mentioned in this comment\nPRINT_MES(M00040000, default2)\nSELECT(default2, M00040001, default2)\nstop()\n::loop::\nskip(1)\nstop()\n";
        let texts=Texts::from_json(r#"{"messages":[{"id":"M00040000","text":"Woof!"},{"id":"M00040001","text":"Choose."},{"id":"MAIL","text":"M00040000"}]}"#).unwrap();
        LuaEditor::new("sample".into(), Origin::New, lua.into()).with_texts(texts)
    }

    #[test]
    fn inline_import_keeps_local_placement_and_ignores_labels_in_comments() {
        let lua = concat!(
            "version(2002, 6, 14, 0)\n::init::\nskip(1)\n",
            "--[=[\n::M00020000::\ntext(1, [[Example]])\n]=]\n",
            "PRINT_MES(M00040000, default2)\nstop()\n",
            "::M00040000::\ntext(1, [[Hello]])\nstop()\n::loop::\nskip(1)\nstop()\n"
        );
        let mut source = Source::default();
        source.update(lua);
        let (code, texts) = messages::import_inline(lua, &source.inline);
        assert_eq!(texts.messages.len(), 1);
        assert_eq!(texts.messages[0].id, "M00040000");
        assert!(code.contains("::M00020000::"));
        assert!(code.contains("::_dialogue_M00040000::"));
        assert_eq!(
            messages::compile(&code, &texts).unwrap(),
            messages::compile(lua, &Texts::default()).unwrap()
        );
    }

    #[test]
    fn deleting_a_group_retargets_choices_and_keeps_prose_intact() {
        let mut ed = example();
        let mut view = DialogueEditor::default();
        view.select("M00040000");
        ed.texts.group_names.insert("M0004".into(), "Pow".into());
        let ids = BTreeSet::from(["M00040000".to_string(), "M00040001".into()]);
        let before = ed.text.clone();
        assert!(view.delete(&mut ed, &ids, "", true).is_err());
        assert_eq!(ed.text, before);
        assert!(view.delete(&mut ed, &ids, "M00040000", false).is_err());
        view.delete(&mut ed, &ids, "MAIL", false).unwrap();
        assert!(ed.text.contains("PRINT_MES(MAIL, default2)"));
        assert!(ed.text.contains("SELECT(default2, MAIL, default2)"));
        assert!(ed.text.contains("-- M00040000 is mentioned"));
        assert_eq!(ed.texts.messages[0].text, "M00040000");
        assert!(ed.texts.group_names.is_empty());
        messages::compile(&ed.text, &ed.texts).unwrap();
    }

    #[test]
    fn author_can_create_edit_duplicate_and_delete_a_dialogue_in_the_ui() {
        use egui::{Event, Pos2};
        let mut ed = example();
        let mut view = DialogueEditor::default();
        let ctx = egui::Context::default();
        let mut time = 0.;
        let mut draw = |ed: &mut LuaEditor, view: &mut DialogueEditor, events: Vec<Event>| {
            time += 0.14;
            let input = egui::RawInput {
                events,
                time: Some(time),
                screen_rect: Some(egui::Rect::from_min_size(Pos2::ZERO, egui::vec2(960., 800.))),
                ..Default::default()
            };
            ctx.run_ui(input, |ui| {
                view.ui(ui, ed, true);
            })
            .shapes
            .into_iter()
            .filter_map(|s| match s.shape {
                egui::Shape::Text(t) => Some((t.galley.text().to_owned(), t.visual_bounding_rect().center())),
                _ => None,
            })
            .collect::<Vec<_>>()
        };
        let mut click = |ed: &mut LuaEditor, view: &mut DialogueEditor, label: &str, typed: &str| {
            draw(ed, view, vec![]);
            let screen = draw(ed, view, vec![]);
            let pos = screen
                .iter()
                .rev()
                .find(|(s, _)| s == label)
                .unwrap_or_else(|| panic!("missing {label}: {:?}", screen.iter().map(|r| &r.0).collect::<Vec<_>>()))
                .1;
            for pressed in [true, false] {
                draw(
                    ed,
                    view,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: egui::Modifiers::NONE,
                        },
                    ],
                );
            }
            if !typed.is_empty() {
                draw(ed, view, vec![Event::Text(typed.to_owned())]);
            }
        };
        click(&mut ed, &mut view, "New dialogue…", "");
        click(&mut ed, &mut view, "e.g. Pow at the docks", "Harbour");
        click(&mut ed, &mut view, "Create dialogue", "");
        assert_eq!(view.selected, "M00010000");
        click(&mut ed, &mut view, "No speaker", "Pow");
        click(&mut ed, &mut view, "Write the message…", "Hello!");
        assert_eq!(ed.texts.get("M00010000").unwrap().text, "\\h(《Pow》)Hello!\\e");
        click(&mut ed, &mut view, "Duplicate", "");
        assert_eq!(
            ed.texts.get("M00010001").unwrap().text,
            ed.texts.get("M00010000").unwrap().text
        );
        click(&mut ed, &mut view, "New message", "");
        assert_eq!(view.selected, "M00010002");
        click(&mut ed, &mut view, "Delete message…", "");
        click(&mut ed, &mut view, "Cancel", "");
        assert!(ed.texts.get("M00010002").is_some());
        click(&mut ed, &mut view, "Delete message…", "");
        click(&mut ed, &mut view, "Confirm deletion", "");
        assert!(ed.texts.get("M00010002").is_none());
        click(&mut ed, &mut view, "Edit dialogue…", "");
        click(&mut ed, &mut view, "Delete dialogue…", "");
        click(&mut ed, &mut view, "Confirm deletion", "");
        assert!(ed.texts.messages.iter().all(|m| group(&m.id) != "M0001"));
        messages::compile(&ed.text, &ed.texts).unwrap();
    }
}
