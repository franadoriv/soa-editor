//! Help for the script's text: completions, a command's signature and description, and what the cursor is on.
//! Commands come from the command table (`sct::ops`), with the names the Lua text uses (`lua::op_names`).

use crate::dol::Dol;
use crate::sct::lua::op_names;
use crate::sct::names;
use crate::sct::ops::OPS;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{OnceLock, RwLock};

// --- what numbers stand for, from the executable -------------------------------------------------------

/// The treasure table that OP_TREASURE reads (scptCmdOpenTreasure, scpteve.c: `lbl_802D5648 + 0x3A0`):
/// (item, amount) pairs, up to the end of the object that holds it (`lbl_802D5940`).
const TREASURES: (u32, u32) = (0x802D_59E8, 0x802D_5DA0);
/// The flag OP_TREASURE sets for treasure entry k is 0x800 + k (and tests, to tell an opened chest).
const TREASURE_FLAGS: usize = 0x800;
/// Item records by category (itemGetName, itemGetCategory in party_inventory.c): first item, next
/// category's first item, table address, record size; each record starts with the item's name (17 bytes).
const ITEM_TABLES: [(i32, i32, u32, u32); 8] = [
    (0x000, 0x050, 0x802C_5790, 0x20),
    (0x050, 0x0A0, 0x802C_6190, 0x28),
    (0x0A0, 0x0F0, 0x802C_6E10, 0x28),
    (0x0F0, 0x140, 0x802C_7C34, 0x24),
    (0x140, 0x190, 0x802C_8774, 0x16),
    (0x190, 0x1B8, 0x802D_7E4C, 0x24),
    (0x1B8, 0x1E0, 0x802D_83EC, 0x28),
    (0x1E0, 0x1FE, 0x802D_8A2C, 0x24),
];

static GAME: RwLock<Option<Dol>> = RwLock::new(None);

/// Read the executable of the disc whose files are in `files` (its `../sys/main.dol`); without it the
/// help says less.
pub fn load_game(files: &Path) {
    let dol = Dol::open(&files.join("..").join("sys").join("main.dol")).ok();
    if let Ok(mut g) = GAME.write() {
        *g = dol;
    }
}

fn item_name(dol: &Dol, item: i32) -> Option<String> {
    let (first, _, base, size) = ITEM_TABLES.iter().find(|(f, n, _, _)| item >= *f && item < *n)?;
    dol.text(base + (item - first) as u32 * size, 0x11)
}

/// What treasure entry `k` gives: "Name ×2", or "50 gold" (an item from 0x200 on is money).
pub fn treasure(k: usize) -> Option<String> {
    let g = GAME.read().ok()?;
    let dol = g.as_ref()?;
    let at = TREASURES.0 + k as u32 * 8;
    if at + 8 > TREASURES.1 {
        return None;
    }
    let (item, amount) = (dol.be32(at)? as i32, dol.be32(at + 4)? as i32);
    Some(if item >= 0x200 { format!("{amount} gold") } else { format!("{} ×{amount}", item_name(dol, item)?) })
}

/// The event block of object `id`: the line of its label `::M0nnnn::` (1-based) and the lines after it, up
/// to the next label that is not internal.
fn object_block(text: &str, id: u32) -> Option<(usize, Vec<&str>)> {
    let mark = format!("::M{id:05}::");
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.iter().position(|l| l.trim() == mark)?;
    let body = lines[start + 1..]
        .iter()
        .take_while(|l| !(l.trim_start().starts_with("::") && !l.trim_start().starts_with("::_")))
        .copied()
        .collect();
    Some((start + 1, body))
}

/// For a chest's block: the treasure flag it tests and what the entry gives.
fn chest(text: &str, id: u32) -> Option<String> {
    let (_, body) = object_block(text, id)?;
    if !body.iter().any(|l| l.contains("OP_TREASURE(")) {
        return None;
    }
    let flag = body.iter().find_map(|l| {
        let at = l.find("flag[0x")? + 7;
        let hex: String = l[at..].chars().take_while(|c| c.is_ascii_hexdigit()).collect();
        usize::from_str_radix(&hex, 16).ok()
    })?;
    let k = flag.checked_sub(TREASURE_FLAGS)?;
    Some(match treasure(k) {
        Some(what) => format!("a chest: its block tests flag 0x{flag:x}, treasure entry {k}, which gives {what}"),
        None => format!("a chest: its block tests flag 0x{flag:x}, treasure entry {k}"),
    })
}

fn number(word: &str) -> Option<u32> {
    match word.strip_prefix("0x") {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => word.parse().ok(),
    }
}

/// What the word at character `at` is, for a tooltip: a command, a word of the form, a label, or a number
/// read in its place (a flag, an object of the scene, an argument).
pub fn describe_at(text: &str, at: usize) -> Option<Vec<String>> {
    let word = word_at(text, at)?;
    let Some(value) = number(&word) else {
        let mut lines = describe_word(&word, text)?;
        if let Some(id) = word.strip_prefix('M').filter(|d| d.len() == 5).and_then(|d| d.parse::<u32>().ok()) {
            lines.push(format!("the event block of object {id}: the game runs it when that object's event starts \
                                (scptStartActorEvent looks the label up as M%05d)"));
            if let Some(c) = chest(text, id) {
                lines.push(c);
            }
        }
        return Some(lines);
    };
    let before: String = text.chars().take(at).collect();
    let start = before.rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_')).map_or(0, |p| p + 1);
    let call = call_at(text, at);
    let flag_op = call.is_some_and(|(op, _)| matches!(op_names()[op].as_str(), "flag_set" | "flag_clear" | "flag_toggle"));
    let mut lines = Vec::new();
    if before[..start].ends_with("flag[") || flag_op {
        lines.push(format!("progress flag 0x{value:x} ({value}): saved with the game, 0 or 1"));
        if let Some(k) = (value as usize).checked_sub(TREASURE_FLAGS).filter(|&k| k < 0x200) {
            lines.push(match treasure(k) {
                Some(what) => format!("OP_TREASURE sets it when a chest of treasure entry {k} is opened: {what}"),
                None => format!("OP_TREASURE sets it when a chest of treasure entry {k} is opened"),
            });
        }
    }
    if object_block(text, value).is_some() {
        lines.push(format!("object {value} of this scene: its event block is ::M{value:05}:: (Ctrl+click to go there)"));
        if let Some(c) = chest(text, value) {
            lines.push(c);
        }
    }
    if let Some((op, arg)) = call {
        lines.push(format!("argument {} of {}", arg + 1, signature(op)));
        if op_names()[op] == "OP_TREASURE" {
            lines.push("OP_TREASURE(object): opens that chest; the item comes from the treasure entry in the \
                        object's map record, and flag 0x800 + entry marks it opened (scptCmdOpenTreasure)"
                .into());
        }
    }
    (!lines.is_empty()).then(|| {
        lines.insert(0, format!("{word} = {value} = 0x{value:x}"));
        lines
    })
}

/// Ids of the objects that have an event block (`::M0nnnn::`) in the text.
pub fn object_blocks(text: &str) -> Vec<u32> {
    text.lines()
        .filter_map(|l| crate::actor_scripts::actor_id(l.trim().strip_prefix("::")?.strip_suffix("::")?))
        .collect()
}

/// The object the word at `at` names: a number with an event block in the text, or an `M0nnnn` label.
pub fn object_at(text: &str, at: usize) -> Option<u32> {
    let word = word_at(text, at)?;
    let id = match number(&word) {
        Some(v) => v,
        None => word.strip_prefix('M').filter(|d| d.len() == 5)?.parse().ok()?,
    };
    object_blocks(text).contains(&id).then_some(id)
}

/// Replace whole words `from` by `to` in a line.
fn replace_word(line: &str, from: &str, to: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(p) = rest.find(from) {
        let before = rest[..p].chars().next_back();
        let after = rest[p + from.len()..].chars().next();
        out += &rest[..p];
        if before.is_some_and(is_word) || after.is_some_and(is_word) {
            out += from;
        } else {
            out += to;
        }
        rest = &rest[p + from.len()..];
    }
    out + rest
}

/// The text with an event block for new object `id`, a copy of object `from`'s: its number becomes `id`,
/// its internal labels get `id` added, and a chest's flag changes from `flag.0` to `flag.1`. It goes at the
/// end (before a closing `tail`).
pub fn copy_object_block(text: &str, from: u32, id: u32, flag: Option<(usize, usize)>) -> Result<String, String> {
    if object_blocks(text).contains(&id) {
        return Err(format!("the script has a block for object {id} already"));
    }
    let index = crate::actor_scripts::Index::new(text);
    let actor = index.actors.get(&from).ok_or_else(|| format!("the script has no block for object {from}"))?;
    let body: Vec<_> = text[actor.body.clone()].lines().collect();
    let internal: Vec<String> = body
        .iter()
        .filter_map(|l| l.trim().strip_prefix("::_")?.strip_suffix("::").map(|n| format!("_{n}")))
        .collect();
    let mut block = format!("::M{id:05}::\n");
    for line in &body {
        let mut l = replace_word(line, &from.to_string(), &id.to_string());
        for label in &internal {
            l = replace_word(&l, label, &format!("{label}_{id}"));
        }
        if let Some((a, b)) = flag {
            l = replace_word(&l, &format!("0x{a:x}"), &format!("0x{b:x}"));
        }
        block += &l;
        block.push('\n');
    }
    let mut out = text.trim_end_matches('\n').to_string();
    out.push('\n');
    match out.rfind("\ntail ") {
        Some(p) => out.insert_str(p + 1, &block),
        None => out += &block,
    }
    Ok(out)
}

/// Where Ctrl+click on the word at `at` goes: a label's line, or an object's event block.
pub fn jump_at(text: &str, at: usize) -> Option<usize> {
    let word = word_at(text, at)?;
    if let Some(value) = number(&word) {
        return object_block(text, value).map(|(line, _)| line);
    }
    label_line(text, &word)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Command,
    Keyword,
    Variable,
    Label,
}

#[derive(Clone, Debug)]
pub struct Item {
    pub label: String,
    /// The text that replaces the typed prefix; the cursor goes `back` characters before its end.
    pub insert: String,
    pub back: usize,
    /// One line shown beside the label: a signature, or what the word is.
    pub detail: String,
    pub kind: Kind,
}

/// Lua words of the text form that are not commands: (word, what it is).
const WORDS: [(&str, &str, Kind); 30] = [
    ("if", "if condition then … end", Kind::Keyword),
    ("then", "keyword", Kind::Keyword),
    ("else", "keyword", Kind::Keyword),
    ("elseif", "keyword", Kind::Keyword),
    ("end", "keyword", Kind::Keyword),
    ("not", "keyword", Kind::Keyword),
    ("and", "keyword", Kind::Keyword),
    ("or", "keyword", Kind::Keyword),
    ("goto", "goto label: jump", Kind::Keyword),
    ("gosub", "gosub(label): run a label's code, then come back", Kind::Keyword),
    ("stop", "stop(): end this label's code (or return from a gosub)", Kind::Keyword),
    ("skip", "skip(1): the header every label starts with", Kind::Keyword),
    ("switch", "switch(value, {[0] = label, default = label})", Kind::Keyword),
    ("defer", "defer(frames, function() command() end): run one command later", Kind::Keyword),
    ("parallel", "parallel.command(…): start it and go on without waiting", Kind::Keyword),
    ("text", "text(1, [[\\h(name)message\\e]]): a message block", Kind::Keyword),
    ("function", "keyword (in defer)", Kind::Keyword),
    ("version", "version(year, month, day, n): the script's header", Kind::Keyword),
    ("entry", "entry \"label\": a label in the script's directory", Kind::Keyword),
    ("words", "words \"hex\": raw words the decompiler kept as they were", Kind::Keyword),
    ("byte", "byte[index]: a byte variable of the scene", Kind::Variable),
    ("flag", "flag[index]: a game progress flag (0 or 1), saved with the game", Kind::Variable),
    ("f", "f[index]: a float variable", Kind::Variable),
    ("sys", "sys[index]: a system variable; 0 and 1 are saved", Kind::Variable),
    ("default", "the sentinel 0x7F7FFFFF: \"keep the current value\"", Kind::Variable),
    ("default2", "the sentinel 0x7FFFFFFF", Kind::Variable),
    ("default3", "the sentinel 0x7FFFFFFE", Kind::Variable),
    ("fx", "fx(i[, f]): a fixed-point literal", Kind::Variable),
    ("band", "band(a, b): bitwise and", Kind::Variable),
    ("bor", "bor(a, b): bitwise or", Kind::Variable),
];

/// What a command's operands look like in the Lua text, from its grammar (docs: "Operand grammar").
pub fn arguments(grammar: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut tokens = grammar.split_whitespace().peekable();
    while let Some(t) = tokens.next() {
        match t {
            "E" | "E0" => out.push("value".into()),
            "R" => out.push("\"file\" or message".into()),
            "L" => out.push("function() command() end".into()),
            "-" => {}
            "C" => {
                let n = tokens.peek().and_then(|g| g.strip_prefix('*')).map(|g| g.trim_end_matches("stop").to_string());
                if n.is_some() {
                    tokens.next();
                }
                let n = n.unwrap_or_else(|| "1".into());
                out.push(if n == "1" { "{value}, …".into() } else { format!("{{{n} values}}, …") });
            }
            t if t.starts_with('E') && t[1..].parse::<usize>().is_ok() => {
                let n: usize = t[1..].parse().unwrap();
                if n <= 4 {
                    out.extend((1..=n).map(|i| format!("v{i}")));
                } else {
                    out.push(format!("v1, …, v{n}"));
                }
            }
            _ => out.push(t.to_lowercase()),
        }
    }
    out.join(", ")
}

/// Index of the command a Lua name stands for.
pub fn op_index(name: &str) -> Option<usize> {
    static INDEX: OnceLock<HashMap<String, usize>> = OnceLock::new();
    INDEX.get_or_init(|| op_names().iter().enumerate().map(|(i, n)| (n.clone(), i)).collect()).get(name).copied()
}

/// A command as it is written: `name(arguments)`.
pub fn signature(op: usize) -> String {
    format!("{}({})", op_names()[op], arguments(OPS[op].grammar))
}

fn usable(op: usize) -> bool {
    !matches!(OPS[op].grammar, "STUB" | "IF" | "SWITCH" | "SKIP" | "GOTO" | "GOSUB" | "END") && OPS[op].kind != "stub"
}

/// Lines describing a command for a tooltip: signature, then where its name comes from, then its note.
pub fn describe(op: usize) -> Vec<String> {
    let o = &OPS[op];
    let source = match o.kind {
        "original" => "name from the game's own messages".to_string(),
        "descriptive" if !o.confidence.is_empty() => format!("descriptive name, {} confidence", o.confidence),
        "descriptive" => "descriptive name".to_string(),
        "control" => "interpreter keyword".to_string(),
        k => k.to_string(),
    };
    let mut lines = vec![signature(op), format!("command {op}, handler {}; {source}", o.handler)];
    if !o.cont {
        lines.push("waits until it finishes (parallel.… does not)".into());
    }
    if !o.note.is_empty() {
        lines.push(o.note.to_string());
    }
    lines
}

/// What a word of the text is, for a tooltip: a command, a word of the form, or a label of `text`; for the
/// label of a message, who says it and what.
pub fn describe_word(word: &str, text: &str) -> Option<Vec<String>> {
    if let Some(op) = op_index(word).filter(|&op| usable(op)) {
        return Some(describe(op));
    }
    if let Some((_, what, _)) = WORDS.iter().find(|(w, _, _)| *w == word) {
        return Some(vec![what.to_string()]);
    }
    if let Some(n) = names::by_lua(word) {
        return Some(vec![name_detail(n), "named in include/game/script/scpt_names.h".to_string()]);
    }
    let line = label_line(text, word)?;
    let Some(d) = message(text, word) else {
        return Some(vec![format!("label {word}, line {line} (Ctrl+click to go there)")]);
    };
    let mut lines = vec![format!("message {word}, line {line} (Ctrl+click to go there)")];
    lines.push(match &d.speaker {
        Some(who) => format!("{who} says:"),
        None => "no speaker named:".to_string(),
    });
    // one quotation for the whole message, its lines as the box breaks them
    let last = d.lines.len().saturating_sub(1);
    lines.extend(d.lines.iter().enumerate().map(|(k, l)| {
        let open = if k == 0 { "“" } else { "" };
        let close = if k == last { "”" } else { "" };
        format!("{open}{}{close}", l.trim_end())
    }));
    Some(lines)
}

/// One line for a name of include/game/script/scpt_names.h: what number it stands for and its note.
fn name_detail(n: &names::Name) -> String {
    let what = match n.what {
        names::What::Flag(i) => format!("flag 0x{i:x}"),
        names::What::Sys(i) => format!("system variable {i}"),
        names::What::Value { sys, value } => match names::sys(sys) {
            Some(s) => format!("{value}, a value of sys[{s}]"),
            None => format!("{value}, a value of sys[{sys}]"),
        },
    };
    if n.note.is_empty() { what } else { format!("{what}: {}", n.note) }
}

/// A message of the script's texts file, for a tooltip: who says it and its lines.
pub fn describe_message(m: &crate::sct::messages::Message) -> Vec<String> {
    let d = crate::sct::text::dialogue(&m.text.replace('\n', "\\n"));
    let mut lines = vec![format!("message {} (in the Texts tab; Ctrl+click opens it)", m.id)];
    lines.push(match &d.speaker {
        Some(who) => format!("{who} says:"),
        None => "no speaker named:".to_string(),
    });
    let last = d.lines.len().saturating_sub(1);
    lines.extend(d.lines.iter().enumerate().map(|(k, l)| {
        let open = if k == 0 { "“" } else { "" };
        let close = if k == last { "”" } else { "" };
        format!("{open}{}{close}", l.trim_end())
    }));
    lines
}

/// One line for a list: the speaker and the start of the message.
pub fn message_preview(m: &crate::sct::messages::Message) -> String {
    let d = crate::sct::text::dialogue(&m.text.replace('\n', "\\n"));
    let words = d.lines.join(" ");
    match d.speaker {
        Some(who) => format!("{who}: {words}"),
        None => words,
    }
}

/// The message block that starts at `::label::`: the text of the `text(…)` that follows the label, as the
/// message box shows it (speaker, lines). The Lua text form keeps a message's line breaks as lines.
pub fn message(text: &str, label: &str) -> Option<crate::sct::text::Dialogue> {
    let mark = format!("::{label}::");
    let mut offset = 0;
    let mut after = None;
    for l in text.split_inclusive('\n') {
        offset += l.len();
        if l.trim() == mark {
            after = Some(offset);
            break;
        }
    }
    let body = text[after?..].trim_start().strip_prefix("text(")?;
    // the long string after an optional first argument
    let open = body.find('[')?;
    if body[..open].contains(['(', ')', ']', '\n']) {
        return None;
    }
    let level = body[open + 1..].chars().take_while(|&c| c == '=').count();
    if body[open + 1 + level..].chars().next() != Some('[') {
        return None;
    }
    let start = open + 2 + level;
    let end = start + body[start..].find(&format!("]{}]", "=".repeat(level)))?;
    let inner = &body[start..end];
    let inner = inner.strip_prefix('\n').unwrap_or(inner);
    Some(crate::sct::text::dialogue(&inner.replace('\n', "\\n")))
}

/// The line (1-based) where `::label::` is defined.
pub fn label_line(text: &str, label: &str) -> Option<usize> {
    let mark = format!("::{label}::");
    text.lines().position(|l| l.trim() == mark).map(|i| i + 1)
}

fn labels(text: &str) -> Vec<String> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("::")?.strip_suffix("::").map(str::to_string))
        .filter(|l| !l.starts_with('_'))
        .collect()
}

/// Everything that can be completed in `text`: commands, words of the form, the text's labels.
pub fn items(text: &str) -> Vec<Item> {
    static FIXED: OnceLock<Vec<Item>> = OnceLock::new();
    let fixed = FIXED.get_or_init(|| {
        let mut v: Vec<Item> = WORDS
            .iter()
            .map(|(w, what, kind)| Item { label: w.to_string(), insert: w.to_string(), back: 0, detail: what.to_string(), kind: *kind })
            .collect();
        for n in names::all() {
            v.push(Item { label: n.lua.clone(), insert: n.lua.clone(), back: 0, detail: name_detail(n), kind: Kind::Variable });
        }
        for (op, name) in op_names().iter().enumerate() {
            if !usable(op) || v.iter().any(|i| &i.label == name) {
                continue;
            }
            let none = matches!(OPS[op].grammar, "" | "-" | "HALT");
            v.push(Item {
                label: name.clone(),
                insert: format!("{name}()"),
                back: if none { 0 } else { 1 },
                detail: signature(op),
                kind: Kind::Command,
            });
        }
        v
    });
    let mut out = fixed.clone();
    for l in labels(text) {
        if !out.iter().any(|i| i.label == l) {
            out.push(Item { label: l.clone(), insert: l, back: 0, detail: "label".into(), kind: Kind::Label });
        }
    }
    out
}

/// Items that match a typed prefix: those that start with it (any case) first, then those that contain it.
/// Nothing when the prefix is a whole name already (`end`, `wait`): Enter then means a new line.
pub fn complete(text: &str, prefix: &str) -> Vec<Item> {
    let p = prefix.to_ascii_lowercase();
    let all = items(text);
    if all.iter().any(|i| i.label.to_ascii_lowercase() == p) {
        return Vec::new();
    }
    let mut starts: Vec<Item> = Vec::new();
    let mut contains: Vec<Item> = Vec::new();
    for item in all {
        let l = item.label.to_ascii_lowercase();
        if l == p {
            continue;
        } else if l.starts_with(&p) {
            starts.push(item);
        } else if p.len() >= 4 && l.contains(&p) {
            contains.push(item);
        }
    }
    let key = |i: &Item| (i.kind != Kind::Label, i.label.len(), i.label.to_ascii_lowercase());
    starts.sort_by_key(key);
    contains.sort_by_key(key);
    starts.extend(contains);
    starts
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// The identifier that ends at character `at` (what is being typed), and where it starts.
pub fn prefix_at(text: &str, at: usize) -> Option<(usize, String)> {
    let chars: Vec<char> = text.chars().take(at).collect();
    let start = chars.iter().rposition(|&c| !is_word(c)).map_or(0, |p| p + 1);
    let word: String = chars[start..].iter().collect();
    let first = word.chars().next()?;
    // not inside a number, a string or a comment
    let line: String = chars[..start].iter().rev().take_while(|&&c| c != '\n').collect::<Vec<_>>().into_iter().rev().collect();
    let quotes = line.matches('"').count() % 2 == 1;
    (!first.is_ascii_digit() && !quotes && !line.contains("--") && !line.contains("[[")).then_some((start, word))
}

/// The identifier around character `at` (for a tooltip or Ctrl+click).
pub fn word_at(text: &str, at: usize) -> Option<String> {
    let chars: Vec<char> = text.chars().collect();
    if at > chars.len() {
        return None;
    }
    let start = chars[..at].iter().rposition(|&c| !is_word(c)).map_or(0, |p| p + 1);
    let end = chars[at..].iter().position(|&c| !is_word(c)).map_or(chars.len(), |p| at + p);
    (end > start).then(|| chars[start..end].iter().collect())
}

/// The command whose argument list holds character `at`, and the argument's index.
pub fn call_at(text: &str, at: usize) -> Option<(usize, usize)> {
    let chars: Vec<char> = text.chars().take(at).collect();
    let (mut depth, mut commas) = (0i32, 0usize);
    for i in (0..chars.len()).rev() {
        match chars[i] {
            '\n' => return None,
            ')' | '}' => depth += 1,
            '{' if depth > 0 => depth -= 1,
            '(' if depth > 0 => depth -= 1,
            '{' => commas = 0,
            ',' if depth == 0 => commas += 1,
            '(' => {
                let end = i;
                let start = chars[..end].iter().rposition(|&c| !is_word(c)).map_or(0, |p| p + 1);
                let name: String = chars[start..end].iter().collect();
                return op_index(&name).filter(|&op| usable(op)).map(|op| (op, commas));
            }
            _ => {}
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With the user's extracted disc only: treasure entries read from its executable (no game text here).
    #[test]
    fn treasures_from_the_executable() {
        let files = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../build/disc-extract/files");
        if !files.join("../sys/main.dol").is_file() {
            return;
        }
        load_game(&files);
        let one = treasure(34).expect("treasure entry 34");
        assert!(one.ends_with(" ×1") && one.len() > 4, "{one}");
        assert_eq!(treasure(36).as_deref(), Some("50 gold"));
        assert_eq!(treasure(10_000), None);
    }

    #[test]
    fn signatures_and_completion() {
        assert_eq!(arguments("E"), "value");
        assert_eq!(arguments("E C *1"), "value, {value}, …");
        assert_eq!(arguments("E9"), "v1, …, v9");
        assert_eq!(arguments("C *3stop"), "{3 values}, …");
        let wait = op_index("wait").unwrap();
        assert_eq!(signature(wait), "wait(value)");
        let text = "::init::\nskip(1)\nmap_ch\n::mylabel::\n";
        let found = complete(text, "map_ch");
        assert_eq!(found[0].label, "map_change");
        assert_eq!((found[0].insert.as_str(), found[0].back), ("map_change()", 1));
        assert!(complete(text, "myl").iter().any(|i| i.label == "mylabel" && i.kind == Kind::Label));
        assert_eq!(prefix_at(text, text.find("map_ch").unwrap() + 6), Some((17, "map_ch".into())));
        assert_eq!(prefix_at("wait(12", 7), None);
        assert_eq!(prefix_at("text(1, \"ab", 11), None);
        assert_eq!(word_at("x = wait(3)", 6).as_deref(), Some("wait"));
        assert_eq!(label_line(text, "mylabel"), Some(4));
        let line = "PutA(1004, {1, 2}, 7";
        assert_eq!(call_at(line, line.len()), Some((op_index("PutA").unwrap(), 2)));
        assert!(describe_word("flag", "").is_some() && describe_word("mylabel", text).is_some());
        assert!(complete(text, "end").is_empty() && complete(text, "wait").is_empty());
        let script = "::M04113::\nskip(1)\nif flag[0x822] == 0 then\n  OP_TREASURE(4113)\nend\n::_9::\ngoto _9\n::M04104::\nstop()\n";
        let more = copy_object_block(script, 4113, 4114, Some((0x822, 0x823))).unwrap();
        assert!(more.ends_with("::M04114::\nskip(1)\nif flag[0x823] == 0 then\n  OP_TREASURE(4114)\nend\n::_9_4114::\ngoto _9_4114\n"), "{more}");
        assert!(more.starts_with(script));
        assert!(copy_object_block(&more, 4113, 4114, None).is_err());
        let chest = "::M04113::\nskip(1)\nif flag[0x822] == 0 then\n  OP_TREASURE(4113)\nend\nstop()\n";
        let at = chest.find("4113)").unwrap() + 1;
        let lines = describe_at(chest, at).unwrap();
        assert!(lines.iter().any(|l| l.contains("object 4113") && l.contains("::M04113::")), "{lines:?}");
        assert!(lines.iter().any(|l| l.contains("treasure entry 34")), "{lines:?}");
        assert_eq!(jump_at(chest, at), Some(1)); // the label's line
        let flag = describe_at(chest, chest.find("0x822").unwrap() + 2).unwrap();
        assert!(flag.iter().any(|l| l.contains("progress flag 0x822")) && flag.iter().any(|l| l.contains("entry 34")), "{flag:?}");
    }

    /// The name of a message, where a command shows it, gives its speaker and lines (a made-up message).
    #[test]
    fn messages_by_their_names() {
        let script = "::M00010001::\ntext(1, [[\\h(《Ann》)Hi there\nsecond line\\e]])\n::M00010002::\ntext([=[No one]=])\n\
                      ::talk::\nskip(1)\nPRINT_MES(M00010001, default2)\nPRINT_MES(M00010002, default2)\ngoto talk\n";
        // describe_at takes a character index; the made-up message has characters of several bytes
        let at = |pattern: &str, from_end: bool| {
            let byte = if from_end { script.rfind(pattern) } else { script.find(pattern) }.unwrap();
            script[..byte].chars().count() + 3
        };
        let lines = describe_at(script, at("(M00010001", false)).unwrap();
        assert_eq!(lines[0], "message M00010001, line 1 (Ctrl+click to go there)");
        assert_eq!(lines[1..], ["Ann says:", "“Hi there", "second line”"]);
        let other = describe_at(script, at("(M00010002", false)).unwrap();
        assert_eq!(other[1..], ["no speaker named:", "“No one”"]);
        // a label that is not a message
        let plain = describe_at(script, at(" talk", true)).unwrap();
        assert_eq!(plain, ["label talk, line 6 (Ctrl+click to go there)"]);
        assert!(message(script, "talk").is_none());
    }
}
