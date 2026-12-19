use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    Bold,
    Code,
}

pub fn inline(input: &str) -> (String, Vec<(Range<usize>, Style)>) {
    let b = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut styles = Vec::new();
    let mut i = 0;

    while i < b.len() {
        if b[i] == b'*' && i + 1 < b.len() && b[i + 1] == b'*' {
            let mut j = i + 2;
            let mut close = None;
            while j + 1 < b.len() {
                if b[j] == b'*' && b[j + 1] == b'*' {
                    close = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(c) = close {
                let start = out.len();
                out.push_str(&input[i + 2..c]);
                if out.len() > start {
                    styles.push((start..out.len(), Style::Bold));
                }
                i = c + 2;
            } else {
                out.push_str("**");
                i += 2;
            }
        } else if b[i] == b'`' {
            let mut j = i + 1;
            let mut close = None;
            while j < b.len() {
                if b[j] == b'`' {
                    close = Some(j);
                    break;
                }
                j += 1;
            }
            if let Some(c) = close {
                let start = out.len();
                out.push_str(&input[i + 1..c]);
                if out.len() > start {
                    styles.push((start..out.len(), Style::Code));
                }
                i = c + 1;
            } else {
                out.push('`');
                i += 1;
            }
        } else {
            let start = i;
            i += 1;
            while i < b.len() && b[i] != b'*' && b[i] != b'`' {
                i += 1;
            }
            out.push_str(&input[start..i]);
        }
    }

    (out, styles)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn basic() {
        let (s, st) = inline("hi **bold** and `code`!");
        assert_eq!(s, "hi bold and code!");
        assert_eq!(st, vec![(3..7, Style::Bold), (12..16, Style::Code)]);
    }

    #[test]
    fn unmatched() {
        let (s, st) = inline("**a `b");
        assert_eq!(s, "**a `b");
        assert!(st.is_empty());
    }

    #[test]
    fn utf8() {
        let (s, st) = inline("**héllo**");
        assert_eq!(s, "héllo");
        assert_eq!(st, vec![(0..6, Style::Bold)]);
    }

    #[test]
    fn code_prevents_bold() {
        let (s, st) = inline("`**a**`");
        assert_eq!(s, "**a**");
        assert_eq!(st, vec![(0..5, Style::Code)]);
    }

    #[test]
    fn bold_with_backticks_raw() {
        let (s, st) = inline("**a `b` c**");
        assert_eq!(s, "a `b` c");
        assert_eq!(st, vec![(0..7, Style::Bold)]);
    }

    #[test]
    fn empty_delims() {
        let (s, st) = inline("****``");
        assert_eq!(s, "");
        assert!(st.is_empty());
    }
}
