//! Pair adjacent removals and additions without copying the patch text.
pub(super) type Row = [Option<usize>; 2];

pub(super) fn rows(lines: &[String], git: bool) -> Vec<Row> {
    let mut result = Vec::new();
    let mut in_body = !git;
    let mut pending = 0;
    for (i, line) in lines.iter().enumerate() {
        if line.starts_with("diff --git ") {
            in_body = false;
        }
        if line.starts_with("@@ ") {
            in_body = true;
        }
        match line.as_bytes().first() {
            Some(b'-') if in_body => {
                result.push([Some(i), None]);
            }
            Some(b'+') if in_body => {
                if pending < result.len() {
                    result[pending][1] = Some(i);
                } else {
                    result.push([None, Some(i)]);
                }
                pending += 1;
            }
            _ => {
                result.push([Some(i), Some(i)]);
                pending = result.len();
            }
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unequal_runs_do_not_shift_context() {
        let lines = ["-a", "-b", "+c", " same", "+d", "+e", " end"].map(String::from);
        assert_eq!(
            rows(&lines, false),
            vec![
                [Some(0), Some(2)],
                [Some(1), None],
                [Some(3), Some(3)],
                [None, Some(4)],
                [None, Some(5)],
                [Some(6), Some(6)]
            ]
        );
    }
    #[test]
    fn git_headers_are_not_edits() {
        let lines = [
            "--- a/file",
            "+++ b/file",
            "@@ -1 +1 @@",
            "--- old",
            "+++ new",
        ]
        .map(String::from);
        assert_eq!(
            rows(&lines, true),
            vec![[Some(0); 2], [Some(1); 2], [Some(2); 2], [Some(3), Some(4)]]
        );
    }
}
