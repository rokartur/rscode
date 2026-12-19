use std::io::Read;
use std::time::Duration;

use crate::search::{SearchProvider, SearchResult, Startpage};

const TIMEOUT: Duration = Duration::from_secs(15);
const MAX_BYTES: usize = 2 * 1024 * 1024;

/// Query Startpage and return `"title\turl"` lines.
/// All returned text is untrusted third-party content and must not be
/// rendered as HTML or interpreted as trusted markup.
pub fn search(query: &str) -> Result<String, String> {
    let query = query.trim();
    if query.is_empty() {
        return Err("empty query".to_string());
    }

    // Never send a search to a second provider without explicit configuration.
    let provider: Box<dyn SearchProvider> = match std::env::var("RUSTCODER_SEARXNG_URL") {
        Ok(base) => Box::new(crate::searxng::Searxng::new(base.trim())?),
        Err(std::env::VarError::NotPresent) => Box::new(Startpage),
        Err(_) => return Err("Invalid RUSTCODER_SEARXNG_URL".into()),
    };
    fetch(query, provider.as_ref())
}

pub fn bing(query: &str) -> Result<String,String> {
    if query.trim().is_empty(){return Err("empty query".into());}
    fetch(query.trim(),&crate::bing_rss::BingRss)
}

#[test]
#[ignore = "live Bing RSS"]
fn live_bing_search(){
    let results=bing("rust programming language").unwrap();
    assert!(results.contains("\thttps://"));
}

/// Separate, explicitly approved programming Q&A search. Never an automatic fallback.
pub fn stack_overflow(query: &str) -> Result<String, String> {
    if query.trim().is_empty() {return Err("empty query".into());}
    fetch(query.trim(), &StackOverflow)
}

struct StackOverflow;
impl SearchProvider for StackOverflow {
    fn request(&self,query:&str)->Result<url::Url,String>{
        let mut url=url::Url::parse("https://api.stackexchange.com/2.3/search/advanced").unwrap();
        url.query_pairs_mut().append_pair("site","stackoverflow").append_pair("pagesize","8").append_pair("sort","relevance").append_pair("q",query);
        Ok(url)
    }
    fn parse(&self,body:&str)->Result<Vec<SearchResult>,String>{
        let data:serde_json::Value=serde_json::from_str(body).map_err(|_|"Invalid Stack Exchange response")?;
        Ok(data["items"].as_array().ok_or("Missing Stack Exchange results")?.iter().filter_map(|item| {
            let id=item["question_id"].as_u64()?;
            Some(SearchResult{title:crate::search::decode_entities(item["title"].as_str()?),url:format!("https://stackoverflow.com/questions/{id}")})
        }).take(8).collect())
    }
}

#[test]
#[ignore = "live Stack Exchange API"]
fn live_stack_search(){
    let results=stack_overflow("rust borrow checker").unwrap();
    assert!(results.contains("https://stackoverflow.com/questions/"));
}

fn fetch(query:&str,provider:&dyn SearchProvider)->Result<String,String>{
    let url = provider.request(query)?;
    if url.host_str().is_none() || !url.username().is_empty() || url.password().is_some() {
        return Err("refusing url with credentials or without host".to_string());
    }

    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(TIMEOUT))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();

    let mut resp = agent
        .get(url.as_str())
        .call()
        .map_err(|e| format!("request failed: {e}"))?;

    let status = resp.status().as_u16();
    if !(200..300).contains(&status) {
        return Err(format!("unexpected status {status}"));
    }

    let mut body = Vec::new();
    let mut reader = resp.body_mut().as_reader();
    let mut buf = [0u8; 8192];
    loop {
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("read failed: {e}"))?;
        if n == 0 {
            break;
        }
        if body.len() + n > MAX_BYTES {
            return Err("response exceeded 2 MiB limit".to_string());
        }
        body.extend_from_slice(&buf[..n]);
    }

    if body.is_empty() {
        return Err("empty response body".to_string());
    }

    let html =
        String::from_utf8(body).map_err(|_| "response body is not valid utf-8".to_string())?;
    if html.trim().is_empty() {
        return Err("blank response body".to_string());
    }

    let results: Vec<SearchResult> = provider.parse(&html)?;

    let lines: Vec<String> = results
        .into_iter()
        .filter_map(|r| {
            let title = sanitize(&r.title);
            let link = sanitize(&r.url);
            if title.is_empty() || link.is_empty() {
                return None;
            }
            if !(link.starts_with("https://") || link.starts_with("http://")) {
                return None;
            }
            Some(format!("{title}\t{link}"))
        })
        .collect();

    if lines.is_empty() {
        return Err("no results parsed".to_string());
    }

    Ok(lines.join("\n"))
}

fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
