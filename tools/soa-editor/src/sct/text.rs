//! Message text and names, decoded for display only.
//!
//! Text bytes are ASCII with 0x7F as the space, plus Shift-JIS for symbols such as the 《》 brackets of a
//! speaker name. Control sequences: `\h(name)` speaker header, `\n` line break, `\e` and `\c` markers
//! (meaning not yet established), other `\x` kept as markers.

/// Bytes from a byte address up to (not including) the first NUL.
pub fn bytes_at(words: &[u32], addr: usize) -> Vec<u8> {
    let mut out = Vec::new();
    let mut a = addr;
    while a / 4 < words.len() {
        let b = words[a / 4].to_be_bytes()[a % 4];
        if b == 0 {
            break;
        }
        out.push(b);
        a += 1;
    }
    out
}

pub fn decode(bytes: &[u8]) -> String {
    let spaced: Vec<u8> = bytes.iter().map(|&c| if c == 0x7F { b' ' } else { c }).collect();
    let (s, _) = encoding_rs::SHIFT_JIS.decode_without_bom_handling(&spaced);
    s.into_owned()
}

#[derive(Default, Debug, Clone)]
pub struct Dialogue {
    pub speaker: Option<String>,
    pub lines: Vec<String>,
    /// Control markers in order of appearance, e.g. "e", "c".
    pub markers: Vec<String>,
}

pub fn dialogue(s: &str) -> Dialogue {
    let mut d = Dialogue::default();
    let mut line = String::new();
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            line.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => d.lines.push(std::mem::take(&mut line)),
            Some('h') if chars.peek() == Some(&'(') => {
                chars.next();
                let mut name = String::new();
                for c in chars.by_ref() {
                    if c == ')' {
                        break;
                    }
                    name.push(c);
                }
                d.speaker = Some(name.trim_matches(|c| matches!(c, '【' | '】' | '《' | '》' | '「' | '」')).to_string());
            }
            Some(other) => {
                d.markers.push(other.to_string());
                if other != 'e' && other != 'c' && other != 'h' {
                    line.push_str(&format!("⟨{other}⟩"));
                }
            }
            None => {}
        }
    }
    if !line.is_empty() || d.lines.is_empty() {
        d.lines.push(line);
    }
    d
}

/// The decoded text of the text block an instruction pointer refers to, if it is one.
pub fn text_block(an: &super::Analysis, words: &[u32], addr: u32) -> Option<Dialogue> {
    let k = addr as usize / 4;
    if !addr.is_multiple_of(4) {
        return None;
    }
    let (first, _) = an.instrs.get(&k)?.text?;
    Some(dialogue(&decode(&bytes_at(words, first * 4))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speaker_lines_and_markers() {
        let raw = b"\\h(\x81\x79Ann\x81\x7a)Hi\x7fthere\\nBye\\e";
        let d = dialogue(&decode(raw));
        assert_eq!(d.speaker.as_deref(), Some("Ann"));
        assert_eq!(d.lines, vec!["Hi there".to_string(), "Bye".to_string()]);
        assert_eq!(d.markers, vec!["e".to_string()]);
    }
}
