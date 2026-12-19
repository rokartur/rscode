use std::string::String;

fn is_untrusted_id(id: &str) -> bool {
    id.starts_with("session-public-")
}

fn parse_query(query: &str) -> (String, bool, bool) {
    let mut want_trusted = false;
    let mut want_untrusted = false;
    let mut kept = Vec::new();
    let mut removed = false;

    for token in query.split_whitespace() {
        match token {
            "is:trusted" => {
                want_trusted = true;
                removed = true;
            }
            "is:untrusted" => {
                want_untrusted = true;
                removed = true;
            }
            _ => kept.push(token),
        }
    }

    if removed {
        (kept.join(" "), want_trusted, want_untrusted)
    } else {
        (query.to_owned(), false, false)
    }
}

fn allow(ids: &[String], idx: usize, want_trusted: bool, want_untrusted: bool) -> bool {
    if !want_trusted && !want_untrusted {
        return true;
    }
    let Some(id) = ids.get(idx).map(String::as_str) else {
        return false;
    };
    let untrusted = is_untrusted_id(id);
    (!want_trusted || !untrusted) && (!want_untrusted || untrusted)
}

fn apply_filters(
    ranked: Vec<usize>,
    ids: &[String],
    want_trusted: bool,
    want_untrusted: bool,
) -> Vec<usize> {
    if !want_trusted && !want_untrusted {
        return ranked;
    }
    ranked
        .into_iter()
        .filter(|&i| allow(ids, i, want_trusted, want_untrusted))
        .collect()
}

pub fn filter(items: &[(String, String)], ids: &[String], query: &str) -> Vec<usize> {
    let (clean, want_trusted, want_untrusted) = parse_query(query);
    let ranked = crate::session_index::rank(&clean, items);
    apply_filters(ranked, ids, want_trusted, want_untrusted)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ids() -> Vec<String> {
        vec![
            "session-public-abc".to_string(),
            "session-private-123".to_string(),
        ]
    }

    #[test]
    fn parses_and_strips_known_filters() {
        assert_eq!(
            parse_query("alpha  beta"),
            ("alpha  beta".to_string(), false, false)
        );
        assert_eq!(
            parse_query("alpha is:trusted beta is:untrusted"),
            ("alpha beta".to_string(), true, true)
        );
        assert_eq!(
            parse_query("is:trusted"),
            (String::new(), true, false)
        );
        assert_eq!(
            parse_query("is:trustedness"),
            ("is:trustedness".to_string(), false, false)
        );
    }

    #[test]
    fn filters_ranked_indices_by_id_prefix() {
        let ids = sample_ids();
        assert_eq!(
            apply_filters(vec![0, 1], &ids, false, false),
            vec![0, 1]
        );
        assert_eq!(
            apply_filters(vec![0, 1], &ids, true, false),
            vec![1]
        );
        assert_eq!(
            apply_filters(vec![1, 0], &ids, false, true),
            vec![0]
        );
        assert!(apply_filters(vec![0, 1], &ids, true, true).is_empty());
    }

    #[test]
    fn missing_ids_are_neither_trusted_nor_untrusted() {
        let ids = vec!["session-public-1".to_string()];
        assert!(
            apply_filters(vec![0, 1], &ids, true, false).is_empty()
        );
        assert_eq!(
            apply_filters(vec![0, 1], &ids, false, true),
            vec![0]
        );
    }
}
