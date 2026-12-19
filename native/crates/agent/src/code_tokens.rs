#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind { Plain, Keyword, Comment, Literal, Number }

struct Spec { kw: &'static [&'static str], lit: &'static [&'static str], lc: &'static [&'static str], block: bool, quotes: &'static [u8], rust_char: bool, triple: bool }
const RUST_KW: &[&str] = &["as","async","await","break","const","continue","crate","dyn","else","enum","extern","fn","for","if","impl","in","let","loop","match","mod","move","mut","pub","ref","return","self","Self","static","struct","super","trait","type","unsafe","use","where","while"];
const JS_KW: &[&str] = &["var","let","const","function","return","if","else","for","while","do","switch","case","default","break","continue","new","delete","typeof","instanceof","in","of","this","class","extends","super","import","export","from","as","async","await","try","catch","finally","throw","yield","void","static","get","set","with","debugger"];
const TS_KW: &[&str] = &["var","let","const","function","return","if","else","for","while","do","switch","case","default","break","continue","new","delete","typeof","instanceof","in","of","this","class","extends","super","import","export","from","as","async","await","try","catch","finally","throw","yield","void","static","get","set","interface","type","enum","implements","declare","namespace","abstract","readonly","public","private","protected","keyof","infer","is","satisfies","any","unknown","never","bigint","symbol","string","number","boolean"];
const PY_KW: &[&str] = &["and","as","assert","async","await","break","class","continue","def","del","elif","else","except","finally","for","from","global","if","import","in","is","lambda","nonlocal","not","or","pass","raise","return","try","while","with","yield","match","case"];
const JS_LIT: &[&str] = &["true","false","null","undefined","NaN","Infinity"];

fn spec(lang: &str) -> Spec {
    match lang.to_ascii_lowercase().as_str() {
        "rust" | "rs" => Spec { kw: RUST_KW, lit: &["true", "false"], lc: &["//"], block: true, quotes: &[b'"', b'\''], rust_char: true, triple: false },
        "js" | "javascript" | "jsx" => Spec { kw: JS_KW, lit: JS_LIT, lc: &["//"], block: true, quotes: &[b'"', b'\'', b'`'], rust_char: false, triple: false },
        "ts" | "typescript" | "tsx" => Spec { kw: TS_KW, lit: JS_LIT, lc: &["//"], block: true, quotes: &[b'"', b'\'', b'`'], rust_char: false, triple: false },
        "py" | "python" => Spec { kw: PY_KW, lit: &["True", "False", "None"], lc: &["#"], block: false, quotes: &[b'"', b'\''], rust_char: false, triple: true },
        "json" => Spec { kw: &[], lit: &["true", "false", "null"], lc: &[], block: false, quotes: &[b'"'], rust_char: false, triple: false },
        _ => Spec { kw: &[], lit: JS_LIT, lc: &["//"], block: false, quotes: &[b'"', b'\''], rust_char: false, triple: false },
    }
}

pub fn tokens(line: &str, lang: &str) -> Vec<(Kind, String)> {
    let sp = spec(lang);
    let b = line.as_bytes();
    let n = b.len();
    let mut out: Vec<(Kind, String)> = Vec::new();
    let mut i = 0;
    while i < n {
        let c = b[i];
        if c.is_ascii_whitespace() {
            let s = i;
            while i < n && b[i].is_ascii_whitespace() { i += 1; }
            push(&mut out, Kind::Plain, &line[s..i]);
        } else if sp.lc.iter().any(|p| line[i..].starts_with(*p)) {
            push(&mut out, Kind::Comment, &line[i..]);
            break;
        } else if sp.block && line[i..].starts_with("/*") {
            let end = line[i + 2..].find("*/").map_or(n, |k| i + k + 4);
            push(&mut out, Kind::Comment, &line[i..end]);
            i = end;
        } else if sp.quotes.contains(&c) {
            if sp.rust_char && c == b'\'' {
                match rust_char_lit(line, i) {
                    Some(end) => { push(&mut out, Kind::Literal, &line[i..end]); i = end; }
                    None => { push(&mut out, Kind::Plain, "'"); i += 1; }
                }
            } else {
                let end = scan_string(b, i, c, sp.triple);
                push(&mut out, Kind::Literal, &line[i..end]);
                i = end;
            }
        } else if c.is_ascii_alphabetic() || c == b'_' || c == b'$' {
            let s = i;
            while i < n && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'$') { i += 1; }
            let w = &line[s..i];
            let k = if sp.kw.contains(&w) { Kind::Keyword } else if sp.lit.contains(&w) { Kind::Literal } else { Kind::Plain };
            push(&mut out, k, w);
        } else if c.is_ascii_digit() {
            let end = scan_number(b, i);
            push(&mut out, Kind::Number, &line[i..end]);
            i = end;
        } else {
            let end = (i + utf8_len(c)).min(n);
            push(&mut out, Kind::Plain, &line[i..end]);
            i = end;
        }
    }
    out
}

fn push(out: &mut Vec<(Kind, String)>, k: Kind, s: &str) {
    if s.is_empty() { return; }
    match out.last_mut() {
        Some((lk, ls)) if *lk == k => ls.push_str(s),
        _ => out.push((k, s.to_owned())),
    }
}
fn utf8_len(c: u8) -> usize {
    match c { 0..=0x7f => 1, 0xc0..=0xdf => 2, 0xe0..=0xef => 3, 0xf0..=0xf7 => 4, _ => 1 }
}
fn rust_char_lit(line: &str, i: usize) -> Option<usize> {
    let b = line.as_bytes();
    let n = b.len();
    if i + 1 >= n { return None; }
    if b[i + 1] == b'\\' {
        let mut j = i + 2;
        if j < n && (b[j] == b'u' || b[j] == b'x') {
            while j < n && b[j] != b'\'' && j - i < 12 { j += 1; }
        } else {
            j += 1;
        }
        return (j < n && b[j] == b'\'').then_some(j + 1);
    }
    let ch = line[i + 1..].chars().next()?;
    let q = i + 1 + ch.len_utf8();
    (q < n && b[q] == b'\'').then_some(q + 1)
}
fn scan_string(b: &[u8], i: usize, q: u8, triple: bool) -> usize {
    let n = b.len();
    if triple && i + 2 < n && b[i + 1] == q && b[i + 2] == q {
        let mut j = i + 3;
        while j + 2 < n {
            if b[j] == b'\\' { j += 2; continue; }
            if b[j] == q && b[j + 1] == q && b[j + 2] == q { return j + 3; }
            j += 1;
        }
        return n;
    }
    let mut j = i + 1;
    while j < n {
        if b[j] == b'\\' { j += 2; continue; }
        if b[j] == q { return j + 1; }
        j += 1;
    }
    n
}
fn scan_number(b: &[u8], i: usize) -> usize {
    let n = b.len();
    let hex = i + 1 < n && b[i] == b'0' && matches!(b[i + 1], b'x' | b'X' | b'o' | b'O' | b'b' | b'B');
    let mut j = i;
    while j < n {
        let c = b[j];
        if c.is_ascii_alphanumeric() || c == b'_' {
            j += if !hex && (c == b'e' || c == b'E') && j + 1 < n && (b[j + 1] == b'+' || b[j + 1] == b'-') { 2 } else { 1 };
        } else if c == b'.' && j + 1 < n && b[j + 1].is_ascii_digit() {
            j += 1;
        } else {
            break;
        }
    }
    j
}

#[cfg(test)]
mod tests {
    use super::*;
    fn joined(line: &str, lang: &str) -> String { tokens(line, lang).into_iter().map(|(_, t)| t).collect() }
    #[test]
    fn preserves_every_byte() {
        let samples = ["", "  hi  ", "let x = \"héllo\"; // ok", "/* a */ b = 1.5e3;", "k: [1, true, null]", "fn f<'a>(x: &'a str) -> char { 'x' }", "s = \"\"\"a \"b\" c\"\"\" # t", "x = `t ${y} // no`; // yes", "let s = \"unterminated", "π_λ + 1"];
        for lang in ["rust", "js", "ts", "python", "json", "unknown"] {
            for s in samples { assert_eq!(joined(s, lang), s, "{lang}: {s:?}"); }
        }
    }
    #[test]
    fn rust_tokens() {
        assert_eq!(tokens("let s = \"a // b\"; // c", "rust"), vec![(Kind::Keyword, "let".into()), (Kind::Plain, " s = ".into()), (Kind::Literal, "\"a // b\"".into()), (Kind::Plain, "; ".into()), (Kind::Comment, "// c".into())]);
        assert_eq!(tokens("let x = 0..10;", "rust").iter().map(|(k, _)| *k).collect::<Vec<_>>(), [Kind::Keyword, Kind::Plain, Kind::Number, Kind::Plain, Kind::Number, Kind::Plain]);
        assert_eq!(tokens("fn f<'a>(x: &'a str) -> char { 'x' } /* end", "rust").iter().filter(|(k, _)| *k == Kind::Literal).cloned().collect::<Vec<_>>(), vec![(Kind::Literal, "'x'".into())]);
        assert_eq!(tokens("a /* b", "rust").last().unwrap().0, Kind::Comment);
    }
    #[test]
    fn other_languages() {
        assert_eq!(tokens("const t = `a ${b} // no`; // yes", "ts").into_iter().filter(|(k, _)| *k == Kind::Comment || *k == Kind::Literal).collect::<Vec<_>>(), vec![(Kind::Literal, "`a ${b} // no`".into()), (Kind::Comment, "// yes".into())]);
        assert_eq!(tokens("x = True # c", "python"), vec![(Kind::Plain, "x = ".into()), (Kind::Literal, "True".into()), (Kind::Plain, " ".into()), (Kind::Comment, "# c".into())]);
        assert_eq!(tokens("s = \"\"\"a \"b\" c\"\"\" # t", "python").into_iter().filter(|(k, _)| *k == Kind::Literal).map(|(_, t)| t).collect::<Vec<_>>(), vec!["\"\"\"a \"b\" c\"\"\"".to_string()]);
        let t = tokens("{\"a\": 1, \"b\": [true, null]}", "json");
        assert_eq!(t.iter().filter(|(k, _)| *k == Kind::Number).count(), 1);
        assert_eq!(t.iter().filter(|(k, _)| *k == Kind::Literal).count(), 4);
        assert!(tokens("", "rust").is_empty());
    }
}
