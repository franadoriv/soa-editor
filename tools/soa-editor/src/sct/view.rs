//! A readable listing of a script: rows of styled pieces, shared by the GUI and `--dump`.
//!
//! Expressions are shown infix, `if` jumps that follow the compiler's pattern become nested blocks
//! (`if c { … } else { … }`), messages show their text, and other branches stay as clickable jumps.

use super::ops::OPS;
use super::text::{self, Dialogue};
use super::{fixed, is_sentinel, literal, relative, Analysis, Gap, Instr, Kind, Script, NAME, TERM};
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Style {
    Plain,
    Keyword,
    Command,
    Number,
    Var,
    Str,
    Text,
    Speaker,
    Dim,
    Jump,
    Label,
    Problem,
}

#[derive(Clone, Debug)]
pub struct Piece {
    pub text: String,
    pub style: Style,
    /// Word index this piece jumps to when clicked.
    pub jump: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    /// Word address shown in the margin.
    pub addr: Option<usize>,
    pub indent: u16,
    pub parallel: bool,
    /// Start of the instruction this row belongs to (for the inspector).
    pub instr: Option<usize>,
    pub pieces: Vec<Piece>,
}

pub struct Listing {
    pub rows: Vec<Row>,
    /// Word address -> first row that shows it.
    pub row_of: HashMap<usize, usize>,
    /// Label index -> row of its header.
    pub label_rows: Vec<usize>,
}

fn piece(text: impl Into<String>, style: Style) -> Piece {
    Piece { text: text.into(), style, jump: None }
}

fn jump(target: usize) -> Piece {
    Piece { text: format!("➜{target}"), style: Style::Jump, jump: Some(target) }
}

pub fn number(v: f32) -> String {
    if v.is_finite() && v.fract() == 0.0 && v.abs() < 1e9 {
        format!("{}", v as i64)
    } else {
        let s = format!("{v:.4}");
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// Binary operators: text and precedence (higher binds tighter).
fn operator(w: u32) -> (&'static str, u8) {
    match w {
        0 => ("<", 6),
        1 => ("<=", 6),
        2 => (">", 6),
        3 => (">=", 6),
        4 => ("==", 5),
        5 => ("!=", 5),
        6 | 16 => ("&", 4),
        7 | 17 => ("|", 3),
        8 => ("&&", 2),
        9 => ("||", 1),
        10 => ("=", 0),
        11 | 18 => ("*", 8),
        12 | 19 => ("/", 8),
        13 | 20 => ("%", 8),
        14 | 21 => ("+", 7),
        _ => ("-", 7),
    }
}

pub fn variable(w: u32) -> String {
    let i = w & 0xFF_FFFF;
    if w >= 0x5000_0000 {
        format!("sys[{i}]")
    } else if w >= 0x4000_0000 {
        format!("f[{i}]")
    } else if w >= 0x2000_0000 {
        format!("flag[0x{i:x}]")
    } else {
        format!("byte[0x{i:x}]")
    }
}

/// Infix rendering of the expression in words[first..end].
pub fn expression(words: &[u32], first: usize, end: usize) -> Vec<Piece> {
    if end == first + 1 && is_sentinel(words[first]) {
        return vec![piece("default", Style::Dim)];
    }
    let mut stack: Vec<(Vec<Piece>, u8)> = Vec::new();
    let mut k = first;
    while k < end {
        let w = words[k];
        if w == TERM {
            break;
        }
        if (0x0400_0000..0x0800_0000).contains(&w) {
            k += 1;
            stack.push((vec![piece(number(f32::from_bits(words[k])), Style::Number)], 9));
        } else if (0x0800_0000..0x1000_0000).contains(&w) {
            stack.push((vec![piece(number(fixed(w)), Style::Number)], 9));
        } else if w >= 0x1000_0000 {
            stack.push((vec![piece(variable(w), Style::Var)], 9));
        } else if w <= 22 {
            let (op, prec) = operator(w);
            let b = stack.pop().unwrap_or((vec![piece("?", Style::Problem)], 9));
            let a = stack.pop().unwrap_or((vec![piece("?", Style::Problem)], 9));
            let mut out = Vec::new();
            let wrap = |out: &mut Vec<Piece>, side: (Vec<Piece>, u8), paren: bool| {
                if paren {
                    out.push(piece("(", Style::Plain));
                }
                out.extend(side.0);
                if paren {
                    out.push(piece(")", Style::Plain));
                }
            };
            let pa = a.1 < prec;
            let pb = b.1 <= prec && b.1 != 9;
            wrap(&mut out, a, pa);
            out.push(piece(format!(" {op} "), Style::Plain));
            wrap(&mut out, b, pb);
            stack.push((out, prec));
        }
        // other words below 0x04000000 are ignored by the evaluator
        k += 1;
    }
    match stack.len() {
        0 => vec![piece("()", Style::Dim)],
        1 => stack.pop().unwrap().0,
        _ => {
            let mut out = vec![piece("[", Style::Problem)];
            for (i, (p, _)) in stack.into_iter().enumerate() {
                if i > 0 {
                    out.push(piece(", ", Style::Plain));
                }
                out.extend(p);
            }
            out.push(piece("]", Style::Problem));
            out
        }
    }
}

pub fn mnemonic(op: usize) -> String {
    let name = OPS[op].name;
    if name.is_empty() { format!("op{op}") } else { name.to_string() }
}

struct Builder<'a> {
    script: &'a Script,
    an: &'a Analysis,
    labels_at: BTreeMap<usize, Vec<usize>>,
    label_starts: HashSet<usize>,
    rows: Vec<Row>,
    label_rows: Vec<usize>,
}

/// Something in address order at the top level: an instruction, a gap, or a run of names.
#[derive(Clone, Copy)]
enum Item {
    Instr(usize),
    Gap(usize, usize, Gap),
    Names(usize, usize),
}

impl Item {
    fn start(self) -> usize {
        match self {
            Item::Instr(s) | Item::Gap(s, _, _) | Item::Names(s, _) => s,
        }
    }
}

impl<'a> Builder<'a> {
    fn push(&mut self, row: Row) {
        self.rows.push(row);
    }

    fn label_headers(&mut self, addr: usize) {
        if let Some(list) = self.labels_at.get(&addr).cloned() {
            for i in list {
                let label = &self.script.labels[i];
                self.label_rows[i] = self.rows.len();
                self.push(Row {
                    addr: Some(addr),
                    pieces: vec![
                        piece(format!("■ #{i} "), Style::Label),
                        piece(label.name.clone(), Style::Label),
                    ],
                    ..Default::default()
                });
            }
        }
    }

    fn dialogue_rows(&mut self, d: &Dialogue, indent: u16, instr: usize) {
        for line in &d.lines {
            self.push(Row {
                indent,
                instr: Some(instr),
                pieces: vec![piece(format!("“{line}”"), Style::Text)],
                ..Default::default()
            });
        }
    }

    fn operand_pieces(&self, ins: &Instr, out: &mut Vec<Piece>) {
        let words = &self.script.words;
        let mut first = true;
        for o in &ins.operands {
            if !first {
                out.push(piece(", ", Style::Plain));
            }
            first = false;
            match o.kind {
                Kind::Expr => {
                    // flag commands: show a literal argument as the flag it names
                    let lit = literal(words, o.first, o.end);
                    match (ins.op, lit) {
                        (17..=19, Some(v)) => out.push(piece(format!("flag[0x{:x}]", v as u32), Style::Var)),
                        _ => out.extend(expression(words, o.first, o.end)),
                    }
                }
                Kind::Jump => out.push(jump((relative(o.first, words[o.first] & !3) / 4) as usize)),
                Kind::Ptr => {
                    let addr = relative(o.first, words[o.first]);
                    if let Some(d) = text::text_block(self.an, words, addr) {
                        let who = d.speaker.clone().unwrap_or_default();
                        out.push(piece(if who.is_empty() { "text".into() } else { format!("{who}:") }, Style::Speaker));
                    } else if (addr as usize / 4) < self.an.kinds.len() && self.an.kinds[addr as usize / 4] == NAME {
                        let s = text::decode(&text::bytes_at(words, addr as usize));
                        out.push(piece(format!("\"{s}\""), Style::Str));
                    } else {
                        out.push(piece(format!("@{addr}"), Style::Dim));
                    }
                }
                Kind::Word | Kind::Count => out.push(piece(format!("#{}", words[o.first]), Style::Number)),
                Kind::Case => {
                    let v = words[o.first];
                    let t = (relative(o.first + 1, words[o.first + 1] & !3) / 4) as usize;
                    out.push(piece(if v == u32::MAX { "default ".into() } else { format!("{v} ") }, Style::Number));
                    out.push(jump(t));
                }
                Kind::Block => out.push(piece("{…}", Style::Dim)),
            }
        }
    }

    /// Rows for one instruction rendered on its own (no structuring).
    fn instruction_rows(&mut self, ins: &Instr, indent: u16) {
        let words = &self.script.words;
        let base = Row { addr: Some(ins.start), indent, parallel: ins.parallel, instr: Some(ins.start), pieces: vec![] };
        let mut row = base.clone();
        let op = ins.op;
        match op {
            9 => {
                let header_first = ins.start + 1 + ins.parallel as usize;
                let header_end = match ins.text {
                    Some((a, _)) => a,
                    None => ins.end,
                };
                if let Some((a, _)) = ins.text {
                    let d = text::dialogue(&text::decode(&text::bytes_at(words, a * 4)));
                    row.pieces.push(piece("text ", Style::Keyword));
                    row.pieces.push(piece(d.speaker.clone().map(|s| format!("{s}:")).unwrap_or_default(), Style::Speaker));
                    self.push(row);
                    self.dialogue_rows(&d, indent + 1, ins.start);
                    return;
                }
                row.pieces.push(piece("header ", Style::Dim));
                if header_end > header_first + 1 {
                    row.pieces.extend(expression(words, header_first, header_end));
                }
            }
            0 => {
                row.pieces.push(piece("if ", Style::Keyword));
                let e = &ins.operands[0];
                row.pieces.extend(expression(words, e.first, e.end));
                row.pieces.push(piece("  else ", Style::Keyword));
                row.pieces.push(jump(ins.targets[0]));
            }
            3 => {
                row.pieces.push(piece("switch ", Style::Keyword));
                let e = &ins.operands[0];
                row.pieces.extend(expression(words, e.first, e.end));
                self.push(row);
                for o in ins.operands.iter().filter(|o| o.kind == Kind::Case) {
                    let v = words[o.first];
                    let t = (relative(o.first + 1, words[o.first + 1] & !3) / 4) as usize;
                    self.push(Row {
                        indent: indent + 1,
                        instr: Some(ins.start),
                        pieces: vec![
                            piece(if v == u32::MAX { "default ".into() } else { format!("case {v} ") }, Style::Keyword),
                            jump(t),
                        ],
                        ..Default::default()
                    });
                }
                return;
            }
            10 | 11 => {
                row.pieces.push(piece(if op == 10 { "goto " } else { "gosub " }, Style::Keyword));
                row.pieces.push(jump(ins.targets[0]));
            }
            12 => row.pieces.push(piece("end", Style::Keyword)),
            5..=7 => {
                // assignment: the expression starts with the destination variable
                let e = &ins.operands[0];
                row.pieces.extend(expression(words, e.first, e.end));
            }
            16 => {
                row.pieces.push(piece("wait ", Style::Keyword));
                let e = &ins.operands[0];
                row.pieces.extend(expression(words, e.first, e.end));
            }
            129 => {
                row.pieces.push(piece("defer ", Style::Keyword));
                let e = &ins.operands[0];
                row.pieces.extend(expression(words, e.first, e.end));
                row.pieces.push(piece(" frames {", Style::Keyword));
                self.push(row);
                if let Some((first, _)) = ins.block
                    && let Some(inner) = self.an.instrs.get(&first).cloned() {
                        self.instruction_rows(&inner, indent + 1);
                    }
                self.push(Row { indent, instr: Some(ins.start), pieces: vec![piece("}", Style::Keyword)], ..Default::default() });
                return;
            }
            _ => {
                row.pieces.push(piece(mnemonic(op), Style::Command));
                row.pieces.push(piece("(", Style::Plain));
                self.operand_pieces(ins, &mut row.pieces);
                row.pieces.push(piece(")", Style::Plain));
            }
        }
        if ins.swapped {
            row.pieces.push(piece("  ~LE", Style::Dim));
        }
        for note in &ins.notes {
            row.pieces.push(piece(format!("  ⚠ {note}"), Style::Problem));
        }
        self.push(row);
        // message text under the command
        if ins.operands.iter().any(|o| o.kind == Kind::Ptr) {
            for o in ins.operands.iter().filter(|o| o.kind == Kind::Ptr) {
                if let Some(d) = text::text_block(self.an, words, relative(o.first, words[o.first])) {
                    self.dialogue_rows(&d, indent + 1, ins.start);
                }
            }
        }
    }

    /// Emits items[lo..hi) (all inside the word range [.., limit)), structuring compiler-shaped ifs.
    fn emit(&mut self, items: &[Item], lo: usize, hi: usize, indent: u16) {
        let mut i = lo;
        while i < hi {
            let item = items[i];
            self.label_headers(item.start());
            match item {
                Item::Gap(s, e, g) => {
                    self.push(Row {
                        addr: Some(s),
                        indent,
                        pieces: vec![piece(format!("⋯ {} words: {}", e - s, g.describe()), Style::Dim)],
                        ..Default::default()
                    });
                    i += 1;
                }
                Item::Names(s, e) => {
                    self.push(Row {
                        addr: Some(s),
                        indent,
                        pieces: vec![piece(format!("⋯ {} words: name pool", e - s), Style::Dim)],
                        ..Default::default()
                    });
                    i += 1;
                }
                Item::Instr(s) => {
                    let ins = self.an.instrs[&s].clone();
                    if let Some(next) = self.structured_if(items, i, hi, &ins, indent) {
                        i = next;
                    } else {
                        self.instruction_rows(&ins, indent);
                        i += 1;
                    }
                }
            }
        }
    }

    /// `if` whose false-branch jumps forward to T inside this range and no label enters its body:
    /// `if c { body }`, or with a trailing `goto U` (U > T) `if c { body } else { [T, U) }`.
    /// A trailing `goto T` (the compiler's empty else) is dropped. Returns the next item index.
    fn structured_if(&mut self, items: &[Item], i: usize, hi: usize, ins: &Instr, indent: u16) -> Option<usize> {
        if ins.op != 0 {
            return None;
        }
        let t = ins.targets[0];
        let limit = if hi < items.len() { items[hi].start() } else { usize::MAX };
        if t <= ins.end || t > limit {
            return None;
        }
        let body_end = i + 1 + items[i + 1..hi].iter().take_while(|it| it.start() < t).count();
        if (body_end < hi && items[body_end].start() != t) || (body_end == hi && t != limit) {
            return None;
        }
        if items[i + 1..body_end].iter().any(|it| self.label_starts.contains(&it.start()) || !matches!(it, Item::Instr(_))) {
            return None;
        }
        // trailing goto?
        let mut then_end = body_end;
        let mut else_range = None;
        if body_end > i + 1
            && let Item::Instr(last) = items[body_end - 1] {
                let g = &self.an.instrs[&last];
                if g.op == 10 && !g.parallel && g.notes.is_empty() {
                    let u = g.targets[0];
                    if u == t {
                        then_end = body_end - 1;
                    } else if u > t && u <= limit {
                        let else_end = body_end + items[body_end..hi].iter().take_while(|it| it.start() < u).count();
                        let clean = (else_end >= hi || items[else_end].start() == u)
                            && !items[body_end..else_end]
                                .iter()
                                .any(|it| self.label_starts.contains(&it.start()) || !matches!(it, Item::Instr(_)));
                        if clean {
                            then_end = body_end - 1;
                            else_range = Some(else_end);
                        }
                    }
                }
            }
        let mut head = Row { addr: Some(ins.start), indent, parallel: ins.parallel, instr: Some(ins.start), pieces: vec![] };
        head.pieces.push(piece("if ", Style::Keyword));
        let e = &ins.operands[0];
        head.pieces.extend(expression(&self.script.words, e.first, e.end));
        head.pieces.push(piece(" {", Style::Keyword));
        self.push(head);
        self.emit(items, i + 1, then_end, indent + 1);
        let next = match else_range {
            Some(else_end) => {
                self.push(Row { indent, pieces: vec![piece("} else {", Style::Keyword)], ..Default::default() });
                self.emit(items, body_end, else_end, indent + 1);
                else_end
            }
            None => body_end,
        };
        self.push(Row { indent, pieces: vec![piece("}", Style::Keyword)], ..Default::default() });
        Some(next)
    }
}

pub fn build(script: &Script, an: &Analysis) -> Listing {
    let mut labels_at: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for l in &script.labels {
        labels_at.entry((l.offset / 4) as usize).or_default().push(l.index);
    }
    let label_starts = labels_at.keys().copied().collect();
    // top-level items in address order
    let mut items: Vec<Item> = an.instrs.keys().filter(|s| !an.nested.contains(s)).map(|&s| Item::Instr(s)).collect();
    items.extend(an.gaps.iter().map(|&(s, e, g)| Item::Gap(s, e, g)));
    let mut k = 0;
    while k < an.kinds.len() {
        if an.kinds[k] == NAME {
            let s = k;
            while k < an.kinds.len() && an.kinds[k] == NAME {
                k += 1;
            }
            items.push(Item::Names(s, k));
        } else {
            k += 1;
        }
    }
    items.sort_by_key(|it| it.start());
    let mut b = Builder { script, an, labels_at, label_starts, rows: Vec::new(), label_rows: vec![0; script.labels.len()] };
    for (k, msg) in &an.problems {
        b.push(Row { addr: Some(*k), pieces: vec![piece(format!("⚠ {msg}"), Style::Problem)], ..Default::default() });
    }
    b.emit(&items, 0, items.len(), 0);
    let mut row_of = HashMap::new();
    for (i, row) in b.rows.iter().enumerate() {
        if let Some(a) = row.addr {
            row_of.entry(a).or_insert(i);
        }
    }
    Listing { rows: b.rows, row_of, label_rows: b.label_rows }
}

/// Plain-text rendering of one row (for `--dump`).
pub fn plain(row: &Row) -> String {
    let addr = row.addr.map(|a| format!("{a:>7}")).unwrap_or_else(|| " ".repeat(7));
    let mut s = format!("{addr} {} {}", if row.parallel { '&' } else { ' ' }, "    ".repeat(row.indent as usize));
    for p in &row.pieces {
        s.push_str(&p.text);
    }
    s
}
