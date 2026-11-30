//! Names for numbers in field scripts: flags, system variables and the values of a system variable.
//!
//! They come from the game source's include/game/script/scpt_names.h, which the C code uses too, so a
//! name added there reaches both. The Lua form shows a name where its number stands (`flag[EVENT_LOCK]`,
//! `sys[ARRIVAL] == ARRIVAL_FROM_BATTLE`) and reads it back to the same number, so the bytes of a script
//! do not change. The header's comment describes the forms of its lines.

use std::sync::OnceLock;

const HEADER: &str = include_str!("../../../../include/game/script/scpt_names.h");

#[derive(Clone, Debug, PartialEq)]
pub struct Name {
    /// The Lua name.
    pub lua: String,
    pub what: What,
    /// The comment after the number.
    pub note: String,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum What {
    Flag(u32),
    Sys(u32),
    /// A value of system variable `sys`.
    Value { sys: u32, value: u32 },
}

fn number(t: &str) -> Option<u32> {
    match t.strip_prefix("0x").or_else(|| t.strip_prefix("0X")) {
        Some(h) => u32::from_str_radix(h, 16).ok(),
        None => t.parse().ok(),
    }
}

/// The `#define SCPT_<...> <number>` lines of a header: (name without `SCPT_`, number, comment).
fn defines(text: &str) -> Vec<(String, u32, String)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("#define SCPT_") else { continue };
        let mut parts = rest.splitn(2, char::is_whitespace);
        let name = parts.next().unwrap_or("");
        if name.contains('(') {
            continue; // a C helper macro
        }
        let rest = parts.next().unwrap_or("").trim();
        let (num, comment) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let Some(value) = number(num) else { continue };
        let note = comment.trim().trim_start_matches("/*").trim_end_matches("*/").trim().to_string();
        out.push((name.to_string(), value, note));
    }
    out
}

/// The names of a header; an error names a line that fits none of the forms.
fn parse(text: &str) -> Result<Vec<Name>, String> {
    let defs = defines(text);
    let mut out = Vec::new();
    for (name, value, note) in &defs {
        if let Some(n) = name.strip_prefix("FLAG_") {
            out.push(Name { lua: n.to_string(), what: What::Flag(*value), note: note.clone() });
        } else if let Some(n) = name.strip_prefix("SYS_") {
            out.push(Name { lua: n.to_string(), what: What::Sys(*value), note: note.clone() });
        }
    }
    for (name, value, note) in &defs {
        if name.starts_with("FLAG_") || name.starts_with("SYS_") {
            continue;
        }
        let sys = out.iter().find_map(|n| match n.what {
            What::Sys(i) if name.strip_prefix(&n.lua).is_some_and(|r| r.starts_with('_')) => Some(i),
            _ => None,
        });
        let Some(sys) = sys else { return Err(format!("SCPT_{name}: not SCPT_FLAG_, SCPT_SYS_ or a value of a named sys")) };
        out.push(Name { lua: name.clone(), what: What::Value { sys, value: *value }, note: note.clone() });
    }
    Ok(out)
}

pub fn all() -> &'static [Name] {
    static NAMES: OnceLock<Vec<Name>> = OnceLock::new();
    NAMES.get_or_init(|| parse(HEADER).unwrap_or_default())
}

pub fn by_lua(lua: &str) -> Option<&'static Name> {
    all().iter().find(|n| n.lua == lua)
}

pub fn flag(index: u32) -> Option<&'static str> {
    all().iter().find(|n| n.what == What::Flag(index)).map(|n| n.lua.as_str())
}

pub fn sys(index: u32) -> Option<&'static str> {
    all().iter().find(|n| n.what == What::Sys(index)).map(|n| n.lua.as_str())
}

/// The name of `value` as a value of system variable `sys`.
pub fn value(sys: u32, value: u32) -> Option<&'static str> {
    all().iter().find(|n| n.what == (What::Value { sys, value })).map(|n| n.lua.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sct::lua::{is_ident, op_names};

    #[test]
    fn the_header_reads() {
        let names = parse(HEADER).unwrap();
        assert!(names.contains(&Name { lua: "EVENT_LOCK".into(), what: What::Flag(0x43F), note: names[0].note.clone() }));
        assert_eq!(sys(15), Some("ARRIVAL"));
        assert_eq!(value(15, 10000), Some("ARRIVAL_FROM_BATTLE"));
        assert_eq!(defines(HEADER).len(), names.len(), "every SCPT_ number has a form");
    }

    #[test]
    fn names_are_unique_and_free() {
        for (k, n) in all().iter().enumerate() {
            assert!(is_ident(&n.lua), "{}", n.lua);
            assert!(!op_names().iter().any(|o| *o == n.lua), "{} is a command name", n.lua);
            assert!(all()[k + 1..].iter().all(|m| m.lua != n.lua), "{} twice", n.lua);
            let same = all().iter().filter(|m| m.what == n.what).count();
            assert_eq!(same, 1, "{:?} has two names", n.what);
        }
    }

    #[test]
    fn names_compile_to_their_numbers() {
        use crate::sct::{lua, lua_compile};
        let named = "version(2002, 6, 14, 0)\n::init::\nskip(1)\nflag_set(EVENT_LOCK)\n\
            if sys[ARRIVAL] == ARRIVAL_FROM_BATTLE and flag[EVENT_LOCK] == 1 then\n  sys[ARRIVAL] = ARRIVAL_FROM_SAVE\nelse\nend\n\
            switch(sys[ARRIVAL], {[ARRIVAL_FROM_BATTLE] = _a, default = _a})\n::_a::\nstop()\n";
        let numbers = "version(2002, 6, 14, 0)\n::init::\nskip(1)\nflag_set(0x43f)\n\
            if sys[15] == 10000 and flag[0x43f] == 1 then\n  sys[15] = 20000\nelse\nend\n\
            switch(sys[15], {[10000] = _a, default = _a})\n::_a::\nstop()\n";
        let a = lua::assemble(&lua_compile::compile(named).unwrap()).unwrap();
        let b = lua::assemble(&lua_compile::compile(numbers).unwrap()).unwrap();
        assert_eq!(a, b);
        // and the numbers come back as the names
        let text = lua::render(&lua::decompile(&b).unwrap().0, "t");
        for n in ["flag_set(EVENT_LOCK)", "sys[ARRIVAL] == ARRIVAL_FROM_BATTLE", "flag[EVENT_LOCK] == 1",
            "sys[ARRIVAL] = ARRIVAL_FROM_SAVE", "switch(sys[ARRIVAL], {[ARRIVAL_FROM_BATTLE] = _"] {
            assert!(text.contains(n), "{n} in\n{text}");
        }
        let err = lua_compile::compile("::init::\nflag_set(ARRIVAL)\nstop()\n").err().unwrap();
        assert!(err.contains("write sys[ARRIVAL]"), "{err}");
    }

    #[test]
    fn a_value_needs_its_sys() {
        assert!(parse("#define SCPT_SYS_A 1\n#define SCPT_A_X 2\n").is_ok());
        assert!(parse("#define SCPT_B_X 2\n").is_err());
    }
}
