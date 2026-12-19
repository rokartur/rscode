use std::io::{self, Read};

pub fn capture(
    mut input: impl Read,
    limit: usize,
    mut on_chunk: impl FnMut(&str),
) -> io::Result<(String, bool)> {
    let mut out = String::new();
    let mut pending = Vec::new();
    let mut buf = [0u8; 8192];
    let (mut capped, mut truncated) = (false, false);
    loop {
        let n = match input.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if capped {
            continue;
        }
        pending.extend_from_slice(&buf[..n]);
        let mut i = 0;
        while i < pending.len() {
            match std::str::from_utf8(&pending[i..]) {
                Ok(s) => {
                    if !emit(&mut out, limit, s, &mut on_chunk) {
                        capped = true;
                        truncated = true;
                        break;
                    }
                    i = pending.len();
                }
                Err(e) => {
                    let v = e.valid_up_to();
                    if v > 0 {
                        let s = std::str::from_utf8(&pending[i..i + v]).unwrap();
                        if !emit(&mut out, limit, s, &mut on_chunk) {
                            capped = true;
                            truncated = true;
                            break;
                        }
                        i += v;
                    }
                    match e.error_len() {
                        Some(k) => {
                            if !emit(&mut out, limit, "\u{FFFD}", &mut on_chunk) {
                                capped = true;
                                truncated = true;
                                break;
                            }
                            i += k;
                        }
                        None => break,
                    }
                }
            }
        }
        if capped {
            pending.clear();
        } else if i > 0 {
            pending.drain(..i);
        }
    }
    if !capped && !pending.is_empty() && !emit(&mut out, limit, "\u{FFFD}", &mut on_chunk) {
        truncated = true;
    }
    Ok((out, truncated))
}

fn emit(out: &mut String, limit: usize, s: &str, on_chunk: &mut impl FnMut(&str)) -> bool {
    let rem = limit.saturating_sub(out.len());
    if s.len() <= rem {
        if !s.is_empty() {
            out.push_str(s);
            on_chunk(s);
        }
        return true;
    }
    let mut fit = 0;
    for (i, ch) in s.char_indices() {
        let end = i + ch.len_utf8();
        if end > rem {
            break;
        }
        fit = end;
    }
    if fit > 0 {
        let p = &s[..fit];
        out.push_str(p);
        on_chunk(p);
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, rc::Rc};
    struct Chunks {
        c: Vec<Vec<u8>>,
        i: usize,
        o: usize,
        seen: Rc<Cell<usize>>,
        int: bool,
    }
    impl Chunks {
        fn new(c: Vec<Vec<u8>>) -> (Self, Rc<Cell<usize>>) {
            let seen = Rc::new(Cell::new(0));
            (
                Self {
                    c,
                    i: 0,
                    o: 0,
                    seen: seen.clone(),
                    int: false,
                },
                seen,
            )
        }
        fn interrupted(mut self) -> Self {
            self.int = true;
            self
        }
    }
    impl Read for Chunks {
        fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
            if self.int {
                self.int = false;
                return Err(io::Error::new(io::ErrorKind::Interrupted, "x"));
            }
            while self.i < self.c.len() && self.o >= self.c[self.i].len() {
                self.i += 1;
                self.o = 0;
            }
            if self.i >= self.c.len() {
                return Ok(0);
            }
            let n = (self.c[self.i].len() - self.o).min(b.len());
            b[..n].copy_from_slice(&self.c[self.i][self.o..self.o + n]);
            self.o += n;
            self.seen.set(self.seen.get() + n);
            Ok(n)
        }
    }
    fn go(d: &[u8], mask: u32, limit: usize) -> (String, bool, String, usize) {
        let (mut c, mut s) = (Vec::new(), 0);
        for i in 1..d.len() {
            if mask & (1u32 << (i - 1)) != 0 {
                c.push(d[s..i].to_vec());
                s = i;
            }
        }
        c.push(d[s..].to_vec());
        let (r, seen) = Chunks::new(c);
        let mut cb = String::new();
        let (out, tr) = capture(r, limit, |x| cb.push_str(x)).unwrap();
        (out, tr, cb, seen.get())
    }
    #[test]
    fn valid_boundaries() {
        let d = "aé€😀中".as_bytes();
        let exp = String::from_utf8(d.to_vec()).unwrap();
        for m in 0..(1u32 << (d.len() - 1)) {
            let (out, tr, cb, seen) = go(d, m, usize::MAX);
            assert_eq!(
                (out.as_str(), tr, cb.as_str(), seen),
                (exp.as_str(), false, exp.as_str(), d.len())
            );
        }
    }
    #[test]
    fn invalid_boundaries() {
        let d = b"a\xff\xe2\x82A\xf0\x9f\x98\xac\xc3";
        let exp = String::from_utf8_lossy(d).into_owned();
        for m in 0..(1u32 << (d.len() - 1)) {
            let (out, tr, cb, seen) = go(d, m, usize::MAX);
            assert_eq!(
                (out.as_str(), tr, cb.as_str(), seen),
                (exp.as_str(), false, exp.as_str(), d.len()),
                "mask {m}"
            );
        }
    }
    #[test]
    fn limits_and_drain() {
        let d = "aé€😀b".as_bytes();
        for (lim, exp, tr) in [
            (0usize, "", true),
            (1, "a", true),
            (2, "a", true),
            (3, "aé", true),
            (5, "aé", true),
            (6, "aé€", true),
            (9, "aé€", true),
            (10, "aé€😀", true),
            (11, "aé€😀b", false),
            (12, "aé€😀b", false),
        ] {
            let (out, t, cb, seen) = go(d, u32::MAX, lim);
            assert_eq!(
                (out.as_str(), t, cb.as_str(), seen),
                (exp, tr, exp, d.len()),
                "lim {lim}"
            );
        }
    }
    #[test]
    fn interrupted_and_callback() {
        let (r, _) = Chunks::new(vec![b"h\xc3".to_vec(), b"\xa9!".to_vec()]);
        let mut cb = String::new();
        let (out, tr) = capture(r.interrupted(), 100, |s| cb.push_str(s)).unwrap();
        assert_eq!((out.as_str(), tr, cb.as_str()), ("hé!", false, "hé!"));
        assert_eq!(
            capture(&b""[..], 0, |_| {}).unwrap(),
            (String::new(), false)
        );
    }
}
