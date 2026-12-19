//! Blocking model discovery. Call from a background worker only.
use crate::{models::parse_models, provider::Provider};
use std::{io::Read, time::Duration};

pub fn load(provider: &Provider, bearer: Option<&str>) -> Result<Vec<String>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let url = provider.models_url();
    let mut req = agent.get(url.as_str()).header("Accept", "application/json");
    if let Some(key) = bearer.filter(|s| !s.is_empty()) {
        if key.chars().any(char::is_control) {
            return Err("invalid bearer token".into());
        }
        req = req.header("Authorization", format!("Bearer {key}"));
    }
    let mut response = req.call().map_err(|_| "model discovery request failed")?;
    if !response.status().is_success() {
        return Err(format!(
            "model discovery HTTP {}",
            response.status().as_u16()
        ));
    }
    let mut data = String::new();
    response
        .body_mut()
        .as_reader()
        .take(2 * 1024 * 1024 + 1)
        .read_to_string(&mut data)
        .map_err(|_| "invalid model response")?;
    parse_models(&data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_invalid_key_before_connecting() {
        let p = Provider::new("http://127.0.0.1:1/v1", "test").unwrap();
        assert_eq!(
            load(&p, Some("bad\r\nheader")).unwrap_err(),
            "invalid bearer token"
        );
    }
    #[test]
    #[ignore = "requires a running local Surplus server"]
    fn local_surplus_catalog() {
        let model = "deepseek-v4.1-flash-1214";
        let p = Provider::new("http://127.0.0.1:4141/v1", model).unwrap();
        let ids = load(&p, None).unwrap();
        assert!(
            ids.iter().any(|id| id == model),
            "configured model absent from {} entries",
            ids.len()
        );
    }
}
