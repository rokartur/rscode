pub fn propose(before: Option<&str>, old: &str, new: &str, limit: usize) -> Result<String, String> {
    match before {
        None => {
            if !old.is_empty() {
                return Err("old must be empty when creating a new file".into());
            }
            if new.len() > limit {
                return Err("result exceeds byte limit".into());
            }
            Ok(new.to_owned())
        }
        Some(before) => {
            if old.is_empty() {
                return Err("old must be nonempty for an existing file".into());
            }

            // match_indices has the same non-overlapping semantics as str::matches.
            let mut matches = before.match_indices(old);
            let (idx, _) = matches
                .next()
                .ok_or_else(|| "old text not found".to_string())?;
            if matches.next().is_some() {
                return Err("old text is ambiguous".into());
            }

            let result_len = before
                .len()
                .checked_sub(old.len())
                .and_then(|n| n.checked_add(new.len()))
                .ok_or_else(|| "result size overflow".to_string())?;
            if result_len > limit {
                return Err("result exceeds byte limit".into());
            }

            let mut out = String::with_capacity(result_len);
            out.push_str(&before[..idx]);
            out.push_str(new);
            out.push_str(&before[idx + old.len()..]);
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::propose;

    #[test]
    fn creates_absent_file() {
        assert_eq!(propose(None, "", "hi", 2).unwrap(), "hi");
        assert!(propose(None, "", "hi", 1).is_err());
        assert!(propose(None, "x", "hi", 10).is_err());
        assert_eq!(propose(None, "", "", 0).unwrap(), "");
    }

    #[test]
    fn rejects_empty_old_for_existing_file() {
        assert!(propose(Some("abc"), "", "x", 10).is_err());
    }

    #[test]
    fn ambiguous_and_missing_old() {
        assert!(propose(Some("a a"), "a", "b", 10).is_err());
        assert!(propose(Some("abc"), "x", "y", 10).is_err());
        assert!(propose(Some("aaaa"), "aa", "b", 10).is_err());

        // str::matches is non-overlapping: "aaa" contains one match of "aa".
        assert_eq!(propose(Some("aaa"), "aa", "X", 10).unwrap(), "Xa");
    }

    #[test]
    fn utf8_and_byte_cap() {
        assert_eq!(propose(Some("aé"), "é", "🙂🙂", 9).unwrap(), "a🙂🙂");
        assert!(propose(Some("aé"), "é", "🙂🙂", 8).is_err());
    }

    #[test]
    fn crlf_is_preserved() {
        let before = "alpha\r\nold value\r\nomega\r\n";
        let got = propose(Some(before), "old value", "new value", before.len()).unwrap();
        assert_eq!(got, "alpha\r\nnew value\r\nomega\r\n");

        let before = "head\r\nkeep\r\n";
        let got = propose(Some(before), "head\r\n", "HEAD\r\n", before.len()).unwrap();
        assert_eq!(got, "HEAD\r\nkeep\r\n");
    }

    #[test]
    fn preserves_surrounding_lines() {
        let before = "one\ntwo\nthree\nfour\n";
        let got = propose(Some(before), "two\nthree", "TWO\nTHREE", before.len()).unwrap();
        assert_eq!(got, "one\nTWO\nTHREE\nfour\n");
        assert!(propose(Some(before), "two\nthree", "TWO\nTHREE", before.len() - 1).is_err());
    }
}
