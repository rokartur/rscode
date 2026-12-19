use serde_json::{Value, json};

// `status` is the raw two-byte XY field: X = index, Y = work tree.
// Rename/copy records in -z format are: `XY dest\0original\0`.
pub fn parse_status(bytes: &[u8]) -> Result<Value, String> {
    const LIMIT: usize = 250;

    if bytes.is_empty() {
        return Ok(json!({"changes": [], "truncated": false}));
    }
    if bytes.last() != Some(&0) {
        return Err("input must be NUL-terminated".into());
    }

    let mut parts: Vec<&[u8]> = bytes.split(|&b| b == 0).collect();
    if parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }

    let mut changes = Vec::new();
    let mut total = 0usize;
    let mut i = 0usize;

    while i < parts.len() {
        let token = parts[i];
        if token.len() < 4 {
            return Err(format!("short record at {i}"));
        }

        let (x, y) = (token[0], token[1]);
        if token[2] != b' ' {
            return Err(format!("missing separator at {i}"));
        }
        validate_xy(x, y)?;

        let path = decode(&token[3..])?;
        let needs_original = matches!(x, b'R' | b'C') || matches!(y, b'R' | b'C');
        let original_path = if needs_original {
            i += 1;
            let orig = parts
                .get(i)
                .ok_or_else(|| "missing original path".to_string())?;
            Some(decode(orig)?)
        } else {
            None
        };

        total += 1;
        if changes.len() < LIMIT {
            changes.push(json!({
                "path": path,
                "original_path": original_path,
                "status": format!("{}{}", x as char, y as char),
            }));
        }
        i += 1;
    }

    Ok(json!({
        "changes": changes,
        "truncated": total > LIMIT,
    }))
}

fn decode(bytes: &[u8]) -> Result<String, String> {
    if bytes.is_empty() {
        return Err("empty path".into());
    }
    std::str::from_utf8(bytes)
        .map(str::to_owned)
        .map_err(|_| "path is not valid UTF-8".to_string())
}

fn validate_xy(x: u8, y: u8) -> Result<(), String> {
    if x == b'?' || y == b'?' {
        return if x == b'?' && y == b'?' {
            Ok(())
        } else {
            Err("invalid untracked status".into())
        };
    }
    if x == b'!' || y == b'!' {
        return Err("ignored entries are not supported".into());
    }

    const VALID: &[u8] = b" MTADRCU";
    if !VALID.contains(&x) || !VALID.contains(&y) {
        return Err(format!("invalid status flags {}{}", x as char, y as char));
    }
    if x == b' ' && y == b' ' {
        return Err("empty status".into());
    }

    let conflict = matches!(
        (x, y),
        (b'D', b'D')
            | (b'A', b'U')
            | (b'U', b'D')
            | (b'U', b'A')
            | (b'D', b'U')
            | (b'A', b'A')
            | (b'U', b'U')
    );
    if (x == b'U' || y == b'U') && !conflict {
        return Err("invalid conflict status".into());
    }
    if matches!(x, b'R' | b'C') && matches!(y, b'R' | b'C') {
        return Err("multiple rename/copy flags".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_and_basic() {
        let v = parse_status(b"").unwrap();
        assert_eq!(v["changes"].as_array().unwrap().len(), 0);
        assert_eq!(v["truncated"].as_bool(), Some(false));

        let input = b"?? new file\nname\0 M src/a b.rs\0D  deleted\0 D work deleted\0R  new name\0old name\0C  copy\0orig\0UU conflict\0DD both deleted\0";
        let v = parse_status(input).unwrap();
        let c = v["changes"].as_array().unwrap();
        assert_eq!(c.len(), 8);

        assert_eq!(c[0]["path"].as_str(), Some("new file\nname"));
        assert_eq!(c[0]["status"].as_str(), Some("??"));
        assert!(c[0]["original_path"].is_null());

        assert_eq!(c[1]["path"].as_str(), Some("src/a b.rs"));
        assert_eq!(c[1]["status"].as_str(), Some(" M"));
        assert_eq!(c[2]["status"].as_str(), Some("D "));
        assert_eq!(c[3]["status"].as_str(), Some(" D"));

        assert_eq!(c[4]["path"].as_str(), Some("new name"));
        assert_eq!(c[4]["original_path"].as_str(), Some("old name"));
        assert_eq!(c[4]["status"].as_str(), Some("R "));

        assert_eq!(c[5]["path"].as_str(), Some("copy"));
        assert_eq!(c[5]["original_path"].as_str(), Some("orig"));
        assert_eq!(c[5]["status"].as_str(), Some("C "));

        assert_eq!(c[6]["status"].as_str(), Some("UU"));
        assert_eq!(c[7]["status"].as_str(), Some("DD"));
        assert_eq!(v["truncated"].as_bool(), Some(false));
    }

    #[test]
    fn rename_with_worktree_edit() {
        let v = parse_status(b"RM staged-new\0staged-old\0").unwrap();
        let c = v["changes"].as_array().unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0]["status"].as_str(), Some("RM"));
        assert_eq!(c[0]["path"].as_str(), Some("staged-new"));
        assert_eq!(c[0]["original_path"].as_str(), Some("staged-old"));
    }

    #[test]
    fn truncation_and_malformed() {
        let mut s = String::new();
        for i in 0..251 {
            s.push_str(&format!("?? f{i}\0"));
        }
        let v = parse_status(s.as_bytes()).unwrap();
        assert_eq!(v["changes"].as_array().unwrap().len(), 250);
        assert_eq!(v["truncated"].as_bool(), Some(true));

        assert!(parse_status(b"?? no-nul").is_err());
        assert!(parse_status(b"?? ok\0\0").is_err());
        assert!(parse_status(b"X? bad\0").is_err());
        assert!(parse_status(b"R  only\0").is_err());
        assert!(parse_status(b"?? \0").is_err());
        assert!(parse_status(b"!! ignored\0").is_err());
        assert!(parse_status(b"UU a\0").is_ok());
        assert!(parse_status(b"DD a\0").is_ok());
        assert!(parse_status(b"?? \xff\0").is_err());
    }
}
