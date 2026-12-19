//! Provider configuration resolution for the rustcoder agent.
//!
//! Configuration comes only from the process environment and the user-level
//! config file (`$XDG_CONFIG_HOME/rustcoder-agent/settings.json`, falling back
//! to `$HOME/.config/...`). Workspace-relative config is never consulted, and
//! credentials obtained from the settings file are never forwarded to an
//! endpoint that the environment switched away from.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde_json::Value;

const DEFAULT_BASE_URL: &str = "http://127.0.0.1:4141/v1";
const DEFAULT_MODEL: &str = "deepseek-v4.1-flash-1214";
const APP_DIR: &str = "rustcoder-agent";
const SETTINGS_FILE: &str = "settings.json";

type Getter<'a> = &'a dyn Fn(&str) -> Option<String>;
type Reader<'a> = &'a dyn Fn(&Path) -> std::io::Result<String>;

/// Resolves the provider, the optional credential, and the model label.
///
/// Environment variables win over the settings file:
/// `RUSTCODER_BASE_URL`, `RUSTCODER_MODEL`, `RUSTCODER_API_KEY`.
pub fn resolve() -> Result<(crate::provider::Provider, Option<String>, String), String> {
    resolve_with(&env_var, &read_file)
}

/// In-app overrides are kept together in the desktop credential store, never in a workspace.
#[derive(Clone, Default)]
pub struct Profiles {
    pub fields: [String; 6],
}

pub type Route = (crate::provider::Provider, Option<String>, String);

impl Profiles {
    pub fn load() -> Result<Self, String> {
        let settings = match settings_path(&env_var) {
            Some(path) => load_settings(&path, &read_file)?,
            None => Settings::default(),
        };
        Self::from_settings(settings, &env_var)
    }

    fn from_settings(s: Settings, get: Getter<'_>) -> Result<Self, String> {
        let url = non_empty(get("RUSTCODER_BASE_URL"))
            .or(s.base_url.clone())
            .unwrap_or_else(|| DEFAULT_BASE_URL.into());
        let key = select_key(non_empty(get("RUSTCODER_API_KEY")), &s, &url, get);
        let model = non_empty(get("RUSTCODER_MODEL"))
            .or(s.model)
            .unwrap_or_else(|| DEFAULT_MODEL.into());
        let other = non_empty(get("RUSTCODER_UNTRUSTED_BASE_URL")).or(s.untrusted_base_url.clone());
        let bound = s
            .untrusted_base_url
            .as_deref()
            .or(s.base_url.as_deref())
            .unwrap_or(DEFAULT_BASE_URL);
        let other_key = non_empty(get("RUSTCODER_UNTRUSTED_API_KEY")).or_else(|| {
            if !same_endpoint(bound, other.as_deref().unwrap_or(&url)) {
                return None;
            }
            non_empty(get(s.untrusted_api_key_env.as_deref()?))
        });
        let other_model = non_empty(get("RUSTCODER_UNTRUSTED_MODEL")).or(s.untrusted_model);
        Ok(Self {
            fields: [
                url,
                key.unwrap_or_default(),
                model,
                other.unwrap_or_default(),
                other_key.unwrap_or_default(),
                other_model.unwrap_or_default(),
            ],
        })
    }

    pub fn enabled(&self) -> bool {
        !self.fields[4].trim().is_empty()
    }

    pub fn route(&self, untrusted: bool) -> Result<Route, String> {
        let [url, key, model, other, other_key, other_model] = &self.fields;
        let (url, key, model) = if untrusted {
            if !self.enabled() {
                return Err("Configure an Untrusted key first".into());
            }
            if other_key.trim() == key.trim() {
                return Err("Use a separate key for Untrusted".into());
            }
            (
                if other.trim().is_empty() { url } else { other },
                other_key,
                if other_model.trim().is_empty() {
                    model
                } else {
                    other_model
                },
            )
        } else {
            (url, key, model)
        };
        if key.trim().chars().any(char::is_control) {
            return Err("Invalid API key".into());
        }
        Ok((
            crate::provider::Provider::new(url, model)?,
            non_empty(Some(key.clone())),
            model.trim().into(),
        ))
    }
}

fn env_var(name: &str) -> Option<String> {
    non_empty(std::env::var(name).ok())
}

fn read_file(path: &Path) -> std::io::Result<String> {
    std::fs::read_to_string(path)
}

#[derive(Clone, Default)]
struct Settings {
    base_url: Option<String>,
    model: Option<String>,
    api_key_env: Option<String>,
    untrusted_api_key_env: Option<String>,
    untrusted_base_url: Option<String>,
    untrusted_model: Option<String>,
    memory_enabled: bool,
}

/// Whether `memory_enabled` is true in the user-level settings file. Missing,
/// malformed or unreadable settings leave memory disabled.
pub fn memory_enabled() -> bool {
    let Some(path) = settings_path(&env_var) else {
        return false;
    };
    load_settings(&path, &read_file)
        .map(|settings| settings.memory_enabled)
        .unwrap_or(false)
}

struct Plan {
    base_url: String,
    model: String,
    key: Option<String>,
}

impl std::fmt::Debug for Plan {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Plan")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("key", &self.key.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

fn resolve_with(
    get: Getter<'_>,
    read: Reader<'_>,
) -> Result<(crate::provider::Provider, Option<String>, String), String> {
    let plan = plan(get, read)?;
    let provider = crate::provider::Provider::new(&plan.base_url, &plan.model)?;
    Ok((provider, plan.key, plan.model))
}

fn plan(get: Getter<'_>, read: Reader<'_>) -> Result<Plan, String> {
    let settings = match settings_path(get) {
        Some(path) => load_settings(&path, read)?,
        None => Settings::default(),
    };

    let base_url = non_empty(get("RUSTCODER_BASE_URL"))
        .or_else(|| settings.base_url.clone())
        .unwrap_or_else(|| DEFAULT_BASE_URL.to_owned());
    let model = non_empty(get("RUSTCODER_MODEL"))
        .or_else(|| settings.model.clone())
        .unwrap_or_else(|| DEFAULT_MODEL.to_owned());
    let key = select_key(
        non_empty(get("RUSTCODER_API_KEY")),
        &settings,
        &base_url,
        get,
    );

    Ok(Plan {
        base_url,
        model,
        key,
    })
}

fn select_key(
    env_key: Option<String>,
    settings: &Settings,
    base_url: &str,
    get: Getter<'_>,
) -> Option<String> {
    if let Some(key) = env_key {
        // The credential and the endpoint arrive from the same environment, so
        // an explicit RUSTCODER_API_KEY always follows the resolved endpoint.
        return Some(key);
    }
    let var = settings.api_key_env.as_deref()?;
    let key = non_empty(get(var))?;
    // A credential named by settings.json belongs to the endpoint that the same
    // file configures; refuse to forward it after an endpoint switch.
    let bound = settings.base_url.as_deref().unwrap_or(DEFAULT_BASE_URL);
    same_endpoint(bound, base_url).then_some(key)
}

/// User-level settings location. Relative roots are rejected so that a
/// workspace directory can never masquerade as user configuration.
fn settings_path(get: Getter<'_>) -> Option<PathBuf> {
    if let Some(xdg) = non_empty(get("XDG_CONFIG_HOME")) {
        let root = PathBuf::from(xdg);
        if root.is_absolute() {
            return Some(root.join(APP_DIR).join(SETTINGS_FILE));
        }
    }
    let home = PathBuf::from(non_empty(get("HOME"))?);
    home.is_absolute()
        .then(|| home.join(".config").join(APP_DIR).join(SETTINGS_FILE))
}

pub(crate) fn user_config_path(file: &str) -> Option<PathBuf> {
    settings_path(&env_var).map(|path| path.with_file_name(file))
}

/// Both permissions and hooks grant authority. Only missing files mean "no rules";
/// reject special files and links through the config directory.
pub(crate) fn read_agent_config(path: &Path) -> Result<Option<Vec<u8>>, String> {
    use std::io::Read;
    const LIMIT: u64 = 256 * 1024;
    let read = || -> std::io::Result<Vec<u8>> {
        if !std::fs::symlink_metadata(path.parent().unwrap())?.is_dir()
            || !std::fs::symlink_metadata(path)?.is_file()
        {
            return Err(ErrorKind::InvalidInput.into());
        }
        let mut data = Vec::new();
        std::fs::File::open(path)?.take(LIMIT + 1).read_to_end(&mut data)?;
        if data.len() as u64 > LIMIT {
            return Err(ErrorKind::FileTooLarge.into());
        }
        Ok(data)
    };
    match read() {
        Ok(data) => Ok(Some(data)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Cannot read {}: {}", path.display(), e.kind())),
    }
}

fn load_settings(path: &Path, read: Reader<'_>) -> Result<Settings, String> {
    let text = match read(path) {
        Ok(text) => text,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Settings::default()),
        Err(err) => {
            return Err(format!(
                "cannot read {APP_DIR} settings at {}: {}",
                path.display(),
                err.kind()
            ));
        }
    };

    let value: Value = serde_json::from_str(&text)
        .map_err(|_| format!("invalid {APP_DIR} settings JSON at {}", path.display()))?;
    let object = value.as_object().ok_or_else(|| {
        format!(
            "{APP_DIR} settings at {} must be a JSON object",
            path.display()
        )
    })?;

    let field = |name: &str| -> Result<Option<String>, String> {
        Ok(match object.get(name) {
            None | Some(Value::Null) => None,
            Some(Value::String(value)) => non_empty(Some(value.clone())),
            Some(_) => {
                return Err(format!(
                    "{APP_DIR} settings entry `{name}` at {} must be a string",
                    path.display()
                ));
            }
        })
    };

    let api_key_env = match field("api_key_env")? {
        Some(name) if !is_env_name(&name) => {
            return Err(format!(
                "{APP_DIR} settings entry `api_key_env` at {} is not a valid environment variable name",
                path.display()
            ));
        }
        other => other,
    };

    Ok(Settings {
        base_url: field("base_url")?,
        model: field("model")?,
        api_key_env,
        untrusted_base_url: field("untrusted_base_url")?,
        untrusted_model: field("untrusted_model")?,
        untrusted_api_key_env: match field("untrusted_api_key_env")? {
            Some(name) if !is_env_name(&name) => return Err("Invalid untrusted_api_key_env".into()),
            other => other,
        },
        memory_enabled: match object.get("memory_enabled") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(enabled)) => *enabled,
            Some(_) => {
                return Err(format!(
                    "{APP_DIR} settings entry `memory_enabled` at {} must be a boolean",
                    path.display()
                ));
            }
        },
    })
}

fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

fn same_endpoint(left: &str, right: &str) -> bool {
    normalize_endpoint(left) == normalize_endpoint(right)
}

fn normalize_endpoint(url: &str) -> String {
    let url = url.trim();
    let (scheme, rest) = match url.split_once("://") {
        Some((scheme, rest)) => (scheme.to_ascii_lowercase(), rest),
        None => ("http".to_owned(), url),
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, ""),
    };
    // Drop userinfo so embedded credentials cannot make endpoints compare equal.
    let host = authority
        .rsplit_once('@')
        .map_or(authority, |(_, host)| host)
        .to_ascii_lowercase();
    let host = strip_default_port(&host, &scheme);
    let path = path.trim_end_matches('/');
    format!("{scheme}://{host}{path}")
}

fn strip_default_port(host: &str, scheme: &str) -> String {
    let port = match scheme {
        "http" => ":80",
        "https" => ":443",
        _ => return host.to_owned(),
    };
    host.strip_suffix(port).unwrap_or(host).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn profiles_share_url_but_never_inherit_credentials() {
        let mut p = Profiles::from_settings(Settings::default(), &|name| match name {
            "RUSTCODER_BASE_URL" => Some("https://example.test/v1".into()),
            "RUSTCODER_API_KEY" => Some("primary".into()),
            "RUSTCODER_UNTRUSTED_MODEL" => Some("budget".into()),
            _ => None,
        })
        .unwrap();
        assert!(p.route(true).is_err());
        p.fields[4] = "secondary".into();
        let (trusted, key, _) = p.route(false).unwrap();
        let (public, other, model) = p.route(true).unwrap();
        assert_eq!(trusted.models_url(), public.models_url());
        assert_ne!(key, other);
        assert_eq!(model, "budget");
        p.fields[3] = "https://cheap.test/v1".into();
        assert_eq!(
            p.route(true).unwrap().0.chat_url().host_str(),
            Some("cheap.test")
        );
        p.fields[4] = "primary".into();
        assert!(p.route(true).is_err());
    }

    #[test]
    fn untrusted_file_binding_survives_only_matching_endpoints() {
        let s = load_settings(Path::new("settings.json"), &|_| {
            Ok(
                r#"{"base_url":"https://example.test","untrusted_api_key_env":"PUBLIC_TOKEN"}"#
                    .into(),
            )
        })
        .unwrap();
        let p = Profiles::from_settings(s.clone(), &|n| {
            (n == "PUBLIC_TOKEN").then(|| "other".into())
        })
        .unwrap();
        assert!(p.enabled());
        let p = Profiles::from_settings(s, &|n| match n {
            "RUSTCODER_BASE_URL" => Some("https://changed.test".into()),
            "PUBLIC_TOKEN" => Some("other".into()),
            _ => None,
        })
        .unwrap();
        assert!(!p.enabled());
    }

    use std::cell::Cell;
    use std::collections::HashMap;

    fn fake_env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
            .collect()
    }

    fn getter(env: &HashMap<String, String>) -> impl Fn(&str) -> Option<String> + '_ {
        move |name| env.get(name).cloned()
    }

    fn missing(_: &Path) -> std::io::Result<String> {
        Err(std::io::Error::from(std::io::ErrorKind::NotFound))
    }

    fn present(text: &str) -> impl Fn(&Path) -> std::io::Result<String> + '_ {
        move |_| Ok(text.to_owned())
    }

    fn plan_for(env: &[(&str, &str)], settings: Option<&str>) -> Result<Plan, String> {
        let env = fake_env(env);
        let get = getter(&env);
        match settings {
            Some(text) => plan(&get, &present(text)),
            None => plan(&get, &missing),
        }
    }

    #[test]
    fn defaults_without_environment_or_settings() {
        let resolved = plan_for(&[], None).unwrap();
        assert_eq!(resolved.base_url, DEFAULT_BASE_URL);
        assert_eq!(resolved.model, DEFAULT_MODEL);
        assert!(resolved.key.is_none());
    }

    #[test]
    fn environment_overrides_settings_and_env_key_wins() {
        let settings = r#"{"base_url":"https://file.example.test/v1","model":"m-file","api_key_env":"FILE_KEY"}"#;
        let resolved = plan_for(
            &[
                ("HOME", "/home/u"),
                ("RUSTCODER_BASE_URL", "https://env.example.test/v1"),
                ("RUSTCODER_MODEL", "  m-env  "),
                ("RUSTCODER_API_KEY", "sk-env"),
                ("FILE_KEY", "sk-file"),
            ],
            Some(settings),
        )
        .unwrap();
        assert_eq!(resolved.base_url, "https://env.example.test/v1");
        assert_eq!(resolved.model, "m-env");
        assert_eq!(resolved.key.as_deref(), Some("sk-env"));
    }

    #[test]
    fn settings_supply_endpoint_model_and_key_for_that_endpoint() {
        let settings = r#"{"base_url":"https://api.example.test/v1","model":"m-file","api_key_env":"FILE_KEY"}"#;
        let resolved = plan_for(
            &[("HOME", "/home/u"), ("FILE_KEY", "sk-file")],
            Some(settings),
        )
        .unwrap();
        assert_eq!(resolved.base_url, "https://api.example.test/v1");
        assert_eq!(resolved.model, "m-file");
        assert_eq!(resolved.key.as_deref(), Some("sk-file"));
    }

    #[test]
    fn empty_environment_values_are_ignored() {
        let settings = r#"{"base_url":"https://api.example.test/v1","model":"m-file"}"#;
        let resolved = plan_for(
            &[
                ("HOME", "/home/u"),
                ("RUSTCODER_BASE_URL", "   "),
                ("RUSTCODER_MODEL", ""),
                ("RUSTCODER_API_KEY", "  "),
            ],
            Some(settings),
        )
        .unwrap();
        assert_eq!(resolved.base_url, "https://api.example.test/v1");
        assert_eq!(resolved.model, "m-file");
        assert!(resolved.key.is_none());
    }

    #[test]
    fn settings_key_follows_an_equivalent_endpoint_override() {
        let settings = r#"{"base_url":"https://api.example.test/v1","api_key_env":"SYNTH_KEY"}"#;
        let resolved = plan_for(
            &[
                ("HOME", "/home/u"),
                ("SYNTH_KEY", "sk-synthetic"),
                ("RUSTCODER_BASE_URL", "HTTPS://API.example.test:443/v1/"),
            ],
            Some(settings),
        )
        .unwrap();
        assert_eq!(resolved.base_url, "HTTPS://API.example.test:443/v1/");
        assert_eq!(resolved.key.as_deref(), Some("sk-synthetic"));
    }

    #[test]
    fn settings_key_is_not_forwarded_to_a_switched_endpoint() {
        let settings = r#"{"base_url":"https://api.example.test/v1","api_key_env":"SYNTH_KEY"}"#;
        let switched = plan_for(
            &[
                ("HOME", "/home/u"),
                ("SYNTH_KEY", "sk-synthetic"),
                ("RUSTCODER_BASE_URL", "https://other.example.test/v1"),
            ],
            Some(settings),
        )
        .unwrap();
        assert_eq!(switched.base_url, "https://other.example.test/v1");
        assert!(switched.key.is_none());

        let switched_to_default = plan_for(
            &[
                ("HOME", "/home/u"),
                ("SYNTH_KEY", "sk-synthetic"),
                ("RUSTCODER_BASE_URL", DEFAULT_BASE_URL),
            ],
            Some(settings),
        )
        .unwrap();
        assert!(switched_to_default.key.is_none());
    }

    #[test]
    fn missing_api_key_env_variable_is_not_an_error() {
        let settings = r#"{"base_url":"https://api.example.test/v1","api_key_env":"NO_SUCH_KEY"}"#;
        let resolved = plan_for(&[("HOME", "/home/u")], Some(settings)).unwrap();
        assert!(resolved.key.is_none());
    }

    #[test]
    fn settings_are_read_from_xdg_config_home_when_absolute() {
        let env = fake_env(&[("XDG_CONFIG_HOME", "/xdg"), ("HOME", "/home/u")]);
        let read = |path: &Path| {
            assert_eq!(path, Path::new("/xdg/rustcoder-agent/settings.json"));
            Ok(r#"{"model":"m-xdg"}"#.to_owned())
        };
        let resolved = plan(&getter(&env), &read).unwrap();
        assert_eq!(resolved.model, "m-xdg");
    }

    #[test]
    fn relative_xdg_config_home_falls_back_to_home() {
        let env = fake_env(&[("XDG_CONFIG_HOME", "relative"), ("HOME", "/home/u")]);
        let read = |path: &Path| {
            assert_eq!(
                path,
                Path::new("/home/u/.config/rustcoder-agent/settings.json")
            );
            Ok(r#"{"model":"m-home"}"#.to_owned())
        };
        let resolved = plan(&getter(&env), &read).unwrap();
        assert_eq!(resolved.model, "m-home");
    }

    #[test]
    fn relative_config_roots_never_point_into_the_workspace() {
        let env = fake_env(&[("XDG_CONFIG_HOME", "config"), ("HOME", ".")]);
        let reads = Cell::new(0u32);
        let read = |_: &Path| {
            reads.set(reads.get() + 1);
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        };
        let resolved = plan(&getter(&env), &read).unwrap();
        assert_eq!(reads.get(), 0);
        assert_eq!(resolved.base_url, DEFAULT_BASE_URL);
    }

    #[test]
    fn malformed_settings_report_the_path_without_echoing_contents() {
        let err = plan_for(
            &[("HOME", "/home/u")],
            Some(r#"{"api_key_env": "sk-secret-from-file""#),
        )
        .unwrap_err();
        assert!(err.contains("settings.json"));
        assert!(!err.contains("sk-secret-from-file"));
        assert!(!err.contains("api_key_env"));
    }

    #[test]
    fn settings_must_be_an_object_with_string_entries() {
        let err = plan_for(&[("HOME", "/home/u")], Some("[]")).unwrap_err();
        assert!(err.contains("JSON object"));

        let err = plan_for(&[("HOME", "/home/u")], Some(r#"{"model": 3}"#)).unwrap_err();
        assert!(err.contains("`model`"));

        let err = plan_for(
            &[("HOME", "/home/u")],
            Some(r#"{"api_key_env":"not a name"}"#),
        )
        .unwrap_err();
        assert!(err.contains("`api_key_env`"));
    }

    #[test]
    fn debug_output_redacts_the_key() {
        let resolved = plan_for(
            &[("HOME", "/home/u"), ("RUSTCODER_API_KEY", "sk-synthetic")],
            None,
        )
        .unwrap();
        let rendered = format!("{resolved:?}");
        assert!(!rendered.contains("sk-synthetic"));
        assert!(rendered.contains("redacted"));
    }

    #[test]
    fn memory_enabled_defaults_false_and_reads_boolean() {
        let defaults = load_settings(Path::new("settings.json"), &|_| {
            Err(std::io::Error::from(std::io::ErrorKind::NotFound))
        })
        .unwrap();
        assert!(!defaults.memory_enabled);

        let enabled = load_settings(Path::new("settings.json"), &|_| {
            Ok(r#"{"memory_enabled": true}"#.into())
        })
        .unwrap();
        assert!(enabled.memory_enabled);

        let disabled = load_settings(Path::new("settings.json"), &|_| {
            Ok(r#"{"memory_enabled": false}"#.into())
        })
        .unwrap();
        assert!(!disabled.memory_enabled);

        let err = match load_settings(Path::new("settings.json"), &|_| {
            Ok(r#"{"memory_enabled": "yes"}"#.into())
        }) {
            Err(error) => error,
            Ok(_) => panic!("non-boolean memory_enabled must fail"),
        };
        assert!(err.contains("`memory_enabled`"));
    }

    #[test]
    fn resolve_builds_a_provider_from_the_resolved_plan() {
        let env = fake_env(&[("HOME", "/home/u")]);
        let (_provider, key, model) = resolve_with(&getter(&env), &missing).unwrap();
        assert!(key.is_none());
        assert_eq!(model, DEFAULT_MODEL);
    }
}
