use serde_json::Value;
use std::collections::HashSet;

const MAX_BODY: usize = 2 * 1024 * 1024;
const MAX_NAME: usize = 256;
const MAX_MODELS: usize = 512;

pub fn parse_models(body: &str) -> Result<Vec<String>, String> {
    if body.len() > MAX_BODY {
        return Err(format!("body exceeds {MAX_BODY} bytes"));
    }
    let root: Value = serde_json::from_str(body).map_err(|e| format!("invalid json: {e}"))?;
    let data = root
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| "missing data array".to_owned())?;
    let mut out = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for (i, item) in data.iter().enumerate() {
        let raw = item
            .get("id")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("data[{i}].id must be a string"))?;
        let id = raw.trim();
        if id.is_empty() {
            return Err(format!("data[{i}].id is empty"));
        }
        if id.len() > MAX_NAME {
            return Err(format!("data[{i}].id exceeds {MAX_NAME} bytes"));
        }
        if !id.chars().all(|c| c.is_ascii_graphic()) {
            return Err(format!("data[{i}].id has invalid/control characters"));
        }
        if seen.insert(id) {
            if out.len() == MAX_MODELS {
                return Err(format!("more than {MAX_MODELS} models"));
            }
            out.push(id.to_owned());
        }
    }
    if out.is_empty() {
        return Err("no models".to_owned());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_trims_dedups_and_preserves_order() {
        let body = r#"{"data":[{"id":"  a  "},{"id":"b"},{"id":"a"},{"id":"c/d:e"}]}"#;
        assert_eq!(parse_models(body).unwrap(), vec!["a", "b", "c/d:e"]);
    }

    #[test]
    fn rejects_invalid_payloads_and_names() {
        let bad = [
            "{",
            r#"{"data":{}}"#,
            r#"{"data":[{"id":1}]}"#,
            r#"{"data":[{"id":"ok"},{"id":"bad\nname"}]}"#,
            r#"{"data":[{"id":"bad name"}]}"#,
            r#"{"data":[{"id":"caf\u00e9"}]}"#,
            r#"{"data":[{"id":"   "}]}"#,
            r#"{"data":[]}"#,
            r#"{"data":[{"nope":"x"}]}"#,
        ];
        for b in bad {
            assert!(parse_models(b).is_err(), "expected error: {b}");
        }
    }

    #[test]
    fn enforces_name_and_body_limits() {
        let too_long = format!(r#"{{"data":[{{"id":"{}"}}]}}"#, "a".repeat(257));
        assert!(parse_models(&too_long).is_err());
        let exact = format!(r#"{{"data":[{{"id":"{}"}}]}}"#, "a".repeat(256));
        assert!(parse_models(&exact).is_ok());
        let huge = " ".repeat(MAX_BODY + 1);
        assert!(parse_models(&huge).is_err());
    }

    #[test]
    fn enforces_model_cap() {
        let make = |n: usize| {
            let items: Vec<String> = (0..n).map(|i| format!(r#"{{"id":"m{i}"}}"#)).collect();
            format!(r#"{{"data":[{}]}}"#, items.join(","))
        };
        assert_eq!(parse_models(&make(512)).unwrap().len(), 512);
        assert!(parse_models(&make(513)).is_err());
    }
}
