//! The remote agent connection of a remote window (P1 of port/notes.md "Remote (proposal)"):
//! abstractRemoteAgentService.ts `RemoteAgentConnection` (the management connection, its address provider and state
//! events), `getRawEnvironment`/`getEnvironment`/`endConnection`, remoteAgentService.ts
//! `RemoteConnectionFailureNotificationContribution`, and the parts of nativeExtensionService.ts `_resolveExtensions`
//! that watch the connection. Only a window with a remote authority gets here; a local window starts nothing.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{Context, Window};
use ::remote::clock::{Clock, SystemClock};
use ::remote::connection::{Address, AddressProvider, ConnectionError, ConnectionEvent, ConnectionOptions, LogLevel, ManagementConnection, READ_POLL, SocketFactory, TcpSocketFactory, connect_remote_agent_management};
use ::remote::environment::{self, RemoteEnvironment};
use ::remote::ipc::CallError;

use super::{ConnectionState, Workbench, localize, resolve_with_logging};
use crate::notifications::Severity;
use crate::remote_authority::{ConnectTo, ResolvedAuthority, ResolverError};

/// The sockets and clock a window's connection runs on: TCP and the system clock, or a test's fake server and clock
/// (port/notes.md "Remote (proposal)").
#[derive(Clone)]
pub(crate) struct RemoteConnector {
    pub socket_factory: Arc<dyn SocketFactory>,
    pub clock: Arc<dyn Clock>,
    pub read_poll: Duration,
}

impl Default for RemoteConnector {
    fn default() -> Self {
        Self { socket_factory: Arc::new(TcpSocketFactory), clock: Arc::new(SystemClock::new()), read_poll: READ_POLL }
    }
}

/// The window's management connection; dropped, it ends as `endConnection` does (Disconnect, then drain), so a window
/// that goes away without a shutdown does not leave the server waiting out its grace time.
pub(crate) struct AgentConnection(Option<ManagementConnection>);

impl AgentConnection {
    fn connection(&self) -> &ManagementConnection {
        self.0.as_ref().expect("taken only by end")
    }

    /// `endConnection` on a thread of its own, so a peer that stops reading blocks that thread and not the caller's;
    /// the receiver settles once the Disconnect is out.
    fn end(&mut self) -> Option<oneshot::Receiver<()>> {
        let connection = self.0.take()?;
        let (ended, receiver) = oneshot::channel();
        // A thread that cannot start drops the connection unended: the server waits out its grace time.
        drop(std::thread::Builder::new().name("remote-end".into()).spawn(move || {
            connection.end();
            let _ = ended.send(());
        }));
        Some(receiver)
    }
}

impl Drop for AgentConnection {
    fn drop(&mut self) {
        drop(self.end());
    }
}

/// What the connection's threads hand the window's GPUI loop.
enum AgentEvent {
    /// `connectRemoteAgentManagement` settled.
    Connected(Result<AgentConnection, ConnectionError>),
    /// `onDidStateChange`, from the `ConnectionGain` of the connection this window created (L260-263).
    State(ConnectionEvent),
    Log(LogLevel, String),
    /// `onReconnecting`: the address provider waits for this re-resolve.
    Reresolve(oneshot::Sender<Result<Address, ConnectionError>>),
}

/// abstractRemoteAgentService.ts `_createConnection`'s `addressProvider` (L229-237): the first call answers the
/// initial resolve; a later one fires `onReconnecting`, which a resolved window answers with a new resolve
/// (nativeExtensionService.ts L431 `_resolveAuthorityAgain`) and a window whose resolve failed answers with the same
/// error (`resolveAuthority` returns the rejected result until a new resolve, and none comes).
struct WindowAddressProvider {
    initial: Result<Address, ConnectionError>,
    first_call: AtomicBool,
    events: mpsc::UnboundedSender<AgentEvent>,
}

impl AddressProvider for WindowAddressProvider {
    fn get_address(&self) -> Result<Address, ConnectionError> {
        if self.first_call.swap(false, Ordering::SeqCst) || self.initial.is_err() {
            return self.initial.clone();
        }
        let (sender, receiver) = oneshot::channel();
        // A window that is gone answers `Canceled`: the attempt fails and the connect loop ends.
        drop(self.events.unbounded_send(AgentEvent::Reresolve(sender)));
        futures::executor::block_on(receiver).unwrap_or_else(|_| Err(ConnectionError::new("Canceled")))
    }
}

/// `{ connectTo, connectionToken }` of a resolve, or its error as the connection sees it.
fn address_of(resolved: &Result<ResolvedAuthority, ResolverError>) -> Result<Address, ConnectionError> {
    match resolved {
        Ok(ResolvedAuthority { connect_to: ConnectTo::WebSocket { host, port }, connection_token, .. }) => Ok(Address { host: host.clone(), port: *port, connection_token: connection_token.clone() }),
        // Port decision (notes.md "Remote (proposal)"): no managed sockets through the extension host yet.
        Ok(ResolvedAuthority { connect_to: ConnectTo::Managed { .. }, .. }) => Err(ConnectionError::new("Managed remote connections are not supported yet")),
        // The connection reads only the message and `isHandled` of a resolver error.
        Err(error) => Err(ConnectionError { message: error.message.clone(), code: None, handled: error.handled }),
    }
}

/// logService levels of the Window log.
fn window_level(level: LogLevel) -> u8 {
    match level {
        LogLevel::Trace => 1,
        LogLevel::Info => 3,
        LogLevel::Error => 5,
    }
}

/// `err ? err.message : ''` of a rejected `getEnvironmentData` (remoteAgentService.ts L70) as nls.ts `_format` puts it
/// in the message: a falsy rejection is `''`; a string `message` is itself, a number, boolean or null one `String(arg)`;
/// an array or object one leaves `{0}` in place; any other rejection has no `message`, which shows as `undefined`.
pub(super) fn call_error_message(error: &CallError) -> String {
    use ::remote::ipc::Value;
    use serde_json::Value as Json;
    match error {
        CallError::Error(data) => data.message.clone(),
        // errors.ts `CancellationError`'s message.
        CallError::Canceled => "Canceled".into(),
        // The falsy values the decoder produces (`Value::from_json`: `''` is a string, `0` an `Int`).
        CallError::Value(Value::Undefined | Value::Int(0) | Value::Object(Json::Null | Json::Bool(false))) => String::new(),
        CallError::Value(Value::String(text)) if text.is_empty() => String::new(),
        CallError::Value(Value::Object(Json::Object(fields))) => match fields.get("message") {
            None => "undefined".into(),
            Some(Json::String(text)) => text.clone(),
            Some(Json::Null) => "null".into(),
            Some(Json::Bool(value)) => value.to_string(),
            Some(Json::Number(number)) => number.as_f64().unwrap_or_default().to_string(),
            Some(Json::Array(_) | Json::Object(_)) => "{0}".into(),
        },
        CallError::Value(_) => "undefined".into(),
    }
}

impl Workbench {
    /// `_createConnection` once the resolve settled (the first `getRawEnvironment` waits on it): the blocking connect
    /// on its own thread, its events into this window's GPUI loop.
    pub(super) fn start_remote_agent(&self, resolved: &Result<ResolvedAuthority, ResolverError>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(authority) = self.remote.authority.clone() else { return };
        let connector = self.remote.connector.clone().unwrap_or_default();
        let (events, mut receiver) = mpsc::unbounded();
        let address_provider = Arc::new(WindowAddressProvider { initial: address_of(resolved), first_call: AtomicBool::new(true), events: events.clone() });
        let log_events = events.clone();
        let options = ConnectionOptions {
            commit: crate::product::get("commit").as_str().map(String::from),
            quality: crate::product::quality().map(String::from),
            address_provider,
            socket_factory: connector.socket_factory,
            clock: connector.clock,
            log: Arc::new(move |level, line| drop(log_events.unbounded_send(AgentEvent::Log(level, line.to_owned())))),
            read_poll: connector.read_poll,
        };
        let state_events = events.clone();
        let gained = AtomicBool::new(false);
        let on_state = Arc::new(move |event: &ConnectionEvent| {
            // L260: only the events of the connection this window created, which starts with its `ConnectionGain`;
            // the initial failure's static `triggerPermanentFailure` reaches no connection (L534-540).
            if *event == ConnectionEvent::ConnectionGain {
                gained.store(true, Ordering::SeqCst);
            }
            if gained.load(Ordering::SeqCst) {
                drop(state_events.unbounded_send(AgentEvent::State(event.clone())));
            }
        });
        let thread_authority = authority.clone();
        std::thread::Builder::new()
            .name("remote-connect".into())
            .spawn(move || {
                let result = connect_remote_agent_management(options, &thread_authority, "renderer", on_state);
                // A window gone by now drops the connection with the event, which ends it.
                drop(events.unbounded_send(AgentEvent::Connected(result.map(|connection| AgentConnection(Some(connection))))));
            })
            .expect("spawn remote-connect thread");
        cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = receiver.next().await {
                if this.update_in(cx, |workbench, window, cx| workbench.remote_agent_event(&authority, event, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn remote_agent_event(&mut self, authority: &str, event: AgentEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            AgentEvent::Log(level, line) => self.output.log_window(window_level(level), &line),
            AgentEvent::Connected(Ok(connection)) => {
                self.fetch_remote_environment(&connection, authority, window, cx);
                self.remote.agent = Some(connection);
            }
            AgentEvent::Connected(Err(error)) => self.remote_environment_failed(&error.message, error.handled, cx),
            AgentEvent::State(event) => self.remote_agent_state(&event, cx),
            AgentEvent::Reresolve(answer) => {
                // abstractExtensionService.ts `_resolveAuthorityAgain`: one resolve, then its result or error (no
                // address: `_getTroubleshootingURL` is null).
                let authority = authority.to_owned();
                cx.spawn_in(window, async move |this, cx| {
                    let result = resolve_with_logging(this.clone(), cx.clone(), authority).await;
                    let _ = this.update(cx, |workbench, _| workbench.remote.connect_to = result.as_ref().ok().map(|resolved| resolved.connect_to.clone()));
                    drop(answer.send(address_of(&result)));
                })
                .detach();
            }
        }
    }

    /// remoteIndicator.ts L273-292, and nativeExtensionService.ts L426-428: a lost connection clears the resolved
    /// authority (the troubleshooting address goes with it).
    pub(super) fn remote_agent_state(&mut self, event: &ConnectionEvent, cx: &mut Context<Self>) {
        let state = match event {
            ConnectionEvent::ConnectionLost { .. } => {
                self.remote.connect_to = None;
                ConnectionState::Reconnecting
            }
            ConnectionEvent::ReconnectionPermanentFailure { .. } => ConnectionState::Disconnected,
            ConnectionEvent::ConnectionGain => ConnectionState::Connected,
        };
        self.set_connection_state(state, cx);
    }

    /// remoteIndicator.ts `setConnectionState`: only a change redraws.
    pub(super) fn set_connection_state(&mut self, state: ConnectionState, cx: &mut Context<Self>) {
        if self.remote.state != state {
            self.remote.state = state;
            cx.notify();
        }
    }

    /// `getRawEnvironment`'s `getEnvironmentData` (L57-75), once per connection: the profile unless it is the
    /// default one (L61). The call writes to the socket, so it runs on a thread of its own.
    fn fetch_remote_environment(&self, connection: &AgentConnection, authority: &str, window: &mut Window, cx: &mut Context<Self>) {
        let profile = self.user_data_profiles.state.as_ref().map(|state| &state.current).filter(|current| !current.is_default).map(|current| current.id.clone());
        let channel = connection.connection().client().channel(environment::CHANNEL);
        let authority = authority.to_owned();
        let (replied, reply) = oneshot::channel();
        // As `AgentConnection::end`: a thread that cannot start drops the sender, and the call fails `Canceled`.
        drop(std::thread::Builder::new().name("remote-environment".into()).spawn(move || drop(replied.send(futures::executor::block_on(environment::get_environment_data(&channel, &authority, profile.as_deref()))))));
        cx.spawn_in(window, async move |this, cx| {
            let result = reply.await.unwrap_or(Err(CallError::Canceled));
            let _ = this.update(cx, |workbench, cx| workbench.remote_environment_fetched(result, cx));
        })
        .detach();
    }

    fn remote_environment_fetched(&mut self, result: Result<RemoteEnvironment, CallError>, cx: &mut Context<Self>) {
        // The connection ended (`endConnection` on shutdown): its canceled call is not a failure to report.
        if self.remote.agent.is_none() {
            return;
        }
        let environment = match result {
            Ok(environment) => environment,
            Err(error) => return self.remote_environment_failed(&call_error_message(&error), false, cx),
        };
        let grace_time = environment.reconnection_grace_time;
        self.output.log_window(3, &format!("[reconnection-grace-time] Client received grace time from server: {grace_time}ms ({}s)", (grace_time / 1000.0).floor()));
        if let Some(agent) = &self.remote.agent {
            agent.connection().update_grace_time(grace_time);
        }
        self.remote.environment = Some(Ok(environment));
        cx.notify();
    }

    /// A rejected `getRawEnvironment`: remoteAgentService.ts L51-73 prompts unless the resolver handled the error;
    /// after a successful resolve, nativeExtensionService.ts L438-441 also reports the missing environment.
    fn remote_environment_failed(&mut self, message: &str, handled: bool, cx: &mut Context<Self>) {
        self.remote.environment = Some(Err(message.to_owned()));
        if !handled {
            // `_getTroubleshootingURL`: the resolved WebSocket address's `/version`. "Open Developer Tools" is left
            // out: the port has no developer tools (notes.md "Remote (proposal)").
            let url = match &self.remote.connect_to {
                Some(ConnectTo::WebSocket { host, port }) => Some(format!("http://{host}:{port}/version")),
                _ => None,
            };
            let open_in_browser = localize("vs/workbench/services/remote/electron-browser/remoteAgentService#directUrl", "Open in browser");
            let choices: Vec<&str> = url.iter().map(|_| open_in_browser.as_str()).collect();
            let answer = self.prompt_notification(Severity::Error, super::connection_error(message), &choices);
            if let Some(url) = url {
                cx.spawn(async move |_, cx| {
                    if answer.await == Ok(Ok(serde_json::json!(0))) {
                        let _ = cx.update(|cx| cx.open_url(&url));
                    }
                })
                .detach();
            }
        }
        if self.remote.resolved {
            self.notify_error(localize("vs/workbench/services/extensions/electron-browser/nativeExtensionService#getEnvironmentFailure", "Could not fetch remote environment"));
        }
        cx.notify();
    }

    /// abstractRemoteAgentService.ts `endConnection` on shutdown (Disconnect, then drain) off the UI thread, settled
    /// once the Disconnect is out; nothing in a local window.
    pub(crate) fn end_remote_connection(&mut self) -> Option<oneshot::Receiver<()>> {
        self.remote.agent.take()?.end()
    }
}
