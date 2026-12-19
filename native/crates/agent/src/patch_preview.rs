use serde_json::Value;

#[derive(Clone, PartialEq, Eq)]
struct Line {
    text: String,
    newline: bool,
}

fn split_lines(s: &str) -> Vec<Line> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, byte) in s.bytes().enumerate() {
        if byte == b'\n' {
            out.push(Line {
                text: s[start..i].to_owned(),
                newline: true,
            });
            start = i + 1;
        }
    }
    if start < s.len() {
        out.push(Line {
            text: s[start..].to_owned(),
            newline: false,
        });
    }
    out
}

fn escape_controls(s: &str) -> String {
    let mut out = String::new();
    for ch in s.chars() {
        match ch {
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\0' => out.push_str("\\0"),
            c if c.is_control() => {
                use std::fmt::Write;
                let _ = write!(out, "\\u{{{:x}}}", c as u32);
            }
            c => out.push(c),
        }
    }
    out
}

fn render(out: &mut String, prefix: &str, line: &Line) {
    out.push_str(prefix);
    out.push_str(&escape_controls(&line.text));
    if !line.newline {
        out.push_str(" \\ No newline at end of file");
    }
    out.push('\n');
}

fn field<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn edit_preview(args: &Value) -> String {
    let path = field(args, "path");
    let old = field(args, "old_text");
    let new = field(args, "new_text");
    let a = split_lines(old);
    let b = split_lines(new);

    let mut pre = 0;
    while pre < a.len() && pre < b.len() && a[pre] == b[pre] {
        pre += 1;
    }
    let mut suf = 0;
    while suf < a.len() - pre && suf < b.len() - pre && a[a.len() - 1 - suf] == b[b.len() - 1 - suf]
    {
        suf += 1;
    }

    let mut out = String::new();
    out.push_str(if old.is_empty() { "create " } else { "edit " });
    out.push_str(&escape_controls(path));
    out.push('\n');

    for line in &a[..pre] {
        render(&mut out, "  ", line);
    }
    for line in &a[pre..a.len() - suf] {
        render(&mut out, "- ", line);
    }
    for line in &b[pre..b.len() - suf] {
        render(&mut out, "+ ", line);
    }
    for line in &a[a.len() - suf..] {
        render(&mut out, "  ", line);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn replace_with_context() {
        let got = edit_preview(&json!({
            "path": "src/a.rs",
            "old_text": "a\nb\nc\n",
            "new_text": "a\nB\nc\n"
        }));
        assert_eq!(got, "edit src/a.rs\n  a\n- b\n+ B\n  c\n");
    }

    #[test]
    fn create_marks_added_lines_and_no_newline() {
        let got = edit_preview(&json!({
            "path": "notes.txt",
            "old_text": "",
            "new_text": "x\ny"
        }));
        assert_eq!(
            got,
            "create notes.txt\n+ x\n+ y \\ No newline at end of file\n"
        );
    }

    #[test]
    fn final_newline_change_is_visible() {
        let got = edit_preview(&json!({
            "path": "f",
            "old_text": "x\n",
            "new_text": "x"
        }));
        assert_eq!(got, "edit f\n- x\n+ x \\ No newline at end of file\n");
    }

    #[test]
    fn escapes_controls_but_keeps_line_breaks_and_blank_lines() {
        let got = edit_preview(&json!({
            "path": "f",
            "old_text": "\n",
            "new_text": "\t\n"
        }));
        assert_eq!(got, "edit f\n- \n+ \\t\n");
    }

    #[test]
    fn identical_text_is_all_context() {
        let got = edit_preview(&json!({
            "path": "p",
            "old_text": "a\nb",
            "new_text": "a\nb"
        }));
        assert_eq!(got, "edit p\n  a\n  b \\ No newline at end of file\n");
    }
}
