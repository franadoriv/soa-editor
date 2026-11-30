//! A script's messages apart from its code. The editor keeps a project script as two files: the Lua text
//! without its message blocks (`<name>.lua`), and the blocks as records (`<name>.texts.json`: id, text,
//! header). Before compiling, the two are merged into one Lua text with every block back where it stood, so
//! that a script nobody changed compiles to the bytes it came from; a new message goes at the end.
//!
//! A block is split out only when a label of the code follows it (it goes back before that label); one
//! followed by anything else (padding, raw words, the end) stays in the Lua text. A source with its messages
//! written in the Lua text, as before, compiles as it is.

use super::lua::{self, Doc, Stmt};
use serde::{Deserialize, Serialize};

fn one() -> Option<String> {
    Some("1".into())
}

fn is_one(h: &Option<String>) -> bool {
    h.as_deref() == Some("1")
}

/// One message block.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Message {
    /// Its label, the name `PRINT_MES(…)` and `SELECT(…)` use (at most 16 bytes, not starting with `_`).
    pub id: String,
    /// The text as the Lua form writes it: line breaks as lines, control codes as written (`\h(…)`, `\e`).
    pub text: String,
    /// The expression of the block's `skip` header, as Lua (the disc's blocks have `1`, the default);
    /// `null`: no expression.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub header: Option<String>,
    /// The label of the code the block stands before (`None`: at the end of the script).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
}

/// The messages of a script, in their order in the file.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Texts {
    pub messages: Vec<Message>,
    /// Optional author-facing titles keyed by the label prefix, local to this scene.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub group_names: std::collections::BTreeMap<String, String>,
}

impl Texts {
    pub fn is_empty(&self) -> bool {
        self.messages.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Message> {
        self.messages.iter().find(|m| m.id == id)
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_default() + "\n"
    }

    pub fn from_json(s: &str) -> Result<Texts, String> {
        serde_json::from_str(s).map_err(|e| format!("the texts file: {e}"))
    }

    /// A free id after `from` (or after the last message): its number part plus one, as wide as it was
    /// (`M04170016` → `M04170017`), else `MSG0001`, `MSG0002`…
    pub fn next_id(&self, from: Option<&str>) -> String {
        let base = from.map(str::to_string).or_else(|| self.messages.last().map(|m| m.id.clone()));
        let taken = |id: &str| self.messages.iter().any(|m| m.id == id);
        if let Some(base) = base {
            let digits = base.chars().rev().take_while(|c| c.is_ascii_digit()).count();
            if digits > 0 {
                let (head, num) = base.split_at(base.len() - digits);
                let mut n: u64 = num.parse().unwrap_or(0);
                loop {
                    n += 1;
                    let id = format!("{head}{n:0digits$}");
                    if id.len() > 16 {
                        break;
                    }
                    if !taken(&id) {
                        return id;
                    }
                }
            }
        }
        (1..).map(|n| format!("MSG{n:04}")).find(|id| !taken(id)).unwrap()
    }
}

/// Is `id` a name a message can have.
pub fn check_id(id: &str) -> Result<(), String> {
    if id.is_empty() || id.len() > 16 {
        return Err("a message's id has 1 to 16 characters".into());
    }
    if id.starts_with('_') || id.starts_with(|c: char| c.is_ascii_digit()) {
        return Err("a message's id starts with a letter".into());
    }
    if !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return Err("a message's id has letters, digits and _ only".into());
    }
    Ok(())
}

/// The document without the message blocks that can go back by a label, and those blocks.
pub fn split(doc: &Doc) -> (Doc, Texts) {
    let body = &doc.body;
    let mut keep: Vec<Stmt> = Vec::with_capacity(body.len());
    let mut texts = Texts::default();
    // blocks waiting for the statement that follows them
    let mut waiting: Vec<(Message, Stmt, Stmt)> = Vec::new();
    let mut i = 0;
    while i < body.len() {
        if let (Stmt::Label(id), Some(Stmt::Text { header, text })) = (&body[i], body.get(i + 1))
            && !id.starts_with('_')
            && let Some(lua_text) = lua::text_to_lua(text)
        {
            let m = Message { id: id.clone(), text: lua_text, header: header.as_ref().map(lua::expr), before: None };
            waiting.push((m, body[i].clone(), body[i + 1].clone()));
            i += 2;
            continue;
        }
        let anchor = match &body[i] {
            Stmt::Label(n) if !n.starts_with('_') => Some(n.clone()),
            _ => None,
        };
        for (mut m, label, text) in waiting.drain(..) {
            match &anchor {
                Some(n) => {
                    m.before = Some(n.clone());
                    texts.messages.push(m);
                }
                // not before a label of the code: it stays in the text
                None => keep.extend([label, text]),
            }
        }
        keep.push(body[i].clone());
        i += 1;
    }
    for (mut m, _, _) in waiting {
        m.before = None;
        texts.messages.push(m);
    }
    (Doc { version: doc.version, body: keep, tail: doc.tail.clone() }, texts)
}

/// The message blocks of a Lua text taken out of it, by its lines, so that the rest (comments, spacing)
/// stays as written: `::id::` followed by `text(…)`, moved when a label of the code follows (after any
/// other such blocks and blank lines), as `split` does. The lines of a block are its label's, its text's,
/// and none between.
pub fn split_text(lua_text: &str) -> (String, Texts) {
    split_text_impl(lua_text, None)
}

/// Import author-selected inline blocks. A local label keeps a block in place when it has no named anchor.
pub fn import_inline(lua_text: &str, labels: &std::collections::BTreeSet<usize>) -> (String, Texts) {
    split_text_impl(lua_text, Some(labels))
}

fn split_text_impl(lua_text: &str, editable: Option<&std::collections::BTreeSet<usize>>) -> (String, Texts) {
    use std::borrow::Cow;
    let lines: Vec<&str> = lua_text.lines().collect();
    // the blocks: (first line, last line, message)
    let mut blocks: Vec<(usize, usize, Message)> = Vec::new();
    let mut n = 0;
    while n < lines.len() {
        let label = lines[n].trim().strip_prefix("::").and_then(|l| l.strip_suffix("::"));
        if let Some(id) = label.filter(|id| !id.starts_with('_'))
            && editable.is_none_or(|labels| labels.contains(&(n + 1)))
            && let Some(next) = lines.get(n + 1)
            && next.trim_start().starts_with("text(")
            && let Some((last, header, text)) = text_statement(&lines, n + 1)
        {
            blocks.push((n, last, Message { id: id.to_string(), text, header, before: None }));
            n = last + 1;
            continue;
        }
        n += 1;
    }
    let mut out_lines: Vec<Cow<'_, str>> = Vec::with_capacity(lines.len());
    let mut texts = Texts::default();
    let mut b = 0;
    let mut n = 0;
    while n < lines.len() {
        if b < blocks.len() && blocks[b].0 == n {
            // a run of blocks: where does the code go on?
            let mut end = b;
            let mut after = blocks[b].1 + 1;
            loop {
                while after < lines.len() && lines[after].trim().is_empty() {
                    after += 1;
                }
                if end + 1 < blocks.len() && blocks[end + 1].0 == after {
                    end += 1;
                    after = blocks[end].1 + 1;
                    continue;
                }
                break;
            }
            let anchor = lines.get(after).and_then(|l| l.trim().strip_prefix("::")?.strip_suffix("::")).filter(|l| !l.starts_with('_'));
            let at_end = after >= lines.len() || lines[after].starts_with("tail \"");
            if anchor.is_some() || at_end || editable.is_some() {
                let mut before = anchor.map(str::to_owned);
                if before.is_none() && !at_end {
                    let mut local = format!("_dialogue_{}", blocks[b].2.id);
                    while lua_text.contains(&format!("::{local}::")) {
                        local.push('_');
                    }
                    out_lines.push(Cow::Owned(format!("::{local}::")));
                    before = Some(local);
                }
                for (_, _, m) in &blocks[b..=end] {
                    texts.messages.push(Message { before: before.clone(), ..m.clone() });
                }
                // the blank lines between the blocks go with them
                n = blocks[end].1 + 1;
                b = end + 1;
                continue;
            }
            // not before a label of the code: these stay in the text
            out_lines.extend(lines[n..=blocks[end].1].iter().copied().map(Cow::Borrowed));
            n = blocks[end].1 + 1;
            b = end + 1;
            continue;
        }
        out_lines.push(Cow::Borrowed(lines[n]));
        n += 1;
    }
    let mut out = out_lines.join("\n");
    if lua_text.ends_with('\n') {
        out.push('\n');
    }
    (out, texts)
}

/// A `text(…)` statement starting at line `n`: its last line, its header and its text.
fn text_statement(lines: &[&str], n: usize) -> Option<(usize, Option<String>, String)> {
    let first = lines[n].trim_start().strip_prefix("text(")?;
    let open = first.find('[')?;
    let head = first[..open].trim();
    let header = match head.strip_suffix(',') {
        Some(h) => Some(h.trim().to_string()),
        None if head.is_empty() => None,
        None => return None,
    };
    let level = first[open + 1..].chars().take_while(|&c| c == '=').count();
    if first[open + 1 + level..].chars().next() != Some('[') {
        return None;
    }
    let close = format!("]{}]", "=".repeat(level));
    let mut body = first[open + 2 + level..].to_string();
    let mut last = n;
    loop {
        if let Some(at) = body.find(&close) {
            if body[at + close.len()..].trim() != ")" {
                return None;
            }
            body.truncate(at);
            break;
        }
        last += 1;
        body.push('\n');
        body.push_str(lines.get(last)?);
    }
    // Lua drops a line break right after the opening bracket
    let text = body.strip_prefix('\n').map(str::to_string).unwrap_or(body);
    Some((last, header, text))
}

/// Where a line of a merged text comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Origin {
    /// Line of the Lua source (1-based).
    Lua(usize),
    /// The message at this index of the texts: its label's line, and the lines of its text.
    MessageLabel(usize),
    Message(usize),
}

/// The Lua text with the messages back in it, and where each of its lines comes from.
pub struct Merged {
    pub text: String,
    pub lines: Vec<Origin>,
}

impl Merged {
    /// A compiler's message about the merged text, about the source instead: `line N` of the Lua, or the
    /// message by its id.
    pub fn explain(&self, error: &str, texts: &Texts) -> String {
        let Some(rest) = error.strip_prefix("line ") else { return error.to_string() };
        let (num, tail) = rest.split_once(':').unwrap_or((rest, ""));
        let Some(n) = num.trim().parse::<usize>().ok().filter(|&n| n >= 1 && n <= self.lines.len()) else {
            return error.to_string();
        };
        match self.lines[n - 1] {
            Origin::Lua(l) => format!("line {l}:{tail}"),
            Origin::Message(k) => format!("message {}:{tail}", texts.messages[k].id),
            // the parser found the error at the label of a message: what is wrong is the code before it
            Origin::MessageLabel(_) => {
                match self.lines[..n - 1].iter().rev().find_map(|o| if let Origin::Lua(l) = o { Some(*l) } else { None }) {
                    Some(l) => format!("line {l}:{tail}"),
                    None => error.to_string(),
                }
            }
        }
    }

    /// The source line of a line of the merged text (None: a message's).
    pub fn lua_line(&self, line: usize) -> Option<usize> {
        match self.lines.get(line.wrapping_sub(1))? {
            Origin::Lua(l) => Some(*l),
            Origin::Message(_) | Origin::MessageLabel(_) => None,
        }
    }
}

/// A message as Lua lines: its label, then `text(…)`.
fn block(m: &Message) -> String {
    let body = lua::long_string(&m.text);
    match &m.header {
        Some(h) => format!("::{}::\ntext({h}, {body})", m.id),
        None => format!("::{}::\ntext({body})", m.id),
    }
}

/// The Lua text with every message before its label (the ones whose label is gone, and new ones, at the
/// end, before a `tail` line).
pub fn merge(lua_text: &str, texts: &Texts) -> Merged {
    let mut out = Merged { text: String::with_capacity(lua_text.len() + texts.messages.len() * 80), lines: Vec::new() };
    let mut placed = vec![false; texts.messages.len()];
    let labels: std::collections::HashSet<&str> =
        lua_text.lines().filter_map(|l| l.trim().strip_prefix("::")?.strip_suffix("::")).collect();
    let emit = |out: &mut Merged, k: usize| {
        for (i, l) in block(&texts.messages[k]).split('\n').enumerate() {
            out.text.push_str(l);
            out.text.push('\n');
            out.lines.push(if i == 0 { Origin::MessageLabel(k) } else { Origin::Message(k) });
        }
    };
    let lines: Vec<&str> = lua_text.lines().collect();
    let tail_at = lines.iter().rposition(|l| l.starts_with("tail \""));
    for (n, line) in lines.iter().enumerate() {
        if Some(n) == tail_at {
            for k in 0..texts.messages.len() {
                if !placed[k] {
                    placed[k] = true;
                    emit(&mut out, k);
                }
            }
        }
        if let Some(label) = line.trim().strip_prefix("::").and_then(|l| l.strip_suffix("::")) {
            for (k, m) in texts.messages.iter().enumerate() {
                if !placed[k] && m.before.as_deref() == Some(label) {
                    placed[k] = true;
                    emit(&mut out, k);
                }
            }
        }
        out.text.push_str(line);
        out.text.push('\n');
        out.lines.push(Origin::Lua(n + 1));
    }
    for k in 0..texts.messages.len() {
        if !placed[k] && texts.messages[k].before.as_deref().is_none_or(|b| !labels.contains(b)) {
            placed[k] = true;
            emit(&mut out, k);
        }
    }
    out
}

/// Compile a Lua source and its texts into a script file.
pub fn compile(lua_text: &str, texts: &Texts) -> Result<Vec<u8>, String> {
    let merged = merge(lua_text, texts);
    super::lua_compile::compile(&merged.text)
        .and_then(|doc| lua::assemble(&doc))
        .map_err(|e| merged.explain(&e, texts))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = "version(2002, 6, 14, 0)\n::init::\nskip(1)\nPRINT_MES(MA01, default2)\nPRINT_MES(MA02, default2)\nstop()\n\
                          ::MA01::\ntext(1, [[\\h(《Ann》)Hi\nthere\\e]])\n::MA02::\ntext([[Bye\\e]])\n::loop::\nskip(1)\nstop()\n\
                          ::MZ01::\ntext(1, [[Last\\e]])\n";

    /// A made-up script: its two messages before `loop` and the last one at the end go out and come back.
    #[test]
    fn split_and_merge_give_the_same_script() {
        let doc = crate::sct::lua_compile::compile(SCRIPT).unwrap();
        let want = lua::assemble(&doc).unwrap();
        let (code, texts) = split(&doc);
        let ids: Vec<(&str, Option<&str>, Option<&str>)> =
            texts.messages.iter().map(|m| (m.id.as_str(), m.before.as_deref(), m.header.as_deref())).collect();
        assert_eq!(ids, [("MA01", Some("loop"), Some("1")), ("MA02", Some("loop"), None), ("MZ01", None, Some("1"))]);
        assert_eq!(texts.messages[0].text, "\\h(《Ann》)Hi\nthere\\e");
        let lua_text = lua::render(&code, "t.sct");
        assert!(!lua_text.contains("text("));
        // through the files and back
        let texts = Texts::from_json(&texts.to_json()).unwrap();
        assert!(!texts.to_json().contains("\"header\": \"1\""));
        assert_eq!(compile(&lua_text, &texts).unwrap(), want);
        // an error in a message names it; one in the code names the source's line
        let mut broken = texts.clone();
        broken.messages[1].header = Some("1 +".into());
        assert!(compile(&lua_text, &broken).unwrap_err().starts_with("message MA02:"));
        let bad = lua_text.replacen("stop()", "stop(", 1);
        let line = bad.lines().position(|l| l == "stop(").unwrap() + 1;
        let e = compile(&bad, &texts).unwrap_err();
        assert!(e.starts_with(&format!("line {line}:")), "{e}");
    }

    /// Taking the blocks out of the text keeps what is around them and gives what `split` gives.
    #[test]
    fn the_text_split_keeps_comments() {
        let commented = SCRIPT.replace("PRINT_MES(MA01, default2)", "PRINT_MES(MA01, default2) -- hello");
        let (code, texts) = split_text(&commented);
        assert!(code.contains("-- hello") && !code.contains("text("), "{code}");
        let doc = crate::sct::lua_compile::compile(SCRIPT).unwrap();
        let (_, by_doc) = split(&doc);
        assert_eq!(texts, by_doc);
        assert_eq!(compile(&code, &texts).unwrap(), lua::assemble(&doc).unwrap());
    }

    #[test]
    fn new_ids_follow_the_last() {
        let mut t = Texts::default();
        assert_eq!(t.next_id(None), "MSG0001");
        let m = |id: &str| Message { id: id.into(), text: String::new(), header: one(), before: None };
        t.messages = vec![m("M04170015"), m("M04170016")];
        assert_eq!(t.next_id(None), "M04170017");
        assert_eq!(t.next_id(Some("M04170015")), "M04170017");
        t.messages.push(m("MAPPLES"));
        assert_eq!(t.next_id(None), "MSG0001");
        assert!(check_id("MAPPLES").is_ok() && check_id("_x").is_err() && check_id("ab cd").is_err());
        assert!(check_id("M123456789012345678").is_err());
    }
}
