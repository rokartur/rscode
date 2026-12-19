use serde_json::{Value, json};
use url::{Host, Url};

#[derive(Clone, Debug)]
pub struct Provider {
    base: Url,
    model: String,
    bare: bool,
}

impl Provider {
    pub fn new(base_url: &str, model: &str) -> Result<Self, String> {
        let model = model.trim();
        if model.is_empty() {
            return Err("model must not be empty".into());
        }
        let raw = base_url.trim();
        if has_userinfo(raw) {
            return Err("base URL must not contain userinfo".into());
        }
        let base = Url::parse(raw).map_err(|e| format!("invalid base URL: {e}"))?;
        if !base.username().is_empty() || base.password().is_some() {
            return Err("base URL must not contain userinfo".into());
        }
        if base.query().is_some() || base.fragment().is_some() {
            return Err("base URL must not contain query or fragment".into());
        }
        match base.scheme() {
            "https" => {}
            "http" => {
                let loopback = match base.host() {
                    Some(Host::Domain(d)) => d.eq_ignore_ascii_case("localhost"),
                    Some(Host::Ipv4(ip)) => ip.is_loopback(),
                    Some(Host::Ipv6(ip)) => ip.is_loopback(),
                    _ => false,
                };
                if !loopback {
                    return Err("HTTP is only allowed for loopback hosts".into());
                }
            }
            _ => return Err("base URL must use https or http".into()),
        }
        let bare = matches!(base.path(), "" | "/");
        Ok(Self {
            base,
            model: model.to_owned(),
            bare,
        })
    }

    pub fn with_model(&self, model: &str) -> Result<Self, String> {
        Self::new(self.base.as_str(), model)
    }

    pub fn chat_url(&self) -> Url {
        self.endpoint(&["chat", "completions"])
    }

    pub fn models_url(&self) -> Url {
        self.endpoint(&["models"])
    }

    pub fn request(&self, messages: &[Value], tools: &[Value]) -> Value {
        let mut body = json!({
            "model": self.model,
            "messages": messages,
            "stream": true,
        });
        if !tools.is_empty() {
            body["tools"] = json!(tools);
        }
        body
    }

    fn endpoint(&self, leaf: &[&str]) -> Url {
        let mut url = self.base.clone();
        let mut segments = url
            .path_segments_mut()
            .expect("HTTP URL supports path segments");
        segments.pop_if_empty();
        if self.bare {
            segments.push("v1");
        }
        for part in leaf {
            segments.push(part);
        }
        drop(segments);
        url
    }
}

fn has_userinfo(raw: &str) -> bool {
    let rest = raw.split_once(':').map_or(raw, |(_, rest)| rest);
    let authority = rest
        .trim_start_matches('/')
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    authority.contains('@')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn urls_and_request() {
        let p = Provider::new("https://api.example.com", "gpt-test").unwrap();
        assert_eq!(
            p.chat_url().as_str(),
            "https://api.example.com/v1/chat/completions"
        );
        assert_eq!(p.models_url().as_str(), "https://api.example.com/v1/models");
        let v = Provider::new("http://localhost:11434/api/v1/", "m").unwrap();
        assert_eq!(
            v.chat_url().as_str(),
            "http://localhost:11434/api/v1/chat/completions"
        );
        assert_eq!(
            v.models_url().as_str(),
            "http://localhost:11434/api/v1/models"
        );
        let v6 = Provider::new("http://[::1]:8080/v1", "m").unwrap();
        assert_eq!(
            v6.chat_url().as_str(),
            "http://[::1]:8080/v1/chat/completions"
        );
        let msgs = vec![json!({"role": "user", "content": "hi"})];
        let body = p.request(&msgs, &[]);
        assert_eq!(body["stream"], json!(true));
        assert_eq!(body["model"], json!("gpt-test"));
        assert!(body.get("tools").is_none());
        let tools = vec![json!({"type": "function"})];
        assert_eq!(p.request(&msgs, &tools)["tools"], json!(tools));
    }

    #[test]
    fn rejects_invalid_inputs() {
        for base in [
            "ftp://example.com",
            "http://example.com",
            "https://user:pass@example.com",
            "https://example.com/v1?x=1",
            "https://example.com/v1#frag",
            "not a url",
        ] {
            assert!(Provider::new(base, "m").is_err(), "{base}");
        }
        assert!(Provider::new("https://example.com", "").is_err());
        assert!(Provider::new("https://example.com", "  ").is_err());
    }
}
