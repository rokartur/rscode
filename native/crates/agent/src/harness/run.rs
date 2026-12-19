use super::approval::Gate;
use super::r#loop::{run_inner, send_final};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;

const CHANNEL_CAP: usize = 64;

pub type Chat = fn(
    &crate::provider::Provider,
    &[Value],
    &[Value],
    Option<&str>,
    &AtomicBool,
    &mut dyn FnMut(&str),
) -> Result<Value, String>;

#[derive(Debug)]
pub enum Update {
    Text(String),
    Terminal { stderr: bool, chunk: String },
    Approval(String, Value),
    /// Open the Simple Browser beside the editor (integrated browser mirror).
    Browse(String),
    Checkpoint(crate::checkpoint::Checkpoint),
    Finished(Result<Vec<Value>, String>),
}

pub struct Run {
    rx: Mutex<Receiver<Update>>,
    cancel: Arc<AtomicBool>,
    gate: Arc<Gate>,
    journal: Arc<Mutex<Vec<Value>>>,
}

impl Run {
    pub fn start(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
    ) -> Self {
        Self::start_routed(provider, messages, bearer, root, None)
    }

    pub fn start_routed(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
        reviewer: Option<crate::settings::Route>,
    ) -> Self {
        Self::start_with_policy(
            provider,
            messages,
            bearer,
            root,
            reviewer,
            Default::default(),
        )
    }

    /// `root` must be None unless the workspace is trusted.
    pub fn start_with_policy(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
        reviewer: Option<crate::settings::Route>,
        policy: crate::policy::Policy,
    ) -> Self {
        Self::start_with_mcp(provider, messages, bearer, root, reviewer, policy, None)
    }

    pub fn start_with_mcp(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
        reviewer: Option<crate::settings::Route>,
        policy: crate::policy::Policy,
        server: Option<String>,
    ) -> Self {
        let servers = server.into_iter().collect();
        Self::start_with_routes(
            provider,
            messages,
            bearer,
            root,
            reviewer,
            None,
            policy,
            servers,
            None,
        )
    }

    /// Like `start_with_mcp`, but also carries a separate route a delegated subagent may use
    /// when its tool call explicitly requests `untrusted: true`.
    pub fn start_with_routes(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
        reviewer: Option<crate::settings::Route>,
        untrusted_reviewer: Option<crate::settings::Route>,
        policy: crate::policy::Policy,
        mcp_servers: Vec<String>,
        plan_path: Option<PathBuf>,
    ) -> Self {
        Self::start_with_transport(
            provider,
            messages,
            bearer,
            root,
            reviewer,
            untrusted_reviewer,
            policy,
            mcp_servers,
            plan_path,
            |p, messages, tools, key, cancel, emit| {
                crate::transport::chat(p, messages, tools, key, cancel, emit)
            },
        )
    }

    /// Use the same transport for the main turn and any delegated rounds.
    /// As with `start_with_policy`, only supply a trusted workspace root.
    pub fn start_with_transport(
        provider: crate::provider::Provider,
        messages: Vec<Value>,
        bearer: Option<String>,
        root: Option<PathBuf>,
        reviewer: Option<crate::settings::Route>,
        untrusted_reviewer: Option<crate::settings::Route>,
        policy: crate::policy::Policy,
        mcp_servers: Vec<String>,
        plan_path: Option<PathBuf>,
        chat: Chat,
    ) -> Self {
        let (tx, rx) = sync_channel(CHANNEL_CAP);
        let cancel = Arc::new(AtomicBool::new(false));
        let gate = Arc::new(Gate::new());

        let c = Arc::clone(&cancel);
        let g = Arc::clone(&gate);
        let journal = Arc::new(Mutex::new(Vec::new()));
        let progress = Arc::clone(&journal);

        thread::spawn(move || {
            let result = run_inner(
                chat,
                reviewer,
                untrusted_reviewer,
                provider,
                messages,
                bearer,
                root,
                c.as_ref(),
                g.as_ref(),
                &tx,
                &progress,
                policy,
                mcp_servers,
                plan_path,
            );
            send_final(&tx, c.as_ref(), Update::Finished(result));
        });

        Self {
            rx: Mutex::new(rx),
            cancel,
            gate,
            journal,
        }
    }

    pub fn interrupted_messages(&self) -> Vec<Value> {
        crate::turn_recovery::recover(&self.journal.lock().unwrap())
    }

    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.gate.wake();
    }

    pub fn poll(&self) -> Option<Update> {
        self.rx.lock().unwrap().try_recv().ok()
    }

    pub fn approve(&self, allow: bool) {
        self.gate.decide(allow);
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::SeqCst);
        self.gate.wake();
    }
}
