//! Field scripts as Lua source: a readable form of an SCT file that assembles back to the same bytes.
//!
//! `decompile` turns a script into a [`Doc`], a list of statements in Lua 5.2 syntax: commands are calls,
//! expressions are infix, `if` jumps in the compiler's shape become `if … then … else … end`, other jumps
//! are `goto` with `::labels::`. Each instruction is encoded again as soon as it is decompiled and compared
//! with its original words; one that does not come out the same is kept as raw words (`words "…"`), so a
//! document always assembles to the original file (`assemble`). `render` writes the Lua text. The text
//! form is described in docs/lua-scripting.md; reading it back is the compiler's job.

use super::ops::{COUNT, OPS};
use super::{grammar, is_sentinel, names, parse, relative, swap, walk, Analysis, Gap, Instr, Kind, Script, NAME, PREFIX, TERM};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::OnceLock;

// --- expressions ---------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BinOp {
    Lt,
    Le,
    Gt,
    Ge,
    Eq,
    Ne,
    BAnd,
    BOr,
    And,
    Or,
    Mul,
    Div,
    Mod,
    Add,
    Sub,
}

impl BinOp {
    /// Operator words the compiler used inside expressions. The others (10-17) are only read here as
    /// the final operator of an assignment (`x e 14` is `x = x + e`); 16 and 17 never occur.
    fn from_word(w: u32) -> Option<BinOp> {
        use BinOp::*;
        Some(match w {
            0 => Lt,
            1 => Le,
            2 => Gt,
            3 => Ge,
            4 => Eq,
            5 => Ne,
            6 => BAnd,
            7 => BOr,
            8 => And,
            9 => Or,
            18 => Mul,
            19 => Div,
            20 => Mod,
            21 => Add,
            22 => Sub,
            _ => return None,
        })
    }

    pub fn word(self) -> u32 {
        use BinOp::*;
        match self {
            Lt => 0,
            Le => 1,
            Gt => 2,
            Ge => 3,
            Eq => 4,
            Ne => 5,
            BAnd => 6,
            BOr => 7,
            And => 8,
            Or => 9,
            Mul => 18,
            Div => 19,
            Mod => 20,
            Add => 21,
            Sub => 22,
        }
    }

    fn from_update(w: u32) -> Option<BinOp> {
        use BinOp::*;
        Some(match w {
            11 => Mul,
            12 => Div,
            13 => Mod,
            14 => Add,
            15 => Sub,
            _ => return None,
        })
    }

    pub fn update_word(self) -> Option<u32> {
        use BinOp::*;
        Some(match self {
            Mul => 11,
            Div => 12,
            Mod => 13,
            Add => 14,
            Sub => 15,
            _ => return None,
        })
    }

    pub fn text(self) -> &'static str {
        use BinOp::*;
        match self {
            Lt => "<",
            Le => "<=",
            Gt => ">",
            Ge => ">=",
            Eq => "==",
            Ne => "~=",
            BAnd => "band",
            BOr => "bor",
            And => "and",
            Or => "or",
            Mul => "*",
            Div => "/",
            Mod => "%",
            Add => "+",
            Sub => "-",
        }
    }

    /// Lua precedence; `band`/`bor` are written as calls.
    pub fn prec(self) -> u8 {
        use BinOp::*;
        match self {
            Or => 1,
            And => 2,
            Lt | Le | Gt | Ge | Eq | Ne => 3,
            Add | Sub => 5,
            Mul | Div | Mod => 6,
            BAnd | BOr => ATOM,
        }
    }
}

const ATOM: u8 = 10;
const UNARY: u8 = 7;

#[derive(Clone, Debug, PartialEq)]
pub enum Expr {
    /// `f32` bits of a `0x04000000` literal.
    Num(u32),
    /// A fixed-point literal word (`0x08xxxxxx`).
    Fixed(u32),
    /// A variable word: byte `0x10`, flag `0x20`, float `0x40` or system `0x50` plus the index.
    Var(u32),
    /// A one-word operand (`0x7F7FFFFF` and friends).
    Sentinel(u32),
    Bin(BinOp, Box<Expr>, Box<Expr>),
}

/// Postfix words ending with 0x1D, as one expression tree.
pub fn rpn(words: &[u32]) -> Option<Expr> {
    let (&last, body) = words.split_last()?;
    if last != TERM {
        return None;
    }
    let mut stack: Vec<Expr> = Vec::new();
    let mut k = 0;
    while k < body.len() {
        let w = body[k];
        if w == 0x0400_0000 {
            let bits = *body.get(k + 1)?;
            if !f32::from_bits(bits).is_finite() {
                return None;
            }
            stack.push(Expr::Num(bits));
            k += 2;
            continue;
        }
        match w >> 24 {
            0x08 => stack.push(Expr::Fixed(w)),
            0x10 | 0x20 | 0x40 | 0x50 => stack.push(Expr::Var(w)),
            0 if w <= 22 => {
                let op = BinOp::from_word(w)?;
                let b = stack.pop()?;
                let a = stack.pop()?;
                stack.push(Expr::Bin(op, Box::new(a), Box::new(b)));
            }
            _ => return None,
        }
        k += 1;
    }
    if stack.len() == 1 { stack.pop() } else { None }
}

/// Expression operand in words[first..end]: one sentinel word, or postfix words ending with 0x1D.
pub fn expr_at(words: &[u32], first: usize, end: usize) -> Option<Expr> {
    if end == first + 1 && is_sentinel(words[first]) {
        return Some(Expr::Sentinel(words[first]));
    }
    rpn(&words[first..end])
}

pub fn emit_expr(e: &Expr, out: &mut Vec<u32>) {
    match e {
        Expr::Num(bits) => out.extend([0x0400_0000, *bits]),
        Expr::Fixed(w) | Expr::Var(w) | Expr::Sentinel(w) => out.push(*w),
        Expr::Bin(op, a, b) => {
            emit_expr(a, out);
            emit_expr(b, out);
            out.push(op.word());
        }
    }
}

/// An operand: a sentinel alone, else the postfix words and 0x1D.
pub fn operand_words(e: &Expr, out: &mut Vec<u32>) {
    emit_expr(e, out);
    if !matches!(e, Expr::Sentinel(_)) {
        out.push(TERM);
    }
}

pub const SENTINELS: [(u32, &str); 4] =
    [(0x7F7F_FFFF, "default"), (0x7FFF_FFFF, "default2"), (0x7FFF_FFFE, "default3"), (0x0080_0000, "min_float")];

// --- statements -----------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Arg {
    Expr(Expr),
    /// A text block, by the label at its start.
    Label(String),
    /// A name (a file or script name). The compiler stored one copy per use, in the order of use, in a
    /// pool after the code; the assembler does the same.
    Name(Vec<u8>),
    Word(u32),
    /// One entry of a counted list; the count word is the number of groups.
    Group(Vec<Expr>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Stmt {
    /// `::name::`; a directory entry unless the name starts with `_`.
    Label(String),
    /// `entry "name"`: a directory entry whose name is not a usable Lua label.
    Entry(Vec<u8>),
    Cmd { op: usize, parallel: bool, args: Vec<Arg> },
    /// Ops 5, 6, 7. `update` is the operator of `x = x + e` (stored as `x e 14`).
    Assign { op: usize, var: u32, update: Option<BinOp>, value: Expr },
    /// `if` (op 0) over the following statements; `els: Some(vec![])` keeps the compiler's empty else, a
    /// `goto` to the next instruction at the end of the then-part.
    If { cond: Expr, then: Vec<Stmt>, els: Option<Vec<Stmt>> },
    /// `if not (cond) then goto target end`: op 0 on its own.
    IfNot { cond: Expr, target: String },
    Goto(String),
    /// `gosub(label)`; with the prefix, the subroutine runs alongside (`parallel.gosub`).
    Gosub { parallel: bool, target: String },
    Switch { value: Expr, cases: Vec<(u32, String)> },
    Defer { parallel: bool, frames: Expr, inner: Box<Stmt> },
    /// A message block: `skip` header and text bytes up to the NUL.
    Text { header: Option<Expr>, text: Vec<u8> },
    /// Words kept as they are.
    Words { words: Vec<u32>, note: String },
    Pad(usize),
    /// `pool_name "x"`: a name added to the pool at this point without a use (the copy of a raw
    /// instruction's name, or a name nothing points to).
    PoolName(Vec<u8>),
}

pub struct Doc {
    pub version: [u16; 4],
    pub body: Vec<Stmt>,
    /// Bytes after the name pool.
    pub tail: Vec<u8>,
}

#[derive(Default, Debug, Clone)]
pub struct Report {
    pub instructions: usize,
    /// Instructions kept as raw words, by reason.
    pub raw: BTreeMap<String, usize>,
    pub ifs: usize,
    pub structured_ifs: usize,
}

// --- names ----------------------------------------------------------------------------------------

const KEYWORDS: [&str; 21] = [
    "and", "break", "do", "else", "elseif", "end", "false", "for", "function", "goto", "if", "in", "local", "nil",
    "not", "or", "repeat", "return", "then", "true", "until",
];
/// Words the text form uses for itself; command names never take them.
const RESERVED: [&str; 23] = [
    "while", "version", "entry", "words", "pool_name", "pad", "text", "parallel", "defer", "gosub",
    "switch", "fx", "band", "bor", "byte", "flag", "f", "sys", "default", "default2", "default3", "min_float", "tail",
];

pub fn is_ident(s: &str) -> bool {
    let mut c = s.chars();
    matches!(c.next(), Some(ch) if ch.is_ascii_alphabetic() || ch == '_')
        && c.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
        && !KEYWORDS.contains(&s)
        && s != "while"
}

/// The Lua name of each opcode: its command name, made unique.
pub fn op_names() -> &'static [String] {
    static NAMES: OnceLock<Vec<String>> = OnceLock::new();
    NAMES.get_or_init(|| {
        let mut used: HashSet<String> = RESERVED.iter().map(|s| s.to_string()).collect();
        let mut out = Vec::with_capacity(COUNT);
        for (op, o) in OPS.iter().enumerate() {
            let base = if op == 12 { "stop" } else { o.name };
            let mut name = if is_ident(base) { base.to_string() } else { format!("op{op}") };
            if used.contains(&name) {
                name = format!("{name}_{op}");
            }
            used.insert(name.clone());
            out.push(name);
        }
        out
    })
}

// --- assembling -----------------------------------------------------------------------------------

enum Target {
    Name(String),
    At(usize),
}

enum Fix {
    /// Byte offset from the word itself (`if`, `gosub`, `switch` cases).
    Rel(Target),
    /// As `Rel`, byte-swapped when the runtime would swap it (offsets beyond 64 KiB).
    Goto(Target),
    TextPtr(String),
    /// Offset of a name's copy in the pool.
    NamePtr(usize),
}

/// Where the name pool of a single instruction being checked lies: its byte address in the file, and
/// the offset of the instruction's first name copy in it.
#[derive(Clone, Copy)]
struct PoolAt {
    address: usize,
    offset: usize,
}

struct Asm<'a> {
    base: usize,
    words: Vec<u32>,
    fixes: Vec<(usize, Fix)>,
    labels: HashMap<String, usize>,
    entries: Vec<(Vec<u8>, usize)>,
    pool: Vec<u8>,
    known_labels: Option<&'a HashMap<String, usize>>,
    /// Set when one instruction is assembled at its original place; else the pool follows the code.
    pool_at: Option<PoolAt>,
    /// Word position of every statement of a list, a statement before those inside it.
    placed: Vec<usize>,
}

fn word_bytes(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}

fn bytes_words(bytes: &[u8]) -> Vec<u32> {
    let mut b = bytes.to_vec();
    b.resize(bytes.len().div_ceil(4) * 4, 0);
    b.chunks_exact(4).map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]])).collect()
}

impl<'a> Asm<'a> {
    fn new(base: usize, known_labels: Option<&'a HashMap<String, usize>>, pool_at: Option<PoolAt>) -> Self {
        Asm {
            base,
            words: Vec::new(),
            fixes: Vec::new(),
            labels: HashMap::new(),
            entries: Vec::new(),
            pool: Vec::new(),
            known_labels,
            pool_at,
            placed: Vec::new(),
        }
    }

    fn add_name(&mut self, name: &[u8]) -> usize {
        let at = self.pool.len();
        self.pool.extend(name);
        self.pool.push(0);
        at
    }

    fn pos(&self) -> usize {
        self.base + self.words.len()
    }

    fn fix(&mut self, f: Fix) {
        self.fixes.push((self.words.len(), f));
        self.words.push(0);
    }

    fn stmts(&mut self, list: &[Stmt]) -> Result<(), String> {
        list.iter().try_for_each(|s| {
            self.placed.push(self.pos());
            self.stmt(s)
        })
    }

    fn stmt(&mut self, s: &Stmt) -> Result<(), String> {
        match s {
            Stmt::Label(name) => {
                if self.labels.insert(name.clone(), self.pos()).is_some() {
                    return Err(format!("label {name} defined twice"));
                }
                if !name.starts_with('_') {
                    self.entries.push((name.as_bytes().to_vec(), self.pos()));
                }
            }
            Stmt::Entry(name) => self.entries.push((name.clone(), self.pos())),
            Stmt::Cmd { op, parallel, args } => self.cmd(*op, *parallel, args)?,
            Stmt::Assign { op, var, update, value } => {
                self.words.extend([*op as u32, *var]);
                emit_expr(value, &mut self.words);
                self.words.push(match update {
                    None => 10,
                    Some(u) => u.update_word().ok_or("bad assignment operator")?,
                });
                self.words.push(TERM);
            }
            Stmt::If { cond, then, els } => {
                self.words.push(0);
                operand_words(cond, &mut self.words);
                let jump = self.words.len();
                self.words.push(0);
                self.stmts(then)?;
                let mut goto = None;
                if els.is_some() {
                    self.words.push(10);
                    goto = Some(self.words.len());
                    self.words.push(0);
                }
                self.fixes.push((jump, Fix::Rel(Target::At(self.pos()))));
                if let Some(list) = els {
                    self.stmts(list)?;
                }
                if let Some(g) = goto {
                    self.fixes.push((g, Fix::Goto(Target::At(self.pos()))));
                }
            }
            Stmt::IfNot { cond, target } => {
                self.words.push(0);
                operand_words(cond, &mut self.words);
                self.fix(Fix::Rel(Target::Name(target.clone())));
            }
            Stmt::Goto(t) => {
                self.words.push(10);
                self.fix(Fix::Goto(Target::Name(t.clone())));
            }
            Stmt::Gosub { parallel, target: t } => {
                if *parallel {
                    self.words.push(PREFIX);
                }
                self.words.push(11);
                self.fix(Fix::Rel(Target::Name(t.clone())));
            }
            Stmt::Switch { value, cases } => {
                self.words.push(3);
                operand_words(value, &mut self.words);
                self.words.push(cases.len() as u32);
                for (v, t) in cases {
                    self.words.push(*v);
                    self.fix(Fix::Rel(Target::Name(t.clone())));
                }
            }
            Stmt::Defer { parallel, frames, inner } => {
                if *parallel {
                    self.words.push(PREFIX);
                }
                self.words.push(129);
                operand_words(frames, &mut self.words);
                let len = self.words.len();
                self.words.push(0);
                let start = self.pos();
                self.stmt(inner)?;
                self.words[len] = ((self.pos() - start) * 4) as u32;
            }
            Stmt::Text { header, text } => {
                self.words.push(9);
                if let Some(e) = header {
                    emit_expr(e, &mut self.words);
                }
                self.words.push(TERM);
                let mut bytes = text.clone();
                bytes.push(0);
                self.words.extend(bytes_words(&bytes));
            }
            Stmt::Words { words, .. } => self.words.extend(words),
            Stmt::Pad(n) => self.words.extend(std::iter::repeat_n(0, *n)),
            Stmt::PoolName(name) => {
                self.add_name(name);
            }
        }
        Ok(())
    }

    fn cmd(&mut self, op: usize, parallel: bool, args: &[Arg]) -> Result<(), String> {
        if op >= COUNT {
            return Err(format!("opcode {op} out of range"));
        }
        if parallel {
            self.words.push(PREFIX);
        }
        self.words.push(op as u32);
        let groups: Vec<&Vec<Expr>> = args.iter().filter_map(|a| if let Arg::Group(g) = a { Some(g) } else { None }).collect();
        let mut args = args.iter();
        let name = &op_names()[op];
        let mut next = |what: &str| args.next().ok_or_else(|| format!("{name}: missing {what}"));
        match OPS[op].grammar {
            "" | "END" | "HALT" => {}
            "SKIP" => {
                if let Some(Arg::Expr(e)) = args.next() {
                    emit_expr(e, &mut self.words);
                }
                self.words.push(TERM);
                return Ok(());
            }
            "IF" | "SWITCH" | "GOTO" | "GOSUB" | "STUB" => return Err(format!("{name} is not a command")),
            _ => {
                for t in grammar(op) {
                    if let Some(rest) = t.strip_prefix('*') {
                        let n: usize = rest.trim_end_matches("stop").parse().map_err(|_| "bad grammar")?;
                        for g in &groups {
                            if g.len() != n {
                                return Err(format!("{name}: a list entry needs {n} values"));
                            }
                            for e in g.iter() {
                                operand_words(e, &mut self.words);
                            }
                        }
                        continue;
                    }
                    match t {
                        "E" => match next("an expression")? {
                            Arg::Expr(e) => operand_words(e, &mut self.words),
                            _ => return Err(format!("{name}: expected an expression")),
                        },
                        "E0" => match next("an expression")? {
                            Arg::Expr(e) => {
                                emit_expr(e, &mut self.words);
                                self.words.push(TERM);
                            }
                            _ => return Err(format!("{name}: expected an expression")),
                        },
                        "R" => match next("a text or name")? {
                            Arg::Label(l) => self.fix(Fix::TextPtr(l.clone())),
                            Arg::Name(b) => {
                                let at = self.add_name(b);
                                self.fix(Fix::NamePtr(at));
                            }
                            _ => return Err(format!("{name}: expected a text label or a name")),
                        },
                        "W" => match next("a word")? {
                            Arg::Word(w) => self.words.push(*w),
                            _ => return Err(format!("{name}: expected a number")),
                        },
                        "C" => self.words.push(groups.len() as u32),
                        "L" => return Err(format!("{name}: a deferred block is written with defer")),
                        other => return Err(format!("bad grammar token {other}")),
                    }
                }
                if args.any(|a| !matches!(a, Arg::Group(_))) {
                    return Err(format!("{name}: too many arguments"));
                }
            }
        }
        Ok(())
    }

    fn label(&self, name: &str) -> Result<usize, String> {
        self.labels
            .get(name)
            .or_else(|| self.known_labels.and_then(|m| m.get(name)))
            .copied()
            .ok_or_else(|| format!("no label {name}"))
    }

    /// Resolve every offset; returns the words, the directory and the name pool.
    fn finish(mut self) -> Result<(Vec<u32>, Vec<(Vec<u8>, usize)>, Vec<u8>), String> {
        let fixes = std::mem::take(&mut self.fixes);
        let pool = self.pool_at.unwrap_or(PoolAt { address: (self.base + self.words.len()) * 4, offset: 0 });
        for (i, f) in fixes {
            let here = ((self.base + i) * 4) as u64;
            let target = |t: &Target| -> Result<u64, String> {
                Ok(match t {
                    Target::Name(n) => self.label(n)? as u64 * 4,
                    Target::At(p) => *p as u64 * 4,
                })
            };
            let off = |to: u64| (to.wrapping_sub(here) & 0xFFFF_FFFF) as u32;
            self.words[i] = match &f {
                Fix::Rel(t) => off(target(t)?),
                Fix::Goto(t) => {
                    let o = off(target(t)?);
                    if o > 0x10000 && o < 0xFFFF_0000 { swap(o) } else { o }
                }
                Fix::TextPtr(n) => off(self.label(n)? as u64 * 4),
                Fix::NamePtr(at) => off((pool.address + pool.offset + at) as u64),
            };
        }
        Ok((self.words, self.entries, self.pool))
    }
}

/// The SCT file of a document: header, directory, code, name pool, tail.
pub fn assemble(doc: &Doc) -> Result<Vec<u8>, String> {
    assemble_lines(doc).map(|(bytes, _)| bytes)
}

/// Which source line every instruction comes from: word position in the code (after the header and the
/// directory, as the game holds it) to line, for the lines `lua_compile::compile_lines` gives.
pub fn line_map(placed: &[usize], lines: &[usize]) -> std::collections::BTreeMap<usize, usize> {
    // a later statement at the same position (the command after a label) names the line
    placed.iter().zip(lines).map(|(&p, &l)| (p, l)).collect()
}

/// As `assemble`, with the word position of every statement, in the order `compile_lines` gives lines.
pub fn assemble_lines(doc: &Doc) -> Result<(Vec<u8>, Vec<usize>), String> {
    let mut asm = Asm::new(0, None, None);
    asm.stmts(&doc.body)?;
    let placed = std::mem::take(&mut asm.placed);
    let (words, entries, pool) = asm.finish()?;
    let mut out = Vec::with_capacity(12 + entries.len() * 20 + words.len() * 4 + doc.tail.len());
    for v in doc.version {
        out.extend(v.to_be_bytes());
    }
    out.extend((entries.len() as u32).to_be_bytes());
    for (name, pos) in &entries {
        if name.len() > 16 {
            return Err(format!("label name {} is longer than 16 bytes", String::from_utf8_lossy(name)));
        }
        out.extend(((pos * 4) as u32).to_be_bytes());
        let mut slot = name.clone();
        slot.resize(16, 0);
        out.extend(slot);
    }
    out.extend(word_bytes(&words));
    out.extend(pool);
    out.extend(&doc.tail);
    Ok((out, placed))
}

// --- decompiling ----------------------------------------------------------------------------------

/// One top-level piece in address order.
struct Item {
    pos: usize,
    end: usize,
    stmt: Stmt,
    /// A decoded instruction (only those can sit inside a structured `if`).
    code: bool,
    /// Pool names placed before it (`pool_name`).
    pre: Vec<Stmt>,
}

struct Decomp<'s> {
    script: &'s Script,
    an: &'s Analysis,
    /// Lua label of every position that a directory entry or a branch names.
    names: HashMap<usize, String>,
    label_pos: HashMap<String, usize>,
    /// Directory entries whose names are not usable labels, by position.
    entries: HashMap<usize, Vec<Vec<u8>>>,
    is_entry: HashSet<usize>,
    /// Branch target -> instruction starts that jump or point there.
    sources: HashMap<usize, Vec<usize>>,
    /// Code, name pool and tail bytes.
    full: &'s [u8],
    /// Byte address of the name pool (the first name).
    pool: usize,
    report: Report,
}

pub(crate) fn text_to_lua(bytes: &[u8]) -> Option<String> {
    if bytes.contains(&b' ') {
        return None;
    }
    let spaced: Vec<u8> = bytes.iter().map(|&c| if c == 0x7F { b' ' } else { c }).collect();
    let s = encoding_rs::SHIFT_JIS.decode_without_bom_handling_and_without_replacement(&spaced)?;
    if s.contains(['\n', '\r']) {
        return None;
    }
    let s = s.replace("\\n", "\n");
    (lua_to_text(&s)? == bytes).then_some(s)
}

/// Text bytes of a message string as the Lua text shows it (`\n` codes as line breaks, 0x7F as space).
pub fn lua_to_text(s: &str) -> Option<Vec<u8>> {
    let s = s.replace('\n', "\\n");
    let (b, _, unmappable) = encoding_rs::SHIFT_JIS.encode(&s);
    if unmappable {
        return None;
    }
    Some(b.iter().map(|&c| if c == b' ' { 0x7F } else { c }).collect())
}

impl<'s> Decomp<'s> {
    fn words(&self) -> &'s [u32] {
        &self.script.words
    }

    fn name(&self, pos: usize) -> Result<String, &'static str> {
        self.names.get(&pos).cloned().ok_or("target without a label")
    }

    fn pointer(&self, k: usize) -> Result<Arg, &'static str> {
        let words = self.words();
        let addr = relative(k, words[k]) as usize;
        if addr.is_multiple_of(4) && self.an.instrs.get(&(addr / 4)).is_some_and(|i| i.text.is_some()) {
            return Ok(Arg::Label(self.name(addr / 4)?));
        }
        if addr >= self.pool && addr < self.full.len() {
            let len = self.full[addr..].iter().position(|&c| c == 0).ok_or("name")?;
            return Ok(Arg::Name(self.full[addr..addr + len].to_vec()));
        }
        Err("pointer")
    }

    /// Addresses of the names an instruction (or its deferred instruction) points to, in order.
    fn name_uses(&self, ins: &Instr) -> Vec<usize> {
        let text = |a: usize| a.is_multiple_of(4) && self.an.instrs.get(&(a / 4)).is_some_and(|i| i.text.is_some());
        let mut out: Vec<usize> = ins.pointers.iter().map(|&a| a as usize).filter(|&a| !text(a)).collect();
        if let Some((first, _)) = ins.block
            && let Some(inner) = self.an.instrs.get(&first)
        {
            out.extend(self.name_uses(inner));
        }
        out
    }

    fn name_at(&self, addr: usize) -> Vec<u8> {
        let len = self.full[addr..].iter().position(|&c| c == 0).unwrap_or(self.full.len() - addr);
        self.full[addr..addr + len].to_vec()
    }

    fn instr(&self, ins: &Instr) -> Result<Stmt, &'static str> {
        let words = self.words();
        if ins.swapped {
            return Err("little-endian opcode");
        }
        let op = ins.op;
        let control = |s: Stmt| if ins.parallel { Err("parallel control word") } else { Ok(s) };
        let first_expr = || ins.operands.first().and_then(|o| expr_at(words, o.first, o.end)).ok_or("expression");
        match OPS[op].grammar {
            "IF" => control(Stmt::IfNot { cond: first_expr()?, target: self.name(ins.targets[0])? }),
            "GOTO" => control(Stmt::Goto(self.name(ins.targets[0])?)),
            "GOSUB" => Ok(Stmt::Gosub { parallel: ins.parallel, target: self.name(ins.targets[0])? }),
            "SWITCH" => {
                let cases = ins
                    .operands
                    .iter()
                    .filter(|o| o.kind == Kind::Case)
                    .zip(&ins.targets)
                    .map(|(o, &t)| Ok((words[o.first], self.name(t)?)))
                    .collect::<Result<Vec<_>, &'static str>>()?;
                control(Stmt::Switch { value: first_expr()?, cases })
            }
            "SKIP" => {
                let first = ins.start + 1 + ins.parallel as usize;
                match ins.text {
                    Some((a, b)) => {
                        let header = if a == first + 1 { None } else { Some(rpn(&words[first..a]).ok_or("text header")?) };
                        let raw = word_bytes(&words[a..b]);
                        let nul = raw.iter().position(|&c| c == 0).ok_or("text")?;
                        if raw[nul..].iter().any(|&c| c != 0) || text_to_lua(&raw[..nul]).is_none() {
                            return Err("text");
                        }
                        control(Stmt::Text { header, text: raw[..nul].to_vec() })
                    }
                    None => {
                        let args = if ins.end == first + 1 {
                            vec![]
                        } else {
                            vec![Arg::Expr(rpn(&words[first..ins.end]).ok_or("skip header")?)]
                        };
                        Ok(Stmt::Cmd { op, parallel: ins.parallel, args })
                    }
                }
            }
            "" | "END" | "HALT" => Ok(Stmt::Cmd { op, parallel: ins.parallel, args: vec![] }),
            _ if (5..=7).contains(&op) => {
                let o = ins.operands.first().ok_or("assignment")?;
                let w = &words[o.first..o.end];
                let n = w.len();
                let base = [0x10u32, 0x50, 0x40][op - 5];
                if ins.parallel || n < 4 || w[0] >> 24 != base {
                    return Err("assignment");
                }
                let mut rhs = w[1..n - 2].to_vec();
                rhs.push(TERM);
                let value = rpn(&rhs).ok_or("assignment")?;
                let update = match w[n - 2] {
                    10 => None,
                    u => Some(BinOp::from_update(u).ok_or("assignment")?),
                };
                Ok(Stmt::Assign { op, var: w[0], update, value })
            }
            _ if op == 129 => {
                let (first, end) = ins.block.ok_or("defer")?;
                let inner = self.an.instrs.get(&first).ok_or("defer")?;
                if inner.end != end {
                    return Err("defer with a little-endian copy");
                }
                let inner = self.instr(inner)?;
                if !matches!(inner, Stmt::Cmd { .. } | Stmt::Assign { .. }) {
                    return Err("defer");
                }
                Ok(Stmt::Defer { parallel: ins.parallel, frames: first_expr()?, inner: Box::new(inner) })
            }
            _ => {
                let mut args = Vec::new();
                let mut count = None;
                let mut oi = 0;
                let ops = &ins.operands;
                for t in grammar(op) {
                    if let Some(rest) = t.strip_prefix('*') {
                        let n: usize = rest.trim_end_matches("stop").parse().map_err(|_| "grammar")?;
                        let list = &ops[oi..];
                        if list.len() % n != 0 || list.iter().any(|o| o.kind != Kind::Expr) {
                            return Err("list");
                        }
                        if count != Some((list.len() / n) as u32) {
                            return Err("list count");
                        }
                        for g in list.chunks(n) {
                            let g = g.iter().map(|o| expr_at(words, o.first, o.end)).collect::<Option<Vec<_>>>();
                            args.push(Arg::Group(g.ok_or("expression")?));
                        }
                        oi = ops.len();
                        continue;
                    }
                    let o = ops.get(oi).ok_or("operands")?;
                    oi += 1;
                    match t {
                        "E" => args.push(Arg::Expr(expr_at(words, o.first, o.end).ok_or("expression")?)),
                        "E0" => args.push(Arg::Expr(rpn(&words[o.first + 1..o.end]).ok_or("expression")?)),
                        "R" => args.push(self.pointer(o.first)?),
                        "W" => args.push(Arg::Word(words[o.first])),
                        "C" => count = Some(words[o.first]),
                        _ => return Err("grammar"),
                    }
                }
                if oi != ops.len() {
                    return Err("operands");
                }
                Ok(Stmt::Cmd { op, parallel: ins.parallel, args })
            }
        }
    }

    /// The statement of an instruction if it encodes back to the same words, else its raw words after
    /// `pool_name` copies of the names it points to.
    fn checked(&mut self, ins: &Instr, pre: &mut Vec<Stmt>) -> Stmt {
        let words = self.words();
        let original = &words[ins.start..ins.end];
        let uses = self.name_uses(ins);
        let pool_at = PoolAt { address: self.pool, offset: uses.first().map_or(0, |a| a - self.pool) };
        let reason = match self.instr(ins) {
            Ok(stmt) => {
                let mut asm = Asm::new(ins.start, Some(&self.label_pos), Some(pool_at));
                let encoded = asm.stmt(&stmt).map_err(|e| e.to_string()).and_then(|_| asm.finish().map(|(w, _, _)| w));
                let same = encoded.as_ref().is_ok_and(|w| w == original);
                // SOA_LUA_DEBUG=<command name> prints that command's mismatches, original and encoded words
                if !same && std::env::var("SOA_LUA_DEBUG").is_ok_and(|v| v == op_names()[ins.op]) {
                    eprintln!("{} at {}: original {}\n  encoded {:?}", op_names()[ins.op], ins.start, hex_words(original),
                        encoded.map(|w| hex_words(&w)));
                }
                if same {
                    self.report.instructions += 1;
                    return stmt;
                }
                "encodes differently"
            }
            Err(reason) => reason,
        };
        self.report.instructions += 1;
        let key = if matches!(reason, "encodes differently" | "parallel control word" | "assignment" | "expression") { format!("{reason}: {}", op_names()[ins.op]) } else { reason.to_string() };
        *self.report.raw.entry(key).or_default() += 1;
        pre.extend(uses.iter().map(|&a| Stmt::PoolName(self.name_at(a))));
        Stmt::Words { words: original.to_vec(), note: format!("{}: {reason}", op_names()[ins.op]) }
    }

    /// Positions in items[a..b) are free of directory entries and of jumps from outside [lo, hi)
    /// other than from `allowed`, and are all instructions.
    fn clean(&self, items: &[Item], a: usize, b: usize, lo: usize, hi: usize, allowed: usize) -> bool {
        items[a..b].iter().all(|it| {
            it.code
                && !self.is_entry.contains(&it.pos)
                && self
                    .sources
                    .get(&it.pos)
                    .is_none_or(|s| s.iter().all(|&s| (lo..hi).contains(&s) || s == allowed))
        })
    }

    fn structure(&mut self, items: &[Item], lo: usize, hi: usize, limit: usize, out: &mut Vec<Stmt>) {
        let mut i = lo;
        while i < hi {
            let pos = items[i].pos;
            if let Some(n) = self.names.get(&pos) {
                out.push(Stmt::Label(n.clone()));
            }
            for e in self.entries.get(&pos).into_iter().flatten() {
                out.push(Stmt::Entry(e.clone()));
            }
            out.extend(items[i].pre.iter().cloned());
            if let Stmt::IfNot { .. } = items[i].stmt {
                self.report.ifs += 1;
                if let Some((stmt, next)) = self.try_if(items, i, hi, limit) {
                    self.report.structured_ifs += 1;
                    out.push(stmt);
                    i = next;
                    continue;
                }
            }
            out.push(items[i].stmt.clone());
            i += 1;
        }
    }

    fn try_if(&mut self, items: &[Item], i: usize, hi: usize, limit: usize) -> Option<(Stmt, usize)> {
        let it = &items[i];
        let Stmt::IfNot { cond, target } = &it.stmt else { return None };
        let t = self.label_pos[target];
        if t < it.end || t > limit {
            return None;
        }
        let at = |end: usize, p: usize| if end < hi { items[end].pos == p } else { p == limit };
        let body_end = i + 1 + items[i + 1..hi].iter().take_while(|x| x.pos < t).count();
        if !at(body_end, t) || !self.clean(items, i + 1, body_end, it.end, t, usize::MAX) {
            return None;
        }
        let (mut then_end, mut els, mut next) = (body_end, None, body_end);
        if body_end > i + 1
            && let Stmt::Goto(u) = &items[body_end - 1].stmt
            && !self.sources.contains_key(&items[body_end - 1].pos)
            && !self.is_entry.contains(&items[body_end - 1].pos)
        {
            let u = self.label_pos[u];
            if u == t {
                then_end = body_end - 1;
                els = Some((body_end, body_end, t));
            } else if u > t && u <= limit {
                let else_end = body_end + items[body_end..hi].iter().take_while(|x| x.pos < u).count();
                if at(else_end, u) && self.clean(items, body_end, else_end, t, u, it.pos) {
                    then_end = body_end - 1;
                    els = Some((body_end, else_end, u));
                    next = else_end;
                }
            }
        }
        let cond = cond.clone();
        let mut then = Vec::new();
        let then_limit = if then_end < body_end { items[then_end].pos } else { t };
        self.structure(items, i + 1, then_end, then_limit, &mut then);
        let els = els.map(|(a, b, u)| {
            let mut list = Vec::new();
            self.structure(items, a, b, u, &mut list);
            list
        });
        Some((Stmt::If { cond, then, els }, next))
    }
}

/// NUL-terminated strings that fill `bytes` exactly.
fn split_names(bytes: &[u8]) -> Option<Vec<Vec<u8>>> {
    if bytes.last().is_some_and(|&c| c != 0) {
        return None;
    }
    Some(bytes.split(|&c| c == 0).take(bytes.iter().filter(|&&c| c == 0).count()).map(|n| n.to_vec()).collect())
}

fn referenced(list: &[Stmt], out: &mut HashSet<String>) {
    for s in list {
        match s {
            Stmt::IfNot { target, .. } => {
                out.insert(target.clone());
            }
            Stmt::Goto(t) | Stmt::Gosub { target: t, .. } => {
                out.insert(t.clone());
            }
            Stmt::Switch { cases, .. } => out.extend(cases.iter().map(|c| c.1.clone())),
            Stmt::Cmd { args, .. } => out.extend(args.iter().filter_map(|a| if let Arg::Label(l) = a { Some(l.clone()) } else { None })),
            Stmt::If { then, els, .. } => {
                referenced(then, out);
                if let Some(e) = els {
                    referenced(e, out);
                }
            }
            _ => {}
        }
    }
}

fn drop_unused_labels(list: &mut Vec<Stmt>, used: &HashSet<String>) {
    list.retain(|s| !matches!(s, Stmt::Label(n) if n.starts_with('_') && !used.contains(n)));
    for s in list.iter_mut() {
        if let Stmt::If { then, els, .. } = s {
            drop_unused_labels(then, used);
            if let Some(e) = els {
                drop_unused_labels(e, used);
            }
        }
    }
}

/// Decompile one decompressed SCT file. The document assembles to exactly `data`.
pub fn decompile(data: &[u8]) -> Result<(Doc, Report), String> {
    let script = parse(data)?;
    let an = walk(&script);
    if let Some((k, msg)) = an.problems.first() {
        return Err(format!("word {k}: {msg}"));
    }
    let words = &script.words;
    let n = words.len();
    let base = 12 + 20 * script.labels.len();
    let full = &data[base..];

    // labels: directory names where they are usable, `_<word>` elsewhere
    let mut names: HashMap<usize, String> = HashMap::new();
    let mut entries: HashMap<usize, Vec<Vec<u8>>> = HashMap::new();
    let mut used: HashSet<String> = HashSet::new();
    let mut is_entry = HashSet::new();
    for (i, l) in script.labels.iter().enumerate() {
        let slot = &data[12 + 20 * i + 4..12 + 20 * i + 20];
        let len = slot.iter().position(|&c| c == 0).unwrap_or(16);
        if slot[len..].iter().any(|&c| c != 0) {
            return Err(format!("label {i} has bytes after its name"));
        }
        if !l.offset.is_multiple_of(4) {
            return Err(format!("label {i} is not word-aligned"));
        }
        let pos = (l.offset / 4) as usize;
        let raw = slot[..len].to_vec();
        is_entry.insert(pos);
        let text = String::from_utf8(raw.clone()).unwrap_or_default();
        if !names.contains_key(&pos) && is_ident(&text) && !text.starts_with('_') && !used.contains(&text) {
            used.insert(text.clone());
            names.insert(pos, text);
        } else {
            names.entry(pos).or_insert_with(|| format!("_{pos}"));
            entries.entry(pos).or_default().push(raw);
        }
    }
    let mut sources: HashMap<usize, Vec<usize>> = HashMap::new();
    for ins in an.instrs.values() {
        for &t in &ins.targets {
            sources.entry(t).or_default().push(ins.start);
        }
        for &addr in &ins.pointers {
            let a = addr as usize;
            if a.is_multiple_of(4) && an.instrs.get(&(a / 4)).is_some_and(|i| i.text.is_some()) {
                sources.entry(a / 4).or_default().push(ins.start);
            }
        }
    }
    for &t in sources.keys() {
        names.entry(t).or_insert_with(|| format!("_{t}"));
    }
    let label_pos: HashMap<String, usize> = names.iter().map(|(&p, n)| (n.clone(), p)).collect();

    // the name pool: one copy per name operand, in the order of the instructions, after the code
    let top: Vec<usize> = an.instrs.keys().copied().filter(|s| !an.nested.contains(s)).collect();
    let mut d = Decomp { script: &script, an: &an, names, label_pos, entries, is_entry, sources, full, pool: usize::MAX, report: Report::default() };
    let uses: Vec<(usize, usize)> = top.iter().flat_map(|&s| d.name_uses(&an.instrs[&s]).into_iter().map(move |a| (s, a))).collect();
    let pool = uses.iter().map(|u| u.1).min().unwrap_or(n * 4);
    if !pool.is_multiple_of(4) || pool > n * 4 {
        return Err(format!("the name pool starts at byte {pool}, not after the code"));
    }
    d.pool = pool;
    let mut pre: HashMap<usize, Vec<Stmt>> = HashMap::new();
    let mut cursor = pool;
    for &(s, a) in &uses {
        if a < cursor {
            return Err(format!("names out of order at byte {a}"));
        }
        let unused = split_names(&full[cursor..a]).ok_or_else(|| format!("bytes between names at {cursor}"))?;
        pre.entry(s).or_default().extend(unused.into_iter().map(Stmt::PoolName));
        cursor = a + full[a..].iter().position(|&c| c == 0).ok_or("unterminated name")? + 1;
    }
    let (end_names, tail) = if uses.is_empty() {
        (Vec::new(), full[cursor..].to_vec())
    } else {
        let rest = &full[cursor..];
        let cut = rest.iter().rposition(|&c| c == 0).map_or(0, |p| p + 1);
        (split_names(&rest[..cut]).unwrap_or_default(), rest[cut..].to_vec())
    };

    // top-level items in address order, up to the pool
    let code_end = pool / 4;
    let mut items: Vec<Item> = Vec::new();
    for s in top {
        let ins = &an.instrs[&s];
        if ins.end > code_end {
            return Err(format!("instruction at word {s} runs into the name pool"));
        }
        let mut before = pre.remove(&s).unwrap_or_default();
        let stmt = d.checked(ins, &mut before);
        items.push(Item { pos: s, end: ins.end, code: !matches!(stmt, Stmt::Words { .. }), stmt, pre: before });
    }
    for &(s, e, g) in &an.gaps {
        let e = e.min(code_end);
        if s >= e {
            continue;
        }
        let stmt = if g == Gap::ZeroPadding {
            Stmt::Pad(e - s)
        } else {
            Stmt::Words { words: words[s..e].to_vec(), note: g.describe().to_string() }
        };
        items.push(Item { pos: s, end: e, stmt, code: false, pre: Vec::new() });
    }
    if an.kinds[..code_end].contains(&NAME) {
        return Err("a name lies inside the code".into());
    }
    items.sort_by_key(|it| it.pos);
    for w in items.windows(2) {
        if w[0].end != w[1].pos {
            return Err(format!("pieces do not tile the code at word {}", w[0].end));
        }
    }
    if items.last().map_or(0, |it| it.end) != code_end {
        return Err("pieces do not reach the name pool".into());
    }

    let mut body = Vec::new();
    d.structure(&items, 0, items.len(), code_end, &mut body);
    body.extend(end_names.into_iter().map(Stmt::PoolName));
    let mut used = HashSet::new();
    referenced(&body, &mut used);
    drop_unused_labels(&mut body, &used);
    let report = d.report;
    let doc = Doc { version: script.version, body, tail };
    let again = assemble(&doc)?;
    if again != data {
        let at = again.iter().zip(data).position(|(a, b)| a != b).unwrap_or(again.len().min(data.len()));
        return Err(format!("the document does not assemble to the original (first difference at byte {at})"));
    }
    Ok((doc, report))
}

// --- rendering ------------------------------------------------------------------------------------

fn number(bits: u32, hex: bool) -> String {
    let v = f32::from_bits(bits);
    if v.fract() == 0.0 && v.abs() < 16_777_216.0 && !(v == 0.0 && v.is_sign_negative()) {
        let i = v as i64;
        if hex && i > 9 { format!("0x{i:x}") } else { format!("{i}") }
    } else {
        format!("{v}")
    }
}

fn variable(w: u32) -> String {
    let i = w & 0xFF_FFFF;
    match w >> 24 {
        0x10 => format!("byte[0x{i:x}]"),
        0x20 => match names::flag(i) {
            Some(n) => format!("flag[{n}]"),
            None => format!("flag[0x{i:x}]"),
        },
        0x40 => format!("f[{i}]"),
        _ => match names::sys(i) {
            Some(n) => format!("sys[{n}]"),
            None => format!("sys[{i}]"),
        },
    }
}

/// A whole number that fits a word exactly, from the `f32` bits of a literal.
fn whole(bits: u32) -> Option<u32> {
    let v = f32::from_bits(bits);
    (v.fract() == 0.0 && (0.0..16_777_216.0).contains(&v) && bits >> 31 == 0).then_some(v as u32)
}

/// The name of literal `e` as a value of the system variable `var`, when both are that.
fn value_name(var: &Expr, e: &Expr) -> Option<&'static str> {
    match (var, e) {
        (Expr::Var(w), Expr::Num(bits)) if w >> 24 == 0x50 => names::value(w & 0xFF_FFFF, whole(*bits)?),
        _ => None,
    }
}

/// The name of literal `e` as a flag index (the operand of flag_set and the like).
fn flag_name(e: &Expr) -> Option<&'static str> {
    match e {
        Expr::Num(bits) => names::flag(whole(*bits)?),
        _ => None,
    }
}

fn expr_into(e: &Expr, parent: u8, right: bool, hex: bool, out: &mut String) {
    let (text, prec) = match e {
        Expr::Num(bits) => {
            let t = number(*bits, hex);
            let p = if t.starts_with('-') { UNARY } else { ATOM };
            (t, p)
        }
        Expr::Fixed(w) => {
            let whole = ((w >> 8) as u16) as i16;
            let frac = w & 0xFF;
            (if frac == 0 { format!("fx({whole})") } else { format!("fx({whole}, {frac})") }, ATOM)
        }
        Expr::Var(w) => (variable(*w), ATOM),
        Expr::Sentinel(w) => (SENTINELS.iter().find(|s| s.0 == *w).map_or("default", |s| s.1).to_string(), ATOM),
        Expr::Bin(op, a, b) => {
            let mut s = String::new();
            if op.prec() == ATOM {
                s.push_str(op.text());
                s.push('(');
                expr_into(a, 0, false, false, &mut s);
                s.push_str(", ");
                expr_into(b, 0, false, false, &mut s);
                s.push(')');
            } else {
                let compare = op.prec() == 3;
                match value_name(b, a).filter(|_| compare) {
                    Some(n) => s.push_str(n),
                    None => expr_into(a, op.prec(), false, false, &mut s),
                }
                s.push(' ');
                s.push_str(op.text());
                s.push(' ');
                match value_name(a, b).filter(|_| compare) {
                    Some(n) => s.push_str(n),
                    None => expr_into(b, op.prec(), true, false, &mut s),
                }
            }
            (s, op.prec())
        }
    };
    if prec < parent || (prec == parent && right) {
        out.push('(');
        out.push_str(&text);
        out.push(')');
    } else {
        out.push_str(&text);
    }
}

pub fn expr(e: &Expr) -> String {
    let mut s = String::new();
    expr_into(e, 0, false, false, &mut s);
    s
}

/// A Lua string literal; bytes outside printable ASCII as `\ddd`.
pub fn lua_string(bytes: &[u8]) -> String {
    let mut s = String::from("\"");
    for &c in bytes {
        match c {
            b'"' => s.push_str("\\\""),
            b'\\' => s.push_str("\\\\"),
            0x20..=0x7E => s.push(c as char),
            _ => s.push_str(&format!("\\{c:03}")),
        }
    }
    s.push('"');
    s
}

pub(crate) fn long_string(text: &str) -> String {
    let mut level = 0;
    loop {
        let close = format!("]{}]", "=".repeat(level));
        let full = format!("{text}{close}");
        if full.find(&close) == Some(text.len()) {
            let open = format!("[{}[", "=".repeat(level));
            // Lua drops a line break right after the opening bracket
            let lead = if text.starts_with('\n') { "\n" } else { "" };
            return format!("{open}{lead}{text}{close}");
        }
        level += 1;
    }
}

fn hex_words(words: &[u32]) -> String {
    words.iter().map(|w| format!("{w:08x}")).collect::<Vec<_>>().join(" ")
}

struct Writer {
    out: String,
}

impl Writer {
    fn line(&mut self, indent: usize, text: &str) {
        for _ in 0..indent {
            self.out.push_str("  ");
        }
        self.out.push_str(text);
        self.out.push('\n');
    }

    fn args(&self, op: usize, args: &[Arg], indent: usize) -> String {
        let hex = (17..=19).contains(&op);
        let groups = args.iter().filter(|a| matches!(a, Arg::Group(_))).count();
        let mut parts = Vec::new();
        for a in args {
            parts.push(match a {
                Arg::Expr(e) => match flag_name(e).filter(|_| hex) {
                    Some(n) => n.to_string(),
                    None => {
                        let mut s = String::new();
                        expr_into(e, 0, false, hex, &mut s);
                        s
                    }
                },
                Arg::Label(l) => l.clone(),
                Arg::Name(b) => lua_string(b),
                Arg::Word(w) => if *w < 0x10000 { format!("{w}") } else { format!("0x{w:x}") },
                Arg::Group(g) => format!("{{{}}}", g.iter().map(expr).collect::<Vec<_>>().join(", ")),
            });
        }
        if groups > 2 {
            let pad = "  ".repeat(indent + 1);
            format!("\n{pad}{}", parts.join(&format!(",\n{pad}")))
        } else {
            parts.join(", ")
        }
    }

    fn stmt_text(&self, s: &Stmt, indent: usize) -> String {
        match s {
            Stmt::Cmd { op, parallel, args } => {
                let prefix = if *parallel { "parallel." } else { "" };
                format!("{prefix}{}({})", op_names()[*op], self.args(*op, args, indent))
            }
            Stmt::Assign { var, update, value, .. } => {
                let v = variable(*var);
                match update {
                    // `x = x + e` is the update form; a plain assignment of that shape is parenthesized
                    None => match value {
                        Expr::Bin(op, a, _) if op.update_word().is_some() && **a == Expr::Var(*var) => {
                            format!("{v} = ({})", expr(value))
                        }
                        _ => match value_name(&Expr::Var(*var), value) {
                            Some(n) => format!("{v} = {n}"),
                            None => format!("{v} = {}", expr(value)),
                        },
                    },
                    Some(op) => {
                        let mut r = String::new();
                        expr_into(value, op.prec(), true, false, &mut r);
                        format!("{v} = {v} {} {r}", op.text())
                    }
                }
            }
            Stmt::Defer { parallel, frames, inner } => {
                let prefix = if *parallel { "parallel." } else { "" };
                format!("{prefix}defer({}, function() {} end)", expr(frames), self.stmt_text(inner, indent))
            }
            _ => String::new(),
        }
    }

    fn stmts(&mut self, list: &[Stmt], indent: usize) {
        for s in list {
            match s {
                Stmt::Label(n) => self.line(indent, &format!("::{n}::")),
                Stmt::Entry(n) => self.line(indent, &format!("entry {}", lua_string(n))),
                Stmt::Cmd { .. } | Stmt::Assign { .. } | Stmt::Defer { .. } => {
                    let t = self.stmt_text(s, indent);
                    self.line(indent, &t);
                }
                Stmt::If { cond, then, els } => {
                    self.line(indent, &format!("if {} then", expr(cond)));
                    self.stmts(then, indent + 1);
                    if let Some(e) = els {
                        self.line(indent, "else");
                        self.stmts(e, indent + 1);
                    }
                    self.line(indent, "end");
                }
                Stmt::IfNot { cond, target } => self.line(indent, &format!("if not ({}) then goto {target} end", expr(cond))),
                Stmt::Goto(t) => self.line(indent, &format!("goto {t}")),
                Stmt::Gosub { parallel, target } => {
                    let prefix = if *parallel { "parallel." } else { "" };
                    self.line(indent, &format!("{prefix}gosub({target})"));
                }
                Stmt::Switch { value, cases } => {
                    let cases: Vec<String> = cases
                        .iter()
                        .map(|(v, t)| match (*v, value) {
                            (u32::MAX, _) => format!("default = {t}"),
                            (v, Expr::Var(w)) if w >> 24 == 0x50 && names::value(w & 0xFF_FFFF, v).is_some() => {
                                format!("[{}] = {t}", names::value(w & 0xFF_FFFF, v).unwrap_or_default())
                            }
                            (v, _) => format!("[{v}] = {t}"),
                        })
                        .collect();
                    self.line(indent, &format!("switch({}, {{{}}})", expr(value), cases.join(", ")));
                }
                Stmt::Text { header, text } => {
                    let body = long_string(&text_to_lua(text).unwrap_or_default());
                    match header {
                        Some(h) => self.line(indent, &format!("text({}, {body})", expr(h))),
                        None => self.line(indent, &format!("text({body})")),
                    }
                }
                Stmt::Words { words, note } => {
                    for (i, chunk) in words.chunks(8).enumerate() {
                        let comment = if i == 0 && !note.is_empty() { format!("  -- {note}") } else { String::new() };
                        self.line(indent, &format!("words \"{}\"{comment}", hex_words(chunk)));
                    }
                }
                Stmt::Pad(n) => self.line(indent, &format!("pad({n})")),
                Stmt::PoolName(n) => self.line(indent, &format!("pool_name {}", lua_string(n))),
            }
        }
    }
}

/// The Lua text of a document.
pub fn render(doc: &Doc, title: &str) -> String {
    let mut w = Writer { out: String::new() };
    w.line(0, &format!("-- {title}: field script as Lua 5.2 source (soa-editor --lua); docs/lua-scripting.md"));
    let v = doc.version;
    w.line(0, &format!("version({}, {}, {}, {})", v[0], v[1], v[2], v[3]));
    w.stmts(&doc.body, 0);
    if !doc.tail.is_empty() {
        w.line(0, &format!("tail \"{}\"", doc.tail.iter().map(|b| format!("{b:02x}")).collect::<String>()));
    }
    w.out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number_words(v: f32) -> Vec<u32> {
        vec![0x0400_0000, v.to_bits(), TERM]
    }

    /// A file with the given label names (offsets in words) and code words.
    fn file(labels: &[(&str, u32)], words: &[u32], tail: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for v in [2002u16, 6, 14, 0] {
            out.extend(v.to_be_bytes());
        }
        out.extend((labels.len() as u32).to_be_bytes());
        for (name, at) in labels {
            out.extend((at * 4).to_be_bytes());
            let mut slot = name.as_bytes().to_vec();
            slot.resize(16, 0);
            out.extend(slot);
        }
        for w in words {
            out.extend(w.to_be_bytes());
        }
        out.extend(tail);
        out
    }

    #[test]
    fn if_else_assignment_and_goto() {
        // 0: skip; if flag[5] == 0 -> 13; byte[3] += 2; goto 18; 13: wait 1; 17: (end); 18: end
        let mut w = vec![9, TERM, 0, 0x2000_0005];
        w.extend([0x0400_0000, 0, 4, TERM, 0]); // cond, offset patched below
        w.extend([5, 0x1000_0003, 0x0400_0000, 2.0f32.to_bits(), 14, TERM]); // 9..15
        w.extend([10, 0]); // 15: goto -> 18
        w.extend([16]);
        w.extend(number_words(1.0)); // 17..20 wait 1
        w.extend([12]); // 21: end
        let if_word = 8;
        w[if_word] = ((17 - if_word) * 4) as u32;
        w[16] = ((21 - 16) * 4) as u32;
        let data = file(&[("init", 0)], &w, &[0xAB]);
        let (doc, report) = decompile(&data).unwrap();
        assert_eq!(assemble(&doc).unwrap(), data);
        assert_eq!(report.structured_ifs, 1);
        assert!(report.raw.is_empty(), "{:?}", report.raw);
        let text = render(&doc, "test.sct");
        assert!(text.contains("::init::\nskip()\nif flag[0x5] == 0 then\n  byte[0x3] = byte[0x3] + 2\nelse\n  wait(1)\nend\nstop()"), "{text}");
        assert!(text.contains("tail \"ab\""), "{text}");
    }

    #[test]
    fn unstructured_jumps_messages_and_names() {
        // 0: skip; 2: PRINT_MES(-> text at 9, fx(1)); 6: model_load_wait("a.mld"); 8: end;
        // 9: text block "H i" (label M01); 12: name pool "a.mld" (the last two bytes after the words)
        let mut w = vec![9, TERM, 144, 0, 0x0800_0100, TERM, 23, 0, 12];
        w.extend([9, TERM, u32::from_be_bytes([b'H', 0x7F, b'i', 0])]);
        w.push(u32::from_be_bytes(*b"a.ml"));
        w[3] = ((9 - 3) * 4) as u32;
        w[7] = ((12 - 7) * 4) as u32;
        let data = file(&[("init", 0), ("M01", 9)], &w, b"d\0");
        let (doc, report) = decompile(&data).unwrap();
        assert_eq!(assemble(&doc).unwrap(), data);
        assert!(report.raw.is_empty(), "{:?}", report.raw);
        let text = render(&doc, "test.sct");
        assert!(text.contains("PRINT_MES(M01, fx(1))"), "{text}");
        assert!(text.contains("::M01::\ntext([[H i]])"), "{text}");
        assert!(text.contains("model_load_wait(\"a.mld\")"), "{text}");
        assert!(!text.contains("tail"), "{text}");
    }

    #[test]
    fn odd_label_names_become_entries() {
        let data = file(&[("1st.cut", 0)], &[9, TERM, 12], &[]);
        let (doc, _) = decompile(&data).unwrap();
        assert_eq!(assemble(&doc).unwrap(), data);
        let text = render(&doc, "test.sct");
        assert!(text.contains("entry \"1st.cut\""), "{text}");
    }

    #[test]
    fn expressions_follow_lua_precedence() {
        let w = [0x1000_0001, 0x0400_0000, 2.0f32.to_bits(), 21, 0x0400_0000, 3.0f32.to_bits(), 18, TERM];
        assert_eq!(expr(&rpn(&w).unwrap()), "(byte[0x1] + 2) * 3");
        let w = [0x1000_0001, 0x0400_0000, 2.0f32.to_bits(), 0x0400_0000, 3.0f32.to_bits(), 22, 22, TERM];
        assert_eq!(expr(&rpn(&w).unwrap()), "byte[0x1] - (2 - 3)");
        let w = [0x0400_0000, (-1.5f32).to_bits(), 0x5000_0002, 18, TERM];
        assert_eq!(expr(&rpn(&w).unwrap()), "-1.5 * sys[2]");
        assert!(rpn(&[0x0400_0000, 1.0f32.to_bits(), 0x0400_0000, 1.0f32.to_bits(), 14, TERM]).is_none());
    }

    #[test]
    fn command_names_are_unique_identifiers() {
        let names = op_names();
        let set: HashSet<&String> = names.iter().collect();
        assert_eq!(set.len(), COUNT);
        assert!(names.iter().all(|n| is_ident(n)));
    }
}
