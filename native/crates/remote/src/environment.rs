//! remoteAgentEnvironmentChannel.ts `RemoteExtensionEnvironmentChannelClient.getEnvironmentData`: the
//! `remoteextensionsenvironment` channel's `getEnvironmentData` call and its `IRemoteAgentEnvironmentDTO` revived into
//! `IRemoteAgentEnvironment`.

use crate::cancellation::CancellationToken;
use crate::ipc::{CallError, Channel, ErrorData, Value};
use crate::protocol::RECONNECTION_GRACE_TIME_MS;
use serde_json::json;
use std::future::Future;

/// The channel name abstractRemoteAgentService.ts `_withChannel` uses.
pub const CHANNEL: &str = "remoteextensionsenvironment";

/// A revived `UriComponents` (uri.ts `URI.revive`: the components as sent, missing ones empty, no validation).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UriComponents {
    pub scheme: String,
    pub authority: String,
    pub path: String,
    pub query: String,
    pub fragment: String,
}

impl UriComponents {
    /// `URI.revive`: a falsy value stays absent.
    fn revive(json: &serde_json::Value) -> Option<Self> {
        let serde_json::Value::Object(components) = json else { return None };
        let part = |key: &str| components.get(key).and_then(serde_json::Value::as_str).unwrap_or_default().to_owned();
        Some(Self { scheme: part("scheme"), authority: part("authority"), path: part("path"), query: part("query"), fragment: part("fragment") })
    }
}

/// platform.ts `OperatingSystem`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OperatingSystem {
    Windows = 1,
    Macintosh = 2,
    Linux = 3,
}

impl OperatingSystem {
    fn from_number(number: u64) -> Option<Self> {
        match number {
            1 => Some(Self::Windows),
            2 => Some(Self::Macintosh),
            3 => Some(Self::Linux),
            _ => None,
        }
    }
}

/// `IRemoteAgentEnvironment`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RemoteEnvironment {
    pub pid: Option<u64>,
    pub connection_token: String,
    pub app_root: Option<UriComponents>,
    pub exec_path: String,
    pub tmp_dir: Option<UriComponents>,
    pub settings_path: Option<UriComponents>,
    pub mcp_resource: Option<UriComponents>,
    pub logs_path: Option<UriComponents>,
    pub extension_host_logs_path: Option<UriComponents>,
    pub global_storage_home: Option<UriComponents>,
    pub workspace_storage_home: Option<UriComponents>,
    pub local_history_home: Option<UriComponents>,
    pub user_home: Option<UriComponents>,
    pub os: Option<OperatingSystem>,
    pub arch: String,
    /// `performance.PerformanceMark[]`, as sent.
    pub marks: serde_json::Value,
    pub use_host_proxy: bool,
    /// `{ all, home }`, as sent (`revive` only marks its URIs).
    pub profiles: serde_json::Value,
    pub is_unsupported_glibc: bool,
    /// Milliseconds; the server's when it sent a number >= 0, else `RECONNECTION_GRACE_TIME_MS`.
    pub reconnection_grace_time: f64,
}

impl RemoteEnvironment {
    /// The `getEnvironmentData` reply revived.
    pub fn revive(data: &serde_json::Value) -> Self {
        let text = |key: &str| data[key].as_str().unwrap_or_default().to_owned();
        let uri = |key: &str| UriComponents::revive(&data[key]);
        let reconnection_grace_time = data["reconnectionGraceTime"].as_f64().filter(|time| *time >= 0.0).unwrap_or(RECONNECTION_GRACE_TIME_MS);
        Self {
            pid: data["pid"].as_u64(),
            connection_token: text("connectionToken"),
            app_root: uri("appRoot"),
            exec_path: text("execPath"),
            tmp_dir: uri("tmpDir"),
            settings_path: uri("settingsPath"),
            mcp_resource: uri("mcpResource"),
            logs_path: uri("logsPath"),
            extension_host_logs_path: uri("extensionHostLogsPath"),
            global_storage_home: uri("globalStorageHome"),
            workspace_storage_home: uri("workspaceStorageHome"),
            local_history_home: uri("localHistoryHome"),
            user_home: uri("userHome"),
            os: data["os"].as_u64().and_then(OperatingSystem::from_number),
            arch: text("arch"),
            marks: data["marks"].clone(),
            use_host_proxy: data["useHostProxy"] == true,
            profiles: data["profiles"].clone(),
            is_unsupported_glibc: data["isUnsupportedGlibc"] == true,
            reconnection_grace_time,
        }
    }
}

/// `IGetEnvironmentDataArguments`: `profile` left out for the default profile, as `JSON.stringify` drops `undefined`.
pub fn environment_args(remote_authority: &str, profile: Option<&str>) -> Value {
    let mut args = json!({ "remoteAuthority": remote_authority });
    if let Some(profile) = profile {
        args["profile"] = json!(profile);
    }
    Value::Object(args)
}

/// `getEnvironmentData`: the call goes out now; the future is its revived reply. A reply of `undefined` or `null`
/// fails as upstream's first field read of it throws.
pub fn get_environment_data(channel: &Channel, remote_authority: &str, profile: Option<&str>) -> impl Future<Output = Result<RemoteEnvironment, CallError>> + Send + 'static {
    let reply = channel.call("getEnvironmentData", environment_args(remote_authority, profile), &CancellationToken::none());
    async move {
        let data = match reply.await.unwrap_or(Err(CallError::Canceled))? {
            Value::Undefined => return Err(type_error("undefined")),
            Value::Object(serde_json::Value::Null) => return Err(type_error("null")),
            Value::Object(json) => json,
            _ => serde_json::Value::Null,
        };
        Ok(RemoteEnvironment::revive(&data))
    }
}

/// V8's message for `data.reconnectionGraceTime` of `undefined` or `null`.
fn type_error(of: &str) -> CallError {
    CallError::Error(ErrorData { message: format!("Cannot read properties of {of} (reading 'reconnectionGraceTime')"), name: Some("TypeError".into()), stack: None })
}

#[cfg(test)]
mod tests;
