//! The search of the browser build, where there is no ripgrep to start: the files of a folder are the ones the page
//! keeps (vfs), few and already in memory, so this walks them and matches each line itself. It reads no ignore
//! files and no globs: `TextSearchManager` tests every result against the query's includes and excludes anyway.
//! A PDF is searched by its text, a page a line, so a match's line is its page.

use std::path::{Path, PathBuf};

use regex::{Regex, RegexBuilder};

use crate::query::{PatternInfo, PreviewOptions};
use crate::ripgrep::Cancellation;
use crate::text_search::{Complete, SearchRange, TextSearchResult, text_search_match, utf16_len};

/// The files under `folder`, as paths relative to it with `/` between their names, in name order.
pub fn files(folder: &Path) -> Vec<String> {
    let mut found = Vec::new();
    walk(folder, "", &mut found);
    found
}

fn walk(folder: &Path, prefix: &str, found: &mut Vec<String>) {
    let mut entries: Vec<(String, bool)> = vfs::fs::read_dir(folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.file_type().is_ok_and(|kind| kind.is_dir())))
        .collect();
    entries.sort();
    for (name, is_dir) in entries {
        let relative = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        match is_dir {
            // ripgrep's `--hidden` still leaves `.git` to the excludes; here nothing else names it.
            true if name == ".git" => {}
            true => walk(&folder.join(&name), &relative, found),
            false => found.push(relative),
        }
    }
}

/// The pattern as the regex ripgrep would run: escaped unless it is one, between word boundaries for a word match.
fn regex(pattern: &PatternInfo) -> Result<Regex, String> {
    let text = if pattern.is_reg_exp { pattern.pattern.clone() } else { regex::escape(&pattern.pattern) };
    let text = if pattern.is_word_match { format!(r"\b(?:{text})\b") } else { text };
    RegexBuilder::new(&text).case_insensitive(!pattern.is_case_sensitive).build().map_err(|error| error.to_string())
}

/// The lines to search of a file: a PDF's pages, a text file's lines, nothing of another binary file.
fn lines(path: &Path, bytes: &[u8]) -> Vec<String> {
    if path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")) {
        return pdf_pages(bytes);
    }
    // ripgrep's own test of a binary file: a NUL byte.
    if bytes.contains(&0) {
        return Vec::new();
    }
    String::from_utf8_lossy(bytes).lines().map(str::to_owned).collect()
}

/// The text of each page of a PDF, its line breaks as spaces; a page whose text cannot be read is empty.
fn pdf_pages(bytes: &[u8]) -> Vec<String> {
    let Ok(document) = lopdf::Document::load_mem(bytes) else { return Vec::new() };
    document.get_pages().keys().map(|page| document.extract_text(&[*page]).unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ")).collect()
}

/// Searches the files under `folder`: `on_result` gets each line with matches, until it answers false.
pub fn search(pattern: &PatternInfo, folder: &Path, max_file_size: Option<u64>, preview: PreviewOptions, max_results: usize, cancellation: &Cancellation, on_result: &mut dyn FnMut(TextSearchResult) -> bool) -> Result<Complete, String> {
    let regex = regex(pattern)?;
    let mut count = 0;
    for relative_path in files(folder) {
        if cancellation.is_cancelled() {
            break;
        }
        let path: PathBuf = folder.join(&relative_path);
        let Ok(bytes) = vfs::fs::read(&path) else { continue };
        if max_file_size.is_some_and(|max| bytes.len() as u64 > max) && !path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("pdf")) {
            continue;
        }
        for (line_number, line) in lines(&path, &bytes).iter().enumerate() {
            let mut ranges = Vec::new();
            for found in regex.find_iter(line).filter(|found| !found.is_empty()) {
                if count == max_results {
                    break;
                }
                count += 1;
                ranges.push(SearchRange { start_line: line_number, start_column: utf16_len(&line[..found.start()]), end_line: line_number, end_column: utf16_len(&line[..found.end()]) });
            }
            if ranges.is_empty() {
                continue;
            }
            let (preview_text, ranges) = text_search_match(line, &ranges, preview);
            if !on_result(TextSearchResult::Match { relative_path: relative_path.clone(), preview_text, ranges }) || count == max_results {
                return Ok(Complete { limit_hit: count == max_results, messages: Vec::new() });
            }
        }
    }
    Ok(Complete::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pattern(text: &str) -> PatternInfo {
        PatternInfo { pattern: text.into(), ..PatternInfo::default() }
    }

    fn found(folder: &Path, pattern: &PatternInfo) -> Vec<(String, String, Vec<(usize, usize, usize)>)> {
        let mut results = Vec::new();
        let preview = PreviewOptions { match_lines: 1, chars_per_line: 1000 };
        search(pattern, folder, None, preview, 100, &Cancellation::default(), &mut |result| {
            if let TextSearchResult::Match { relative_path, preview_text, ranges } = result {
                results.push((relative_path, preview_text, ranges.iter().map(|range| (range.source.start_line, range.source.start_column, range.source.end_column)).collect()));
            }
            true
        })
        .expect("a pattern that compiles");
        results
    }

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("rscode-memory-search-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("sub/.git")).expect("a folder");
        std::fs::write(folder.join("a.txt"), "one\r\nTwo two\n").expect("a file");
        std::fs::write(folder.join("sub/b.txt"), "blå two\n").expect("a file");
        std::fs::write(folder.join("sub/.git/c.txt"), "two\n").expect("a file");
        std::fs::write(folder.join("d.bin"), b"two\0two").expect("a file");
        folder
    }

    #[test]
    fn finds_each_line_s_matches_in_the_text_files_of_the_folder() {
        let folder = folder("lines");
        assert_eq!(files(&folder), ["a.txt", "d.bin", "sub/b.txt"]);
        assert_eq!(found(&folder, &pattern("two")), [("a.txt".into(), "Two two".into(), vec![(1, 0, 3), (1, 4, 7)]), ("sub/b.txt".into(), "blå two".into(), vec![(0, 4, 7)])]);
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn follows_the_pattern_s_case_word_and_regex_options() {
        let folder = folder("options");
        let paths = |pattern: &PatternInfo| found(&folder, pattern).into_iter().map(|(path, _, ranges)| (path, ranges.len())).collect::<Vec<_>>();
        assert_eq!(paths(&PatternInfo { is_case_sensitive: true, ..pattern("Two") }), [("a.txt".to_string(), 1)]);
        assert_eq!(paths(&PatternInfo { is_word_match: true, ..pattern("tw") }), []);
        assert_eq!(paths(&PatternInfo { is_reg_exp: true, ..pattern("^o.e$") }), [("a.txt".to_string(), 1)]);
        assert_eq!(paths(&pattern("o.e")), []);
        assert!(search(&PatternInfo { is_reg_exp: true, ..pattern("(") }, &folder, None, PreviewOptions { match_lines: 1, chars_per_line: 10 }, 1, &Cancellation::default(), &mut |_| true).is_err());
        let _ = std::fs::remove_dir_all(folder);
    }

    #[test]
    fn stops_at_the_result_limit() {
        let folder = folder("limit");
        let mut lines = 0;
        let complete = search(&pattern("two"), &folder, None, PreviewOptions { match_lines: 1, chars_per_line: 10 }, 2, &Cancellation::default(), &mut |_| {
            lines += 1;
            true
        });
        assert_eq!((complete, lines), (Ok(Complete { limit_hit: true, messages: Vec::new() }), 1));
        let _ = std::fs::remove_dir_all(folder);
    }
}
