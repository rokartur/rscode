use super::*;
use crate::testing::{PipeEnd, TestClock, pipe};
use std::io::Read;

fn ms(millis: u64) -> Duration {
    Duration::from_millis(millis)
}

/// Everything `wire` can read now.
fn drain(wire: &mut PipeEnd) -> Vec<u8> {
    wire.set_read_timeout(Some(Duration::ZERO));
    let mut out = Vec::new();
    let mut buf = [0u8; 4096];
    while let Ok(n @ 1..) = wire.read(&mut buf) {
        out.extend_from_slice(&buf[..n]);
    }
    out
}

/// The frames in `bytes` as (type, id, ack, data).
fn frames(bytes: &[u8]) -> Vec<(u8, u32, u32, Vec<u8>)> {
    let mut reader = ProtocolReader::new(Duration::ZERO);
    reader.accept_chunk(bytes, Duration::ZERO);
    let mut out = Vec::new();
    while let Some(message) = reader.next_message() {
        out.push((message.kind, message.id, message.ack, message.data));
    }
    assert!(reader.incoming.is_empty(), "a partial frame is left: {:?}", reader.incoming);
    out
}

fn frame(kind: FrameType, id: u32, ack: u32, data: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    encode_frame(&Frame { kind, id, ack, data: data.to_vec() }, &mut out);
    out
}

/// The header's three big-endian words (ipc.net.ts `ProtocolReader`), each byte in its place.
#[test]
fn the_reader_reads_every_byte_of_the_header_words() {
    let data = vec![7u8; 0x0001_0203];
    assert_eq!(frames(&frame(FrameType::Regular, 0x0a0b_0c0d, 0x1a1b_1c1d, &data)), [(REGULAR, 0x0a0b_0c0d, 0x1a1b_1c1d, data)]);
}

/// One protocol and the other end of its socket.
fn one(send_keep_alive: bool) -> (PersistentProtocol, PipeEnd, Arc<TestClock>) {
    let clock = Arc::new(TestClock::default());
    clock.advance(Duration::from_secs(3600));
    let (socket, wire) = pipe();
    (PersistentProtocol::new(Box::new(socket), clock.clone(), &[], send_keep_alive), wire, clock)
}

const NO_EVENTS: [ProtocolEvent; 0] = [];
const REGULAR: u8 = FrameType::Regular as u8;
const CONTROL: u8 = FrameType::Control as u8;
const ACK: u8 = FrameType::Ack as u8;
const DISCONNECT: u8 = FrameType::Disconnect as u8;
const REPLAY: u8 = FrameType::ReplayRequest as u8;
const PAUSE: u8 = FrameType::Pause as u8;
const RESUME: u8 = FrameType::Resume as u8;
const KEEP_ALIVE: u8 = FrameType::KeepAlive as u8;

// ---- ipc.net.test.ts's Ether: two protocols joined by S1 pipes, the clock moved by hand ----------------------------

struct Side {
    protocol: PersistentProtocol,
    /// The other end of this side's socket: what this side wrote.
    wire: PipeEnd,
    messages: VecDeque<Vec<u8>>,
    timeouts: Vec<SocketTimeoutEvent>,
    deadline: Option<Duration>,
}

/// ipc.net.test.ts `Ether`: what one side writes reaches the other `latency` later.
struct Ether {
    clock: Arc<TestClock>,
    latency: Duration,
    sides: [Side; 2],
    in_flight: Vec<(Duration, usize, Vec<u8>)>,
}

const A: usize = 0;
const B: usize = 1;

impl Ether {
    fn new(latency: Duration, send_keep_alive: bool, start: Duration) -> Self {
        let clock = Arc::new(TestClock::default());
        clock.advance(start);
        let side = || {
            let (socket, wire) = pipe();
            let protocol = PersistentProtocol::new(Box::new(socket), clock.clone(), &[], send_keep_alive);
            let deadline = protocol.next_deadline();
            Side { protocol, wire, messages: VecDeque::new(), timeouts: Vec::new(), deadline }
        };
        let sides = [side(), side()];
        Self { clock, latency, sides, in_flight: Vec::new() }
    }

    fn now(&self) -> Duration {
        self.clock.now()
    }

    fn unacked(&self) -> (u32, u32) {
        (self.sides[A].protocol.unacknowledged_count(), self.sides[B].protocol.unacknowledged_count())
    }

    fn collect(&mut self, side: usize) {
        let state = &mut self.sides[side];
        state.deadline = state.protocol.next_deadline();
        for event in state.protocol.take_events() {
            match event {
                ProtocolEvent::Message(data) => state.messages.push_back(data),
                ProtocolEvent::SocketTimeout(timeout) => state.timeouts.push(timeout),
                other => panic!("unexpected event {other:?}"),
            }
        }
    }

    /// Moves written bytes onto the wire and delivers what is due, until nothing moves.
    fn pump(&mut self) {
        loop {
            let now = self.now();
            for from in [A, B] {
                let bytes = drain(&mut self.sides[from].wire);
                if !bytes.is_empty() {
                    self.in_flight.push((now + self.latency, 1 - from, bytes));
                }
            }
            let Some(index) = self.in_flight.iter().position(|(at, _, _)| *at <= now) else { break };
            let (_, to, bytes) = self.in_flight.remove(index);
            self.sides[to].protocol.accept_chunk(&bytes);
            self.collect(to);
        }
        self.collect(A);
        self.collect(B);
    }

    fn tick(&mut self) {
        for side in [A, B] {
            self.sides[side].protocol.tick();
            self.collect(side);
        }
        self.pump();
    }

    /// `await timeout(duration)` under fake timers: every timer and delivery due on the way runs at its time.
    fn run_for(&mut self, duration: Duration) {
        let end = self.now() + duration;
        self.run_until(end, |_| false);
    }

    fn run_until(&mut self, end: Duration, done: impl Fn(&Self) -> bool) {
        self.pump();
        while !done(self) {
            let next = [self.sides[A].deadline, self.sides[B].deadline]
                .into_iter()
                .flatten()
                .chain(self.in_flight.iter().map(|(at, _, _)| *at))
                .min()
                .filter(|at| *at <= end);
            let Some(next) = next else {
                self.clock.advance(end.saturating_sub(self.now()));
                self.tick();
                return;
            };
            self.clock.advance(next.saturating_sub(self.now()));
            self.tick();
        }
    }

    /// `MessageStream.waitForOne`.
    fn wait_for_one(&mut self, side: usize) -> Vec<u8> {
        let end = self.now() + Duration::from_secs(60);
        self.run_until(end, |ether| !ether.sides[side].messages.is_empty());
        self.sides[side].messages.pop_front().expect("a message within 60 s")
    }

    fn send(&mut self, side: usize, text: &str) {
        self.sides[side].protocol.send(text.as_bytes().to_vec());
        self.collect(side);
    }

    /// `aSocket.dispose(); a.beginAcceptReconnection(new NodeSocket(ether.a), null)`.
    fn begin_reconnection(&mut self, side: usize) {
        let (socket, wire) = pipe();
        drop(drain(&mut self.sides[side].wire));
        self.sides[side].wire = wire;
        self.sides[side].protocol.begin_accept_reconnection(Box::new(socket), &[]);
        self.collect(side);
    }

    fn end_reconnection(&mut self, side: usize) {
        self.sides[side].protocol.end_accept_reconnection();
        self.collect(side);
    }
}

#[test]
fn acks_get_piggybacked_with_messages() {
    let mut ether = Ether::new(Duration::ZERO, true, Duration::ZERO);
    ether.send(A, "a1");
    assert_eq!(ether.unacked(), (1, 0));
    ether.send(A, "a2");
    assert_eq!(ether.unacked(), (2, 0));
    ether.send(A, "a3");
    assert_eq!(ether.unacked(), (3, 0));

    assert_eq!(ether.wait_for_one(B), b"a1");
    assert_eq!(ether.unacked(), (3, 0));
    assert_eq!(ether.wait_for_one(B), b"a2");
    assert_eq!(ether.unacked(), (3, 0));
    assert_eq!(ether.wait_for_one(B), b"a3");
    assert_eq!(ether.unacked(), (3, 0));

    ether.send(B, "b1");
    assert_eq!(ether.unacked(), (3, 1));
    assert_eq!(ether.wait_for_one(A), b"b1");
    assert_eq!(ether.unacked(), (0, 1));

    ether.send(A, "a4");
    assert_eq!(ether.unacked(), (1, 1));
    assert_eq!(ether.wait_for_one(B), b"a4");
    assert_eq!(ether.unacked(), (1, 0));
}

#[test]
fn ack_gets_sent_after_a_while() {
    let mut ether = Ether::new(Duration::ZERO, true, Duration::ZERO);
    ether.send(A, "a1");
    assert_eq!(ether.unacked(), (1, 0));
    assert_eq!(ether.wait_for_one(B), b"a1");
    assert_eq!(ether.unacked(), (1, 0));

    ether.run_for(2 * ACKNOWLEDGE_TIME);
    assert_eq!(ether.unacked(), (0, 0));
}

#[test]
fn messages_that_are_never_written_to_a_socket_should_not_cause_an_ack_timeout() {
    let mut ether = Ether::new(Duration::ZERO, false, Duration::from_secs(3600));
    ether.send(A, "a1");
    assert_eq!(ether.unacked(), (1, 0));
    assert_eq!(ether.wait_for_one(B), b"a1");
    assert_eq!(ether.unacked(), (1, 0));
    ether.send(B, "b1");
    assert_eq!(ether.unacked(), (1, 1));
    assert_eq!(ether.wait_for_one(A), b"b1");
    assert_eq!(ether.unacked(), (0, 1));

    ether.begin_reconnection(A);
    ether.send(A, "a2");
    assert_eq!(ether.unacked(), (1, 1));

    ether.run_for(2 * TIMEOUT_TIME);
    assert_eq!(ether.unacked(), (1, 1));
    assert_eq!(ether.sides[A].timeouts, []);

    ether.end_reconnection(A);
    assert_eq!(ether.sides[A].timeouts, []);

    ether.run_for(2 * TIMEOUT_TIME);
    assert_eq!(ether.unacked(), (0, 0));
    assert_eq!(ether.sides[A].timeouts, []);
}

#[test]
fn acks_are_always_sent_after_a_reconnection() {
    let wire_latency = ms(1000);
    let mut ether = Ether::new(wire_latency, true, Duration::ZERO);
    ether.send(A, "a1");
    assert_eq!(ether.unacked(), (1, 0));
    assert_eq!(ether.wait_for_one(B), b"a1");
    assert_eq!(ether.unacked(), (1, 0));

    // B sends its ack, but the link goes before A has it.
    ether.run_for(ACKNOWLEDGE_TIME + wire_latency / 2);
    assert_eq!(ether.unacked(), (1, 0));

    ether.in_flight.clear();
    ether.begin_reconnection(B);
    ether.end_reconnection(B);
    ether.begin_reconnection(A);
    ether.end_reconnection(A);

    ether.run_for(2 * ACKNOWLEDGE_TIME + wire_latency);
    assert_eq!(ether.unacked(), (0, 0));
}

#[test]
fn on_socket_timeout_is_emitted_at_most_once_every_20s() {
    let mut ether = Ether::new(Duration::ZERO, true, Duration::ZERO);
    ether.sides[B].protocol.pause_socket_writing();
    ether.send(A, "a1");

    let end = ether.now() + Duration::from_secs(120);
    ether.run_until(end, |ether| !ether.sides[A].timeouts.is_empty());
    assert_eq!(ether.sides[A].timeouts.len(), 1);

    ether.send(A, "a2");
    ether.send(A, "a3");
    ether.run_for(TIMEOUT_TIME / 2);
    assert_eq!(ether.sides[A].timeouts.len(), 1);
}

#[test]
fn keepalive_detects_dead_connection_when_no_regular_messages_are_pending() {
    let mut ether = Ether::new(Duration::ZERO, true, Duration::ZERO);
    ether.send(A, "a1");
    assert_eq!(ether.wait_for_one(B), b"a1");
    ether.run_for(2 * ACKNOWLEDGE_TIME);
    assert_eq!(ether.unacked().0, 0);

    ether.sides[B].protocol.pause_socket_writing();
    let end = ether.now() + Duration::from_secs(120);
    ether.run_until(end, |ether| !ether.sides[A].timeouts.is_empty());

    let [timeout] = ether.sides[A].timeouts.as_slice() else { panic!("one timeout: {:?}", ether.sides[A].timeouts) };
    assert_eq!(timeout.reason, SocketTimeoutReason::KeepAlive);
    assert!(timeout.time_since_last_received_some_data >= TIMEOUT_TIME, "{timeout:?}");
    assert_eq!(timeout.unacknowledged_msg_count, 0);
    assert_eq!(timeout.time_since_oldest_unacknowledged_msg, None);
}

#[test]
fn writing_can_be_paused() {
    let mut ether = Ether::new(Duration::ZERO, true, Duration::ZERO);
    ether.send(A, "a1");
    assert_eq!(ether.wait_for_one(B), b"a1");

    ether.sides[B].protocol.send_pause();
    ether.send(B, "b1");
    assert_eq!(ether.wait_for_one(A), b"b1");

    ether.send(A, "a2");
    ether.run_for(2 * ACKNOWLEDGE_TIME);
    assert_eq!(ether.unacked(), (1, 1));

    ether.sides[B].protocol.send_resume();
    assert_eq!(ether.wait_for_one(B), b"a2");
    ether.run_for(2 * ACKNOWLEDGE_TIME);
    assert_eq!(ether.unacked(), (0, 0));
}

// ---- The frames on the wire (design §4: ack within 2 s, keepalive at 5 s with the ack, replay, timeout at 20 s) ------

#[test]
fn send_writes_a_regular_frame_with_the_next_id_and_the_last_incoming_id_as_ack() {
    let (mut protocol, mut wire, _) = one(false);
    protocol.accept_chunk(&[frame(FrameType::Regular, 1, 0, b"x"), frame(FrameType::Regular, 2, 0, b"y")].concat());
    protocol.send(b"a1".to_vec());
    protocol.send(b"a2".to_vec());
    assert_eq!(drain(&mut wire), [frame(FrameType::Regular, 1, 2, b"a1"), frame(FrameType::Regular, 2, 2, b"a2")].concat());
    assert_eq!(protocol.unacknowledged_count(), 2);
    assert_eq!(protocol.take_events(), [ProtocolEvent::Message(b"x".to_vec()), ProtocolEvent::Message(b"y".to_vec())]);
}

#[test]
fn an_ack_goes_out_alone_2005_ms_after_a_message_when_nothing_else_is_sent() {
    let (mut protocol, mut wire, clock) = one(false);
    protocol.accept_chunk(&frame(FrameType::Regular, 1, 0, b"x"));
    assert_eq!(drain(&mut wire), b"");
    assert_eq!(protocol.tick(), Some(clock.now() + ms(2005)));
    clock.advance(ms(2004));
    protocol.tick();
    assert_eq!(drain(&mut wire), b"");
    clock.advance(ms(1));
    assert_eq!(protocol.tick(), None);
    assert_eq!(frames(&drain(&mut wire)), [(ACK, 0, 1, vec![])]);
}

#[test]
fn the_ack_check_waits_out_the_rest_of_the_acknowledge_time_of_the_last_message() {
    let (mut protocol, mut wire, clock) = one(false);
    protocol.accept_chunk(&frame(FrameType::Regular, 1, 0, b"x"));
    clock.advance(ms(1000));
    protocol.accept_chunk(&frame(FrameType::Regular, 2, 0, b"y"));
    clock.advance(ms(1005));
    // The check at 2005 ms finds the last message 1005 ms old: again in 2000 - 1005 + 5 ms.
    assert_eq!(protocol.tick(), Some(clock.now() + ms(1000)));
    assert_eq!(drain(&mut wire), b"");
    clock.advance(ms(1000));
    protocol.tick();
    assert_eq!(frames(&drain(&mut wire)), [(ACK, 0, 2, vec![])]);
}

#[test]
fn a_message_sent_before_the_ack_check_carries_the_ack_and_the_check_sends_nothing() {
    let (mut protocol, mut wire, clock) = one(false);
    protocol.accept_chunk(&frame(FrameType::Regular, 1, 0, b"x"));
    protocol.send(b"a1".to_vec());
    assert_eq!(frames(&drain(&mut wire)), [(REGULAR, 1, 1, b"a1".to_vec())]);
    clock.advance(ACKNOWLEDGE_TIME * 2);
    protocol.tick();
    assert_eq!(drain(&mut wire), b"");
}

#[test]
fn a_keepalive_goes_out_every_5_s_carrying_the_ack() {
    let (mut protocol, mut wire, clock) = one(true);
    assert_eq!(protocol.tick(), Some(clock.now() + KEEP_ALIVE_SEND_TIME));
    clock.advance(ms(4999));
    protocol.tick();
    assert_eq!(drain(&mut wire), b"");
    clock.advance(ms(1));
    assert_eq!(protocol.tick(), Some(clock.now() + KEEP_ALIVE_SEND_TIME));
    assert_eq!(frames(&drain(&mut wire)), [(KEEP_ALIVE, 0, 0, vec![])]);

    clock.advance(ms(4000));
    protocol.accept_chunk(&frame(FrameType::Regular, 1, 0, b"x"));
    clock.advance(ms(1000));
    protocol.tick();
    // The keepalive at 10 s carries the ack; the ack check 2005 ms after the message then has nothing to send.
    assert_eq!(frames(&drain(&mut wire)), [(KEEP_ALIVE, 0, 1, vec![])]);
    clock.advance(ACKNOWLEDGE_TIME);
    protocol.tick();
    assert_eq!(drain(&mut wire), b"");
}

#[test]
fn no_keepalive_when_turned_off() {
    let (mut protocol, mut wire, clock) = one(false);
    assert_eq!(protocol.tick(), None);
    clock.advance(Duration::from_secs(60));
    protocol.tick();
    assert_eq!(drain(&mut wire), b"");
}

#[test]
fn a_keepalive_tick_long_overdue_sends_one_keepalive() {
    let (mut protocol, mut wire, clock) = one(true);
    clock.advance(Duration::from_secs(16));
    assert_eq!(protocol.tick(), Some(clock.now() + KEEP_ALIVE_SEND_TIME));
    assert_eq!(frames(&drain(&mut wire)), [(KEEP_ALIVE, 0, 0, vec![])]);
}

#[test]
fn an_ack_pops_every_unacknowledged_message_up_to_its_id() {
    let (mut protocol, mut wire, _) = one(false);
    for text in ["a1", "a2", "a3"] {
        protocol.send(text.as_bytes().to_vec());
    }
    drop(drain(&mut wire));
    protocol.accept_chunk(&frame(FrameType::Ack, 0, 2, b""));
    assert_eq!(protocol.unacknowledged_count(), 1);
    // An older ack changes nothing.
    protocol.accept_chunk(&frame(FrameType::Ack, 0, 1, b""));
    assert_eq!(protocol.unacknowledged_count(), 1);
    protocol.accept_chunk(&frame(FrameType::ReplayRequest, 0, 0, b""));
    assert_eq!(frames(&drain(&mut wire)), [(REGULAR, 3, 0, b"a3".to_vec())]);
    assert_eq!(protocol.take_events(), NO_EVENTS);
}

#[test]
fn a_replay_request_writes_the_unacknowledged_queue_again() {
    let (mut protocol, mut wire, _) = one(false);
    protocol.send(b"a1".to_vec());
    protocol.send(b"a2".to_vec());
    let sent = drain(&mut wire);
    protocol.accept_chunk(&frame(FrameType::ReplayRequest, 0, 0, b""));
    assert_eq!(drain(&mut wire), sent);
    assert_eq!(protocol.unacknowledged_count(), 2);
}

#[test]
fn a_gap_in_the_incoming_ids_asks_for_a_replay_at_most_once_every_10_s() {
    let (mut protocol, mut wire, clock) = one(false);
    protocol.accept_chunk(&frame(FrameType::Regular, 2, 0, b"lost one before"));
    assert_eq!(frames(&drain(&mut wire)), [(REPLAY, 0, 0, vec![])]);
    clock.advance(ms(10000));
    protocol.accept_chunk(&frame(FrameType::Regular, 3, 0, b"z"));
    assert_eq!(drain(&mut wire), b"");
    clock.advance(ms(1));
    protocol.accept_chunk(&frame(FrameType::Regular, 3, 0, b"z"));
    assert_eq!(frames(&drain(&mut wire)), [(REPLAY, 0, 0, vec![])]);
    assert_eq!(protocol.take_events(), NO_EVENTS);
    // The replayed messages arrive in order and are delivered; a repeat of one already seen is not.
    protocol.accept_chunk(&[frame(FrameType::Regular, 1, 0, b"x"), frame(FrameType::Regular, 1, 0, b"x"), frame(FrameType::Regular, 2, 0, b"y")].concat());
    assert_eq!(protocol.take_events(), [ProtocolEvent::Message(b"x".to_vec()), ProtocolEvent::Message(b"y".to_vec())]);
}

/// A repeat of the last delivered message is dropped, not a gap: no replay request.
#[test]
fn a_repeat_of_the_last_message_asks_for_no_replay() {
    let (mut protocol, mut wire, _) = one(false);
    protocol.accept_chunk(&[frame(FrameType::Regular, 1, 0, b"x"), frame(FrameType::Regular, 1, 0, b"x")].concat());
    assert_eq!(drain(&mut wire), b"");
    assert_eq!(protocol.take_events(), [ProtocolEvent::Message(b"x".to_vec())]);
}

/// `_sendAckCheck` with its timer pending does not restart it: a message 3 ms after the first is acked when the first
/// one's timer fires, 2002 ms after it.
#[test]
fn a_second_message_does_not_push_back_the_pending_ack() {
    let (mut protocol, mut wire, clock) = one(false);
    protocol.accept_chunk(&frame(FrameType::Regular, 1, 0, b"x"));
    clock.advance(ms(3));
    protocol.accept_chunk(&frame(FrameType::Regular, 2, 0, b"y"));
    clock.advance(ACKNOWLEDGE_TIME + ACK_CHECK_SLACK - ms(3));
    protocol.tick();
    assert_eq!(frames(&drain(&mut wire)), [(ACK, 0, 2, vec![])]);
}

/// Once every message is acked, the ack timer that fires schedules no other.
#[test]
fn with_everything_acked_the_ack_timer_ends() {
    let (mut protocol, mut wire, clock) = one(false);
    protocol.send(b"a1".to_vec());
    protocol.accept_chunk(&frame(FrameType::Ack, 0, 1, b""));
    drop(drain(&mut wire));
    clock.advance(TIMEOUT_TIME);
    assert_eq!(protocol.tick(), None);
    assert_eq!(drain(&mut wire), b"");
}

#[test]
fn control_disconnect_and_unknown_frames() {
    let (mut protocol, mut wire, _) = one(false);
    protocol.send(b"a1".to_vec());
    drop(drain(&mut wire));
    let unknown = [4u8, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 0, 1, b'?'];
    protocol.accept_chunk(&[frame(FrameType::Control, 0, 0, b"{}"), unknown.to_vec(), frame(FrameType::Disconnect, 0, 0, b""), frame(FrameType::KeepAlive, 0, 0, b""), frame(FrameType::None, 0, 0, b"n")].concat());
    assert_eq!(protocol.take_events(), [ProtocolEvent::ControlMessage(b"{}".to_vec()), ProtocolEvent::DidDispose]);
    // The unknown frame's ack is still taken, as upstream reads `ack` before looking at the type.
    assert_eq!(protocol.unacknowledged_count(), 0);
    assert_eq!(drain(&mut wire), b"");
}

#[test]
fn frames_split_across_reads_and_the_initial_chunk() {
    let clock = Arc::new(TestClock::default());
    let (socket, _wire) = pipe();
    let bytes = [frame(FrameType::Control, 0, 0, b"first"), frame(FrameType::Regular, 1, 0, b"second")].concat();
    let mut protocol = PersistentProtocol::new(Box::new(socket), clock, &bytes[..20], false);
    assert_eq!(protocol.take_events(), [ProtocolEvent::ControlMessage(b"first".to_vec())]);
    protocol.accept_chunk(&bytes[20..25]);
    assert_eq!(protocol.take_events(), NO_EVENTS);
    protocol.accept_chunk(&bytes[25..]);
    assert_eq!(protocol.take_events(), [ProtocolEvent::Message(b"second".to_vec())]);
    protocol.accept_chunk(&[]);
    assert_eq!(protocol.read_entire_buffer(), b"");
    protocol.accept_chunk(&bytes[..3]);
    assert_eq!(protocol.read_entire_buffer(), bytes[..3]);
}

#[test]
fn control_pause_resume_and_disconnect_frames() {
    let (mut protocol, mut wire, _) = one(false);
    protocol.send_control(b"{\"type\":\"auth\"}".to_vec());
    protocol.send_pause();
    protocol.send_resume();
    protocol.send_disconnect();
    protocol.send_disconnect();
    assert_eq!(
        frames(&drain(&mut wire)),
        [(CONTROL, 0, 0, b"{\"type\":\"auth\"}".to_vec()), (PAUSE, 0, 0, vec![]), (RESUME, 0, 0, vec![]), (DISCONNECT, 0, 0, vec![])]
    );
    assert_eq!(protocol.unacknowledged_count(), 0);
}

#[test]
fn a_pause_frame_holds_every_write_until_resume_even_the_disconnect() {
    let (mut protocol, mut wire, clock) = one(true);
    protocol.accept_chunk(&[frame(FrameType::Regular, 1, 0, b"x"), frame(FrameType::Pause, 0, 0, b"")].concat());
    protocol.send(b"a1".to_vec());
    protocol.send_control(b"c".to_vec());
    clock.advance(KEEP_ALIVE_SEND_TIME);
    protocol.tick();
    protocol.send_disconnect();
    protocol.flush();
    assert_eq!(drain(&mut wire), b"");
    protocol.accept_chunk(&frame(FrameType::Resume, 0, 0, b""));
    assert_eq!(
        frames(&drain(&mut wire)),
        [(REGULAR, 1, 1, b"a1".to_vec()), (CONTROL, 0, 0, b"c".to_vec()), (KEEP_ALIVE, 0, 1, vec![]), (DISCONNECT, 0, 0, vec![])]
    );
}

#[test]
fn pause_socket_writing_holds_writes() {
    let (mut protocol, mut wire, _) = one(false);
    protocol.pause_socket_writing();
    protocol.send(b"a1".to_vec());
    protocol.flush();
    assert_eq!(drain(&mut wire), b"");
}

#[test]
fn a_message_unacknowledged_for_20_s_with_no_data_for_20_s_is_a_socket_timeout() {
    let (mut protocol, mut wire, clock) = one(false);
    clock.advance(ms(5000));
    protocol.send(b"a1".to_vec());
    drop(drain(&mut wire));
    // Data came in 5 s ago (the protocol's start), the message went out now: the check waits 20 s for the message.
    assert_eq!(protocol.tick(), Some(clock.now() + TIMEOUT_TIME));
    clock.advance(TIMEOUT_TIME - ms(1));
    protocol.tick();
    assert_eq!(protocol.take_events(), NO_EVENTS);
    clock.advance(ms(1));
    assert_eq!(protocol.tick(), None);
    assert_eq!(
        protocol.take_events(),
        [ProtocolEvent::SocketTimeout(SocketTimeoutEvent {
            reason: SocketTimeoutReason::UnacknowledgedMessage,
            unacknowledged_msg_count: 1,
            time_since_oldest_unacknowledged_msg: Some(TIMEOUT_TIME),
            time_since_last_received_some_data: TIMEOUT_TIME + ms(5000),
        })]
    );
}

#[test]
fn incoming_data_puts_the_unacknowledged_timeout_off() {
    let (mut protocol, mut wire, clock) = one(false);
    protocol.send(b"a1".to_vec());
    drop(drain(&mut wire));
    clock.advance(ms(15000));
    protocol.accept_chunk(&frame(FrameType::KeepAlive, 0, 0, b""));
    clock.advance(ms(5000));
    // Oldest message 20 s, data 5 s ago: again when the data is 20 s old.
    assert_eq!(protocol.tick(), Some(clock.now() + ms(15000)));
    assert_eq!(protocol.take_events(), NO_EVENTS);
}

#[test]
fn the_unacknowledged_check_waits_for_the_latest_of_message_data_and_last_timeout() {
    let (mut protocol, _wire, clock) = one(false);
    clock.advance(TIMEOUT_TIME);
    // The protocol timed out at its start (`_lastSocketTimeoutTime = now`): 20 s ago, data too; the message is new.
    protocol.send(b"a1".to_vec());
    clock.advance(TIMEOUT_TIME - ms(100));
    assert_eq!(protocol.tick(), Some(clock.now() + ms(100)));
    clock.advance(ms(100));
    protocol.tick();
    assert!(matches!(protocol.take_events().as_slice(), [ProtocolEvent::SocketTimeout(_)]));
    protocol.send(b"a2".to_vec());
    // Everything is past 20 s but the last timeout was now: 20 s, the largest wait.
    assert_eq!(protocol.next_deadline(), Some(clock.now() + TIMEOUT_TIME));

    let (mut protocol, _wire, clock) = one(false);
    clock.advance(Duration::from_secs(100));
    protocol.send(b"a1".to_vec());
    protocol.accept_chunk(&frame(FrameType::KeepAlive, 0, 0, b""));
    clock.advance(TIMEOUT_TIME - ms(1));
    protocol.accept_chunk(&frame(FrameType::KeepAlive, 0, 0, b""));
    clock.advance(ms(1));
    // Message 20 s old, data 1 ms ago, last timeout long ago: 20 s from the data.
    assert_eq!(protocol.tick(), Some(clock.now() + TIMEOUT_TIME - ms(1)));
}

#[test]
fn the_unacknowledged_check_runs_again_at_least_500_ms_later() {
    let (mut protocol, _wire, clock) = one(false);
    protocol.send(b"a1".to_vec());
    clock.advance(ms(400));
    protocol.accept_chunk(&frame(FrameType::KeepAlive, 0, 0, b""));
    clock.advance(ms(19600));
    // Message and last timeout 20 s old, data 19.6 s: the 400 ms left are less than the 500 ms floor.
    assert_eq!(protocol.tick(), Some(clock.now() + ms(500)));
    assert_eq!(protocol.take_events(), NO_EVENTS);
    clock.advance(ms(500));
    protocol.tick();
    assert!(matches!(protocol.take_events().as_slice(), [ProtocolEvent::SocketTimeout(_)]));
}

#[test]
fn the_keepalive_check_times_out_after_20_s_without_data() {
    let (mut protocol, mut wire, clock) = one(true);
    clock.advance(ms(15000));
    protocol.tick();
    assert_eq!(protocol.take_events(), NO_EVENTS);
    clock.advance(ms(5000));
    protocol.tick();
    assert_eq!(frames(&drain(&mut wire)), [(KEEP_ALIVE, 0, 0, vec![]), (KEEP_ALIVE, 0, 0, vec![])]);
    assert_eq!(
        protocol.take_events(),
        [ProtocolEvent::SocketTimeout(SocketTimeoutEvent {
            reason: SocketTimeoutReason::KeepAlive,
            unacknowledged_msg_count: 0,
            time_since_oldest_unacknowledged_msg: None,
            time_since_last_received_some_data: TIMEOUT_TIME,
        })]
    );
    // Not again within 20 s of that one.
    clock.advance(TIMEOUT_TIME - ms(5000));
    protocol.tick();
    assert_eq!(protocol.take_events(), NO_EVENTS);
}

#[test]
fn the_keepalive_timeout_counts_unacknowledged_messages() {
    let (mut protocol, _wire, clock) = one(true);
    clock.advance(ms(17000));
    protocol.send(b"a1".to_vec());
    clock.advance(ms(3000));
    protocol.tick();
    assert_eq!(
        protocol.take_events(),
        [ProtocolEvent::SocketTimeout(SocketTimeoutEvent {
            reason: SocketTimeoutReason::KeepAlive,
            unacknowledged_msg_count: 1,
            time_since_oldest_unacknowledged_msg: Some(ms(3000)),
            time_since_last_received_some_data: TIMEOUT_TIME,
        })]
    );
}

#[test]
fn events_wait_for_the_owner_and_a_reconnection_drops_the_control_close_and_timeout_ones() {
    let (mut protocol, _wire, clock) = one(true);
    clock.advance(TIMEOUT_TIME);
    protocol.tick();
    protocol.accept_chunk(&[frame(FrameType::Control, 0, 0, b"c"), frame(FrameType::Regular, 1, 0, b"m"), frame(FrameType::Disconnect, 0, 0, b"")].concat());
    protocol.accept_close(true);
    let (socket, mut wire) = pipe();
    protocol.begin_accept_reconnection(Box::new(socket), &frame(FrameType::Control, 0, 0, b"after"));
    assert_eq!(
        protocol.take_events(),
        [ProtocolEvent::Message(b"m".to_vec()), ProtocolEvent::DidDispose, ProtocolEvent::ControlMessage(b"after".to_vec())]
    );
    protocol.accept_close(false);
    protocol.accept_disconnect();
    assert_eq!(protocol.take_events(), [ProtocolEvent::SocketClose { had_error: false }, ProtocolEvent::DidDispose]);
    assert_eq!(drain(&mut wire), b"");
}

#[test]
fn a_reconnection_holds_sends_then_acks_and_replays_on_the_new_socket() {
    let (mut protocol, mut old_wire, clock) = one(false);
    protocol.accept_chunk(&frame(FrameType::Regular, 1, 0, b"x"));
    protocol.send(b"a1".to_vec());
    drop(drain(&mut old_wire));
    let (socket, mut wire) = pipe();
    protocol.begin_accept_reconnection(Box::new(socket), &[]);
    protocol.send(b"a2".to_vec());
    clock.advance(TIMEOUT_TIME * 2);
    protocol.tick();
    assert_eq!(drain(&mut wire), b"");
    assert_eq!(drain(&mut old_wire), b"");
    assert_eq!(protocol.take_events(), [ProtocolEvent::Message(b"x".to_vec())]);
    protocol.end_accept_reconnection();
    assert_eq!(frames(&drain(&mut wire)), [(ACK, 0, 1, vec![]), (REGULAR, 1, 1, b"a1".to_vec()), (REGULAR, 2, 1, b"a2".to_vec())]);
    // The replayed messages were written now: no timeout before 20 s.
    assert_eq!(protocol.next_deadline(), Some(clock.now() + TIMEOUT_TIME));
    // The new socket's reader started at the reconnection.
    assert_eq!(protocol.time_since_last_incoming_data(), TIMEOUT_TIME * 2);
}

#[test]
fn a_reconnection_resets_the_replay_request_time() {
    let (mut protocol, _old, _clock) = one(false);
    protocol.accept_chunk(&frame(FrameType::Regular, 2, 0, b""));
    let (socket, mut wire) = pipe();
    protocol.begin_accept_reconnection(Box::new(socket), &frame(FrameType::Regular, 2, 0, b""));
    assert_eq!(frames(&drain(&mut wire)), [(REPLAY, 0, 0, vec![])]);
}

#[test]
fn after_dispose_nothing_is_written_or_read() {
    let (mut protocol, mut wire, clock) = one(true);
    protocol.pause_socket_writing();
    protocol.send(b"a1".to_vec());
    protocol.accept_chunk(&frame(FrameType::Resume, 0, 0, b""));
    drop(drain(&mut wire));
    protocol.dispose();
    assert_eq!(protocol.next_deadline(), None);
    protocol.send_control(b"c".to_vec());
    protocol.accept_chunk(&frame(FrameType::Control, 0, 0, b"c"));
    protocol.accept_close(false);
    clock.advance(Duration::from_secs(60));
    assert_eq!(protocol.tick(), None);
    assert_eq!(drain(&mut wire), b"");
    assert_eq!(protocol.take_events(), NO_EVENTS);
}

#[test]
fn the_reasons_as_upstream_logs_them() {
    assert_eq!(SocketTimeoutReason::UnacknowledgedMessage.as_str(), "unacknowledgedMessage");
    assert_eq!(SocketTimeoutReason::KeepAlive.as_str(), "keepAlive");
}
