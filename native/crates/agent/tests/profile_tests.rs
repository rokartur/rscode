//! Integration tests for `rscode_agent::settings::Profiles::route`.
//!
//! Pure configuration logic only: nothing here touches the network.
//! Field order: url, key, model, untrusted_url, untrusted_key, untrusted_model.

use rscode_agent::settings::Profiles;
use url::Url;

const URL: &str = "https://trusted.internal.example/v1";
const KEY: &str = "sk-trusted-local-0001";
const MODEL: &str = "trusted-model";
const UURL: &str = "https://public.remote.example/v1";
const UKEY: &str = "sk-public-remote-0002";
const UMODEL: &str = "public-model";

fn profiles(url: &str, key: &str, model: &str, uurl: &str, ukey: &str, umodel: &str) -> Profiles {
    Profiles {
        fields: [url,key,model,uurl,ukey,umodel].map(str::to_owned),
    }
}

fn full() -> Profiles {
    profiles(URL, KEY, MODEL, UURL, UKEY, UMODEL)
}

fn host(url: impl AsRef<str>) -> String {
    Url::parse(url.as_ref())
        .expect("provider url must be an absolute url")
        .host_str()
        .expect("provider url must name a host")
        .to_owned()
}

#[test]
fn keys_are_separated_by_profile() {
    let (trusted, tkey, _) = full().route(false).ok().expect("trusted route");
    let (public, pkey, _) = full().route(true).ok().expect("public route");

    assert_eq!(tkey.as_deref(), Some(KEY));
    assert_eq!(pkey.as_deref(), Some(UKEY));
    assert_ne!(tkey, pkey);

    assert_eq!(host(trusted.models_url()), "trusted.internal.example");
    assert_eq!(host(trusted.chat_url()), "trusted.internal.example");
    assert_eq!(host(public.models_url()), "public.remote.example");
    assert_eq!(host(public.chat_url()), "public.remote.example");
}

#[test]
fn untrusted_route_rejects_plaintext_remote_http() {
    let err = profiles(URL, KEY, MODEL, "http://public.remote.example/v1", UKEY, UMODEL)
        .route(true)
        .err()
        .expect("plain http to a remote host must be rejected");
    assert!(!err.contains(KEY) && !err.contains(UKEY), "error must not leak secrets: {err}");
}

#[test]
fn empty_untrusted_url_falls_back_to_the_primary_url() {
    let (public, _, _) = profiles(URL, KEY, MODEL, "", UKEY, UMODEL)
        .route(true)
        .ok()
        .expect("untrusted route with an empty url should fall back");
    let (trusted, _, _) = full().route(false).ok().expect("trusted route");

    assert_eq!(public.models_url(), trusted.models_url());
    assert_eq!(public.chat_url(), trusted.chat_url());
    assert_eq!(host(public.chat_url()), "trusted.internal.example");
}

#[test]
fn missing_secondary_key_is_an_error_not_a_trusted_fallback() {
    let err = profiles(URL, KEY, MODEL, UURL, "", UMODEL)
        .route(true)
        .err()
        .expect("a remote untrusted url without its own key must be rejected");
    assert!(!err.contains(KEY), "trusted key must not leak into the error: {err}");
}

#[test]
fn duplicate_keys_are_rejected() {
    let err = profiles(URL, KEY, MODEL, UURL, KEY, UMODEL)
        .route(true)
        .err()
        .expect("untrusted key equal to the trusted key must be rejected");
    assert!(!err.contains(KEY), "error must not echo the secret: {err}");
}

#[test]
fn control_characters_in_keys_are_rejected() {
    for bad in ["sk-public\nX-Injected: 1", "sk-public\r\nX-Injected: 1", "sk-public\0", "sk-public\u{7f}"] {
        assert!(
            profiles(URL, KEY, MODEL, UURL, bad, UMODEL).route(true).is_err(),
            "untrusted key {bad:?} must be rejected"
        );
        assert!(
            profiles(URL, bad, MODEL, UURL, UKEY, UMODEL).route(false).is_err(),
            "trusted key {bad:?} must be rejected"
        );
    }
}

#[test]
fn models_are_independent_between_profiles() {
    assert_eq!(full().route(true).ok().expect("public route").2, UMODEL);
    assert_eq!(full().route(false).ok().expect("trusted route").2, MODEL);

    let swapped = || profiles(URL, KEY, MODEL, UURL, UKEY, "public-model-b");
    assert_eq!(swapped().route(true).ok().expect("public route").2, "public-model-b");
    assert_eq!(swapped().route(false).ok().expect("trusted route").2, MODEL);

    let swapped = || profiles(URL, KEY, "trusted-model-b", UURL, UKEY, UMODEL);
    assert_eq!(swapped().route(false).ok().expect("trusted route").2, "trusted-model-b");
    assert_eq!(swapped().route(true).ok().expect("public route").2, UMODEL);
}
