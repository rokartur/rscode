use crate::search::{SearchProvider, SearchResult};
use serde_json::Value;
use std::collections::HashSet;
use url::{Host, Url};

#[derive(Debug, Clone)]
pub struct Searxng {
    base: Url,
}

impl Searxng {
    pub fn new(base: &str) -> Result<Self, String> {
        let base = Url::parse(base).map_err(|e| format!("invalid base URL: {e}"))?;
        let host = base
            .host()
            .ok_or_else(|| "base URL must include a host".to_string())?;
        if !matches!(base.scheme(), "http" | "https") {
            return Err("base URL must use https, or http on localhost/loopback".into());
        }
        if !base.username().is_empty() || base.password().is_some() {
            return Err("base URL must not contain credentials".into());
        }
        if base.query().is_some() || base.fragment().is_some() {
            return Err("base URL must not contain a query or fragment".into());
        }
        if base.scheme() == "http" && !is_local(host) {
            return Err("http base URL is only allowed for localhost/loopback".into());
        }
        Ok(Self { base })
    }
}

fn is_local(host: Host<&str>) -> bool {
    match host {
        Host::Domain(d) => d.eq_ignore_ascii_case("localhost"),
        Host::Ipv4(ip) => ip.is_loopback(),
        Host::Ipv6(ip) => ip.is_loopback(),
    }
}

impl SearchProvider for Searxng {
    fn request(&self, query: &str) -> Result<Url, String> {
        let mut path = self.base.path().trim_end_matches('/').to_string();
        path.push_str("/search");
        let mut url = self.base.clone();
        url.set_path(&path);
        url.query_pairs_mut()
            .append_pair("q", query)
            .append_pair("format", "json");
        Ok(url)
    }

    fn parse(&self, html: &str) -> Result<Vec<SearchResult>, String> {
        let value: Value =
            serde_json::from_str(html).map_err(|e| format!("invalid SearXNG JSON: {e}"))?;
        let results = value
            .get("results")
            .and_then(Value::as_array)
            .ok_or_else(|| "missing results array".to_string())?;

        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for item in results {
            if out.len() == 8 {
                break;
            }
            let Some(raw) = item.get("url").and_then(Value::as_str) else {
                continue;
            };
            let Ok(url) = Url::parse(raw) else {
                continue;
            };
            if !matches!(url.scheme(), "http" | "https") || url.host().is_none() {
                continue;
            }
            if !url.username().is_empty() || url.password().is_some() {
                continue;
            }
            let url = url.to_string();
            if !seen.insert(url.clone()) {
                continue;
            }
            let title = item
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_owned();
            out.push(SearchResult { title, url });
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::search::SearchProvider;
    use serde_json::json;

    fn ok(base: &str) -> Searxng {
        Searxng::new(base).unwrap()
    }

    #[test]
    fn validates_base() {
        assert!(Searxng::new("https://searx.example/searxng/").is_ok());
        assert!(Searxng::new("http://localhost:8888").is_ok());
        assert!(Searxng::new("http://127.0.0.1:8888/search").is_ok());
        assert!(Searxng::new("http://[::1]:8888/").is_ok());
        assert!(Searxng::new("http://example.com").is_err());
        assert!(Searxng::new("https://user:pass@example.com").is_err());
        assert!(Searxng::new("https://example.com/?a=b").is_err());
        assert!(Searxng::new("https://example.com/#f").is_err());
        assert!(Searxng::new("ftp://example.com").is_err());
        assert!(Searxng::new("not a url").is_err());
    }

    #[test]
    fn builds_request() {
        let p = ok("https://searx.example/searxng/");
        let u = p.request("rust & url").unwrap();
        assert_eq!(u.scheme(), "https");
        assert_eq!(u.host_str(), Some("searx.example"));
        assert_eq!(u.path(), "/searxng/search");
        assert_eq!(u.username(), "");
        assert!(u.password().is_none());
        let pairs: Vec<(String, String)> = u
            .query_pairs()
            .map(|(k, v)| (k.into_owned(), v.into_owned()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("q".to_string(), "rust & url".to_string()),
                ("format".to_string(), "json".to_string())
            ]
        );
        let root = ok("https://searx.example/").request("x").unwrap();
        assert_eq!(root.path(), "/search");
    }

    #[test]
    fn parses_filters_dedupes_and_limits() {
        let p = ok("https://searx.example");
        let mut results = vec![
            json!({"title": "Bad scheme", "url": "javascript:alert(1)"}),
            json!({"title": "Creds", "url": "https://user:pass@example.com/x"}),
            json!({"title": "Relative", "url": "/relative"}),
            json!({"title": "Dup1", "url": "https://example.com/a"}),
            json!({"title": "Dup2", "url": "https://example.com/a"}),
        ];
        for i in 0..10 {
            results
                .push(json!({"title": format!("T{i}"), "url": format!("https://example.com/{i}")}));
        }
        let body = json!({"results": results}).to_string();
        let parsed = p.parse(&body).unwrap();
        assert_eq!(parsed.len(), 8);
        assert_eq!(parsed[0].title, "Dup1");
        assert_eq!(parsed[1].title, "T0");
        assert_eq!(parsed[7].title, "T6");
        let unique: std::collections::HashSet<_> = parsed.iter().map(|r| &r.url).collect();
        assert_eq!(unique.len(), 8);
        assert!(
            parsed
                .iter()
                .all(|r| r.url.starts_with("https://example.com/"))
        );
        assert!(parsed.iter().all(|r| !r.url.contains('@')));
    }

    #[test]
    fn rejects_bad_payload() {
        let p = ok("https://searx.example");
        assert!(p.parse("not json").is_err());
        assert!(p.parse(r#"{"foo":[]}"#).is_err());
        assert_eq!(p.parse(r#"{"results":[]}"#).unwrap().len(), 0);
    }
}
