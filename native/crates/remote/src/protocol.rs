//! ipc.net.ts `PersistentProtocol`: frames with ids and acks over one socket, the unacknowledged queue, replay,
//! pause/resume, keepalive and the socket timeout checks.
//!
//! Upstream's protocol reacts to socket events and `setTimeout`s on one event loop. Here the owner of the socket feeds
//! it: `accept_chunk` with what the socket read, `accept_close` when the read ends, and `tick` when the time `tick`
//! last returned has come. The protocol writes to the socket's write half itself. What upstream fires on its
//! `BufferedEmitter`s is queued as a `ProtocolEvent` until the owner takes it, so nothing is lost before the owner
//! looks, as nothing is lost before upstream's first listener.

use crate::clock::Clock;
use exthost::frame::{Frame, FrameType, HEADER_LENGTH, encode_frame};
use std::collections::VecDeque;
use std::io::Write;
use std::sync::Arc;
use std::time::Duration;

/// `ProtocolConstants.AcknowledgeTime`: an ack goes out at most this long after a message came in.
pub const ACKNOWLEDGE_TIME: Duration = Duration::from_millis(2000);
/// `ProtocolConstants.TimeoutTime`: no data for this long (and an unacknowledged message, or a keepalive check) is a
/// socket timeout.
pub const TIMEOUT_TIME: Duration = Duration::from_millis(20000);
/// `ProtocolConstants.KeepAliveSendTime`.
pub const KEEP_ALIVE_SEND_TIME: Duration = Duration::from_millis(5000);
/// `ProtocolConstants.ReconnectionGraceTime`, in milliseconds (a JS number, as the server sends it): 3 hours.
pub const RECONNECTION_GRACE_TIME_MS: f64 = 3.0 * 60.0 * 60.0 * 1000.0;
/// `_receiveMessage`: a `ReplayRequest` at most once every 10 s.
const REPLAY_REQUEST_INTERVAL: Duration = Duration::from_millis(10000);
/// `_sendAckCheck` waits `AcknowledgeTime - elapsed + 5` ms.
const ACK_CHECK_SLACK: Duration = Duration::from_millis(5);
/// `_recvAckCheck` checks again after at least 500 ms.
const MINIMUM_RECV_ACK_CHECK: Duration = Duration::from_millis(500);

/// `SocketTimeoutReason`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SocketTimeoutReason {
    UnacknowledgedMessage,
    KeepAlive,
}

impl SocketTimeoutReason {
    /// The string value upstream logs.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::UnacknowledgedMessage => "unacknowledgedMessage",
            Self::KeepAlive => "keepAlive",
        }
    }
}

/// `SocketTimeoutEvent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SocketTimeoutEvent {
    pub reason: SocketTimeoutReason,
    pub unacknowledged_msg_count: usize,
    pub time_since_oldest_unacknowledged_msg: Option<Duration>,
    pub time_since_last_received_some_data: Duration,
}

/// What upstream's emitters fire: `onMessage`, `onControlMessage`, `onDidDispose`, `onSocketClose`, `onSocketTimeout`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolEvent {
    Message(Vec<u8>),
    ControlMessage(Vec<u8>),
    DidDispose,
    /// `NodeSocketCloseEvent { hadError }`.
    SocketClose { had_error: bool },
    SocketTimeout(SocketTimeoutEvent),
}

/// The socket's write half. Write errors are dropped, as upstream's `NodeSocket.write` drops them: a broken socket
/// shows up as the read side's close.
pub type SocketWriter = Box<dyn Write + Send>;

/// A frame as `ProtocolReader` reads it: the type byte is kept as is, since upstream ignores types it does not know
/// after taking their ack (exthost's `FrameReader` rejects them).
struct ProtocolMessage {
    kind: u8,
    id: u32,
    ack: u32,
    data: Vec<u8>,
}

/// `ProtocolReader`: chunks to messages.
struct ProtocolReader {
    incoming: Vec<u8>,
    last_read_time: Duration,
}

impl ProtocolReader {
    fn new(now: Duration) -> Self {
        Self { incoming: Vec::new(), last_read_time: now }
    }

    /// `acceptChunk` up to the messages it completes; the caller handles each one.
    fn accept_chunk(&mut self, data: &[u8], now: Duration) {
        self.last_read_time = now;
        self.incoming.extend_from_slice(data);
    }

    fn next_message(&mut self) -> Option<ProtocolMessage> {
        if self.incoming.len() < HEADER_LENGTH {
            return None;
        }
        let word = |at: usize| u32::from_be_bytes([self.incoming[at], self.incoming[at + 1], self.incoming[at + 2], self.incoming[at + 3]]);
        let len = word(9) as usize;
        if self.incoming.len() < HEADER_LENGTH + len {
            return None;
        }
        let (kind, id, ack) = (self.incoming[0], word(1), word(5));
        let data = self.incoming[HEADER_LENGTH..HEADER_LENGTH + len].to_vec();
        self.incoming.drain(..HEADER_LENGTH + len);
        Some(ProtocolMessage { kind, id, ack, data })
    }
}

/// `ProtocolWriter`: buffers frames and writes them in one go "soon" (upstream's `setTimeout(0)`: here, when the
/// protocol call that wrote them returns), not at all while paused.
struct ProtocolWriter {
    socket: SocketWriter,
    disposed: bool,
    paused: bool,
    data: Vec<u8>,
    write_scheduled: bool,
}

impl ProtocolWriter {
    fn new(socket: SocketWriter) -> Self {
        Self { socket, disposed: false, paused: false, data: Vec::new(), write_scheduled: false }
    }

    /// `dispose`. Upstream flushes first; here nothing waits for a scheduled write by then (every protocol call runs
    /// its own), and what a pause holds stays unwritten in both.
    fn dispose(&mut self) {
        self.disposed = true;
    }

    fn write(&mut self, frame: &Frame) {
        if self.disposed {
            return;
        }
        let was_empty = self.data.is_empty();
        encode_frame(frame, &mut self.data);
        if was_empty {
            self.write_scheduled = true;
        }
    }

    fn pause(&mut self) {
        self.paused = true;
    }

    fn resume(&mut self) {
        self.paused = false;
        self.write_scheduled = true;
    }

    /// The scheduled `_writeNow`, if one is.
    fn run_scheduled(&mut self) {
        if std::mem::take(&mut self.write_scheduled) {
            self.write_now();
        }
    }

    fn write_now(&mut self) {
        if self.data.is_empty() || self.paused {
            return;
        }
        let data = std::mem::take(&mut self.data);
        drop(self.socket.write_all(&data));
        drop(self.socket.flush());
    }
}

/// A sent regular message waiting for its ack, with the time it was handed to the writer (`writtenTime`).
struct UnackedMessage {
    frame: Frame,
    written_time: Option<Duration>,
}

/// ipc.net.ts `PersistentProtocol` (it is upstream's `IMessagePassingProtocol` through `send`).
pub struct PersistentProtocol {
    clock: Arc<dyn Clock>,
    is_reconnecting: bool,
    did_send_disconnect: bool,

    outgoing_unack_msg: VecDeque<UnackedMessage>,
    outgoing_msg_id: u32,
    outgoing_ack_id: u32,
    /// `_outgoingAckTimeout`: when `_recvAckCheck` runs again.
    outgoing_ack_timeout: Option<Duration>,

    incoming_msg_id: u32,
    incoming_ack_id: u32,
    incoming_msg_last_time: Duration,
    /// `_incomingAckTimeout`: when `_sendAckCheck` runs again.
    incoming_ack_timeout: Option<Duration>,

    /// The keepalive interval's next run.
    keep_alive_interval: Option<Duration>,

    /// `_lastReplayRequestTime`; upstream starts it at 0 against `Date.now()`, so the first gap always asks.
    last_replay_request_time: Option<Duration>,
    last_socket_timeout_time: Duration,

    writer: ProtocolWriter,
    reader: ProtocolReader,
    events: VecDeque<ProtocolEvent>,
    disposed: bool,
}

impl PersistentProtocol {
    /// `new PersistentProtocol({ socket, initialChunk, sendKeepAlive })`. The `loadEstimator` is not ported: the
    /// port reads the socket on a thread of its own, so a busy UI cannot delay the reads it would excuse.
    pub fn new(socket: SocketWriter, clock: Arc<dyn Clock>, initial_chunk: &[u8], send_keep_alive: bool) -> Self {
        let now = clock.now();
        let mut protocol = Self {
            clock,
            is_reconnecting: false,
            did_send_disconnect: false,
            outgoing_unack_msg: VecDeque::new(),
            outgoing_msg_id: 0,
            outgoing_ack_id: 0,
            outgoing_ack_timeout: None,
            incoming_msg_id: 0,
            incoming_ack_id: 0,
            incoming_msg_last_time: Duration::ZERO,
            incoming_ack_timeout: None,
            keep_alive_interval: send_keep_alive.then(|| now + KEEP_ALIVE_SEND_TIME),
            last_replay_request_time: None,
            last_socket_timeout_time: now,
            writer: ProtocolWriter::new(socket),
            reader: ProtocolReader::new(now),
            events: VecDeque::new(),
            disposed: false,
        };
        protocol.accept_chunk(initial_chunk);
        protocol
    }

    /// `unacknowledgedCount`.
    pub fn unacknowledged_count(&self) -> u32 {
        self.outgoing_msg_id - self.outgoing_ack_id
    }

    /// What the emitters fired since the last call, oldest first.
    pub fn take_events(&mut self) -> Vec<ProtocolEvent> {
        self.events.drain(..).collect()
    }

    /// `dispose`: the timers stop and the socket is no longer read (the owner drops it).
    pub fn dispose(&mut self) {
        self.outgoing_ack_timeout = None;
        self.incoming_ack_timeout = None;
        self.keep_alive_interval = None;
        self.writer.dispose();
        self.disposed = true;
    }

    /// The socket read `data` (`ProtocolReader.acceptChunk`).
    pub fn accept_chunk(&mut self, data: &[u8]) {
        if data.is_empty() || self.disposed {
            return;
        }
        let now = self.clock.now();
        self.reader.accept_chunk(data, now);
        while let Some(message) = self.reader.next_message() {
            self.receive_message(message);
        }
        self.writer.run_scheduled();
    }

    /// The socket closed (`socket.onClose`).
    pub fn accept_close(&mut self, had_error: bool) {
        if !self.disposed {
            self.events.push_back(ProtocolEvent::SocketClose { had_error });
        }
    }

    /// Runs the timers that are due. Returns when the next one is, on the protocol's clock.
    pub fn tick(&mut self) -> Option<Duration> {
        loop {
            let now = self.clock.now();
            let due = |deadline: Option<Duration>| deadline.filter(|at| *at <= now);
            if due(self.incoming_ack_timeout).is_some() {
                self.incoming_ack_timeout = None;
                self.send_ack_check();
            } else if due(self.outgoing_ack_timeout).is_some() {
                self.outgoing_ack_timeout = None;
                self.recv_ack_check();
            } else if due(self.keep_alive_interval).is_some() {
                self.keep_alive_interval = Some(now + KEEP_ALIVE_SEND_TIME);
                self.send_keep_alive();
            } else {
                break;
            }
        }
        self.writer.run_scheduled();
        self.next_deadline()
    }

    fn next_deadline(&self) -> Option<Duration> {
        [self.incoming_ack_timeout, self.outgoing_ack_timeout, self.keep_alive_interval].into_iter().flatten().min()
    }

    /// `sendDisconnect`: once, written at once.
    pub fn send_disconnect(&mut self) {
        if !self.did_send_disconnect {
            self.did_send_disconnect = true;
            self.writer.write(&control_frame(FrameType::Disconnect, 0, Vec::new()));
            self.writer.write_now();
        }
    }

    pub fn send_pause(&mut self) {
        self.writer.write(&control_frame(FrameType::Pause, 0, Vec::new()));
        self.writer.run_scheduled();
    }

    pub fn send_resume(&mut self) {
        self.writer.write(&control_frame(FrameType::Resume, 0, Vec::new()));
        self.writer.run_scheduled();
    }

    /// `pauseSocketWriting`.
    pub fn pause_socket_writing(&mut self) {
        self.writer.pause();
    }

    /// `getMillisSinceLastIncomingData`.
    pub fn time_since_last_incoming_data(&self) -> Duration {
        self.clock.now().saturating_sub(self.reader.last_read_time)
    }

    /// `beginAcceptReconnection`: a new socket; what the old one buffered for the emitters of control messages,
    /// socket close and timeout is dropped.
    pub fn begin_accept_reconnection(&mut self, socket: SocketWriter, initial_data_chunk: &[u8]) {
        self.is_reconnecting = true;
        self.events.retain(|event| matches!(event, ProtocolEvent::Message(_) | ProtocolEvent::DidDispose));
        let now = self.clock.now();
        self.last_replay_request_time = None;
        self.last_socket_timeout_time = now;
        self.writer = ProtocolWriter::new(socket);
        self.reader = ProtocolReader::new(now);
        self.accept_chunk(initial_data_chunk);
    }

    /// `endAcceptReconnection`: tell the other side again what arrived, and send again what it did not ack.
    pub fn end_accept_reconnection(&mut self) {
        self.is_reconnecting = false;
        self.incoming_ack_id = self.incoming_msg_id;
        self.writer.write(&control_frame(FrameType::Ack, self.incoming_ack_id, Vec::new()));
        self.replay_unacknowledged();
        self.recv_ack_check();
        self.writer.run_scheduled();
    }

    /// `acceptDisconnect`.
    pub fn accept_disconnect(&mut self) {
        self.events.push_back(ProtocolEvent::DidDispose);
    }

    /// `flush`.
    pub fn flush(&mut self) {
        self.writer.write_now();
    }

    /// `readEntireBuffer`: what was read but is not a whole frame yet.
    pub fn read_entire_buffer(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.reader.incoming)
    }

    /// `send`: a regular message, kept until the other side acks it.
    pub fn send(&mut self, buffer: Vec<u8>) {
        self.outgoing_msg_id += 1;
        self.incoming_ack_id = self.incoming_msg_id;
        let frame = Frame { kind: FrameType::Regular, id: self.outgoing_msg_id, ack: self.incoming_ack_id, data: buffer };
        let written_time = (!self.is_reconnecting).then(|| self.clock.now());
        if written_time.is_some() {
            self.writer.write(&frame);
        }
        self.outgoing_unack_msg.push_back(UnackedMessage { frame, written_time });
        if !self.is_reconnecting {
            self.recv_ack_check();
        }
        self.writer.run_scheduled();
    }

    /// `sendControl`: outside the ack flow (handshake messages).
    pub fn send_control(&mut self, buffer: Vec<u8>) {
        self.writer.write(&control_frame(FrameType::Control, 0, buffer));
        self.writer.run_scheduled();
    }

    fn receive_message(&mut self, message: ProtocolMessage) {
        // Upstream moves `_outgoingAckId` and pops only for a newer ack; the queue holds only ids above it, so an
        // older ack pops nothing either way.
        self.outgoing_ack_id = self.outgoing_ack_id.max(message.ack);
        while self.outgoing_unack_msg.front().is_some_and(|first| first.frame.id <= message.ack) {
            self.outgoing_unack_msg.pop_front();
        }
        match message.kind {
            kind if kind == FrameType::Regular as u8 => {
                if message.id > self.incoming_msg_id {
                    if message.id != self.incoming_msg_id + 1 {
                        let now = self.clock.now();
                        if self.last_replay_request_time.is_none_or(|last| now - last > REPLAY_REQUEST_INTERVAL) {
                            self.last_replay_request_time = Some(now);
                            self.writer.write(&control_frame(FrameType::ReplayRequest, 0, Vec::new()));
                        }
                    } else {
                        self.incoming_msg_id = message.id;
                        self.incoming_msg_last_time = self.clock.now();
                        self.send_ack_check();
                        self.events.push_back(ProtocolEvent::Message(message.data));
                    }
                }
            }
            kind if kind == FrameType::Control as u8 => self.events.push_back(ProtocolEvent::ControlMessage(message.data)),
            kind if kind == FrameType::Disconnect as u8 => self.events.push_back(ProtocolEvent::DidDispose),
            kind if kind == FrameType::ReplayRequest as u8 => {
                self.replay_unacknowledged();
                self.recv_ack_check();
            }
            kind if kind == FrameType::Pause as u8 => self.writer.pause(),
            kind if kind == FrameType::Resume as u8 => self.writer.resume(),
            // None, Ack (taken above), KeepAlive and types upstream does not know.
            _ => {}
        }
    }

    /// Writes the unacknowledged queue again (`ReplayRequest`, `endAcceptReconnection`).
    fn replay_unacknowledged(&mut self) {
        let now = self.clock.now();
        for message in &mut self.outgoing_unack_msg {
            message.written_time = Some(now);
            self.writer.write(&message.frame);
        }
    }

    fn send_ack_check(&mut self) {
        if self.incoming_msg_id <= self.incoming_ack_id || self.incoming_ack_timeout.is_some() {
            return;
        }
        let now = self.clock.now();
        let time_since_last_incoming_msg = now - self.incoming_msg_last_time;
        if time_since_last_incoming_msg >= ACKNOWLEDGE_TIME {
            self.send_ack();
            return;
        }
        self.incoming_ack_timeout = Some(now + ACKNOWLEDGE_TIME - time_since_last_incoming_msg + ACK_CHECK_SLACK);
    }

    fn recv_ack_check(&mut self) {
        if self.outgoing_msg_id <= self.outgoing_ack_id || self.outgoing_ack_timeout.is_some() || self.is_reconnecting {
            return;
        }
        let now = self.clock.now();
        // Messages queued during a reconnection are written by `endAcceptReconnection` before this runs again.
        let written_time = self.outgoing_unack_msg.front().and_then(|first| first.written_time).unwrap_or(now);
        let time_since_oldest_unacknowledged_msg = now - written_time;
        let time_since_last_received_some_data = now.saturating_sub(self.reader.last_read_time);
        let time_since_last_timeout = now - self.last_socket_timeout_time;
        if time_since_oldest_unacknowledged_msg >= TIMEOUT_TIME
            && time_since_last_received_some_data >= TIMEOUT_TIME
            && time_since_last_timeout >= TIMEOUT_TIME
        {
            self.last_socket_timeout_time = now;
            self.events.push_back(ProtocolEvent::SocketTimeout(SocketTimeoutEvent {
                reason: SocketTimeoutReason::UnacknowledgedMessage,
                unacknowledged_msg_count: self.outgoing_unack_msg.len(),
                time_since_oldest_unacknowledged_msg: Some(time_since_oldest_unacknowledged_msg),
                time_since_last_received_some_data,
            }));
            return;
        }
        let minimum_time_until_timeout = [
            TIMEOUT_TIME.saturating_sub(time_since_oldest_unacknowledged_msg),
            TIMEOUT_TIME.saturating_sub(time_since_last_received_some_data),
            TIMEOUT_TIME.saturating_sub(time_since_last_timeout),
            MINIMUM_RECV_ACK_CHECK,
        ]
        .into_iter()
        .max()
        .unwrap_or(MINIMUM_RECV_ACK_CHECK);
        self.outgoing_ack_timeout = Some(now + minimum_time_until_timeout);
    }

    /// `_keepAliveTimeoutCheck`, after each keepalive: both sides send one every 5 s, so 20 s without data is a dead
    /// link even when nothing waits for an ack.
    fn keep_alive_timeout_check(&mut self) {
        if self.is_reconnecting {
            return;
        }
        let now = self.clock.now();
        let time_since_last_received_some_data = now.saturating_sub(self.reader.last_read_time);
        let time_since_last_timeout = now - self.last_socket_timeout_time;
        if time_since_last_received_some_data >= TIMEOUT_TIME && time_since_last_timeout >= TIMEOUT_TIME {
            self.last_socket_timeout_time = now;
            self.events.push_back(ProtocolEvent::SocketTimeout(SocketTimeoutEvent {
                reason: SocketTimeoutReason::KeepAlive,
                unacknowledged_msg_count: self.outgoing_unack_msg.len(),
                time_since_oldest_unacknowledged_msg: self.outgoing_unack_msg.front().and_then(|first| first.written_time).map(|written| now - written),
                time_since_last_received_some_data,
            }));
        }
    }

    fn send_ack(&mut self) {
        if self.incoming_msg_id <= self.incoming_ack_id {
            return;
        }
        self.incoming_ack_id = self.incoming_msg_id;
        self.writer.write(&control_frame(FrameType::Ack, self.incoming_ack_id, Vec::new()));
    }

    fn send_keep_alive(&mut self) {
        self.incoming_ack_id = self.incoming_msg_id;
        self.writer.write(&control_frame(FrameType::KeepAlive, self.incoming_ack_id, Vec::new()));
        self.keep_alive_timeout_check();
    }

}

/// A frame outside the regular flow: id 0.
fn control_frame(kind: FrameType, ack: u32, data: Vec<u8>) -> Frame {
    Frame { kind, id: 0, ack, data }
}

#[cfg(test)]
mod tests;
