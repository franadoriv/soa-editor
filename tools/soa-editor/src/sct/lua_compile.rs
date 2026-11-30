//! Reading the Lua text form of a field script back into a document, which `lua::assemble` turns into SCT.
//!
//! The input is Lua 5.2 syntax restricted to the forms `lua::render` writes (docs/lua-scripting.md, "The
//! Lua text form"): calls of commands and of the few forms of the text itself, assignments to script
//! variables, `if … then … else … end`, `goto` and `::labels::`. Anything else is an error with its line.

use super::lua::{lua_to_text, op_names, Arg, BinOp, Doc, Expr, Stmt, SENTINELS};
use super::names::{self, What};
use super::ops::OPS;
use super::grammar;
use std::collections::HashMap;

#[derive(Clone, Debug, PartialEq)]
enum Tok {
    Name(String),
    Num(String),
    Str(Vec<u8>),
    Long(String),
    Sym(&'static str),
    Eof,
}

struct Token {
    tok: Tok,
    line: usize,
}

const SYMBOLS: [&str; 22] =
    ["::", "==", "~=", "<=", ">=", "(", ")", "{", "}", "[", "]", ",", ".", "=", "<", ">", "+", "-", "*", "/", "%", ";"];

/// `[`, `=`…, `[` at `i`: the level of a long bracket.
fn long_open(b: &[u8], i: usize) -> Option<usize> {
    if b.get(i) != Some(&b'[') {
        return None;
    }
    let level = b[i + 1..].iter().take_while(|&&c| c == b'=').count();
    (b.get(i + 1 + level) == Some(&b'[')).then_some(level)
}

/// Content of a long bracket opening at `i` and the index after it; Lua drops a line break right after the
/// opening bracket.
fn long_body(src: &str, i: usize, level: usize, line: &mut usize) -> Result<(String, usize), String> {
    let b = src.as_bytes();
    let mut start = i + level + 2;
    if b.get(start) == Some(&b'\r') {
        start += 1;
    }
    if b.get(start) == Some(&b'\n') {
        start += 1;
    }
    let close = format!("]{}]", "=".repeat(level));
    let end = src[start..].find(&close).map(|p| start + p).ok_or_else(|| format!("line {line}: unfinished long string"))?;
    let body = src[start..end].replace("\r\n", "\n");
    *line += src[i..end].matches('\n').count();
    Ok((body, end + close.len()))
}

fn lex(src: &str) -> Result<Vec<Token>, String> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    let mut line = 1;
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            line += 1;
            i += 1;
            continue;
        }
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if src[i..].starts_with("--") {
            if let Some(level) = long_open(b, i + 2) {
                i = long_body(src, i + 2, level, &mut line)?.1;
            } else {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            continue;
        }
        let at = line;
        if c.is_ascii_alphabetic() || c == b'_' {
            let s = i;
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_') {
                i += 1;
            }
            out.push(Token { tok: Tok::Name(src[s..i].to_string()), line: at });
            continue;
        }
        if c.is_ascii_digit() || (c == b'.' && b.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let s = i;
            if src[i..].starts_with("0x") || src[i..].starts_with("0X") {
                i += 2;
                while i < b.len() && b[i].is_ascii_hexdigit() {
                    i += 1;
                }
            } else {
                while i < b.len() && (b[i].is_ascii_digit() || b[i] == b'.') {
                    i += 1;
                }
                if i < b.len() && (b[i] == b'e' || b[i] == b'E') {
                    i += 1;
                    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
                        i += 1;
                    }
                    while i < b.len() && b[i].is_ascii_digit() {
                        i += 1;
                    }
                }
            }
            out.push(Token { tok: Tok::Num(src[s..i].to_string()), line: at });
            continue;
        }
        if c == b'"' || c == b'\'' {
            let mut bytes = Vec::new();
            i += 1;
            loop {
                let Some(&d) = b.get(i) else { return Err(format!("line {at}: unfinished string")) };
                i += 1;
                if d == c {
                    break;
                }
                if d == b'\n' {
                    return Err(format!("line {at}: unfinished string"));
                }
                if d != b'\\' {
                    bytes.push(d);
                    continue;
                }
                let e = *b.get(i).ok_or_else(|| format!("line {at}: unfinished string"))?;
                i += 1;
                match e {
                    b'n' => bytes.push(b'\n'),
                    b't' => bytes.push(b'\t'),
                    b'r' => bytes.push(b'\r'),
                    b'a' => bytes.push(7),
                    b'b' => bytes.push(8),
                    b'f' => bytes.push(12),
                    b'v' => bytes.push(11),
                    b'\\' | b'"' | b'\'' => bytes.push(e),
                    b'x' => {
                        let h = src.get(i..i + 2).ok_or_else(|| format!("line {at}: bad \\x escape"))?;
                        bytes.push(u8::from_str_radix(h, 16).map_err(|_| format!("line {at}: bad \\x escape"))?);
                        i += 2;
                    }
                    d if d.is_ascii_digit() => {
                        let s = i - 1;
                        while i < b.len() && i - s < 3 && b[i].is_ascii_digit() {
                            i += 1;
                        }
                        let v: u32 = src[s..i].parse().unwrap_or(256);
                        bytes.push(u8::try_from(v).map_err(|_| format!("line {at}: escape \\{v} is not a byte"))?);
                    }
                    other => return Err(format!("line {at}: unknown escape \\{}", other as char)),
                }
            }
            out.push(Token { tok: Tok::Str(bytes), line: at });
            continue;
        }
        if let Some(level) = long_open(b, i) {
            let (body, next) = long_body(src, i, level, &mut line)?;
            out.push(Token { tok: Tok::Long(body), line: at });
            i = next;
            continue;
        }
        let sym = SYMBOLS.iter().find(|s| src[i..].starts_with(**s)).ok_or_else(|| {
            format!("line {at}: unexpected character {:?}", src[i..].chars().next().unwrap_or(' '))
        })?;
        out.push(Token { tok: Tok::Sym(sym), line: at });
        i += sym.len();
    }
    out.push(Token { tok: Tok::Eof, line });
    Ok(out)
}

enum RawArg {
    Expr(Expr),
    Ident(String),
    Str(Vec<u8>),
    Table(Vec<Expr>),
}

struct Parser {
    toks: Vec<Token>,
    i: usize,
    ops: HashMap<&'static str, usize>,
    /// The line of every statement read, in the order the assembler visits them (`assemble_lines`): a
    /// statement before those inside it.
    lines: Vec<usize>,
}

fn binop(t: &Tok) -> Option<BinOp> {
    use BinOp::*;
    Some(match t {
        Tok::Name(n) if n == "or" => Or,
        Tok::Name(n) if n == "and" => And,
        Tok::Sym("<") => Lt,
        Tok::Sym("<=") => Le,
        Tok::Sym(">") => Gt,
        Tok::Sym(">=") => Ge,
        Tok::Sym("==") => Eq,
        Tok::Sym("~=") => Ne,
        Tok::Sym("+") => Add,
        Tok::Sym("-") => Sub,
        Tok::Sym("*") => Mul,
        Tok::Sym("/") => Div,
        Tok::Sym("%") => Mod,
        _ => return None,
    })
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.i].tok
    }

    fn peek_at(&self, k: usize) -> &Tok {
        &self.toks[(self.i + k).min(self.toks.len() - 1)].tok
    }

    fn line(&self) -> usize {
        self.toks[self.i].line
    }

    fn err<T>(&self, msg: impl std::fmt::Display) -> Result<T, String> {
        Err(format!("line {}: {msg}", self.line()))
    }

    fn next(&mut self) -> Tok {
        let t = self.toks[self.i].tok.clone();
        if self.i + 1 < self.toks.len() {
            self.i += 1;
        }
        t
    }

    fn is_sym(&self, s: &str) -> bool {
        matches!(self.peek(), Tok::Sym(x) if *x == s)
    }

    fn is_name(&self, s: &str) -> bool {
        matches!(self.peek(), Tok::Name(x) if x == s)
    }

    fn sym(&mut self, s: &str) -> Result<(), String> {
        if self.is_sym(s) {
            self.next();
            Ok(())
        } else {
            self.err(format!("expected `{s}`, found {}", describe(self.peek())))
        }
    }

    fn keyword(&mut self, s: &str) -> Result<(), String> {
        if self.is_name(s) {
            self.next();
            Ok(())
        } else {
            self.err(format!("expected `{s}`, found {}", describe(self.peek())))
        }
    }

    fn name(&mut self) -> Result<String, String> {
        match self.next() {
            Tok::Name(n) => Ok(n),
            t => self.err(format!("expected a name, found {}", describe(&t))),
        }
    }

    fn string(&mut self) -> Result<Vec<u8>, String> {
        match self.next() {
            Tok::Str(s) => Ok(s),
            t => self.err(format!("expected a string, found {}", describe(&t))),
        }
    }

    /// An integer literal, with an optional minus sign.
    fn integer(&mut self) -> Result<i64, String> {
        let neg = self.is_sym("-");
        if neg {
            self.next();
        }
        let v = match self.next() {
            Tok::Num(t) => int_value(&t).ok_or_else(|| format!("line {}: {t} is not an integer", self.line()))?,
            t => return self.err(format!("expected an integer, found {}", describe(&t))),
        };
        Ok(if neg { -v } else { v })
    }

    fn expr(&mut self, min: u8) -> Result<Expr, String> {
        let mut lhs = self.primary()?;
        while let Some(op) = binop(self.peek()) {
            if op.prec() < min {
                break;
            }
            self.next();
            let rhs = self.expr(op.prec() + 1)?;
            lhs = Expr::Bin(op, Box::new(lhs), Box::new(rhs));
        }
        Ok(lhs)
    }

    /// An expression, and whether parentheses enclose all of it.
    fn expr_top(&mut self) -> Result<(Expr, bool), String> {
        let start = self.i;
        let e = self.expr(0)?;
        let mut depth = 0i32;
        let mut whole = self.toks[start].tok == Tok::Sym("(");
        for (k, t) in self.toks[start..self.i].iter().enumerate() {
            match t.tok {
                Tok::Sym("(") => depth += 1,
                Tok::Sym(")") => {
                    depth -= 1;
                    if depth == 0 && start + k + 1 != self.i {
                        whole = false;
                    }
                }
                _ => {}
            }
        }
        Ok((e, whole))
    }

    fn primary(&mut self) -> Result<Expr, String> {
        let line = self.line();
        match self.next() {
            Tok::Sym("-") => match self.next() {
                Tok::Num(t) => Ok(Expr::Num(float_bits(&t, true).ok_or_else(|| format!("line {line}: bad number -{t}"))?)),
                _ => Err(format!("line {line}: a minus sign applies only to a number here")),
            },
            Tok::Num(t) => Ok(Expr::Num(float_bits(&t, false).ok_or_else(|| format!("line {line}: bad number {t}"))?)),
            Tok::Sym("(") => {
                let e = self.expr(0)?;
                self.sym(")")?;
                Ok(e)
            }
            Tok::Name(n) => match n.as_str() {
                "fx" => {
                    self.sym("(")?;
                    let whole = self.integer()?;
                    let frac = if self.is_sym(",") {
                        self.next();
                        self.integer()?
                    } else {
                        0
                    };
                    self.sym(")")?;
                    if !(-32768..=32767).contains(&whole) || !(0..=255).contains(&frac) {
                        return Err(format!("line {line}: fx needs a whole part of 16 bits and 0..255"));
                    }
                    Ok(Expr::Fixed(0x0800_0000 | ((whole as i16 as u16 as u32) << 8) | frac as u32))
                }
                "band" | "bor" => {
                    self.sym("(")?;
                    let a = self.expr(0)?;
                    self.sym(",")?;
                    let b = self.expr(0)?;
                    self.sym(")")?;
                    let op = if n == "band" { BinOp::BAnd } else { BinOp::BOr };
                    Ok(Expr::Bin(op, Box::new(a), Box::new(b)))
                }
                "byte" | "flag" | "f" | "sys" => Ok(Expr::Var(self.variable(&n)?)),
                _ => match SENTINELS.iter().find(|s| s.1 == n) {
                    Some(s) => Ok(Expr::Sentinel(s.0)),
                    None => constant(&n).map_err(|e| format!("line {line}: {e}")),
                },
            },
            t => Err(format!("line {line}: expected an expression, found {}", describe(&t))),
        }
    }

    /// `byte[i]`, `flag[i]`, `f[i]`, `sys[i]` after the name: the variable word.
    fn variable(&mut self, kind: &str) -> Result<u32, String> {
        self.sym("[")?;
        let i = match self.peek().clone() {
            Tok::Name(n) => {
                self.next();
                match (kind, names::by_lua(&n).map(|m| m.what)) {
                    ("flag", Some(What::Flag(i))) | ("sys", Some(What::Sys(i))) => i as i64,
                    (_, Some(_)) => return self.err(format!("`{n}` is not a name of {kind}[…]")),
                    (_, None) => return self.err(format!("unknown name `{n}` (names: include/game/script/scpt_names.h)")),
                }
            }
            _ => self.integer()?,
        };
        self.sym("]")?;
        if !(0..0x100_0000).contains(&i) {
            return self.err("a variable index is 0 to 0xFFFFFF");
        }
        let base = match kind {
            "byte" => 0x1000_0000,
            "flag" => 0x2000_0000,
            "f" => 0x4000_0000,
            _ => 0x5000_0000,
        };
        Ok(base | i as u32)
    }

    /// Arguments of a call: `(a, b)`, or Lua's `f "s"` and `f {…}`.
    fn raw_args(&mut self) -> Result<Vec<RawArg>, String> {
        if let Tok::Str(_) = self.peek() {
            return Ok(vec![RawArg::Str(self.string()?)]);
        }
        self.sym("(")?;
        let mut args = Vec::new();
        while !self.is_sym(")") {
            if !args.is_empty() {
                self.sym(",")?;
            }
            args.push(self.raw_arg()?);
        }
        self.sym(")")?;
        Ok(args)
    }

    fn raw_arg(&mut self) -> Result<RawArg, String> {
        match self.peek().clone() {
            Tok::Str(s) => {
                self.next();
                Ok(RawArg::Str(s))
            }
            Tok::Sym("{") => {
                self.next();
                let mut list = Vec::new();
                while !self.is_sym("}") {
                    if !list.is_empty() {
                        self.sym(",")?;
                    }
                    list.push(self.expr(0)?);
                }
                self.sym("}")?;
                Ok(RawArg::Table(list))
            }
            Tok::Name(n)
                if matches!(self.peek_at(1), Tok::Sym(",") | Tok::Sym(")"))
                    && !SENTINELS.iter().any(|s| s.1 == n) =>
            {
                self.next();
                Ok(RawArg::Ident(n))
            }
            _ => Ok(RawArg::Expr(self.expr(0)?)),
        }
    }

    fn label_arg(&mut self) -> Result<String, String> {
        self.sym("(")?;
        let n = self.name()?;
        self.sym(")")?;
        Ok(n)
    }

    /// A command call: the arguments matched with the operand grammar.
    fn command(&mut self, op: usize, parallel: bool) -> Result<Stmt, String> {
        let line = self.line();
        let raw = self.raw_args()?;
        let name = &op_names()[op];
        let bad = |what: &str| Err(format!("line {line}: {name}: {what}"));
        let mut args = Vec::new();
        let mut it = raw.into_iter().peekable();
        match OPS[op].grammar {
            "" | "END" | "HALT" => {}
            "SKIP" => {
                if let Some(a) = it.next() {
                    match a {
                        RawArg::Expr(e) => args.push(Arg::Expr(e)),
                        _ => return bad("expected an expression"),
                    }
                }
            }
            "IF" | "SWITCH" | "GOTO" | "GOSUB" | "STUB" => return bad("not a command"),
            _ => {
                for t in grammar(op) {
                    if t.starts_with('*') || t == "C" {
                        continue;
                    }
                    let Some(a) = it.next() else { return bad("too few arguments") };
                    match (t, a) {
                        ("E" | "E0", RawArg::Expr(e)) => args.push(Arg::Expr(e)),
                        ("E" | "E0", RawArg::Ident(n)) => match constant(&n) {
                            Ok(e) => args.push(Arg::Expr(e)),
                            Err(e) => return bad(&e),
                        },
                        ("R", RawArg::Ident(n)) => args.push(Arg::Label(n)),
                        ("R", RawArg::Expr(Expr::Sentinel(w))) => {
                            args.push(Arg::Label(SENTINELS.iter().find(|s| s.0 == w).map_or("default", |s| s.1).into()))
                        }
                        ("R", RawArg::Str(s)) => args.push(Arg::Name(s)),
                        ("W", RawArg::Expr(Expr::Num(bits))) => {
                            let v = f32::from_bits(bits);
                            if v.fract() != 0.0 || v < 0.0 {
                                return bad("expected a whole number");
                            }
                            args.push(Arg::Word(v as u32));
                        }
                        _ => return bad(&format!("argument {} has the wrong form", args.len() + 1)),
                    }
                }
                for a in it.by_ref() {
                    match a {
                        RawArg::Table(g) => args.push(Arg::Group(g)),
                        _ => return bad("too many arguments"),
                    }
                }
            }
        }
        if it.next().is_some() {
            return bad("too many arguments");
        }
        Ok(Stmt::Cmd { op, parallel, args })
    }

    fn call(&mut self, name: &str, parallel: bool) -> Result<Stmt, String> {
        let line = self.line();
        let plain = |s: Stmt| if parallel { Err(format!("line {line}: `{name}` takes no parallel prefix")) } else { Ok(s) };
        match name {
            "entry" => {
                let s = self.string_arg()?;
                plain(Stmt::Entry(s))
            }
            "pool_name" => {
                let s = self.string_arg()?;
                plain(Stmt::PoolName(s))
            }
            "words" => {
                let s = self.string_arg()?;
                let words = String::from_utf8_lossy(&s)
                    .split_whitespace()
                    .map(|w| u32::from_str_radix(w, 16))
                    .collect::<Result<Vec<_>, _>>()
                    .map_err(|_| format!("line {line}: words takes hexadecimal words"))?;
                plain(Stmt::Words { words, note: String::new() })
            }
            "pad" => {
                self.sym("(")?;
                let n = self.integer()?;
                self.sym(")")?;
                plain(Stmt::Pad(usize::try_from(n).map_err(|_| format!("line {line}: bad pad"))?))
            }
            "gosub" => Ok(Stmt::Gosub { parallel, target: self.label_arg()? }),
            "switch" => {
                self.sym("(")?;
                let value = self.expr(0)?;
                self.sym(",")?;
                self.sym("{")?;
                let mut cases = Vec::new();
                while !self.is_sym("}") {
                    if !cases.is_empty() {
                        self.sym(",")?;
                    }
                    let key = if self.is_name("default") {
                        self.next();
                        u32::MAX
                    } else {
                        self.sym("[")?;
                        let k = match self.peek().clone() {
                            Tok::Name(n) => {
                                self.next();
                                match names::by_lua(&n).map(|m| m.what) {
                                    Some(What::Value { value, .. }) => value as i64,
                                    _ => return self.err(format!("`{n}` is not a name of a value")),
                                }
                            }
                            _ => self.integer()?,
                        };
                        self.sym("]")?;
                        u32::try_from(k).map_err(|_| format!("line {line}: a case value is 0 to 0xFFFFFFFF"))?
                    };
                    self.sym("=")?;
                    cases.push((key, self.name()?));
                }
                self.sym("}")?;
                self.sym(")")?;
                plain(Stmt::Switch { value, cases })
            }
            "defer" => {
                self.sym("(")?;
                let frames = self.expr(0)?;
                self.sym(",")?;
                self.keyword("function")?;
                self.sym("(")?;
                self.sym(")")?;
                let lines = self.lines.len();
                let inner = self.statement()?.ok_or_else(|| format!("line {line}: defer needs one command"))?;
                self.lines.truncate(lines); // the assembler places the inner command with the defer
                self.keyword("end")?;
                self.sym(")")?;
                if !matches!(inner, Stmt::Cmd { .. } | Stmt::Assign { .. }) {
                    return Err(format!("line {line}: defer runs one command or assignment"));
                }
                Ok(Stmt::Defer { parallel, frames, inner: Box::new(inner) })
            }
            "text" => {
                self.sym("(")?;
                let header = if matches!(self.peek(), Tok::Long(_) | Tok::Str(_)) {
                    None
                } else {
                    let e = self.expr(0)?;
                    self.sym(",")?;
                    Some(e)
                };
                let s = match self.next() {
                    Tok::Long(s) => s,
                    Tok::Str(b) => String::from_utf8(b).map_err(|_| format!("line {line}: text is not UTF-8"))?,
                    t => return self.err(format!("expected the text, found {}", describe(&t))),
                };
                self.sym(")")?;
                let text = lua_to_text(&s).ok_or_else(|| format!("line {line}: the text has characters Shift-JIS cannot hold"))?;
                if text.contains(&0) {
                    return Err(format!("line {line}: the text holds a NUL byte"));
                }
                plain(Stmt::Text { header, text })
            }
            _ => match self.ops.get(name) {
                Some(&op) => self.command(op, parallel),
                None => self.err(format!("unknown command `{name}`")),
            },
        }
    }

    fn string_arg(&mut self) -> Result<Vec<u8>, String> {
        if self.is_sym("(") {
            self.next();
            let s = self.string()?;
            self.sym(")")?;
            Ok(s)
        } else {
            self.string()
        }
    }

    /// One statement, or None at `end`, `else` or the end of the text.
    fn statement(&mut self) -> Result<Option<Stmt>, String> {
        while self.is_sym(";") {
            self.next();
        }
        let line = self.line();
        let t = self.peek().clone();
        if !matches!(&t, Tok::Eof) && !matches!(&t, Tok::Name(n) if n == "end" || n == "else") {
            self.lines.push(line);
        }
        Ok(Some(match t {
            Tok::Eof => return Ok(None),
            Tok::Sym("::") => {
                self.next();
                let n = self.name()?;
                self.sym("::")?;
                Stmt::Label(n)
            }
            Tok::Name(n) => match n.as_str() {
                "end" | "else" => return Ok(None),
                "elseif" => return self.err("elseif is not used: write else if … end"),
                "goto" => {
                    self.next();
                    Stmt::Goto(self.name()?)
                }
                "if" => {
                    self.next();
                    self.if_stmt()?
                }
                "parallel" => {
                    self.next();
                    self.sym(".")?;
                    let name = self.name()?;
                    self.call(&name, true)?
                }
                "byte" | "flag" | "f" | "sys" if matches!(self.peek_at(1), Tok::Sym("[")) => {
                    self.next();
                    let var = self.variable(&n)?;
                    self.sym("=")?;
                    let (value, whole) = self.expr_top()?;
                    let op = match n.as_str() {
                        "byte" => 5,
                        "sys" => 6,
                        "f" => 7,
                        _ => return Err(format!("line {line}: a flag is set with flag_set or flag_clear")),
                    };
                    match value {
                        Expr::Bin(o, a, b) if !whole && *a == Expr::Var(var) && o.update_word().is_some() => {
                            Stmt::Assign { op, var, update: Some(o), value: *b }
                        }
                        value => Stmt::Assign { op, var, update: None, value },
                    }
                }
                _ => {
                    self.next();
                    self.call(&n, false)?
                }
            },
            t => return self.err(format!("unexpected {}", describe(&t))),
        }))
    }

    fn if_stmt(&mut self) -> Result<Stmt, String> {
        if self.is_name("not") {
            // the form of an `if` that is not a block: if not (c) then goto L end
            self.next();
            self.sym("(")?;
            let cond = self.expr(0)?;
            self.sym(")")?;
            self.keyword("then")?;
            self.keyword("goto")?;
            let target = self.name()?;
            self.keyword("end")?;
            return Ok(Stmt::IfNot { cond, target });
        }
        let cond = self.expr(0)?;
        self.keyword("then")?;
        let then = self.block()?;
        let els = if self.is_name("else") {
            self.next();
            Some(self.block()?)
        } else {
            None
        };
        self.keyword("end")?;
        Ok(Stmt::If { cond, then, els })
    }

    fn block(&mut self) -> Result<Vec<Stmt>, String> {
        let mut list = Vec::new();
        loop {
            let line = self.line();
            let Some(s) = self.statement()? else { break };
            if matches!(s, Stmt::Text { .. }) {
                return Err(misplaced_text(line));
            }
            list.push(s);
        }
        if matches!(self.peek(), Tok::Eof) {
            return self.err("missing `end`");
        }
        Ok(list)
    }
}

/// A name of include/game/script/scpt_names.h as a number: a flag's index or a value.
fn constant(n: &str) -> Result<Expr, String> {
    match names::by_lua(n).map(|m| m.what) {
        Some(What::Flag(v) | What::Value { value: v, .. }) => Ok(Expr::Num((v as f32).to_bits())),
        Some(What::Sys(_)) => Err(format!("`{n}` names a system variable: write sys[{n}]")),
        None => Err(format!("unknown name `{n}`")),
    }
}

fn describe(t: &Tok) -> String {
    match t {
        Tok::Name(n) => format!("`{n}`"),
        Tok::Num(n) => format!("number {n}"),
        Tok::Str(_) => "a string".into(),
        Tok::Long(_) => "a long string".into(),
        Tok::Sym(s) => format!("`{s}`"),
        Tok::Eof => "the end of the text".into(),
    }
}

fn int_value(t: &str) -> Option<i64> {
    if let Some(h) = t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        i64::from_str_radix(h, 16).ok()
    } else {
        t.parse().ok()
    }
}

/// `f32` bits of a Lua number literal, read without an intermediate rounding.
fn float_bits(t: &str, neg: bool) -> Option<u32> {
    let v: f32 = if t.starts_with("0x") || t.starts_with("0X") {
        let i = int_value(t)?;
        let f = i as f32;
        if f as i64 != i {
            return None;
        }
        f
    } else {
        let f: f32 = t.parse().ok()?;
        if !f.is_finite() {
            return None;
        }
        f
    };
    Some(if neg { -v } else { v }.to_bits())
}

/// Read the Lua text of a field script.
pub fn compile(src: &str) -> Result<Doc, String> {
    compile_lines(src).map(|(doc, _)| doc)
}

/// As `compile`, with the line of every statement in the order `lua::assemble_lines` places them.
/// **[V: corpus, code]** Every text block of the disc's scripts is a label's first statement (25,347 of
/// 25,347; docs/scripts.md, "Messages"), and `skip` (op 9) steps only over its header: a script that runs
/// into a message runs its letters as instructions.
fn misplaced_text(line: usize) -> String {
    format!(
        "line {line}: text(…) is a message to show, not a command that shows one; the game would run its letters \
         as instructions. Give it a label of its own where the script does not run into it (after a stop() or a \
         goto, with the other messages): `::name::` on one line, `text(…)` on the next. Then show it with \
         PRINT_MES(name, default2)"
    )
}

pub fn compile_lines(src: &str) -> Result<(Doc, Vec<usize>), String> {
    let ops = op_names().iter().enumerate().map(|(op, n)| (n.as_str(), op)).collect();
    let mut p = Parser { toks: lex(src)?, i: 0, ops, lines: Vec::new() };
    let mut version = None;
    let mut tail = Vec::new();
    let mut body = Vec::new();
    loop {
        if p.is_name("version") && matches!(p.peek_at(1), Tok::Sym("(")) {
            if version.is_some() || !body.is_empty() {
                return p.err("version comes first, once");
            }
            p.next();
            p.sym("(")?;
            let mut v = [0u16; 4];
            for (k, slot) in v.iter_mut().enumerate() {
                if k > 0 {
                    p.sym(",")?;
                }
                *slot = u16::try_from(p.integer()?).map_err(|_| format!("line {}: a version field is 0 to 65535", p.line()))?;
            }
            p.sym(")")?;
            version = Some(v);
            continue;
        }
        if p.is_name("tail") {
            p.next();
            let s = p.string_arg()?;
            let hex = String::from_utf8_lossy(&s).to_string();
            if hex.len() % 2 != 0 {
                return p.err("tail takes hexadecimal bytes");
            }
            tail = (0..hex.len())
                .step_by(2)
                .map(|k| u8::from_str_radix(&hex[k..k + 2], 16))
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| format!("line {}: tail takes hexadecimal bytes", p.line()))?;
            if !matches!(p.peek(), Tok::Eof) {
                return p.err("tail comes last");
            }
            break;
        }
        let line = p.line();
        match p.statement()? {
            Some(s) => {
                // a text block is data the game finds by its label, never code it runs into
                if matches!(s, Stmt::Text { .. }) && !matches!(body.last(), Some(Stmt::Label(n)) if !n.starts_with('_')) && !matches!(body.last(), Some(Stmt::Entry(_))) {
                    return Err(misplaced_text(line));
                }
                body.push(s)
            }
            None if matches!(p.peek(), Tok::Eof) => break,
            None => return p.err(format!("unexpected {}", describe(p.peek()))),
        }
    }
    let version = version.ok_or("the text needs version(…) first")?;
    Ok((Doc { version, body, tail }, p.lines))
}

#[cfg(test)]
mod tests {
    use super::super::lua::{assemble, decompile, render};
    use super::*;

    #[test]
    fn reads_what_render_writes() {
        let src = r#"
version(2002, 6, 14, 0)
::init::
skip()
byte[0x3] = byte[0x3] + 2   -- byte[3] += 2
byte[0x4] = (byte[0x4] + 2) -- a plain assignment
if flag[0x5] == 0 and sys[15] ~= -1.5 then
  parallel.wait(fx(1, 128))
else
end
if not (f[2] > 3) then goto init end
switch(sys[9], {[0] = init, default = init})
defer(30, function() flag_set(0x500) end)
model_unload("a.mld")
stop()
"#;
        let doc = compile(src).unwrap();
        let bytes = assemble(&doc).unwrap();
        let (again, _) = decompile(&bytes).unwrap();
        assert_eq!(assemble(&again).unwrap(), bytes);
        let text = render(&again, "t.sct");
        assert!(text.contains("byte[0x3] = byte[0x3] + 2\nbyte[0x4] = (byte[0x4] + 2)\n"), "{text}");
        assert_eq!(assemble(&compile(&text).unwrap()).unwrap(), bytes);
    }

    #[test]
    fn errors_name_the_line() {
        let e = compile("version(1, 2, 3, 4)\nskip()\nnot_a_command(1)\n").err().unwrap();
        assert!(e.starts_with("line 3:"), "{e}");
        let e = compile("version(1, 2, 3, 4)\nif sys[1] == 1 then\nstop()\n").err().unwrap();
        assert!(e.contains("missing `end`"), "{e}");
    }
}

#[cfg(test)]
mod line_tests {
    use super::super::lua::{assemble_lines, line_map};
    use super::*;

    #[test]
    fn every_statement_has_its_line() {
        let src = "version(2002, 6, 14, 0)\n::init::\nskip(1)\nif flag[0x5] == 0 then\n  wait(2)\nelse\n  wait(3)\nend\ndefer(4, function() wait(1) end)\nstop()\n";
        let (doc, lines) = compile_lines(src).unwrap();
        let (_, placed) = assemble_lines(&doc).unwrap();
        assert_eq!(lines.len(), placed.len());
        let map = line_map(&placed, &lines);
        // skip(1) at word 0 (the label shares it), the if at 2, wait(2) after the condition
        assert_eq!(map.get(&0), Some(&3));
        assert_eq!(lines, vec![2, 3, 4, 5, 7, 9, 10]);
    }
}

#[cfg(test)]
mod text_tests {
    #[test]
    fn a_message_goes_after_a_label_of_its_own() {
        let head = "version(2002, 6, 14, 0)\n::init::\nskip(1)\n";
        let inside = format!("{head}if flag[1] == 0 then\n  text(1, [[Hi\\e]])\nend\nstop()\n");
        assert!(super::compile(&inside).err().unwrap().starts_with("line 5: text(…) is a message"));
        let loose = format!("{head}flag_set(1)\ntext(1, [[Hi\\e]])\nstop()\n");
        assert!(super::compile(&loose).err().unwrap().starts_with("line 5: text(…)"));
        let after_branch_label = format!("{head}goto _9\n::_9::\ntext(1, [[Hi\\e]])\n");
        assert!(super::compile(&after_branch_label).is_err());
        let right = format!("{head}PRINT_MES(MHELLO, default2)\nstop()\n::MHELLO::\ntext(1, [[Hi\\e]])\n");
        let doc = super::compile(&right).unwrap();
        assert!(crate::sct::lua::assemble(&doc).is_ok());
    }
}

#[cfg(test)]
mod comment_tests {
    /// With the user's extracted disc only: comments (`--`, at the end of a line, `--[[ ]]`), blank lines and
    /// any indentation, put all through a script outside its texts, change nothing that is compiled.
    #[test]
    fn comments_and_spaces_compile_to_the_same_bytes() {
        let base = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let Ok(data) = crate::paths::load(&base.join("extracted/GEAE8P/files/field/me101b.sct")) else { return };
        let (doc, _) = crate::sct::lua::decompile(&data).unwrap();
        let text = crate::sct::lua::render(&doc, "me101b.sct");
        let want = crate::sct::lua::assemble(&super::compile(&text).unwrap()).unwrap();
        let mut out = String::new();
        let mut inside = false;
        for (k, l) in text.lines().enumerate() {
            let opens = l.matches("[[").count() + l.matches("[=[").count();
            let closes = l.matches("]]").count() + l.matches("]=]").count();
            if inside || opens > closes {
                // a text's lines are the message itself
                inside = if inside { closes == 0 } else { true };
                out.push_str(l);
                out.push_str("
");
                continue;
            }
            match k % 7 {
                0 => out.push_str(&format!("-- a comment before line {k}

")),
                1 => out.push_str("    --[[ a long
  comment ]]
"),
                _ => {}
            }
            let t = l.trim_start();
            if k % 3 == 0 {
                out.push_str(&format!("		{t}   -- trailing
"));
            } else {
                out.push_str(&format!("{t}
"));
            }
            if k % 5 == 0 {
                out.push_str("\n\x20\x20\x20\n");
            }
        }
        let got = super::compile(&out).and_then(|d| crate::sct::lua::assemble(&d));
        assert!(got.as_ref().is_ok_and(|g| *g == want), "{:?}", got.err());
    }
}
