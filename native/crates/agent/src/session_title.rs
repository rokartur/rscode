fn is_bidi(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{206A}'..='\u{206F}')
}

fn clean(s: &str) -> String {
    let mut out = String::new();
    let mut pending_space = false;
    for c in s.chars() {
        if is_bidi(c) {
            continue;
        }
        if c.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
            continue;
        }
        if c.is_control() {
            continue;
        }
        if pending_space {
            out.push(' ');
            pending_space = false;
        }
        out.push(c);
    }
    out
}

fn fence_char(t: &str) -> Option<char> {
    let bt = char::from(96);
    for c in [bt, '~'] {
        if t.chars().take_while(|&x| x == c).count() >= 3 {
            return Some(c);
        }
    }
    None
}

fn is_fence(t: &str, c: char) -> bool {
    t.chars().take_while(|&x| x == c).count() >= 3
}

fn strip_heading(t: &str) -> &str {
    let n = t.chars().take_while(|&c| c == '#').count();
    if n == 0 || n > 6 {
        return t;
    }
    let rest = &t[n..];
    if rest.is_empty() || rest.chars().next().is_some_and(|c| c.is_whitespace()) {
        rest.trim_start()
    } else {
        t
    }
}

fn truncate64(s: &str) -> String {
    if s.chars().count() <= 64 {
        return s.to_string();
    }
    let mut out: String = s.chars().take(63).collect();
    out.push('…');
    out
}

pub fn title(prompt: &str) -> String {
    let mut in_fence: Option<char> = None;
    for raw in prompt.lines() {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        if let Some(fc) = in_fence {
            if is_fence(t, fc) {
                in_fence = None;
            }
            continue;
        }
        if let Some(fc) = fence_char(t) {
            in_fence = Some(fc);
            continue;
        }
        let cleaned = clean(t);
        if cleaned.is_empty() {
            continue;
        }
        let text = strip_heading(&cleaned);
        if text.is_empty() {
            continue;
        }
        return truncate64(text);
    }
    "New Chat".to_string()
}

pub fn matches(title: &str, query: &str) -> bool {
    let title = title.to_lowercase();
    query
        .split_whitespace()
        .all(|term| title.contains(&term.to_lowercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic_title() {
        assert_eq!(title("  Hello   world\t"), "Hello world");
        assert_eq!(title("A\tB"), "A B");
        assert_eq!(title(""), "New Chat");
        assert_eq!(title("  \n\t\n"), "New Chat");
    }

    #[test]
    fn headings() {
        assert_eq!(title("## Fix login\nmore"), "Fix login");
        assert_eq!(title("###"), "New Chat");
    }

    #[test]
    fn fences() {
        let f = char::from(96).to_string().repeat(3);
        let p = format!("{f}rust\nfn main() {{}}\n{f}\nActual   title");
        assert_eq!(title(&p), "Actual title");
        let only = format!("{f}\ncode\n{f}");
        assert_eq!(title(&only), "New Chat");
    }

    #[test]
    fn strips_control_and_bidi() {
        assert_eq!(title("A\u{0007}\u{202E}B\u{200F} C"), "AB C");
        assert_eq!(title("x\u{2066}y\u{2069}z"), "xyz");
    }

    #[test]
    fn truncation() {
        let t = title(&"a".repeat(70));
        assert_eq!(t.chars().count(), 64);
        assert!(t.ends_with('…'));
        let exact = title(&"b".repeat(64));
        assert_eq!(exact.chars().count(), 64);
        assert!(!exact.ends_with('…'));
    }

    #[test]
    fn matching() {
        assert!(matches("Fix Login Bug", "login  BUG"));
        assert!(!matches("Fix Login", "login crash"));
        assert!(matches("Anything", ""));
    }
}
