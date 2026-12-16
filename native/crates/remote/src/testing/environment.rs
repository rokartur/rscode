//! S2's `remoteextensionsenvironment` channel, after remoteAgentEnvironmentImpl.ts `getEnvironmentData`
//! (`_getEnvironmentData` L97-135, its URIs through `transformOutgoingURIs` to `vscode-remote://<remoteAuthority>`).
//! Its observable is the arguments it received.

use crate::cancellation::CancellationToken;
use crate::ipc::{ErrorData, EventSink, Reply, ServerChannel, Value};
use serde_json::json;
use std::sync::Mutex;

/// How the fake answers `getEnvironmentData`.
#[derive(Debug, Clone, PartialEq)]
pub enum EnvironmentReply {
    Answer,
    /// Never answers.
    Hold,
    /// Rejects with this error message.
    Reject(String),
}

pub struct FakeEnvironment {
    /// The remote user's home path.
    pub home: String,
    pub reply: Mutex<EnvironmentReply>,
    /// The `getEnvironmentData` arguments received, in order.
    pub requests: Mutex<Vec<serde_json::Value>>,
}

impl FakeEnvironment {
    pub fn new(home: &str) -> Self {
        Self { home: home.to_owned(), reply: Mutex::new(EnvironmentReply::Answer), requests: Mutex::default() }
    }

    /// The DTO for `remote_authority`, with this home.
    pub fn dto(&self, remote_authority: &str) -> serde_json::Value {
        let uri = |path: String| json!({ "$mid": 1, "scheme": "vscode-remote", "authority": remote_authority, "path": path });
        let server = format!("{}/.vsrustium-server", self.home);
        json!({
            "pid": 4242,
            "connectionToken": "",
            "appRoot": uri(format!("{server}/bin/dev")),
            "execPath": format!("{server}/bin/dev/node"),
            "tmpDir": uri("/tmp".into()),
            "settingsPath": uri(format!("{server}/data/Machine/settings.json")),
            "mcpResource": uri(format!("{server}/data/Machine/mcp.json")),
            "logsPath": uri(format!("{server}/data/logs/20261209T000000")),
            "extensionHostLogsPath": uri(format!("{server}/data/logs/20261209T000000/exthost1")),
            "globalStorageHome": uri(format!("{server}/data/User/globalStorage")),
            "workspaceStorageHome": uri(format!("{server}/data/User/workspaceStorage")),
            "localHistoryHome": uri(format!("{server}/data/User/History")),
            "userHome": uri(self.home.clone()),
            "os": 3,
            "arch": "x64",
            "marks": [],
            "useHostProxy": false,
            "profiles": { "home": uri(format!("{server}/data/User/profiles")), "all": [] },
            "isUnsupportedGlibc": false,
            "reconnectionGraceTime": 10_800_000,
        })
    }
}

impl ServerChannel for FakeEnvironment {
    fn call(&self, _ctx: &Value, command: &str, arg: Value, _token: CancellationToken, reply: Reply) {
        let Value::Object(args) = arg else { return reply.reject(ErrorData { message: "invalid arguments".into(), ..ErrorData::default() }) };
        if command != "getEnvironmentData" {
            return reply.reject(ErrorData { message: format!("IPC Command {command} not found"), ..ErrorData::default() });
        }
        self.requests.lock().unwrap().push(args.clone());
        match self.reply.lock().unwrap().clone() {
            EnvironmentReply::Answer => reply.resolve(Value::Object(self.dto(args["remoteAuthority"].as_str().unwrap_or_default()))),
            // ipc.rs `ServerChannel`: a dropped `Reply` never answers.
            EnvironmentReply::Hold => drop(reply),
            EnvironmentReply::Reject(message) => reply.reject(ErrorData { message, name: Some("Error".into()), stack: None }),
        }
    }

    fn listen(&self, _ctx: &Value, _event: &str, _arg: Value, _sink: EventSink) -> Box<dyn Send> {
        Box::new(())
    }
}
