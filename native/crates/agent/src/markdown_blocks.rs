#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Heading(String),
    Text(String),
    Code(String, String),
    Quote(String),
    Bullet(String),
}

fn fence_start(line: &str) -> Option<(char, usize, &str)> {
    let b = line.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i] == b' ' && i < 3 {
        i += 1;
    }
    if i < b.len() && b[i] == b' ' {
        return None;
    }
    let c = *b.get(i)?;
    let ch = match c {
        96 => char::from(96),
        b'~' => '~',
        _ => return None,
    };
    let mut j = i;
    while j < b.len() && b[j] == c {
        j += 1;
    }
    let n = j - i;
    if n < 3 {
        return None;
    }
    Some((ch, n, &line[j..]))
}

fn heading(line: &str) -> Option<String> {
    let s = line.trim_start();
    let n = s.bytes().take_while(|&b| b == b'#').count();
    if n == 0 || n > 6 {
        return None;
    }
    let rest = &s[n..];
    if !rest.is_empty() && !rest.chars().next().unwrap().is_whitespace() {
        return None;
    }
    let mut t = rest.trim();
    let h = t.bytes().rev().take_while(|&b| b == b'#').count();
    if h > 0 {
        let before = &t[..t.len() - h];
        if before.is_empty() || before.chars().last().unwrap().is_whitespace() {
            t = before.trim_end();
        }
    }
    Some(t.to_string())
}

fn quote(line: &str) -> Option<String> {
    let s = line.trim_start();
    let r = s.strip_prefix('>')?;
    Some(r.strip_prefix(' ').unwrap_or(r).to_string())
}

fn bullet(line: &str) -> Option<String> {
    let s = line.trim_start();
    let mut it = s.chars();
    let m = it.next()?;
    if !matches!(m, '-' | '*' | '+') {
        return None;
    }
    let r = it.as_str();
    if r.is_empty() {
        return Some(String::new());
    }
    if r.chars().next()?.is_whitespace() {
        Some(r.trim_start().to_string())
    } else {
        None
    }
}

fn flush(out: &mut Vec<Block>, buf: &mut Vec<String>) {
    if !buf.is_empty() {
        out.push(Block::Text(buf.join("\n")));
        buf.clear();
    }
}

pub fn parse(input: &str) -> Vec<Block> {
    let lines: Vec<&str> = input.lines().collect();
    let mut out = Vec::new();
    let mut text = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        if let Some((fc, n, rest)) = fence_start(line) {
            flush(&mut out, &mut text);
            let lang = rest.trim().split_whitespace().next().unwrap_or("").to_string();
            let mut body = Vec::new();
            i += 1;
            while i < lines.len() {
                let l = lines[i];
                if let Some((c2, n2, r2)) = fence_start(l) {
                    if c2 == fc && n2 >= n && r2.trim().is_empty() {
                        i += 1;
                        break;
                    }
                }
                body.push(l);
                i += 1;
            }
            out.push(Block::Code(lang, body.join("\n")));
            continue;
        }
        if line.trim().is_empty() {
            flush(&mut out, &mut text);
        } else if let Some(h) = heading(line) {
            flush(&mut out, &mut text);
            out.push(Block::Heading(h));
        } else if let Some(q) = quote(line) {
            flush(&mut out, &mut text);
            out.push(Block::Quote(q));
        } else if let Some(b) = bullet(line) {
            flush(&mut out, &mut text);
            out.push(Block::Bullet(b));
        } else {
            text.push(line.to_string());
        }
        i += 1;
    }
    flush(&mut out, &mut text);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks() {
        let s = "# Title\n\nHello\nworld\n\n> quote\n- one\n* two\n+ three";
        assert_eq!(parse(s), vec![
            Block::Heading("Title".into()),
            Block::Text("Hello\nworld".into()),
            Block::Quote("quote".into()),
            Block::Bullet("one".into()),
            Block::Bullet("two".into()),
            Block::Bullet("three".into()),
        ]);
    }

    #[test]
    fn fences() {
        let f = char::from(96).to_string().repeat(3);
        let s = format!("{f}rust\n    let x = 1;\n\n{f}\n~~~\na\n  b\n~~~");
        assert_eq!(parse(&s), vec![
            Block::Code("rust".into(), "    let x = 1;\n".into()),
            Block::Code("".into(), "a\n  b".into()),
        ]);
    }

    #[test]
    fn unclosed_and_paragraphs() {
        let f = "~".repeat(3);
        let s = format!("{f}py\nx\n  y");
        assert_eq!(parse(&s), vec![Block::Code("py".into(), "x\n  y".into())]);
        assert_eq!(parse("a\nb\n\nc"), vec![
            Block::Text("a\nb".into()),
            Block::Text("c".into()),
        ]);
    }

    #[test]
    fn headings() {
        assert_eq!(parse("### Hi ###\n# C#"), vec![
            Block::Heading("Hi".into()),
            Block::Heading("C#".into()),
        ]);
    }

    #[test]
    fn empty() {
        assert!(parse("\n\n").is_empty());
    }
}
