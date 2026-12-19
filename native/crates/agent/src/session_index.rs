pub fn rank(query: &str, items: &[(String, String)]) -> Vec<usize> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return (0..items.len()).collect();
    }

    let tokens: Vec<&str> = q.split_whitespace().collect();
    let mut buckets: [Vec<usize>; 4] = std::array::from_fn(|_| Vec::new());

    for (i, (title, prompt)) in items.iter().enumerate() {
        let t = title.to_lowercase();
        let p = prompt.to_lowercase();

        if !tokens
            .iter()
            .copied()
            .all(|tok| t.contains(tok) || p.contains(tok))
        {
            continue;
        }

        let tt = t.trim();
        let bucket = if tt == q.as_str() {
            0
        } else if tt.starts_with(q.as_str()) {
            1
        } else if tokens.iter().copied().all(|tok| t.contains(tok)) {
            2
        } else {
            3
        };
        buckets[bucket].push(i);
    }

    buckets.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pair(a: &str, b: &str) -> (String, String) {
        (a.to_string(), b.to_string())
    }

    #[test]
    fn empty_query_returns_all_in_order() {
        let items = vec![pair("a", "x"), pair("b", "y"), pair("c", "z")];
        assert_eq!(rank("", &items), vec![0, 1, 2]);
        assert_eq!(rank("   ", &items), vec![0, 1, 2]);
    }

    #[test]
    fn ranks_exact_prefix_title_then_prompt_stably() {
        let items = vec![
            pair("Rust compiler", "fix borrow"),
            pair("rust", "intro"),
            pair("Python guide", "compare with rust"),
            pair("Rustacean", "community"),
            pair("The Rust compiler", "borrow"),
        ];
        assert_eq!(rank("RUST", &items), vec![1, 0, 3, 4, 2]);
    }

    #[test]
    fn query_tokens_are_anded_across_either_field() {
        let items = vec![
            pair("Compiler", "rust borrow"),
            pair("Compiler for Rust", ""),
            pair("Other", "rust"),
        ];
        assert_eq!(rank("rust compiler", &items), vec![1, 0]);
    }

    #[test]
    fn stable_within_same_bucket() {
        let items = vec![
            pair("Rust one", "p"),
            pair("Rust two", "q"),
            pair("Rust three", "r"),
        ];
        assert_eq!(rank("rust", &items), vec![0, 1, 2]);
    }
}
