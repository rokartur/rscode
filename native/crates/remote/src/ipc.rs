//! base/parts/ipc/common/ipc.ts: the value codec (`serialize`/`deserialize`), `ChannelClient` and `ChannelServer`, and
//! the per-connection halves of `IPCClient` and `IPCServer`. Messages arrive through `on_message` from whoever reads
//! the protocol (the connection's reader thread); replies and events are delivered on that thread.
//! Locks: a client or server lock may be held while `MessagePassingProtocol::send` runs (so request ids reach the wire
//! in order), never while a listener, a channel or a cancellation callback runs.

use crate::cancellation::{CancellationListener, CancellationToken, CancellationTokenSource};
use crate::clock::Clock;
use futures::channel::oneshot;
use serde_json::ser::Formatter;
use std::collections::HashMap;
use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

// ---- codec ---------------------------------------------------------------------------------------------------------

/// A value as ipc.ts `serialize` sees a JS value. `Buffer` (a Node `Buffer`) and `VSBuffer` are distinct on the wire,
/// as is `Object`, any other JS value, sent as `JSON.stringify` text.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Undefined,
    String(String),
    Buffer(Vec<u8>),
    VSBuffer(Vec<u8>),
    Array(Vec<Value>),
    Int(i32),
    Object(serde_json::Value),
}

impl Value {
    /// `serialize`'s dispatch over a JS value built from JSON: strings and arrays keep their own types, a number that
    /// `(n | 0) === n` holds for is an `Int`, everything else (null, booleans, other numbers, objects) is JSON.
    pub fn from_json(json: serde_json::Value) -> Self {
        match json {
            serde_json::Value::String(text) => Self::String(text),
            serde_json::Value::Array(items) => Self::Array(items.into_iter().map(Self::from_json).collect()),
            serde_json::Value::Number(number) => match int32(&number) {
                Some(int) => Self::Int(int),
                None => Self::Object(serde_json::Value::Number(number)),
            },
            other => Self::Object(other),
        }
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::String(text.to_owned())
    }
}

/// `(n | 0) === n`: an integer in the i32 range (`-0` included, it is `0`).
fn int32(number: &serde_json::Number) -> Option<i32> {
    match number.as_i64() {
        Some(int) => i32::try_from(int).ok(),
        None => number.as_f64().filter(|float| float.fract() == 0.0 && *float >= f64::from(i32::MIN) && *float <= f64::from(i32::MAX)).map(|float| float as i32),
    }
}

const DATA_UNDEFINED: u8 = 0;
const DATA_STRING: u8 = 1;
const DATA_BUFFER: u8 = 2;
const DATA_VSBUFFER: u8 = 3;
const DATA_ARRAY: u8 = 4;
const DATA_OBJECT: u8 = 5;
const DATA_INT: u8 = 6;

/// ipc.ts `writeInt32VQL`: 7 bits per byte, low first, of the value as a 32-bit unsigned (`>>> 7`).
fn write_int32_vql(out: &mut Vec<u8>, mut value: u32) {
    if value == 0 {
        out.push(0);
        return;
    }
    while value != 0 {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value > 0 {
            byte |= 0x80;
        }
        out.push(byte);
    }
}

/// ipc.ts `BufferReader`: a read past the end returns what is left (maybe nothing), as `VSBuffer.slice` does.
pub struct BufferReader<'a> {
    buffer: &'a [u8],
    pos: usize,
}

impl<'a> BufferReader<'a> {
    pub fn new(buffer: &'a [u8]) -> Self {
        Self { buffer, pos: 0 }
    }

    fn read(&mut self, bytes: usize) -> &'a [u8] {
        let end = self.pos.saturating_add(bytes).min(self.buffer.len());
        let result = &self.buffer[self.pos..end];
        self.pos = end;
        result
    }

    /// A length read by `read_int_vql`: upstream's `slice(pos, pos + n)` is empty for a negative `n`.
    fn read_length(&mut self) -> &'a [u8] {
        let length = read_int_vql(self);
        self.read(usize::try_from(length).unwrap_or(0))
    }
}

/// ipc.ts `readIntVQL`: JS `|=` and `<<` on 32-bit ints (the shift count wraps at 32); a missing byte reads as 0, so
/// the number ends there.
fn read_int_vql(reader: &mut BufferReader) -> i32 {
    let mut value = 0i32;
    let mut shift = 0u32;
    loop {
        let Some(&byte) = reader.read(1).first() else { return value };
        value |= i32::from(byte & 0x7f).wrapping_shl(shift);
        if byte & 0x80 == 0 {
            return value;
        }
        shift = shift.wrapping_add(7);
    }
}

/// ipc.ts `serialize`.
pub fn serialize(out: &mut Vec<u8>, value: &Value) {
    let with_length = |out: &mut Vec<u8>, kind: u8, bytes: &[u8]| {
        out.push(kind);
        write_int32_vql(out, bytes.len() as u32);
        out.extend_from_slice(bytes);
    };
    match value {
        Value::Undefined => out.push(DATA_UNDEFINED),
        Value::String(text) => with_length(out, DATA_STRING, text.as_bytes()),
        Value::Buffer(bytes) => with_length(out, DATA_BUFFER, bytes),
        Value::VSBuffer(bytes) => with_length(out, DATA_VSBUFFER, bytes),
        Value::Array(items) => {
            out.push(DATA_ARRAY);
            write_int32_vql(out, items.len() as u32);
            for item in items {
                serialize(out, item);
            }
        }
        Value::Int(int) => {
            out.push(DATA_INT);
            write_int32_vql(out, *int as u32);
        }
        Value::Object(json) => with_length(out, DATA_OBJECT, json_stringify(json).as_bytes()),
    }
}

/// ipc.ts `deserialize`. Strings decode as `VSBuffer.toString` (invalid UTF-8 becomes U+FFFD); an unknown type byte,
/// or none, is `undefined`. The only error is `JSON.parse` failing on an `Object`.
pub fn deserialize(reader: &mut BufferReader) -> serde_json::Result<Value> {
    let Some(&kind) = reader.read(1).first() else { return Ok(Value::Undefined) };
    Ok(match kind {
        DATA_STRING => Value::String(String::from_utf8_lossy(reader.read_length()).into_owned()),
        DATA_BUFFER => Value::Buffer(reader.read_length().to_vec()),
        DATA_VSBUFFER => Value::VSBuffer(reader.read_length().to_vec()),
        DATA_ARRAY => {
            let length = read_int_vql(reader);
            let mut items = Vec::new();
            for _ in 0..length {
                items.push(deserialize(reader)?);
            }
            Value::Array(items)
        }
        DATA_OBJECT => Value::Object(serde_json::from_str(&String::from_utf8_lossy(reader.read_length()))?),
        DATA_INT => Value::Int(read_int_vql(reader)),
        _ => Value::Undefined,
    })
}

/// `JSON.stringify`: serde_json writes strings as JS does (only `"`, `\`, and control characters escaped, `\u00xx` in
/// lower case); numbers go through `JsNumbers`.
pub(crate) fn json_stringify(json: &serde_json::Value) -> String {
    let mut out = Vec::new();
    let mut serializer = serde_json::Serializer::with_formatter(&mut out, JsNumbers);
    serde::Serialize::serialize(json, &mut serializer).expect("a JSON value serializes into memory");
    String::from_utf8(out).expect("serde_json writes UTF-8")
}

/// Number::toString (ECMA-262 `Number::toString`, radix 10) for floats: the shortest round-trip digits, as integer
/// digits up to 21 places, as `0.000ddd` down to 6 leading zeros, else in exponent form (`1e+21`, `1.5e-7`).
struct JsNumbers;

impl Formatter for JsNumbers {
    fn write_f64<W: ?Sized + io::Write>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        writer.write_all(js_number(value).as_bytes())
    }
}

fn js_number(value: f64) -> String {
    if value == 0.0 {
        return "0".into();
    }
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific.split_once('e').expect("`{:e}` has an exponent");
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32;
    let n = exponent.parse::<i32>().expect("`{:e}` exponent is an integer") + 1;
    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        format!("{}.{}", &digits[..n as usize], &digits[n as usize..])
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat(-n as usize))
    } else {
        let (first, rest) = digits.split_at(1);
        let fraction = if rest.is_empty() { String::new() } else { format!(".{rest}") };
        format!("{first}{fraction}e{:+}", n - 1)
    };
    if value.is_sign_negative() { format!("-{body}") } else { body }
}

/// A message: `serialize(header)` then `serialize(body)` (ipc.ts `ChannelClient.send`, `ChannelServer.send`).
fn message(header: Vec<Value>, body: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    serialize(&mut out, &Value::Array(header));
    serialize(&mut out, body);
    out
}

/// The header and body of a message: a header that is not an array of an `Int` type reads as no message type, which
/// upstream's `switch (header[0])` ignores.
fn parse_message(bytes: &[u8]) -> serde_json::Result<Option<(i32, Vec<Value>, Value)>> {
    let mut reader = BufferReader::new(bytes);
    let header = deserialize(&mut reader)?;
    let body = deserialize(&mut reader)?;
    Ok(match header {
        Value::Array(header) => match header.first() {
            Some(Value::Int(kind)) => Some((*kind, header, body)),
            _ => None,
        },
        _ => None,
    })
}

fn header_int(header: &[Value], index: usize) -> Option<i32> {
    match header.get(index) {
        Some(Value::Int(int)) => Some(*int),
        _ => None,
    }
}

fn header_str(header: &[Value], index: usize) -> String {
    match header.get(index) {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

// ---- requests and responses ----------------------------------------------------------------------------------------

const REQUEST_PROMISE: i32 = 100;
const REQUEST_PROMISE_CANCEL: i32 = 101;
const REQUEST_EVENT_LISTEN: i32 = 102;
const REQUEST_EVENT_DISPOSE: i32 = 103;
const RESPONSE_INITIALIZE: i32 = 200;
const RESPONSE_PROMISE_SUCCESS: i32 = 201;
const RESPONSE_PROMISE_ERROR: i32 = 202;
const RESPONSE_PROMISE_ERROR_OBJ: i32 = 203;
const RESPONSE_EVENT_FIRE: i32 = 204;

/// ipc.ts `IMessagePassingProtocol.send`. A failed send is dropped, as `sendBuffer` swallows it.
pub trait MessagePassingProtocol: Send + Sync {
    fn send(&self, message: Vec<u8>);
}

/// The `{message, name, stack}` of a `PromiseError` (ipc.ts `IRawPromiseErrorResponse`). `stack` travels as lines.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ErrorData {
    pub message: String,
    pub name: Option<String>,
    pub stack: Option<String>,
}

impl ErrorData {
    /// The error `ChannelClient` rebuilds: `new Error(data.message)`, `name`, `stack` joined with newlines.
    fn from_value(value: &Value) -> Self {
        let Value::Object(json) = value else { return Self::default() };
        let text = |key: &str| json.get(key).and_then(serde_json::Value::as_str).map(str::to_owned);
        let stack = match json.get("stack") {
            Some(serde_json::Value::Array(lines)) => Some(lines.iter().map(|line| line.as_str().unwrap_or_default()).collect::<Vec<_>>().join("\n")),
            Some(serde_json::Value::String(stack)) => Some(stack.clone()),
            _ => None,
        };
        Self { message: text("message").unwrap_or_default(), name: text("name"), stack }
    }

    /// What `ChannelServer.onPromise` sends for a rejected `Error`: `stack` split into lines, left out when absent.
    fn to_value(&self) -> Value {
        let mut json = serde_json::Map::new();
        json.insert("message".into(), self.message.clone().into());
        if let Some(name) = &self.name {
            json.insert("name".into(), name.clone().into());
        }
        if let Some(stack) = &self.stack {
            json.insert("stack".into(), stack.split('\n').collect::<Vec<_>>().into());
        }
        Value::Object(json.into())
    }
}

/// How a call fails: `Canceled` is upstream's `CancellationError` (cancelled locally, or the client is disposed), `Error`
/// a `PromiseError` reply, `Value` a `PromiseErrorObj` reply (a rejected non-`Error`).
#[derive(Debug, Clone, PartialEq)]
pub enum CallError {
    Canceled,
    Error(ErrorData),
    Value(Value),
}

pub type CallResult = Result<Value, CallError>;

// ---- ChannelClient -------------------------------------------------------------------------------------------------

type EventListener = Arc<dyn Fn(&Value) + Send + Sync>;

/// The emitter behind one `listen` (ipc.ts `requestEvent`): its request id is fixed when `listen` is called, so a
/// resubscription after the last listener left sends `EventListen` with the same id.
struct EventShared {
    id: i32,
    channel: String,
    name: String,
    arg: Value,
    listeners: Mutex<EventListeners>,
}

#[derive(Default)]
struct EventListeners {
    next_key: u64,
    list: Vec<(u64, EventListener)>,
    disposed: bool,
}

enum Handler {
    Promise(oneshot::Sender<CallResult>),
    Event(Arc<EventShared>),
}

/// A request waiting for `Initialize` (`whenInitialized`), in call order.
enum Queued {
    Promise { id: i32, channel: String, name: String, arg: Value, reply: oneshot::Sender<CallResult> },
    Listen(Arc<EventShared>),
}

impl Queued {
    fn id(&self) -> i32 {
        match self {
            Self::Promise { id, .. } => *id,
            Self::Listen(event) => event.id,
        }
    }
}

/// `activeRequests`: what `dispose` cancels, in insertion order.
enum Active {
    Promise { id: i32, _cancellation: Option<CancellationListener> },
    Event(Arc<EventShared>),
}

impl Active {
    fn id(&self) -> i32 {
        match self {
            Self::Promise { id, .. } => *id,
            Self::Event(event) => event.id,
        }
    }
}

#[derive(Default)]
struct ClientState {
    initialized: bool,
    disposed: bool,
    last_request_id: i32,
    handlers: HashMap<i32, Handler>,
    queued: Vec<Queued>,
    active: Vec<Active>,
}

impl ClientState {
    /// The request still waiting for `Initialize` under `id`, out of the queue.
    fn take_queued(&mut self, id: i32) -> Option<Queued> {
        let at = self.queued.iter().position(|queued| queued.id() == id)?;
        Some(self.queued.remove(at))
    }
}

struct ClientInner {
    protocol: Arc<dyn MessagePassingProtocol>,
    state: Mutex<ClientState>,
}

impl ClientInner {
    fn send_request(&self, header: Vec<Value>, arg: &Value) {
        self.protocol.send(message(header, arg));
    }

    /// `requestPromise`'s `doRequest`: the reply handler goes in before the request goes out.
    fn send_promise(&self, state: &mut ClientState, id: i32, channel: &str, name: &str, arg: &Value, reply: oneshot::Sender<CallResult>) {
        state.handlers.insert(id, Handler::Promise(reply));
        self.send_request(vec![Value::Int(REQUEST_PROMISE), Value::Int(id), channel.into(), name.into()], arg);
    }

    fn send_listen(&self, event: &EventShared) {
        self.send_request(vec![Value::Int(REQUEST_EVENT_LISTEN), Value::Int(event.id), event.channel.as_str().into(), event.name.as_str().into()], &event.arg);
    }

    /// `requestPromise`'s `cancel`: a queued request leaves the queue, a sent one gets `PromiseCancel`; either way the
    /// call rejects `Canceled`. Nothing happens once the call settled (its `finally` removed the token listener).
    fn cancel_promise(&self, state: &mut ClientState, id: i32) {
        let Some(at) = state.active.iter().position(|active| matches!(active, Active::Promise { id: active_id, .. } if *active_id == id)) else { return };
        let active = state.active.remove(at);
        let reply = match state.take_queued(id) {
            Some(Queued::Promise { reply, .. }) => Some(reply),
            Some(Queued::Listen(_)) => None,
            None => {
                self.send_request(vec![Value::Int(REQUEST_PROMISE_CANCEL), Value::Int(id)], &Value::Undefined);
                match state.handlers.remove(&id) {
                    Some(Handler::Promise(reply)) => Some(reply),
                    _ => None,
                }
            }
        };
        if let Some(reply) = reply {
            drop(reply.send(Err(CallError::Canceled)));
        }
        drop(active);
    }

    /// `onDidRemoveLastListener`: a queued listen leaves the queue, a sent one gets `EventDispose`.
    fn remove_last_listener(&self, state: &mut ClientState, event: &EventShared) {
        match state.take_queued(event.id) {
            Some(queued) => drop(queued),
            None => {
                state.active.retain(|active| !matches!(active, Active::Event(active) if active.id == event.id));
                self.send_request(vec![Value::Int(REQUEST_EVENT_DISPOSE), Value::Int(event.id)], &Value::Undefined);
            }
        }
        state.handlers.remove(&event.id);
    }
}

/// ipc.ts `ChannelClient`: requests and event subscriptions to the other side's `ChannelServer`, held back until its
/// `Initialize` arrives.
#[derive(Clone)]
pub struct ChannelClient {
    inner: Arc<ClientInner>,
}

impl ChannelClient {
    pub fn new(protocol: Arc<dyn MessagePassingProtocol>) -> Self {
        Self { inner: Arc::new(ClientInner { protocol, state: Mutex::default() }) }
    }

    /// `getChannel`.
    pub fn channel(&self, name: &str) -> Channel {
        Channel { client: self.clone(), name: name.to_owned() }
    }

    /// `onBuffer`: a response from the other side. Requests (types 100-103) are the `ChannelServer`'s.
    pub fn on_message(&self, bytes: &[u8]) -> serde_json::Result<()> {
        let Some((kind, header, body)) = parse_message(bytes)? else { return Ok(()) };
        let mut state = self.inner.state.lock().unwrap();
        if state.disposed {
            return Ok(());
        }
        if kind == RESPONSE_INITIALIZE {
            state.initialized = true;
            for queued in std::mem::take(&mut state.queued) {
                match queued {
                    Queued::Promise { id, channel, name, arg, reply } => self.inner.send_promise(&mut state, id, &channel, &name, &arg, reply),
                    Queued::Listen(event) => {
                        self.inner.send_listen(&event);
                        state.active.push(Active::Event(event));
                    }
                }
            }
            return Ok(());
        }
        if !(RESPONSE_PROMISE_SUCCESS..=RESPONSE_EVENT_FIRE).contains(&kind) {
            return Ok(());
        }
        let Some(id) = header_int(&header, 1) else { return Ok(()) };
        match state.handlers.get(&id) {
            // The event handler fires on any response to its id, as upstream's does.
            Some(Handler::Event(event)) => {
                let event = event.clone();
                drop(state);
                // event.ts `fire`: the listeners at fire time, but one removed during the delivery is skipped.
                let listeners: Vec<(u64, EventListener)> = event.listeners.lock().unwrap().list.clone();
                for (key, listener) in listeners {
                    if event.listeners.lock().unwrap().list.iter().any(|(present, _)| *present == key) {
                        listener(&body);
                    }
                }
            }
            Some(Handler::Promise(_)) if kind != RESPONSE_EVENT_FIRE => {
                let Some(Handler::Promise(reply)) = state.handlers.remove(&id) else { unreachable!("matched above") };
                let settled = state.active.iter().position(|active| active.id() == id && matches!(active, Active::Promise { .. })).map(|at| state.active.remove(at));
                drop(state);
                drop(settled);
                drop(reply.send(match kind {
                    RESPONSE_PROMISE_SUCCESS => Ok(body),
                    RESPONSE_PROMISE_ERROR => Err(CallError::Error(ErrorData::from_value(&body))),
                    _ => Err(CallError::Value(body)),
                }));
            }
            _ => {}
        }
        Ok(())
    }

    fn request_promise(&self, channel: &str, name: &str, arg: Value, token: &CancellationToken) -> oneshot::Receiver<CallResult> {
        let (reply, receiver) = oneshot::channel();
        let mut state = self.inner.state.lock().unwrap();
        if state.disposed {
            drop(reply.send(Err(CallError::Canceled)));
            return receiver;
        }
        let id = state.last_request_id;
        state.last_request_id += 1;
        if token.is_cancellation_requested() {
            drop(reply.send(Err(CallError::Canceled)));
            return receiver;
        }
        if state.initialized {
            self.inner.send_promise(&mut state, id, channel, name, &arg, reply);
        } else {
            state.queued.push(Queued::Promise { id, channel: channel.to_owned(), name: name.to_owned(), arg, reply });
        }
        state.active.push(Active::Promise { id, _cancellation: None });
        drop(state);
        // Registered outside the lock: a token cancelled meanwhile runs the listener at once, and it takes the lock.
        let weak = Arc::downgrade(&self.inner);
        let listener = token.on_cancellation_requested(move || {
            if let Some(inner) = weak.upgrade() {
                let mut state = inner.state.lock().unwrap();
                inner.cancel_promise(&mut state, id);
            }
        });
        let mut state = self.inner.state.lock().unwrap();
        if let Some(Active::Promise { _cancellation, .. }) = state.active.iter_mut().find(|active| active.id() == id && matches!(active, Active::Promise { .. })) {
            *_cancellation = Some(listener);
        }
        receiver
    }

    fn request_event(&self, channel: &str, name: &str, arg: Value) -> ChannelEvent {
        let mut state = self.inner.state.lock().unwrap();
        if state.disposed {
            return ChannelEvent { client: None };
        }
        let id = state.last_request_id;
        state.last_request_id += 1;
        let shared = Arc::new(EventShared { id, channel: channel.to_owned(), name: name.to_owned(), arg, listeners: Mutex::default() });
        ChannelEvent { client: Some((self.inner.clone(), shared)) }
    }

    /// ipc.ts `ChannelClient.dispose`: later calls reject `Canceled` and later `listen`s never fire; every active request
    /// is cancelled in the order it started (a sent call gets `PromiseCancel`, a subscribed event `EventDispose`).
    pub fn dispose(&self) {
        let mut state = self.inner.state.lock().unwrap();
        if state.disposed {
            return;
        }
        state.disposed = true;
        let ids: Vec<Active> = std::mem::take(&mut state.active);
        for active in ids {
            match active {
                Active::Promise { id, _cancellation } => {
                    state.active.push(Active::Promise { id, _cancellation });
                    self.inner.cancel_promise(&mut state, id);
                }
                Active::Event(event) => {
                    let had_listeners = {
                        let mut listeners = event.listeners.lock().unwrap();
                        listeners.disposed = true;
                        !std::mem::take(&mut listeners.list).is_empty()
                    };
                    if had_listeners {
                        self.inner.remove_last_listener(&mut state, &event);
                    }
                }
            }
        }
    }
}

/// `getChannel(name)`: `call` and `listen` on one channel.
pub struct Channel {
    client: ChannelClient,
    name: String,
}

impl Channel {
    /// `IChannel.call`: the reply, `Canceled` once `token` is cancelled.
    pub fn call(&self, command: &str, arg: Value, token: &CancellationToken) -> oneshot::Receiver<CallResult> {
        self.client.request_promise(&self.name, command, arg, token)
    }

    /// `IChannel.listen`: an event whose first subscriber sends `EventListen` and whose last leaving sends
    /// `EventDispose`.
    pub fn listen(&self, event: &str, arg: Value) -> ChannelEvent {
        self.client.request_event(&self.name, event, arg)
    }
}

/// The `Event` `listen` returns. Without a client it is `Event.None` (`listen` on a disposed client).
pub struct ChannelEvent {
    client: Option<(Arc<ClientInner>, Arc<EventShared>)>,
}

impl ChannelEvent {
    /// Adds a listener; dropping the result removes it.
    pub fn subscribe(&self, listener: impl Fn(&Value) + Send + Sync + 'static) -> EventSubscription {
        let Some((inner, event)) = &self.client else { return EventSubscription { client: None, key: 0 } };
        let mut state = inner.state.lock().unwrap();
        let mut listeners = event.listeners.lock().unwrap();
        if listeners.disposed {
            return EventSubscription { client: None, key: 0 };
        }
        listeners.next_key += 1;
        let key = listeners.next_key;
        let first = listeners.list.is_empty();
        listeners.list.push((key, Arc::new(listener)));
        drop(listeners);
        if first {
            state.handlers.insert(event.id, Handler::Event(event.clone()));
            if state.initialized {
                inner.send_listen(event);
                state.active.push(Active::Event(event.clone()));
            } else {
                state.queued.push(Queued::Listen(event.clone()));
            }
        }
        EventSubscription { client: Some((inner.clone(), event.clone())), key }
    }
}

/// A listener added by `ChannelEvent::subscribe`.
pub struct EventSubscription {
    client: Option<(Arc<ClientInner>, Arc<EventShared>)>,
    key: u64,
}

impl Drop for EventSubscription {
    fn drop(&mut self) {
        let Some((inner, event)) = self.client.take() else { return };
        let mut state = inner.state.lock().unwrap();
        let last = {
            let mut listeners = event.listeners.lock().unwrap();
            let before = listeners.list.len();
            listeners.list.retain(|(key, _)| *key != self.key);
            before != listeners.list.len() && listeners.list.is_empty()
        };
        if last {
            inner.remove_last_listener(&mut state, &event);
        }
    }
}

// ---- ChannelServer -------------------------------------------------------------------------------------------------

/// ipc.ts `IServerChannel`. `call` answers through `reply`, now or later from any thread (a dropped `Reply` never
/// answers, as a promise that never settles); `token` is cancelled by the client's `PromiseCancel`. `listen` returns
/// the subscription; dropping it is its `dispose` (`EventDispose`).
pub trait ServerChannel: Send + Sync {
    fn call(&self, ctx: &Value, command: &str, arg: Value, token: CancellationToken, reply: Reply);
    fn listen(&self, ctx: &Value, event: &str, arg: Value, sink: EventSink) -> Box<dyn Send>;
}

enum ActiveServerRequest {
    Call(CancellationTokenSource),
    Listen(Box<dyn Send>, Arc<AtomicBool>),
}

enum PendingKind {
    Promise,
    Listen,
}

/// `collectPendingRequest`: a request for a channel not registered yet. Its timeout fires once and leaves it pending,
/// so a late `registerChannel` still runs it, as upstream does.
struct PendingRequest {
    kind: PendingKind,
    id: i32,
    channel: String,
    name: String,
    arg: Value,
    deadline: Duration,
    timed_out: bool,
}

#[derive(Default)]
struct ServerState {
    channels: HashMap<String, Arc<dyn ServerChannel>>,
    active: HashMap<i32, ActiveServerRequest>,
    pending: Vec<PendingRequest>,
    disposed: bool,
}

struct ServerInner {
    protocol: Arc<dyn MessagePassingProtocol>,
    ctx: Value,
    clock: Arc<dyn Clock>,
    timeout_delay: Duration,
    state: Mutex<ServerState>,
}

impl ServerInner {
    fn send_response(&self, kind: i32, id: i32, data: &Value) {
        self.protocol.send(message(vec![Value::Int(kind), Value::Int(id)], data));
    }
}

/// Answers one `call` (`onPromise`'s `then`/`finally`).
pub struct Reply {
    server: Weak<ServerInner>,
    id: i32,
}

impl Reply {
    pub fn resolve(self, data: Value) {
        self.settle(RESPONSE_PROMISE_SUCCESS, &data);
    }

    /// A rejected `Error`.
    pub fn reject(self, error: ErrorData) {
        self.settle(RESPONSE_PROMISE_ERROR, &error.to_value());
    }

    /// A rejected non-`Error` value (`PromiseErrorObj`).
    pub fn reject_value(self, data: Value) {
        self.settle(RESPONSE_PROMISE_ERROR_OBJ, &data);
    }

    /// The reply goes out even after a `PromiseCancel`; then the request's token source is cancelled and forgotten.
    fn settle(self, kind: i32, data: &Value) {
        let Some(server) = self.server.upgrade() else { return };
        server.send_response(kind, self.id, data);
        let active = server.state.lock().unwrap().active.remove(&self.id);
        if let Some(ActiveServerRequest::Call(source)) = active {
            source.cancel();
        }
    }
}

/// Fires one subscribed event to the client (`EventFire`) until it is disposed.
pub struct EventSink {
    server: Weak<ServerInner>,
    id: i32,
    alive: Arc<AtomicBool>,
}

impl EventSink {
    pub fn fire(&self, data: &Value) {
        if !self.alive.load(Ordering::SeqCst) {
            return;
        }
        if let Some(server) = self.server.upgrade() {
            server.send_response(RESPONSE_EVENT_FIRE, self.id, data);
        }
    }
}

/// ipc.ts `ChannelServer`: serves registered channels to the other side's `ChannelClient`; sends `Initialize` when
/// created.
pub struct ChannelServer {
    inner: Arc<ServerInner>,
}

/// ipc.ts `ChannelServer`'s default `timeoutDelay` for a request to a channel that is not registered.
pub const UNKNOWN_CHANNEL_TIMEOUT: Duration = Duration::from_millis(1000);

impl ChannelServer {
    pub fn new(protocol: Arc<dyn MessagePassingProtocol>, ctx: Value, clock: Arc<dyn Clock>, timeout_delay: Duration) -> Self {
        let inner = Arc::new(ServerInner { protocol, ctx, clock, timeout_delay, state: Mutex::default() });
        inner.protocol.send(message(vec![Value::Int(RESPONSE_INITIALIZE)], &Value::Undefined));
        Self { inner }
    }

    /// `registerChannel`: also runs the requests that came for it before (upstream after a 0 ms timeout, here at once).
    pub fn register_channel(&self, name: &str, channel: Arc<dyn ServerChannel>) {
        let pending = {
            let mut state = self.inner.state.lock().unwrap();
            state.channels.insert(name.to_owned(), channel);
            let (flush, keep) = std::mem::take(&mut state.pending).into_iter().partition(|request| request.channel == name);
            state.pending = keep;
            flush
        };
        for request in pending {
            self.dispatch(request.kind, request.id, &request.channel, &request.name, request.arg);
        }
    }

    /// `onRawMessage`: a request from the other side. Responses (types 200-204) are the `ChannelClient`'s.
    pub fn on_message(&self, bytes: &[u8]) -> serde_json::Result<()> {
        let Some((kind, header, body)) = parse_message(bytes)? else { return Ok(()) };
        if self.inner.state.lock().unwrap().disposed {
            return Ok(());
        }
        let Some(id) = header_int(&header, 1) else { return Ok(()) };
        match kind {
            REQUEST_PROMISE => self.dispatch(PendingKind::Promise, id, &header_str(&header, 2), &header_str(&header, 3), body),
            REQUEST_EVENT_LISTEN => self.dispatch(PendingKind::Listen, id, &header_str(&header, 2), &header_str(&header, 3), body),
            REQUEST_PROMISE_CANCEL | REQUEST_EVENT_DISPOSE => self.dispose_active_request(id),
            _ => {}
        }
        Ok(())
    }

    /// `onPromise` / `onEventListen`.
    fn dispatch(&self, kind: PendingKind, id: i32, channel_name: &str, name: &str, arg: Value) {
        let mut state = self.inner.state.lock().unwrap();
        let Some(channel) = state.channels.get(channel_name).cloned() else {
            let deadline = self.inner.clock.now() + self.inner.timeout_delay;
            state.pending.push(PendingRequest { kind, id, channel: channel_name.to_owned(), name: name.to_owned(), arg, deadline, timed_out: false });
            return;
        };
        match kind {
            PendingKind::Promise => {
                let source = CancellationTokenSource::new();
                let token = source.token();
                state.active.insert(id, ActiveServerRequest::Call(source));
                drop(state);
                channel.call(&self.inner.ctx, name, arg, token, Reply { server: Arc::downgrade(&self.inner), id });
            }
            PendingKind::Listen => {
                drop(state);
                let alive = Arc::new(AtomicBool::new(true));
                let sink = EventSink { server: Arc::downgrade(&self.inner), id, alive: alive.clone() };
                let subscription = ActiveServerRequest::Listen(channel.listen(&self.inner.ctx, name, arg, sink), alive);
                // A `dispose` while the channel subscribed did not see this subscription: it ends here, outside the lock.
                let mut state = self.inner.state.lock().unwrap();
                if state.disposed {
                    drop(state);
                    return dispose_server_request(Some(subscription));
                }
                state.active.insert(id, subscription);
            }
        }
    }

    /// `disposeActiveRequest`: cancels a call's token or ends an event subscription. A pending request stays pending.
    fn dispose_active_request(&self, id: i32) {
        let active = self.inner.state.lock().unwrap().active.remove(&id);
        dispose_server_request(active);
    }

    /// Runs the unknown-channel timeouts that are due: `console.error('Unknown channel: ..')`, and a call gets the
    /// `Unknown channel` error. Returns when the next one is due, for the thread that drives the timers.
    pub fn tick(&self) -> Option<Duration> {
        let now = self.inner.clock.now();
        let due: Vec<(bool, i32, String)> = {
            let mut state = self.inner.state.lock().unwrap();
            state
                .pending
                .iter_mut()
                .filter(|request| !request.timed_out && request.deadline <= now)
                .map(|request| {
                    request.timed_out = true;
                    (matches!(request.kind, PendingKind::Promise), request.id, request.channel.clone())
                })
                .collect()
        };
        for (promise, id, channel) in due {
            eprintln!("Unknown channel: {channel}");
            if promise {
                let message = format!("Channel name '{channel}' timed out after {}ms", self.inner.timeout_delay.as_millis());
                let mut data = serde_json::Map::new();
                data.insert("name".into(), "Unknown channel".into());
                data.insert("message".into(), message.into());
                self.inner.send_response(RESPONSE_PROMISE_ERROR, id, &Value::Object(data.into()));
            }
        }
        self.inner.state.lock().unwrap().pending.iter().filter(|request| !request.timed_out).map(|request| request.deadline).min()
    }

    /// `dispose`: no more requests are read; active calls are cancelled and subscriptions ended.
    pub fn dispose(&self) {
        let active: Vec<ActiveServerRequest> = {
            let mut state = self.inner.state.lock().unwrap();
            state.disposed = true;
            state.active.drain().map(|(_, active)| active).collect()
        };
        for request in active {
            dispose_server_request(Some(request));
        }
    }
}

fn dispose_server_request(active: Option<ActiveServerRequest>) {
    match active {
        Some(ActiveServerRequest::Call(source)) => source.cancel(),
        Some(ActiveServerRequest::Listen(subscription, alive)) => {
            alive.store(false, Ordering::SeqCst);
            drop(subscription);
        }
        None => {}
    }
}

// ---- IPCClient / IPCServer connection ------------------------------------------------------------------------------

/// ipc.ts `IPCClient`: sends `serialize(ctx)` as its first message, then is a `ChannelClient` and a `ChannelServer` on
/// the same protocol.
pub struct IpcClient {
    client: ChannelClient,
    server: ChannelServer,
}

impl IpcClient {
    pub fn new(protocol: Arc<dyn MessagePassingProtocol>, ctx: Value, clock: Arc<dyn Clock>) -> Self {
        let mut first = Vec::new();
        serialize(&mut first, &ctx);
        protocol.send(first);
        let client = ChannelClient::new(protocol.clone());
        let server = ChannelServer::new(protocol, ctx, clock, UNKNOWN_CHANNEL_TIMEOUT);
        Self { client, server }
    }

    pub fn channel(&self, name: &str) -> Channel {
        self.client.channel(name)
    }

    pub fn register_channel(&self, name: &str, channel: Arc<dyn ServerChannel>) {
        self.server.register_channel(name, channel);
    }

    /// Every message goes to both halves, as both listen on `protocol.onMessage`.
    pub fn on_message(&self, bytes: &[u8]) -> serde_json::Result<()> {
        self.client.on_message(bytes)?;
        self.server.on_message(bytes)
    }

    /// The `ChannelServer`'s unknown-channel timers.
    pub fn tick(&self) -> Option<Duration> {
        self.server.tick()
    }

    pub fn dispose(&self) {
        self.client.dispose();
        self.server.dispose();
    }
}

/// One client of ipc.ts `IPCServer` (`onDidClientConnect`): its first message is the client's `ctx`; then a
/// `ChannelServer` with the server's channels and a `ChannelClient` share the protocol.
pub struct IpcServerConnection {
    protocol: Arc<dyn MessagePassingProtocol>,
    channels: Vec<(String, Arc<dyn ServerChannel>)>,
    clock: Arc<dyn Clock>,
    timeout_delay: Duration,
    connected: Mutex<Option<(Value, ChannelClient, Arc<ChannelServer>)>>,
}

impl IpcServerConnection {
    pub fn new(protocol: Arc<dyn MessagePassingProtocol>, channels: Vec<(String, Arc<dyn ServerChannel>)>, clock: Arc<dyn Clock>, timeout_delay: Duration) -> Self {
        Self { protocol, channels, clock, timeout_delay, connected: Mutex::new(None) }
    }

    /// The client's `ctx`, once its first message arrived.
    pub fn ctx(&self) -> Option<Value> {
        self.connected.lock().unwrap().as_ref().map(|(ctx, _, _)| ctx.clone())
    }

    /// The `ChannelClient` to the connected client's channels.
    pub fn client(&self) -> Option<ChannelClient> {
        self.connected.lock().unwrap().as_ref().map(|(_, client, _)| client.clone())
    }

    pub fn on_message(&self, bytes: &[u8]) -> serde_json::Result<()> {
        let mut connected = self.connected.lock().unwrap();
        let Some((_, client, server)) = connected.as_ref() else {
            let ctx = deserialize(&mut BufferReader::new(bytes))?;
            let server = Arc::new(ChannelServer::new(self.protocol.clone(), ctx.clone(), self.clock.clone(), self.timeout_delay));
            for (name, channel) in &self.channels {
                server.register_channel(name, channel.clone());
            }
            *connected = Some((ctx, ChannelClient::new(self.protocol.clone()), server));
            return Ok(());
        };
        let (client, server) = (client.clone(), server.clone());
        drop(connected);
        client.on_message(bytes)?;
        server.on_message(bytes)
    }

    pub fn tick(&self) -> Option<Duration> {
        let server = self.connected.lock().unwrap().as_ref().map(|(_, _, server)| server.clone());
        server.and_then(|server| server.tick())
    }

    /// `onDidClientDisconnect`.
    pub fn dispose(&self) {
        if let Some((_, client, server)) = self.connected.lock().unwrap().take() {
            server.dispose();
            client.dispose();
        }
    }
}

#[cfg(test)]
mod tests;
