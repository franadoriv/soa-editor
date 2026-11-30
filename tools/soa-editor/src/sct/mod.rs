//! SCT field-script bytecode: file parsing, instruction decoding and the whole-file walk.
//!
//! A port of `tools/assets/script.py`; the format and its evidence are in docs/scripts.md. Both
//! implementations must give the same corpus totals (`soa-editor --check` and the explorer's `scripts`).

pub mod lua;
pub mod lua_compile;
pub mod messages;
pub mod names;
pub mod ops;
pub mod text;
pub mod view;

use ops::{COUNT, OPS};
use std::collections::{BTreeMap, HashSet};

pub const TERM: u32 = 0x1D;
pub const PREFIX: u32 = 0x0D;

pub fn is_sentinel(w: u32) -> bool {
    matches!(w, 0x7F7F_FFFF | 0x0080_0000 | 0x7FFF_FFFF | 0x7FFF_FFFE)
}

pub fn swap(w: u32) -> u32 {
    w.swap_bytes()
}

pub struct Label {
    pub index: usize,
    /// Original developer identifier from the directory (shown locally, never written out).
    pub name: String,
    /// Byte offset into the code.
    pub offset: u32,
}

pub struct Script {
    pub version: [u16; 4],
    pub labels: Vec<Label>,
    pub words: Vec<u32>,
}

pub fn parse(data: &[u8]) -> Result<Script, String> {
    if data.len() < 12 {
        return Err("short SCT header".into());
    }
    let be16 = |o: usize| u16::from_be_bytes([data[o], data[o + 1]]);
    let be32 = |o: usize| u32::from_be_bytes([data[o], data[o + 1], data[o + 2], data[o + 3]]);
    let version = [be16(0), be16(2), be16(4), be16(6)];
    let count = be32(8) as usize;
    let base = count.checked_mul(20).and_then(|n| n.checked_add(12)).ok_or("bad label count")?;
    if base > data.len() {
        return Err("directory exceeds file".into());
    }
    let labels = (0..count)
        .map(|i| {
            let o = 12 + 20 * i;
            let slot = &data[o + 4..o + 20];
            let n = slot.iter().position(|&b| b == 0).unwrap_or(slot.len());
            Label { index: i, name: slot[..n].iter().map(|&b| b as char).collect(), offset: be32(o) }
        })
        .collect();
    let words = data[base..]
        .chunks_exact(4)
        .map(|c| u32::from_be_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    Ok(Script { version, labels, words })
}

/// Index after one expression operand starting at word `k`.
///
/// `scptAnarize` consumes a lone sentinel word, or words up to and including 0x1D: 0..22 are operators,
/// 0x04000000 is followed by a float word, other words >= 0x08000000 are literals or variables, and the
/// rest (23..0x03FFFFFF) are ignored by the evaluator. Without a counter such words are rejected, which
/// keeps trial decoding strict.
pub fn expression(words: &[u32], mut k: usize, at_opcode: bool, mut ignored: Option<&mut u32>) -> Result<usize, String> {
    let start = k;
    let first = *words.get(k).ok_or("expression past the end")?;
    if !at_opcode && is_sentinel(first) {
        return Ok(k + 1);
    }
    if at_opcode {
        k += 1;
    }
    loop {
        let w = *words.get(k).ok_or_else(|| format!("unterminated expression at {start}"))?;
        if w == TERM {
            return Ok(k + 1);
        }
        if (0x0400_0000..0x0800_0000).contains(&w) {
            k += 2;
        } else if w <= 22 || w >= 0x0800_0000 {
            k += 1;
        } else if let Some(count) = ignored.as_deref_mut() {
            *count += 1;
            k += 1;
        } else {
            return Err(format!("word {w:08x} is ignored by the evaluator (expression at {start})"));
        }
    }
}

pub fn fixed(w: u32) -> f32 {
    ((w >> 8) as u16 as i16) as f32 + (w & 0xFF) as f32 / 255.0
}

/// Value of an expression made of one literal, else None.
pub fn literal(words: &[u32], k: usize, end: usize) -> Option<f32> {
    if end == k + 3 && (0x0400_0000..0x0800_0000).contains(&words[k]) && words[k + 2] == TERM {
        return Some(f32::from_bits(words[k + 1]));
    }
    if end == k + 2 && (0x0800_0000..0x1000_0000).contains(&words[k]) && words[k + 1] == TERM {
        return Some(fixed(words[k]));
    }
    None
}

/// Byte address of `value` added to the address of word `k` (wrapping, as the game's pointer math).
pub fn relative(k: usize, value: u32) -> u32 {
    ((k as u64 * 4 + value as u64) & 0xFFFF_FFFF) as u32
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Expr,
    Jump,
    Ptr,
    Word,
    Count,
    Case,
    Block,
}

#[derive(Clone, Debug)]
pub struct Operand {
    pub kind: Kind,
    pub first: usize,
    pub end: usize,
}

#[derive(Clone, Debug)]
pub struct Instr {
    pub start: usize,
    pub end: usize,
    pub op: usize,
    pub parallel: bool,
    pub swapped: bool,
    /// Word indices of branch targets.
    pub targets: Vec<usize>,
    /// Byte addresses of text blocks or names.
    pub pointers: Vec<u32>,
    /// (first, end) words of a deferred block.
    pub block: Option<(usize, usize)>,
    /// (first, end) words of message text.
    pub text: Option<(usize, usize)>,
    pub falls: bool,
    pub notes: Vec<String>,
    pub operands: Vec<Operand>,
}

/// The operand tokens of an opcode, with `En` expanded to `n` times `E`.
pub(crate) fn grammar(op: usize) -> Vec<&'static str> {
    let mut out = Vec::new();
    for t in OPS[op].grammar.split_whitespace() {
        let n = &t[1..];
        if t.starts_with('E') && t != "E0" && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) {
            out.extend(std::iter::repeat_n("E", n.parse().unwrap()));
        } else {
            out.push(t);
        }
    }
    out
}

fn at(words: &[u32], k: usize) -> Result<u32, String> {
    words.get(k).copied().ok_or_else(|| "instruction runs past the end".to_string())
}

fn operands(words: &[u32], mut k: usize, ins: &mut Instr, mut ignored: Option<&mut u32>) -> Result<usize, String> {
    let mut count: Option<u32> = None;
    for t in grammar(ins.op) {
        if let Some(rest) = t.strip_prefix('*') {
            let stop = rest.ends_with("stop");
            let size: usize = rest.trim_end_matches("stop").parse().map_err(|_| "bad grammar")?;
            let mut n = count.ok_or("list without a count")?;
            if n == 0x10000 {
                ins.notes.push("count 0x10000 (no list)".into());
                n = 0;
            }
            for entry in 0..n {
                for _ in 0..size {
                    let a = k;
                    k = expression(words, k, false, ignored.as_deref_mut())?;
                    ins.operands.push(Operand { kind: Kind::Expr, first: a, end: k });
                }
                if stop {
                    let last = ins.operands.last().unwrap();
                    match literal(words, last.first, last.end) {
                        None => ins.notes.push(format!("op 153 entry {entry} has a computed frame count")),
                        Some(v) if (v as i32) & 0xFFFF == 0 => {
                            if entry != n - 1 {
                                ins.notes.push("op 153 stops before its last entry".into());
                            }
                            break;
                        }
                        Some(_) => {}
                    }
                }
            }
            continue;
        }
        match t {
            "E" => {
                let a = k;
                k = expression(words, k, false, ignored.as_deref_mut())?;
                ins.operands.push(Operand { kind: Kind::Expr, first: a, end: k });
            }
            "E0" => {
                let a = k - 1;
                k = expression(words, k - 1, true, ignored.as_deref_mut())?;
                ins.operands.push(Operand { kind: Kind::Expr, first: a, end: k });
            }
            "R" => {
                ins.pointers.push(relative(k, at(words, k)?));
                ins.operands.push(Operand { kind: Kind::Ptr, first: k, end: k + 1 });
                k += 1;
            }
            "W" => {
                at(words, k)?;
                ins.operands.push(Operand { kind: Kind::Word, first: k, end: k + 1 });
                k += 1;
            }
            "C" => {
                let c = at(words, k)?;
                if c > 0x10000 {
                    return Err(format!("implausible count {c:08x}"));
                }
                count = Some(c);
                ins.operands.push(Operand { kind: Kind::Count, first: k, end: k + 1 });
                k += 1;
            }
            "L" => {
                let length = at(words, k)?;
                if length & 3 != 0 || length > 0x10000 {
                    return Err(format!("bad deferred block length {length:08x}"));
                }
                let end = k + 1 + length as usize / 4;
                ins.block = Some((k + 1, end));
                ins.operands.push(Operand { kind: Kind::Block, first: k, end });
                k = end;
            }
            other => return Err(format!("bad grammar token {other}")),
        }
    }
    Ok(k)
}

/// Decode the instruction at word `k`.
pub fn instruction(words: &[u32], start: usize, mut ignored: Option<&mut u32>) -> Result<Instr, String> {
    let mut ins = Instr {
        start,
        end: start,
        op: 0,
        parallel: false,
        swapped: false,
        targets: vec![],
        pointers: vec![],
        block: None,
        text: None,
        falls: true,
        notes: vec![],
        operands: vec![],
    };
    let mut k = start;
    if at(words, k)? == PREFIX {
        ins.parallel = true;
        k += 1;
    }
    let raw = at(words, k)?;
    // fn_80211298 byte-swaps an opcode word above 0x10000 in place
    let op = if raw > 0x10000 {
        ins.swapped = true;
        swap(raw)
    } else {
        raw
    };
    if op as usize >= COUNT {
        return Err(format!("opcode {raw:08x} out of range"));
    }
    ins.op = op as usize;
    k += 1;
    match OPS[ins.op].grammar {
        "STUB" => return Err(format!("error-stub opcode {}", ins.op)),
        "HALT" => ins.falls = false,
        "SKIP" => {
            while at(words, k)? != TERM {
                k += 1;
            }
            k += 1;
            let next = words.get(k).copied().unwrap_or(0);
            if next > 0x10000 && swap(next) as usize >= COUNT {
                // a message block: text follows the header, up to a NUL byte
                let last = (k..words.len())
                    .find(|&j| words[j].to_be_bytes().contains(&0))
                    .ok_or("unterminated text block")?;
                ins.text = Some((k, last + 1));
                k = last + 1;
                ins.falls = false;
            }
        }
        "IF" => {
            let a = k;
            k = expression(words, k, false, ignored.as_deref_mut())?;
            ins.operands.push(Operand { kind: Kind::Expr, first: a, end: k });
            ins.targets.push((relative(k, at(words, k)? & !3) / 4) as usize);
            ins.operands.push(Operand { kind: Kind::Jump, first: k, end: k + 1 });
            k += 1;
        }
        "SWITCH" => {
            let a = k;
            k = expression(words, k, false, ignored.as_deref_mut())?;
            ins.operands.push(Operand { kind: Kind::Expr, first: a, end: k });
            let count = at(words, k)?;
            if count > 0x1000 {
                return Err(format!("implausible switch count {count:08x}"));
            }
            ins.operands.push(Operand { kind: Kind::Count, first: k, end: k + 1 });
            k += 1;
            for i in 0..count {
                if at(words, k)? == u32::MAX && i != count - 1 {
                    ins.notes.push("switch default is not the last case".into());
                }
                ins.targets.push((relative(k + 1, at(words, k + 1)? & !3) / 4) as usize);
                ins.operands.push(Operand { kind: Kind::Case, first: k, end: k + 2 });
                k += 2;
            }
        }
        "GOTO" => {
            let mut w = at(words, k)?;
            if w > 0x10000 && w < 0xFFFF_0000 {
                // fn_801F5CCC byte-swaps such an offset before using it
                if ((relative(k, swap(w) & !3) / 4) as usize) < words.len() {
                    w = swap(w);
                    ins.notes.push("goto offset stored little-endian".into());
                } else {
                    ins.notes.push("goto offset big-endian beyond 64 KiB: the runtime swap misreads it".into());
                }
            }
            ins.targets.push((relative(k, w & !3) / 4) as usize);
            ins.operands.push(Operand { kind: Kind::Jump, first: k, end: k + 1 });
            ins.falls = false;
            k += 1;
        }
        "GOSUB" => {
            ins.targets.push((relative(k, at(words, k)? & !3) / 4) as usize);
            ins.operands.push(Operand { kind: Kind::Jump, first: k, end: k + 1 });
            k += 1;
        }
        "END" => ins.falls = false,
        _ => k = operands(words, k, &mut ins, ignored)?,
    }
    ins.end = k;
    Ok(ins)
}

fn decodes_as_run(words: &[u32], first: usize, end: usize) -> bool {
    let mut k = first;
    while k < end {
        match instruction(words, k, None) {
            Ok(i) => k = i.end,
            Err(_) => return false,
        }
    }
    k == end
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gap {
    ZeroPadding,
    UnreferencedNames,
    UnreachableCode,
    UnreachableLittleEndian,
    Unclassified,
}

impl Gap {
    pub fn describe(self) -> &'static str {
        match self {
            Gap::ZeroPadding => "zero padding",
            Gap::UnreferencedNames => "unreferenced names",
            Gap::UnreachableCode => "unreachable code",
            Gap::UnreachableLittleEndian => "unreachable little-endian code",
            Gap::Unclassified => "unclassified",
        }
    }
}

pub const CODE: u8 = 1;
pub const TEXT: u8 = 2;
pub const NAME: u8 = 3;

pub struct Analysis {
    pub instrs: BTreeMap<usize, Instr>,
    /// Starts of instructions inside deferred blocks.
    pub nested: HashSet<usize>,
    pub problems: Vec<(usize, String)>,
    pub stats: BTreeMap<String, u64>,
    /// Per word: 0 unreached, CODE, TEXT or NAME.
    pub kinds: Vec<u8>,
    pub gaps: Vec<(usize, usize, Gap)>,
}

fn bump(stats: &mut BTreeMap<String, u64>, key: &str, by: u64) {
    if by != 0 {
        *stats.entry(key.to_string()).or_default() += by;
    }
}

/// Decode everything reachable from the labels and classify the rest of the file.
pub fn walk(script: &Script) -> Analysis {
    let words = &script.words;
    let n = words.len();
    let mut stats = BTreeMap::new();
    let mut problems = Vec::new();
    let mut ignored = 0u32;
    let mut instrs: BTreeMap<usize, Instr> = BTreeMap::new();
    let mut blocks = Vec::new();
    let mut work: Vec<(usize, bool)> = script.labels.iter().map(|l| ((l.offset / 4) as usize, false)).collect();
    while let Some((k, in_block)) = work.pop() {
        if instrs.contains_key(&k) {
            continue;
        }
        if k >= n {
            problems.push((k, "branch target outside the code".to_string()));
            continue;
        }
        let ins = match instruction(words, k, Some(&mut ignored)) {
            Ok(ins) => ins,
            Err(e) => {
                problems.push((k, e));
                continue;
            }
        };
        bump(&mut stats, "instructions", 1);
        bump(&mut stats, "parallel prefixes", ins.parallel as u64);
        bump(&mut stats, "little-endian opcodes", ins.swapped as u64);
        for note in &ins.notes {
            bump(&mut stats, note, 1);
        }
        bump(&mut stats, "text blocks", ins.text.is_some() as u64);
        if let Some(b) = ins.block {
            blocks.push(b);
            work.push((b.0, true));
        }
        work.extend(ins.targets.iter().map(|&t| (t, false)));
        if in_block {
            // fn_80212130 runs a deferred job with fn_80211298(..., 1): one instruction
            if !ins.targets.is_empty() {
                problems.push((k, "branch inside a deferred block".to_string()));
            }
        } else if ins.falls {
            work.push((ins.end, false));
        }
        instrs.insert(k, ins);
    }
    // deferred blocks: one instruction, possibly followed by a little-endian copy
    let mut nested = HashSet::new();
    for &(first, end) in &blocks {
        nested.insert(first);
        let Some(head) = instrs.get(&first) else { continue };
        if head.end == end {
            continue;
        }
        let rest: Vec<u32> = words[head.end.min(end)..end].iter().map(|&w| swap(w)).collect();
        if decodes_as_run(&rest, 0, rest.len()) {
            bump(&mut stats, "deferred blocks with extra little-endian instructions", 1);
        } else {
            problems.push((first, "deferred block holds more than one instruction".to_string()));
        }
    }
    // overlaps and coverage
    let mut kinds = vec![0u8; n];
    let mut last_end = 0usize;
    for (&s, ins) in &instrs {
        if !nested.contains(&s) {
            if s < last_end {
                problems.push((s, "instruction starts inside another".to_string()));
            }
            last_end = last_end.max(ins.end);
        }
        for kind in kinds.iter_mut().take(ins.end.min(n)).skip(s) {
            *kind = CODE;
        }
        if let Some((a, b)) = ins.text {
            for kind in kinds.iter_mut().take(b).skip(a) {
                *kind = TEXT;
            }
        }
    }
    let raw: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
    for ins in instrs.values() {
        for &addr in &ins.pointers {
            let a = addr as usize;
            let k = a / 4;
            if a >= raw.len() {
                problems.push((ins.start, "pointer outside the file".to_string()));
            } else if a.is_multiple_of(4) && instrs.get(&k).is_some_and(|i| i.text.is_some()) {
                bump(&mut stats, "pointers to text blocks", 1);
            } else if kinds[k] == 0 || kinds[k] == NAME {
                bump(&mut stats, "pointers to names", 1);
                let nul = raw[a..].iter().position(|&b| b == 0).map_or(raw.len(), |p| a + p);
                for kind in kinds.iter_mut().take(n.min(nul / 4 + 1)).skip(k) {
                    *kind = NAME;
                }
            } else {
                problems.push((ins.start, "pointer into an instruction".to_string()));
            }
        }
    }
    let mut gaps = Vec::new();
    let mut i = 0;
    while i < n {
        if kinds[i] != 0 {
            let key = match kinds[i] {
                CODE => "code words",
                TEXT => "text words",
                _ => "names words",
            };
            bump(&mut stats, key, 1);
            i += 1;
            continue;
        }
        let mut j = i;
        while j < n && kinds[j] == 0 {
            j += 1;
        }
        let piece = &raw[i * 4..j * 4];
        let gap = if piece.iter().all(|&b| b == 0) {
            Gap::ZeroPadding
        } else if piece.iter().all(|&c| (32..127).contains(&c) || c == 0) && i > 0 && kinds[i - 1] == NAME {
            Gap::UnreferencedNames
        } else if decodes_as_run(words, i, j) {
            Gap::UnreachableCode
        } else if decodes_as_run(&words[i..j].iter().map(|&w| swap(w)).collect::<Vec<_>>(), 0, j - i) {
            Gap::UnreachableLittleEndian
        } else {
            Gap::Unclassified
        };
        bump(&mut stats, &format!("unreached: {}", gap.describe()), (j - i) as u64);
        gaps.push((i, j, gap));
        i = j;
    }
    bump(&mut stats, "ignored expression words", ignored as u64);
    Analysis { instrs, nested, problems, stats, kinds, gaps }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn number(v: f32) -> Vec<u32> {
        vec![0x0400_0000, v.to_bits(), TERM]
    }

    fn script(words: Vec<u32>, labels: &[u32]) -> Script {
        let labels = labels
            .iter()
            .enumerate()
            .map(|(i, &w)| Label { index: i, name: format!("L{i}"), offset: w * 4 })
            .collect();
        Script { version: [0; 4], labels, words }
    }

    /// label 0: skip; if flag 5 -> 11; wait 1; end; 11: &message -> text; goto 10; 17: text block.
    fn program() -> Vec<u32> {
        let mut w = vec![9, TERM, 0, 0x2000_0005, TERM, (11 - 5) * 4, 16];
        w.extend(number(1.0));
        w.extend([12, PREFIX, 144, (17 - 13) * 4, 0x7F7F_FFFF, 10, ((10i32 - 16) * 4) as u32, 9, TERM, 0x4162_0000]);
        w
    }

    #[test]
    fn control_flow_text_and_parallel_prefix() {
        let an = walk(&script(program(), &[0, 17]));
        assert_eq!(an.instrs.keys().copied().collect::<Vec<_>>(), vec![0, 2, 6, 10, 11, 15, 17]);
        assert_eq!(an.instrs[&2].targets, vec![11]);
        assert_eq!(an.instrs[&15].targets, vec![10]);
        assert!(an.instrs[&11].parallel);
        assert_eq!(an.instrs[&17].text, Some((19, 20)));
        assert_eq!(an.stats["pointers to text blocks"], 1);
        assert!(an.problems.is_empty(), "{:?}", an.problems);
    }

    #[test]
    fn branch_into_an_instruction() {
        let an = walk(&script(vec![11, (5 - 1) * 4, 12, 26, 0x2000_0001, 12, TERM, 12], &[0, 3]));
        assert!(an.problems.iter().any(|p| p.1 == "instruction starts inside another"));
    }

    #[test]
    fn long_goto_offset_stored_little_endian() {
        let mut w = vec![10, swap(0x10004)];
        w.extend(std::iter::repeat_n(12, 0x4002));
        let ins = instruction(&w, 0, None).unwrap();
        assert_eq!(ins.targets, vec![0x4002]);
        assert_eq!(ins.notes, vec!["goto offset stored little-endian".to_string()]);
    }

    #[test]
    fn deferred_block_runs_one_instruction() {
        let mut block = vec![17];
        block.extend(number(1.0));
        let copy: Vec<u32> = std::iter::once(17).chain(number(2.0)).map(swap).collect();
        block.extend(copy);
        let mut w = vec![129];
        w.extend(number(5.0));
        w.push(block.len() as u32 * 4);
        w.extend(block);
        w.push(12);
        let an = walk(&script(w, &[0]));
        assert_eq!(an.instrs[&0].block, Some((5, 13)));
        assert_eq!(an.instrs[&5].end, 9);
        assert_eq!(an.stats["deferred blocks with extra little-endian instructions"], 1);
        assert!(an.problems.is_empty(), "{:?}", an.problems);
    }

    #[test]
    fn expressions() {
        assert_eq!(expression(&number(2.0), 0, false, None), Ok(3));
        assert_eq!(expression(&[0x7F7F_FFFF, TERM], 0, false, None), Ok(1));
        assert_eq!(literal(&[0x0800_0180, TERM], 0, 2), Some(1.0 + 128.0 / 255.0));
        let w: Vec<u32> = std::iter::once(0x18).chain(number(1.0)).collect();
        assert!(expression(&w, 0, false, None).is_err());
        let mut ignored = 0;
        assert_eq!(expression(&w, 0, false, Some(&mut ignored)), Ok(4));
        assert_eq!(ignored, 1);
    }
}
