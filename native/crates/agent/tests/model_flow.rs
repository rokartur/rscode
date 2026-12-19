use rscode_agent::models::parse_models;
use rscode_agent::provider::Provider;
use serde_json::json;
use url::Url;

fn openai_models_body() -> String {
    json!({
        "object": "list",
        "data": [
            {"id": "openai/gpt-4o", "object": "model"},
            {"id": "  anthropic/claude-3.5-sonnet  ", "object": "model"},
            {"id": "openai/gpt-4o", "object": "model"},
            {"id": "meta-llama/Llama-3.1-8B-Instruct", "object": "model"}
        ]
    })
    .to_string()
}

fn provider(base: &str, model: &str) -> Provider {
    Provider::new(base, model)
        .unwrap_or_else(|e| panic!("Provider::new({base:?}, {model:?}) failed: {e}"))
}

fn assert_urls(provider: &Provider, models_path: &str, chat_path: &str) {
    let models: Url = provider.models_url();
    let chat: Url = provider.chat_url();
    assert_eq!(models.path(), models_path);
    assert_eq!(chat.path(), chat_path);
    assert_eq!(models.query(), None);
    assert_eq!(chat.query(), None);
    assert_eq!(models.fragment(), None);
    assert_eq!(chat.fragment(), None);
}

#[test]
fn parses_trims_dedups_and_roundtrips_models_into_provider_urls() {
    let parsed = parse_models(&openai_models_body()).expect("valid OpenAI-compatible model list");
    assert_eq!(
        parsed.len(),
        3,
        "duplicate and whitespace-padded ids must normalize: {parsed:?}"
    );
    assert!(parsed.iter().any(|m| m == "openai/gpt-4o"));
    assert!(parsed.iter().any(|m| m == "anthropic/claude-3.5-sonnet"));
    assert!(
        parsed
            .iter()
            .any(|m| m == "meta-llama/Llama-3.1-8B-Instruct")
    );

    let bases = [
        (
            "http://127.0.0.1:18080/v1",
            "/v1/models",
            "/v1/chat/completions",
        ),
        (
            "https://api.example.test/proxy/v1",
            "/proxy/v1/models",
            "/proxy/v1/chat/completions",
        ),
    ];

    for model in &parsed {
        assert_eq!(model.trim(), model, "trimmed id: {model:?}");
        assert!(model.contains('/'), "namespace slash preserved: {model:?}");
        for (base, models_path, chat_path) in bases.iter().copied() {
            let p = provider(base, model);
            assert_urls(&p, models_path, chat_path);
        }
    }
}

#[test]
fn loopback_v1_urls_stay_local_and_preserve_path() {
    let p = provider("http://127.0.0.1:18080/v1", "openai/gpt-4o");
    let models: Url = p.models_url();
    let chat: Url = p.chat_url();
    assert_eq!(models.as_str(), "http://127.0.0.1:18080/v1/models");
    assert_eq!(chat.as_str(), "http://127.0.0.1:18080/v1/chat/completions");
    assert_eq!(models.host_str(), Some("127.0.0.1"));
    assert_eq!(models.port(), Some(18080));
    assert_eq!(chat.host_str(), Some("127.0.0.1"));
    assert_eq!(chat.port(), Some(18080));
}

#[test]
fn https_subpath_proxy_v1_urls_preserve_prefix() {
    let p = provider(
        "https://api.example.test/proxy/v1",
        "meta-llama/Llama-3.1-8B-Instruct",
    );
    let models: Url = p.models_url();
    let chat: Url = p.chat_url();
    assert_eq!(models.scheme(), "https");
    assert_eq!(models.host_str(), Some("api.example.test"));
    assert_eq!(models.path(), "/proxy/v1/models");
    assert_eq!(chat.path(), "/proxy/v1/chat/completions");
    assert_eq!(models.as_str(), "https://api.example.test/proxy/v1/models");
    assert_eq!(
        chat.as_str(),
        "https://api.example.test/proxy/v1/chat/completions"
    );
}
