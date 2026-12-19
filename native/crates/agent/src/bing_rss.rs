//! Minimal Bing RSS search provider.
use crate::search::{decode_entities, SearchProvider, SearchResult};
use std::collections::HashSet;
use url::Url;

const ENDPOINT: &str = "https://www.bing.com/search";
const MAX_RESULTS: usize = 10;

pub struct BingRss;

impl SearchProvider for BingRss {
    fn request(&self, query: &str) -> Result<Url, String> {
        let mut url = Url::parse(ENDPOINT).map_err(|e| e.to_string())?;
        url.query_pairs_mut().append_pair("format", "rss").append_pair("q", query);
        Ok(url)
    }

    fn parse(&self, body: &str) -> Result<Vec<SearchResult>, String> {
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for item in rss_items(body) {
            if out.len() >= MAX_RESULTS {
                break;
            }
            let (Some(title), Some(link)) = (tag_text(item, "title"), tag_text(item, "link")) else {
                continue;
            };
            let title = decode_entities(title.trim()).to_string();
            let link = decode_entities(link.trim()).to_string();
            let Ok(parsed) = Url::parse(link.trim()) else { continue };
            if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
                continue;
            }
            if !parsed.username().is_empty() || parsed.password().is_some() {
                continue;
            }
            let url = parsed.as_str().to_owned();
            if seen.insert(url.clone()) {
                out.push(SearchResult { title, url });
            }
        }
        if out.is_empty() {
            return Err("bing rss: no usable results".to_string());
        }
        Ok(out)
    }
}

/// Extract `<item>…</item>` bodies (case-insensitive), preserving original bytes.
fn rss_items(body: &str) -> Vec<&str> {
    let lower = body.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(rel) = lower[from..].find("<item") {
        let start = from + rel;
        let Some(gt) = lower[start..].find('>').map(|i| start + i) else { break };
        let Some(end) = lower[gt..].find("</item>").map(|i| gt + i) else { break };
        out.push(&body[gt + 1..end]);
        from = end + "</item>".len();
    }
    out
}

/// Extract the raw text of the first `<name>` element, unwrapping CDATA.
fn tag_text(item: &str, name: &str) -> Option<String> {
    let lower = item.to_ascii_lowercase();
    let s = lower.find(&format!("<{name}"))?;
    let gt = s + lower[s..].find('>')?;
    let close = format!("</{name}>");
    let e = gt + 1 + lower[gt + 1..].find(&close)?;
    let raw = item[gt + 1..e].trim();
    let raw = raw.strip_prefix("<![CDATA[").and_then(|r| r.strip_suffix("]]>")).unwrap_or(raw);
    Some(raw.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::SearchProvider;

    const SAMPLE: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel>
<title>Bing: rust</title>
<item><title>Rust &amp; crab</title><link>https://example.com/a?x=1&amp;y=2</link></item>
<item><title>Duplicate</title><link>https://example.com/a?x=1&amp;y=2</link></item>
<item><title>FTP</title><link>ftp://example.com/x</link></item>
<item><title>Creds</title><link>https://user:pw@example.com/b</link></item>
<item><title><![CDATA[CDATA title]]></title><link>https://example.com/c</link></item>
</channel></rss>"#;

    #[test]
    fn builds_rss_request_url() {
        let u = BingRss.request("rust lang & stuff").unwrap();
        assert_eq!(u.scheme(), "https");
        assert_eq!(u.host_str(), Some("www.bing.com"));
        assert_eq!(u.path(), "/search");
        let q: Vec<(String, String)> = u
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert!(q.contains(&("format".to_string(), "rss".to_string())));
        assert!(q.contains(&("q".to_string(), "rust lang & stuff".to_string())));
    }

    #[test]
    fn parses_filters_and_dedupes() {
        let r = BingRss.parse(SAMPLE).unwrap();
        assert_eq!(r.len(), 2, "ftp, credentials and duplicates must be dropped");
        assert_eq!(r[0].title, "Rust & crab");
        assert_eq!(r[0].url, "https://example.com/a?x=1&y=2");
        assert_eq!(r[1].title, "CDATA title");
        assert_eq!(r[1].url, "https://example.com/c");
    }

    #[test]
    fn caps_at_ten_results() {
        let mut body = String::from("<rss><channel>");
        for i in 0..12 {
            body.push_str(&format!(
                "<item><title>T{i}</title><link>https://example.com/{i}</link></item>"
            ));
        }
        body.push_str("</channel></rss>");
        let r = BingRss.parse(&body).unwrap();
        assert_eq!(r.len(), 10);
        assert_eq!(r[0].title, "T0");
        assert_eq!(r[9].url, "https://example.com/9");
    }

    #[test]
    fn errors_when_nothing_usable() {
        assert!(BingRss.parse("").is_err());
        assert!(BingRss.parse("<rss><channel></channel></rss>").is_err());
        let bad = "<rss><channel><item><title>x</title><link>ftp://x/y</link></item>\
                   <item><title>y</title><link>https://u:p@x/y</link></item></channel></rss>";
        assert!(BingRss.parse(bad).is_err());
        // item without a link is skipped, not fatal on its own
        let partial = "<rss><channel><item><title>no link</title></item>\
                       <item><title>ok</title><link>https://ok.example/</link></item></channel></rss>";
        assert_eq!(BingRss.parse(partial).unwrap().len(), 1);
    }
}
