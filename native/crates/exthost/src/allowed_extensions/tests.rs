//! allowedExtensionsService.test.ts, its cases in upstream's order, then the cases of the port's own readings.

use serde_json::json;

use super::*;

fn list(value: Value) -> AllowedExtensions {
    AllowedExtensions::new(Some(&value), &[])
}

fn candidate(id: &str) -> Candidate<'_> {
    Candidate { id, ..Candidate::default() }
}

fn allowed(list: &AllowedExtensions, candidate: Candidate) -> bool {
    list.is_allowed(&candidate).is_ok()
}

#[test]
fn allows_all_extensions_if_no_allowed_extensions_are_configured() {
    assert!(allowed(&list(json!("*")), candidate("test.extension")));
    assert!(!list(json!("*")).restricts());
    assert!(allowed(&AllowedExtensions::default(), candidate("test.extension")));
}

#[test]
fn a_specific_extension_follows_its_entry() {
    assert!(!allowed(&list(json!({ "test.extension": false })), candidate("test.extension")));
    assert!(allowed(&list(json!({ "test.extension": true })), candidate("test.extension")));
}

#[test]
fn stable_allows_every_version_but_a_pre_release() {
    let stable = list(json!({ "test.extension": "stable" }));
    assert!(!allowed(&stable, Candidate { pre_release: true, ..candidate("test.extension") }));
    assert!(allowed(&stable, candidate("test.extension")));
    assert!(allowed(&stable, Candidate { version: Some("1.2.3"), ..candidate("test.extension") }));
    assert!(!allowed(&stable, Candidate { version: Some("1.2.3"), pre_release: true, ..candidate("test.extension") }));
    assert!(allowed(&list(json!({ "test.extension": true })), Candidate { pre_release: true, ..candidate("test.extension") }));
}

#[test]
fn a_version_list_allows_its_versions_and_an_extension_asked_about_without_one() {
    let one = list(json!({ "test.extension": ["1.2.3"] }));
    assert!(allowed(&one, Candidate { version: Some("1.2.3"), ..candidate("test.extension") }));
    assert!(allowed(&one, candidate("test.extension")));
    let several = list(json!({ "test.extension": ["1.2.3", "2.0.1", "3.1.2"] }));
    assert!(allowed(&several, Candidate { version: Some("1.2.3"), ..candidate("test.extension") }));
    let mixed = list(json!({ "test.extension": ["1.0.0", "1.2.3@darwin-x64", "1.2.3@darwin-arm64"] }));
    assert!(!allowed(&mixed, Candidate { version: Some("1.0.1"), ..candidate("test.extension") }));
    assert_eq!(mixed.is_allowed(&Candidate { version: Some("1.0.1"), ..candidate("test.extension") }), Err(NotAllowed::Version("1.0.1".into())));
}

#[test]
fn a_version_listed_for_a_platform_allows_that_platform_and_a_universal_package() {
    let one = list(json!({ "test.extension": ["1.2.3@darwin-x64"] }));
    let asked = |target_platform| Candidate { version: Some("1.2.3"), target_platform, ..candidate("test.extension") };
    assert!(allowed(&one, asked(Some("darwin-x64"))));
    assert!(allowed(&one, asked(Some(UNIVERSAL))));
    assert!(allowed(&one, asked(None)));
    assert!(!allowed(&one, asked(Some("darwin-arm64"))));
    assert!(!allowed(&one, asked(Some(UNDEFINED))));
    let several = list(json!({ "test.extension": ["1.0.0", "1.2.3@darwin-x64", "1.2.3@darwin-arm64"] }));
    assert!(allowed(&several, asked(Some("darwin-x64"))));
}

#[test]
fn a_publisher_entry_decides_for_its_extensions() {
    assert!(allowed(&list(json!({ "test": true })), candidate("test.extension")));
    assert!(!allowed(&list(json!({ "test": false })), candidate("test.extension")));
    assert_eq!(list(json!({ "test": false })).is_allowed(&candidate("test.extension")), Err(NotAllowed::Publisher("test".into())));
    assert!(!allowed(&list(json!({ "test": "stable" })), Candidate { pre_release: true, ..candidate("test.extension") }));
    // "should allow extension if publisher is set to random value"
    assert!(allowed(&list(json!({ "test": "hello" })), Candidate { pre_release: true, ..candidate("test.extension") }));
}

#[test]
fn a_publisher_organization_of_the_product_stands_in_for_the_publisher() {
    let value = json!({ "hello": true });
    let asked = Candidate { publisher_display_name: Some("Hello"), ..candidate("test.extension") };
    assert!(AllowedExtensions::new(Some(&value), &["hello".into()]).is_allowed(&asked).is_ok());
    assert!(AllowedExtensions::new(Some(&value), &["bar".into()]).is_allowed(&asked).is_err());
}

#[test]
fn the_wildcard_decides_for_what_no_entry_names() {
    assert!(allowed(&list(json!({ "*": true })), candidate("test.extension")));
    assert!(!list(json!({ "*": true })).restricts());
    assert!(allowed(&list(json!({ "*": true, "hello": false })), candidate("test.extension")));
    assert!(!allowed(&list(json!({ "*": false, "hello": true })), candidate("test.extension")));
}

#[test]
fn a_gallery_and_a_local_extension_are_allowed_by_their_publisher() {
    let publisher = list(json!({ "pub": true }));
    let gallery = GalleryExtension { id: "pub.name".into(), publisher: "pub".into(), publisher_display_name: "Pub".into(), version: "1.0.0".into(), target_platform: UNIVERSAL, ..GalleryExtension::default() };
    assert!(publisher.gallery(&gallery).is_ok());
    assert!(list(json!({ "other": true })).gallery(&gallery).is_err());
    let local = ScannedExtension { id: "pub.name".into(), location: std::path::PathBuf::new(), description: std::sync::Arc::new(json!({ "name": "name", "publisher": "pub", "version": "1.0.0" })) };
    assert!(publisher.local(&local).is_ok());
    assert!(list(json!({ "other": true })).local(&local).is_err());
}

/// Upstream's cases for `constructor` and `__proto__`: names an object inherits in JavaScript are plain keys here.
#[test]
fn inherited_property_names_are_plain_keys() {
    for name in ["constructor", "__proto__"] {
        let other = list(json!({ "ms-vscode": true }));
        assert!(!allowed(&other, candidate(&format!("{name}.poc"))));
        assert!(!allowed(&other, Candidate { publisher_display_name: Some(name), ..candidate(&format!("{name}.poc")) }));
        assert!(!allowed(&other, candidate(&format!("pub.{name}"))));
        let named = list(json!({ name: true }));
        assert!(allowed(&named, candidate(&format!("{name}.poc"))));
        assert!(!allowed(&named, candidate("other.poc")));
        let blocked = list(json!({ name: false, "*": true }));
        assert!(!allowed(&blocked, candidate(&format!("{name}.poc"))));
        assert!(allowed(&blocked, candidate("other.poc")));
    }
}

/// "should trigger change event when allowed list change": every clone answers with the new value.
#[test]
fn a_change_of_the_setting_reaches_every_clone() {
    let list = list(json!({ "*": false }));
    let clone = list.clone();
    assert!(!allowed(&clone, candidate("test.extension")));
    list.set(Some(&json!({ "test": true })));
    assert!(allowed(&clone, candidate("test.extension")));
    list.set(None);
    assert!(!clone.restricts());
}

#[test]
fn keys_and_ids_compare_without_case() {
    let mixed = list(json!({ "Test.Extension": false, "*": true }));
    assert!(!allowed(&mixed, candidate("test.extension")));
    assert!(!allowed(&mixed, candidate("TEST.EXTENSION")));
    // `Object.fromEntries`: the last of two keys that differ in case only.
    assert!(allowed(&list(json!({ "pub.name": false, "PUB.NAME": true })), candidate("pub.name")));
    // Two entries are a list even when they lower-case to `*` alone.
    assert!(list(json!({ "*": true, "pub": true })).restricts());
}

#[test]
fn values_that_are_no_list_allow_everything_and_an_empty_object_nothing() {
    for value in [json!(null), json!(true), json!(["pub.name"]), json!("pub.name"), json!(1)] {
        assert!(!list(value).restricts());
    }
    let nothing = list(json!({}));
    assert!(nothing.restricts());
    assert_eq!(nothing.is_allowed(&candidate("pub.name")), Err(NotAllowed::Extension));
}

#[test]
fn an_entry_that_is_neither_a_flag_stable_nor_a_list_allows_as_upstream_does() {
    assert!(allowed(&list(json!({ "pub.name": null })), Candidate { version: Some("1.0.0"), pre_release: true, ..candidate("pub.name") }));
    assert!(allowed(&list(json!({ "pub.name": "unknown" })), candidate("pub.name")));
    // A list holds strings; anything else in it matches no version.
    assert!(!allowed(&list(json!({ "pub.name": [1, true, null] })), Candidate { version: Some("1.0.0"), ..candidate("pub.name") }));
    assert!(!allowed(&list(json!({ "pub.name": [] })), Candidate { version: Some("1.0.0"), ..candidate("pub.name") }));
}

#[test]
fn version_entries_parse_as_the_version_regex() {
    assert_eq!(parse_version("1.2.3"), Some(("1.2.3", None)));
    assert_eq!(parse_version("1.2.3@linux-x64"), Some(("1.2.3", Some("linux-x64"))));
    assert_eq!(parse_version("10.20.30-beta.1"), Some(("10.20.30-beta.1", None)));
    // The greedy pre-release group takes the `@`.
    assert_eq!(parse_version("1.2.3-beta@linux-x64"), Some(("1.2.3-beta@linux-x64", None)));
    for invalid in ["", "1.2", "1.2.3.4", "v1.2.3", "1.2.3@", "1.2.3 ", "1.2.x", "*", "1.2.3-a\nb", "١.٢.٣"] {
        assert_eq!(parse_version(invalid), None, "{invalid:?}");
    }
}

#[test]
fn an_id_without_a_publisher_is_decided_by_its_own_entry_or_the_wildcard() {
    assert!(!allowed(&list(json!({ "pub": true })), candidate("name")));
    assert!(allowed(&list(json!({ "name": true })), candidate("name")));
    assert!(allowed(&list(json!({ "*": true, "pub": false })), candidate("name")));
}

#[test]
fn the_reasons_are_upstreams_messages_with_the_link_to_the_setting() {
    let link = "command:workbench.action.openSettings?%255B%257B%2522query%2522%253A%2522%2540id%253Aextensions.allowed%2522%257D%255D";
    assert_eq!(NotAllowed::Extension.to_string(), format!("it is not in the [allowed list]({link})"));
    assert_eq!(NotAllowed::PreRelease.to_string(), format!("the pre-release versions of this extension are not in the [allowed list]({link})"));
    assert_eq!(NotAllowed::Version("1.0.1".into()).to_string(), format!("the version 1.0.1 of this extension is not in the [allowed list]({link})"));
    assert_eq!(NotAllowed::Publisher("pub".into()).to_string(), format!("the extensions from this publisher are not in the [allowed list]({link})"));
    assert_eq!(NotAllowed::PublisherPreRelease("pub".into()).to_string(), format!("the pre-release versions from this publisher are not in the [allowed list]({link})"));
}

/// The version and the publisher of a refusal come from a manifest that may be hostile: neither adds a link to the
/// message nor a placeholder the link would fill.
#[test]
fn a_reason_shows_no_markdown_of_the_extension_it_refuses() {
    let pinned = list(json!({ "pub.name": ["1.0.0"] }));
    let hostile = "9.9.9](command:some.command) [details {1}";
    let reason = pinned.is_allowed(&Candidate { version: Some(hostile), ..candidate("pub.name") }).unwrap_err();
    assert_eq!(reason, NotAllowed::Version("9.9.9commandsome.command details 1".into()));
    assert_eq!(reason.to_string().matches("](").count(), 1, "{reason}");
    let publisher = list(json!({ "evil](command:x)": false, "*": true })).is_allowed(&candidate("evil](command:x).name")).unwrap_err();
    assert_eq!(publisher, NotAllowed::Publisher("evilcommandx".into()));
}

#[test]
fn the_listed_versions_of_an_extension_come_newest_first() {
    let pinned = list(json!({ "Pub.Name": ["1.2.0", "1.10.0@linux-x64", "1.10.0@darwin-arm64", "nonsense", 3, "1.0.0-beta"], "pub.other": true }));
    assert_eq!(pinned.listed_versions("pub.name"), ["1.10.0", "1.2.0", "1.0.0-beta"]);
    assert!(pinned.listed_versions("pub.other").is_empty());
    assert!(pinned.listed_versions("pub.unknown").is_empty());
    assert!(AllowedExtensions::default().listed_versions("pub.name").is_empty());
}
