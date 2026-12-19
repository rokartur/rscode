use std::collections::HashSet;
use url::Url;

const MAX_RESULTS: usize = 20;
const MAX_TITLE_CHARS: usize = 300;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
}

pub trait SearchProvider {
    fn request(&self, query: &str) -> Result<Url, String>;
    fn parse(&self, html: &str) -> Result<Vec<SearchResult>, String>;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Startpage;

impl Startpage {
    pub const BASE: &'static str = "https://www.startpage.com/sp/search";

    pub fn new() -> Self {
        Self
    }
}

impl SearchProvider for Startpage {
    fn request(&self, query: &str) -> Result<Url, String> {
        let mut url =
            Url::parse(Self::BASE).map_err(|e| format!("invalid startpage base url: {e}"))?;
        url.query_pairs_mut().append_pair("query", query);
        Ok(url)
    }

    fn parse(&self, html: &str) -> Result<Vec<SearchResult>, String> {
        if is_challenge_page(html) {
            return Err("startpage returned a challenge or unavailable page".to_string());
        }
        Ok(extract_results(html))
    }
}

fn is_challenge_page(html: &str) -> bool {
    let lower = html.to_ascii_lowercase();
    const MARKERS: &[&str] = &[
        "unusual traffic",
        "verify you are a human",
        "verify you're human",
        "prove you are human",
        "are you a robot",
        "captcha",
        "human verification",
        "checking your browser",
        "challenge-platform",
        "cf-chl",
        "cf_chl",
        "access denied",
    ];
    MARKERS.iter().any(|marker| lower.contains(*marker))
}

fn extract_results(html: &str) -> Vec<SearchResult> {
    let bytes = html.as_bytes();
    let mut results = Vec::new();
    let mut seen = HashSet::new();
    let mut i = 0;

    while i + 1 < bytes.len() && results.len() < MAX_RESULTS {
        if bytes[i] == b'<' && (bytes[i + 1] == b'a' || bytes[i + 1] == b'A') {
            let after = bytes.get(i + 2).copied();
            let is_anchor = matches!(after, Some(b) if b.is_ascii_whitespace() || b == b'>');
            if is_anchor {
                if let Some(tag_end) = find_tag_end(html, i + 2) {
                    let tag = &html[i..=tag_end];
                    if is_result_anchor(tag) {
                        if let Some(href) = attr_value(tag, "href") {
                            let href = decode_entities(&href);
                            if let Ok(url) = Url::parse(href.trim()) {
                                let supported = matches!(url.scheme(), "http" | "https")
                                    && url.host_str().is_some();
                                if supported {
                                    if let Some(close) = find_ci(&html[tag_end + 1..], "</a>")
                                        .map(|off| tag_end + 1 + off)
                                    {
                                        let title = normalize_text(&html[tag_end + 1..close]);
                                        let key = url.as_str().to_string();
                                        if !title.is_empty() && seen.insert(key) {
                                            results.push(SearchResult {
                                                title: truncate_chars(&title, MAX_TITLE_CHARS),
                                                url: url.to_string(),
                                            });
                                        }
                                        i = close + 4;
                                        continue;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }

    results
}

fn is_result_anchor(tag: &str) -> bool {
    attr_value(tag, "class").is_some_and(|class| {
        class
            .split_whitespace()
            .any(|token| token == "result-link" || token == "w-gl__result-title")
    })
}

fn attr_value(tag: &str, name: &str) -> Option<String> {
    let bytes = tag.as_bytes();
    let mut i = 0;

    if i < bytes.len() && bytes[i] == b'<' {
        i += 1;
    }
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/'
    {
        i += 1;
    }

    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] == b'>' {
            break;
        }

        let name_start = i;
        while i < bytes.len()
            && !bytes[i].is_ascii_whitespace()
            && bytes[i] != b'='
            && bytes[i] != b'>'
            && bytes[i] != b'/'
        {
            i += 1;
        }
        let attr_name = &tag[name_start..i];

        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }

        let mut value = None;
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() {
                let quote = bytes[i];
                if quote == b'"' || quote == b'\'' {
                    i += 1;
                    let value_start = i;
                    while i < bytes.len() && bytes[i] != quote {
                        i += 1;
                    }
                    value = Some(tag[value_start..i].to_string());
                    if i < bytes.len() {
                        i += 1;
                    }
                } else {
                    let value_start = i;
                    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                        i += 1;
                    }
                    value = Some(tag[value_start..i].to_string());
                }
            }
        }

        if attr_name.eq_ignore_ascii_case(name) {
            return value;
        }
        if i == name_start {
            i += 1;
        }
    }

    None
}

fn find_tag_end(html: &str, from: usize) -> Option<usize> {
    let bytes = html.as_bytes();
    let mut quote = None;
    let mut i = from;

    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == q {
                    quote = None;
                }
            }
            None => {
                if b == b'"' || b == b'\'' {
                    quote = Some(b);
                } else if b == b'>' {
                    return Some(i);
                }
            }
        }
        i += 1;
    }

    None
}

fn find_ci(haystack: &str, needle: &str) -> Option<usize> {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() || h.len() < n.len() {
        return None;
    }
    (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].eq_ignore_ascii_case(n))
}

fn normalize_text(html: &str) -> String {
    let stripped = strip_tags(html);
    let decoded = decode_entities(&stripped);
    decoded.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn strip_tags(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'<' {
            if input[i..].starts_with("<!--") {
                if let Some(end) = input[i + 4..].find("-->") {
                    i = i + 4 + end + 3;
                    continue;
                }
            }
            if let Some(end) = find_tag_end(input, i + 1) {
                i = end + 1;
                continue;
            }
            out.push('<');
            i += 1;
            continue;
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

pub(crate) fn decode_entities(input: &str) -> String {
    if !input.contains('&') {
        return input.to_string();
    }

    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'&' {
            if let Some(semi_rel) = input[i + 1..].find(';') {
                if semi_rel > 0 && semi_rel <= 12 {
                    let entity = &input[i + 1..i + 1 + semi_rel];
                    if let Some(ch) = decode_entity(entity) {
                        out.push(ch);
                        i += semi_rel + 2;
                        continue;
                    }
                }
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }

    out
}

fn decode_entity(entity: &str) -> Option<char> {
    if let Some(rest) = entity.strip_prefix('#') {
        let (radix, digits) =
            if let Some(hex) = rest.strip_prefix('x').or_else(|| rest.strip_prefix('X')) {
                (16, hex)
            } else {
                (10, rest)
            };
        return u32::from_str_radix(digits, radix)
            .ok()
            .and_then(char::from_u32);
    }
    match entity.to_ascii_lowercase().as_str() {
        "amp" => Some('&'),
        "lt" => Some('<'),
        "gt" => Some('>'),
        "quot" => Some('"'),
        "apos" => Some('\''),
        "nbsp" => Some(' '),
        "ndash" => Some('\u{2013}'),
        "mdash" => Some('\u{2014}'),
        "hellip" => Some('\u{2026}'),
        "copy" => Some('\u{00a9}'),
        "lsquo" => Some('\u{2018}'),
        "rsquo" => Some('\u{2019}'),
        "ldquo" => Some('\u{201c}'),
        "rdquo" => Some('\u{201d}'),
        _ => None,
    }
}

fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars().take(max).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startpage_request_encodes_query() {
        let url = Startpage.request("rust & url").expect("request url");
        assert_eq!(url.scheme(), "https");
        assert_eq!(url.host_str(), Some("www.startpage.com"));
        assert_eq!(url.path(), "/sp/search");
        let pairs: Vec<(String, String)> = url
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(pairs, vec![("query".to_string(), "rust & url".to_string())]);
        assert!(
            url.as_str().contains("query=rust+%26+url")
                || url.as_str().contains("query=rust%20%26%20url")
        );
    }

    #[test]
    fn parse_extracts_dedupes_and_filters() {
        let html = r#"
        <html><body>
          <div class="w-gl__result">
            <a class="w-gl__result-title result-link" href="https://example.com/a?x=1&amp;y=2">Rust <b>lang</b> &amp; tools</a>
          </div>
          <a class="result-link" href='https://example.org/b'>Second&nbsp;result &#39;quoted&#39;</a>
          <a class="result-link" href="https://example.com/a?x=1&amp;y=2">Duplicate</a>
          <a class="result-link" href="javascript:alert(1)">Bad scheme</a>
          <a class="result-link" href="ftp://example.net/file">FTP</a>
          <a class="result-link" href="/sp/redirect?x=1">Relative</a>
          <a class="result-link" href="https://example.net/c"></a>
          <a class="other-link" href="https://ignored.test/">Ignored</a>
          <article href="https://not-anchor.test/">Not an anchor</article>
        </body></html>
        "#;

        let results = Startpage.parse(html).expect("parse results");
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].title, "Rust lang & tools");
        assert_eq!(results[0].url, "https://example.com/a?x=1&y=2");
        assert_eq!(results[1].title, "Second result 'quoted'");
        assert_eq!(results[1].url, "https://example.org/b");
    }

    #[test]
    fn parse_bounds_result_count() {
        let mut html = String::from("<html>");
        for i in 0..(MAX_RESULTS + 7) {
            html.push_str(&format!(
                "<a class=\"result-link\" href=\"https://example.com/{i}\">Result {i}</a>"
            ));
        }
        html.push_str("</html>");

        let results = Startpage.parse(&html).expect("parse results");
        assert_eq!(results.len(), MAX_RESULTS);
        assert_eq!(results[0].url, "https://example.com/0");
    }

    #[test]
    fn long_titles_are_bounded() {
        let long = "x".repeat(MAX_TITLE_CHARS + 50);
        let html =
            format!("<a class=\"w-gl__result-title\" href=\"https://example.com/long\">{long}</a>");
        let results = Startpage.parse(&html).expect("parse results");
        assert_eq!(results[0].title.chars().count(), MAX_TITLE_CHARS);
    }

    #[test]
    fn challenge_page_is_unavailable() {
        let html = "<html><body><form><input name=\"captcha\"></form>Please verify you are a human.</body></html>";
        assert!(Startpage.parse(html).is_err());
    }

    #[test]
    fn no_results_and_dyn_provider() {
        let provider: &dyn SearchProvider = &Startpage;
        let results = provider
            .parse("<html><body>No matches</body></html>")
            .expect("parse results");
        assert!(results.is_empty());
    }
}
