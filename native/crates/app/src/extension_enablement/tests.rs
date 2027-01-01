//! Cases of extensionEnablementService.test.ts the port's states reach.

use serde_json::{Value, json};
use storage::Storage;

use super::*;

fn input<'a>(id: &str, manifest: &'a Value) -> EnablementInput<'a> {
    EnablementInput { identifier: Identifier { id: id.into(), uuid: None }, manifest, disabled_in_env: false, enabled_in_env: false, is_valid: true, virtual_workspace_support: VirtualWorkspaceSupport::Supported, disabled_by_trust: false }
}

fn stored(indexes: &[usize]) -> Result<EnablementChange, String> {
    Ok(EnablementChange { stored: indexes.to_vec(), needs_trust: false })
}

struct Fixture {
    profile: Storage,
    workspace: Storage,
}

impl Fixture {
    fn new() -> Fixture {
        Fixture { profile: Storage::in_memory(), workspace: Storage::in_memory() }
    }

    fn enablement(&mut self) -> Enablement<'_> {
        Enablement { profile: &mut self.profile, workspace: Some(&mut self.workspace), virtual_workspace: false }
    }
}

fn id(id: &str) -> Identifier {
    Identifier { id: id.into(), uuid: None }
}

#[test]
fn disable_an_extension_globally_then_again() {
    let mut fixture = Fixture::new();
    let manifest = json!({});
    let extensions = [input("pub.a", &manifest)];
    assert_eq!(fixture.enablement().set_enablement(&extensions, 0, EnablementState::DisabledGlobally), stored(&[0]));
    assert_eq!(fixture.enablement().set_enablement(&extensions, 0, EnablementState::DisabledGlobally), stored(&[]));
    assert_eq!(fixture.enablement().state(&extensions, 0), EnablementState::DisabledGlobally);
    assert_eq!(fixture.profile.get(DISABLED_EXTENSIONS_STORAGE_PATH), Some(r#"[{"id":"pub.a"}]"#));
}

#[test]
fn workspace_states_win_over_the_global_one() {
    let mut fixture = Fixture::new();
    let mut enablement = fixture.enablement();
    enablement.set_user_state(&id("pub.a"), EnablementState::DisabledWorkspace);
    assert_eq!(enablement.user_state(&id("pub.a")), EnablementState::DisabledWorkspace);
    enablement.set_user_state(&id("pub.a"), EnablementState::DisabledGlobally);
    assert_eq!(enablement.user_state(&id("pub.a")), EnablementState::DisabledGlobally);
    enablement.set_user_state(&id("pub.a"), EnablementState::EnabledWorkspace);
    assert_eq!(enablement.user_state(&id("pub.a")), EnablementState::EnabledWorkspace);
    // Disabled globally and enabled in the workspace: enabled here.
    assert!(enablement.is_disabled_globally(&id("pub.a")));
    enablement.set_user_state(&id("pub.a"), EnablementState::EnabledGlobally);
    assert_eq!(enablement.user_state(&id("pub.a")), EnablementState::EnabledGlobally);
    assert_eq!(fixture.workspace.get(ENABLED_EXTENSIONS_STORAGE_PATH), None);
    assert_eq!(fixture.profile.get(DISABLED_EXTENSIONS_STORAGE_PATH), None);
}

#[test]
fn state_of_multiple_extensions() {
    let mut fixture = Fixture::new();
    let manifest = json!({});
    let extensions: Vec<_> = ["pub.a", "pub.b", "pub.c", "pub.d", "pub.e"].iter().map(|name| input(name, &manifest)).collect();
    let mut enablement = fixture.enablement();
    for (index, state) in [EnablementState::DisabledGlobally, EnablementState::DisabledWorkspace, EnablementState::EnabledWorkspace, EnablementState::EnabledGlobally].into_iter().enumerate() {
        enablement.set_enablement(&extensions, index, state).unwrap();
    }
    let states: Vec<_> = (0..5).map(|index| enablement.state(&extensions, index)).collect();
    assert_eq!(states, [EnablementState::DisabledGlobally, EnablementState::DisabledWorkspace, EnablementState::EnabledWorkspace, EnablementState::EnabledGlobally, EnablementState::EnabledGlobally]);
}

#[test]
fn workspace_enablement_needs_a_workspace() {
    let mut profile = Storage::in_memory();
    let manifest = json!({});
    let mut enablement = Enablement { profile: &mut profile, workspace: None, virtual_workspace: false };
    assert_eq!(enablement.set_enablement(&[input("pub.a", &manifest)], 0, EnablementState::DisabledWorkspace), Err("No workspace.".into()));
}

#[test]
fn enabling_takes_dependencies_and_pack_members_along() {
    for key in ["extensionDependencies", "extensionPack"] {
        let mut fixture = Fixture::new();
        let (target, dependency) = (json!({ key: ["pub.b"] }), json!({}));
        let extensions = [input("pub.a", &target), input("pub.b", &dependency)];
        let mut enablement = fixture.enablement();
        enablement.set_user_state(&id("pub.b"), EnablementState::DisabledGlobally);
        enablement.set_user_state(&id("pub.a"), EnablementState::DisabledGlobally);
        assert_eq!(enablement.set_enablement(&extensions, 0, EnablementState::EnabledGlobally), stored(&[0, 1]));
        assert_eq!(enablement.state(&extensions, 1), EnablementState::EnabledGlobally);
    }
}

#[test]
fn disabled_dependency_disables_its_dependents() {
    let mut fixture = Fixture::new();
    let (dependency, dependent) = (json!({}), json!({ "extensionDependencies": ["pub.a"] }));
    let extensions = [input("pub.a", &dependency), input("pub.b", &dependent)];
    let mut enablement = fixture.enablement();
    enablement.set_enablement(&extensions, 0, EnablementState::DisabledWorkspace).unwrap();
    assert_eq!(enablement.state(&extensions, 1), EnablementState::DisabledByExtensionDependency);
    assert_eq!(enablement.cannot_change(&extensions, 1), Some("Cannot enable 'pub.b' extension because it depends on 'pub.a' extension that cannot be enabled".into()));
    // A missing dependency does not disable.
    assert_eq!(enablement.state(&extensions[1..], 0), EnablementState::EnabledGlobally);
}

#[test]
fn invalid_and_environment_states() {
    let mut fixture = Fixture::new();
    let manifest = json!({});
    let mut invalid = input("pub.a", &manifest);
    invalid.is_valid = false;
    let mut env_disabled = input("pub.b", &manifest);
    env_disabled.disabled_in_env = true;
    let mut env_enabled = input("pub.c", &manifest);
    env_enabled.enabled_in_env = true;
    let extensions = [invalid, env_disabled, env_enabled];
    let mut enablement = fixture.enablement();
    enablement.set_user_state(&id("pub.c"), EnablementState::DisabledGlobally);
    assert_eq!(enablement.state(&extensions, 0), EnablementState::DisabledByInvalidExtension);
    assert_eq!(enablement.state(&extensions, 1), EnablementState::DisabledByEnvironment);
    assert_eq!(enablement.state(&extensions, 2), EnablementState::EnabledByEnvironment);
    assert!(enablement.cannot_change(&extensions, 1).is_some());
    assert!(enablement.cannot_change(&extensions, 2).is_some());
}

#[test]
fn an_extension_without_virtual_workspace_support_is_disabled_in_a_virtual_workspace() {
    let mut fixture = Fixture::new();
    let (unsupported, dependent) = (json!({ "displayName": "Git", "capabilities": { "virtualWorkspaces": false } }), json!({ "extensionDependencies": ["pub.a"] }));
    let configured = json!({});
    let mut extensions = [input("pub.a", &unsupported), input("pub.b", &dependent)];
    extensions[0].virtual_workspace_support = virtual_workspace_support("pub.a", &unsupported, &configured);
    let mut enablement = fixture.enablement();
    assert_eq!(enablement.state(&extensions, 0), EnablementState::EnabledGlobally, "not in a virtual workspace");
    enablement.virtual_workspace = true;
    assert_eq!(enablement.state(&extensions, 0), EnablementState::DisabledByVirtualWorkspace);
    assert_eq!(enablement.state(&extensions, 1), EnablementState::DisabledByExtensionDependency);
    assert_eq!(enablement.cannot_change(&extensions, 0), Some("Cannot change enablement of Git extension because it does not support virtual workspaces".into()));
}

/// extensionEnablementService.test.ts "test extension is disabled by workspace trust" and "test extension without support
/// for untrusted workspaces can be enabled": enabling it asks for trust and stores nothing.
#[test]
fn an_extension_an_untrusted_window_disables_waits_for_trust() {
    let mut fixture = Fixture::new();
    let (blocked, dependent) = (json!({}), json!({ "extensionDependencies": ["pub.a"] }));
    let mut extensions = [input("pub.a", &blocked), input("pub.b", &dependent)];
    extensions[0].disabled_by_trust = true;
    let mut enablement = fixture.enablement();
    assert_eq!(enablement.state(&extensions, 0), EnablementState::DisabledByTrustRequirement);
    assert_eq!(enablement.state(&extensions, 1), EnablementState::DisabledByExtensionDependency);
    assert_eq!(enablement.cannot_change(&extensions, 0), None);
    let asks = Ok(EnablementChange { stored: Vec::new(), needs_trust: true });
    assert_eq!(enablement.set_enablement(&extensions, 0, EnablementState::EnabledWorkspace), asks);
    assert_eq!(enablement.set_enablement(&extensions, 1, EnablementState::EnabledWorkspace), asks, "its disabled dependency only waits for trust");
    assert_eq!(enablement.user_state(&id("pub.a")), EnablementState::EnabledGlobally);
    // The user's own choice wins, and enabling it again is stored.
    enablement.set_user_state(&id("pub.a"), EnablementState::DisabledGlobally);
    assert_eq!(enablement.state(&extensions, 0), EnablementState::DisabledGlobally);
    assert_eq!(enablement.set_enablement(&extensions, 0, EnablementState::EnabledGlobally), stored(&[0]));
    assert_eq!(enablement.state(&extensions, 0), EnablementState::DisabledByTrustRequirement);
}

/// `throwErrorIfCannotChangeWorkspaceEnablement` does not look at the dependencies: enabling for the workspace also works
/// when the dependency that waits for trust is not a direct one.
#[test]
fn enabling_for_the_workspace_asks_for_trust_through_a_dependency_chain() {
    let mut fixture = Fixture::new();
    let (blocked, middle, top) = (json!({}), json!({ "extensionDependencies": ["pub.a"] }), json!({ "extensionDependencies": ["pub.b"] }));
    let mut extensions = [input("pub.a", &blocked), input("pub.b", &middle), input("pub.c", &top)];
    extensions[0].disabled_by_trust = true;
    let change = fixture.enablement().set_enablement(&extensions, 2, EnablementState::EnabledWorkspace);
    assert_eq!(change, Ok(EnablementChange { stored: vec![2], needs_trust: true }));
}

#[test]
fn trust_is_not_asked_for_when_a_dependency_of_a_dependency_is_disabled() {
    let mut fixture = Fixture::new();
    let (bottom, blocked, top) = (json!({}), json!({ "extensionDependencies": ["pub.a"] }), json!({ "extensionDependencies": ["pub.b"] }));
    let mut extensions = [input("pub.a", &bottom), input("pub.b", &blocked), input("pub.c", &top)];
    extensions[1].disabled_by_trust = true;
    let mut enablement = fixture.enablement();
    enablement.set_user_state(&id("pub.a"), EnablementState::DisabledGlobally);
    assert_eq!(enablement.set_enablement(&extensions, 2, EnablementState::DisabledWorkspace), stored(&[2]));
}

#[test]
fn virtual_workspace_support_reads_the_setting_then_the_manifest() {
    let limited = json!({ "capabilities": { "virtualWorkspaces": { "supported": "limited", "description": "Read only." } } });
    let unsupported = json!({ "capabilities": { "virtualWorkspaces": false } });
    assert_eq!(virtual_workspace_support("pub.a", &json!({}), &json!({})), VirtualWorkspaceSupport::Supported);
    assert_eq!(virtual_workspace_support("pub.a", &limited, &json!({})), VirtualWorkspaceSupport::Limited);
    assert_eq!(virtual_workspace_support("pub.a", &unsupported, &json!({})), VirtualWorkspaceSupport::Unsupported);
    assert_eq!(virtual_workspace_support("pub.a", &unsupported, &json!({ "Pub.A": true })), VirtualWorkspaceSupport::Supported);
    assert_eq!(virtual_workspace_support("pub.a", &json!({}), &json!({ "pub.a": false })), VirtualWorkspaceSupport::Unsupported);
}

#[test]
fn language_packs_cannot_change_enablement() {
    let mut fixture = Fixture::new();
    let manifest = json!({ "displayName": "German", "contributes": { "localizations": [{ "languageId": "de" }] } });
    assert_eq!(fixture.enablement().cannot_change(&[input("pub.a", &manifest)], 0), Some("Cannot change enablement of German extension because it contributes language packs.".into()));
}

#[test]
fn uninstall_resets_the_lists() {
    let mut fixture = Fixture::new();
    let mut enablement = fixture.enablement();
    enablement.set_user_state(&id("pub.a"), EnablementState::DisabledWorkspace);
    enablement.set_user_state(&id("pub.a"), EnablementState::DisabledGlobally);
    enablement.reset(&id("pub.a"));
    assert_eq!(enablement.user_state(&id("pub.a")), EnablementState::EnabledGlobally);
}

#[test]
fn identifiers_match_by_uuid_first() {
    let a = Identifier { id: "pub.a".into(), uuid: Some("1".into()) };
    assert!(a.same(&Identifier { id: "PUB.A".into(), uuid: None }));
    assert!(!a.same(&Identifier { id: "pub.a".into(), uuid: Some("2".into()) }));
    assert!(a.same(&Identifier { id: "pub.renamed".into(), uuid: Some("1".into()) }));
}
