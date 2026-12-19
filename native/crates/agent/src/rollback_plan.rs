use serde_json::{Value, json};

pub fn inverse(args: &Value, before: &str, after: &str) -> Result<Value, String> {
    let obj = args
        .as_object()
        .ok_or_else(|| "args must be a JSON object".to_string())?;
    for key in obj.keys() {
        if !matches!(key.as_str(), "path" | "old_text" | "new_text") {
            return Err(format!("unexpected argument: {key}"));
        }
    }
    let path = obj
        .get("path")
        .and_then(Value::as_str)
        .ok_or("path must be a string")?;
    let old_text = obj
        .get("old_text")
        .and_then(Value::as_str)
        .ok_or("old_text must be a string")?;
    let new_text = obj
        .get("new_text")
        .and_then(Value::as_str)
        .ok_or("new_text must be a string")?;

    if path.is_empty() {
        return Err("empty path".into());
    }
    if old_text.is_empty() {
        return Err("empty old_text (creation is not invertible)".into());
    }
    if new_text.is_empty() {
        return Err("empty new_text (deletion is not invertible)".into());
    }
    if before.is_empty() {
        return Err("empty before content".into());
    }
    if after.is_empty() {
        return Err("empty after content".into());
    }
    if old_text == new_text {
        return Err("no change".into());
    }

    let needle = old_text.as_bytes();
    let hay = before.as_bytes();
    let mut count = 0usize;
    let mut first = None;
    if hay.len() >= needle.len() {
        for (i, window) in hay.windows(needle.len()).enumerate() {
            if window == needle {
                count += 1;
                if first.is_none() {
                    first = Some(i);
                }
                if count > 1 {
                    return Err("ambiguous old_text in before".into());
                }
            }
        }
    }
    let idx = first.ok_or("old_text not found in before")?;
    let end = idx + old_text.len();
    let expected = format!("{}{}{}", &before[..idx], new_text, &before[end..]);
    if expected != after {
        return Err("conflict: replacement does not produce after".into());
    }

    Ok(json!({
        "path": path,
        "old_text": after,
        "new_text": before,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn a(p: &str, o: &str, n: &str) -> Value {
        json!({"path": p, "old_text": o, "new_text": n})
    }

    #[test]
    fn basic_success() {
        let out = inverse(
            &a("src/main.rs", "foo", "bar"),
            "let foo = 1;",
            "let bar = 1;",
        )
        .unwrap();
        assert_eq!(
            out,
            json!({
                "path": "src/main.rs",
                "old_text": "let bar = 1;",
                "new_text": "let foo = 1;"
            })
        );
    }

    #[test]
    fn unicode_success() {
        let out = inverse(&a("文件.txt", "🌍", "世界"), "你好，🌍！", "你好，世界！").unwrap();
        assert_eq!(out["path"], "文件.txt");
        assert_eq!(out["old_text"], "你好，世界！");
        assert_eq!(out["new_text"], "你好，🌍！");
        assert!(inverse(&a("f", "é", "e"), "café", "cafe").is_ok());
        assert!(inverse(&a("f", "🌍", "x"), "🌍🌍", "x🌍").is_err());
    }

    #[test]
    fn rejects_empty_creation_deletion() {
        assert!(inverse(&a("f", "", "x"), "a", "ax").is_err());
        assert!(inverse(&a("f", "a", ""), "a", "").is_err());
        assert!(inverse(&a("f", "a", "b"), "", "b").is_err());
        assert!(inverse(&a("f", "a", "b"), "a", "").is_err());
        assert!(inverse(&a("", "a", "b"), "a", "b").is_err());
    }

    #[test]
    fn rejects_conflicts_absent_ambiguity_noop() {
        assert!(inverse(&a("f", "a", "b"), "ac", "dd").is_err());
        assert!(inverse(&a("f", "z", "b"), "ac", "ac").is_err());
        assert!(inverse(&a("f", "a", "b"), "aa", "ba").is_err());
        assert!(inverse(&a("f", "aa", "b"), "aaa", "ba").is_err());
        assert!(inverse(&a("f", "a", "a"), "a", "a").is_err());
    }

    #[test]
    fn rejects_bad_args() {
        assert!(inverse(&json!([]), "a", "b").is_err());
        assert!(inverse(&json!({"path": "f", "old_text": "a"}), "a", "b").is_err());
        assert!(
            inverse(
                &json!({"path": "f", "old_text": "a", "new_text": 3}),
                "a",
                "b"
            )
            .is_err()
        );
        assert!(
            inverse(
                &json!({"path": "f", "old_text": "a", "new_text": "b", "x": 1}),
                "a",
                "b"
            )
            .is_err()
        );
    }
}
