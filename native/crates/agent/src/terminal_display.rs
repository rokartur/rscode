pub fn sanitize(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < text.len() {
        let c = next_char(text, i).unwrap();
        match c {
            '\x1b' => i = consume_escape(text, i + 1),
            '\u{009b}' => i = consume_csi(text, i + c.len_utf8()),
            '\u{009d}' => i = consume_string(text, i + c.len_utf8(), true),
            '\u{0090}' | '\u{0098}' | '\u{009e}' | '\u{009f}' => {
                i = consume_string(text, i + c.len_utf8(), false)
            }
            '\r' if text.as_bytes().get(i + 1) == Some(&b'\n') => {
                out.push_str("\r\n");
                i += 2;
            }
            '\r' => {
                out.push('\n');
                i += 1;
            }
            '\n' | '\t' => {
                out.push(c);
                i += c.len_utf8();
            }
            c if is_bidi(c) || c.is_control() => i += c.len_utf8(),
            c => {
                out.push(c);
                i += c.len_utf8();
            }
        }
    }
    out
}

fn consume_escape(text: &str, mut i: usize) -> usize {
    let Some(c) = next_char(text, i) else {
        return i;
    };
    match c {
        '[' => consume_csi(text, i + 1),
        ']' => consume_string(text, i + 1, true),
        'P' | 'X' | '^' | '_' => consume_string(text, i + 1, false),
        '\\' => i + 1,
        '\u{009b}' => consume_csi(text, i + c.len_utf8()),
        '\u{009d}' => consume_string(text, i + c.len_utf8(), true),
        '\u{0090}' | '\u{0098}' | '\u{009e}' | '\u{009f}' => {
            consume_string(text, i + c.len_utf8(), false)
        }
        _ => {
            if c.is_ascii() && (0x20..=0x2f).contains(&(c as u8)) {
                i += 1;
                while let Some(x) = next_char(text, i) {
                    if x.is_ascii() && (0x20..=0x2f).contains(&(x as u8)) {
                        i += 1;
                    } else {
                        break;
                    }
                }
            }
            if let Some(x) = next_char(text, i) {
                if x.is_ascii() && (0x30..=0x7e).contains(&(x as u8)) {
                    return i + 1;
                }
            }
            i
        }
    }
}

fn consume_csi(text: &str, mut i: usize) -> usize {
    while let Some(c) = next_char(text, i) {
        if !c.is_ascii() {
            return i;
        }
        let b = c as u8;
        if (0x30..=0x3f).contains(&b) || (0x20..=0x2f).contains(&b) {
            i += 1;
            continue;
        }
        if (0x40..=0x7e).contains(&b) {
            return i + 1;
        }
        return i;
    }
    i
}

fn consume_string(text: &str, mut i: usize, bel_terminates: bool) -> usize {
    while let Some(c) = next_char(text, i) {
        if bel_terminates && c == '\x07' {
            return i + 1;
        }
        if c == '\u{009c}' {
            return i + c.len_utf8();
        }
        if c == '\x1b' {
            let j = i + 1;
            if next_char(text, j) == Some('\\') {
                return j + 1;
            }
            i = j;
            continue;
        }
        i += c.len_utf8();
    }
    i
}

fn is_bidi(c: char) -> bool {
    matches!(
        c,
        '\u{061c}'
            | '\u{200e}'
            | '\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2066}'..='\u{2069}'
            | '\u{206a}'..='\u{206f}'
    )
}

fn next_char(text: &str, i: usize) -> Option<char> {
    text.get(i..)?.chars().next()
}

#[cfg(test)]
mod tests {
    use super::sanitize;

    #[test]
    fn strips_csi_and_controls() {
        let s = "a\x1b[31mred\x1b[0m\u{009b}2Kb\x00\x7fc";
        assert_eq!(sanitize(s), "aredbc");
    }

    #[test]
    fn strips_osc_hyperlinks_and_other_strings() {
        let s = "see \x1b]8;;https://e.test\x07link\x1b]8;;\x07 now\x1b]0;title\x1b\\!";
        assert_eq!(sanitize(s), "see link now!");
        assert_eq!(sanitize("\u{009d}0;t\u{009c}ok\u{009d}x\x07tail"), "oktail");
        assert_eq!(sanitize("a\x1bPfoo\x1b\\b\x1b_apc\x1b\\c"), "abc");
    }

    #[test]
    fn preserves_unicode_lines_and_tabs() {
        let s = "héllo\t世界 🦀\r\nnext\nend";
        assert_eq!(sanitize(s), s);
    }

    #[test]
    fn handles_standalone_cr_and_crlf() {
        assert_eq!(sanitize("10%\r20%\r100%\n"), "10%\n20%\n100%\n");
        assert_eq!(sanitize("a\r\nb\rc"), "a\r\nb\nc");
    }

    #[test]
    fn removes_bidi_controls() {
        let s = "a\u{202e}b\u{2066}c\u{200f}d\u{061c}e\u{2067}f";
        assert_eq!(sanitize(s), "abcdef");
    }

    #[test]
    fn malformed_escapes_stay_linear_and_preserve_text() {
        assert_eq!(sanitize("a\x1b[31"), "a");
        assert_eq!(sanitize("a\x1b[\u{4e16}b"), "a世b");
        assert_eq!(sanitize("a\x1b(\u{754c}b"), "a界b");
        assert_eq!(sanitize("ok\x1b]unterminated"), "ok");
        assert_eq!(sanitize("a\x1bXfoo\x1b\\b"), "ab");
        assert_eq!(sanitize("\x1b\u{4e16}"), "世");
        assert_eq!(sanitize("\x1b"), "");
    }
}
