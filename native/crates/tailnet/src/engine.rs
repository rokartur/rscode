//! The data plane, without I/O: the WireGuard session with one machine of the tailnet and the TCP connections inside
//! it. Its owner hands it the packets the machine sent ([`Engine::receive`]) and sends the machine what
//! [`Engine::poll`] returns; how they travel (a DERP relay, in the browser) is not its concern, so it runs under
//! `cargo test` as it runs in the page.
//!
//! WireGuard is `tailscale-core`'s Noise IK handshake and transport; this adds what a connection that outlives one
//! key needs: the handshake's retries, and a new key before the machine drops the old one (REKEY_AFTER_TIME,
//! REJECT_AFTER_TIME of the WireGuard paper, section 6.1). TCP is smoltcp's, on an IP interface whose packets are the
//! tunnel's payloads, as onetun runs it over boringtun.

use std::collections::VecDeque;
use std::net::Ipv4Addr;
use std::sync::Arc;

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::tcp;
use smoltcp::time::{Duration, Instant};
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr};
use tailscale_core::wg;

use crate::stream::{CAPACITY, Notify, Phase, Shared, TcpStream};

/// Tailscale's tunnel MTU.
const MTU: usize = 1280;
/// A key this old is replaced by the side that started it.
const REKEY_AFTER: u64 = 120_000;
/// The side that answered the handshake waits this much longer for the other to start the next.
const REKEY_GRACE: u64 = 15_000;
/// A key this old carries nothing more.
const REJECT_AFTER: u64 = 180_000;
/// An unanswered handshake is sent again after this long.
const REKEY_TIMEOUT: u64 = 5_000;
/// Handshakes unanswered for this long: the machine is not there.
const REKEY_ATTEMPT_TIME: u64 = 90_000;
/// The longest the engine goes without a poll: the handshake's timers have no finer deadline to report.
const MAX_DELAY: u64 = 1_000;

/// The time of a call: `millis` only ever grows, `unix_*` is the wall clock a handshake is stamped with.
#[derive(Clone, Copy)]
pub struct Now {
    pub millis: u64,
    pub unix_secs: u64,
    pub unix_nanos: u32,
}

struct Session {
    tunnel: wg::Tunnel,
    since: u64,
    /// We started its handshake, so we start the next.
    ours: bool,
}

struct Wireguard {
    private: [u8; 32],
    public: [u8; 32],
    peer: [u8; 32],
    current: Option<Session>,
    /// The key before `current`: packets sent under it may still arrive.
    previous: Option<wg::Tunnel>,
    handshake: Option<(wg::Handshake, u64)>,
    /// When the handshakes now unanswered began.
    attempt_since: Option<u64>,
    failed: bool,
}

impl Wireguard {
    /// A handshake of our own stays pending when the machine's arrives first: both sides started one at once, and
    /// each then holds both keys, as `current` and `previous`.
    fn adopt(&mut self, tunnel: wg::Tunnel, now: u64, ours: bool) {
        self.previous = self.current.take().map(|session| session.tunnel);
        self.current = Some(Session { tunnel, since: now, ours });
        self.attempt_since = None;
    }

    /// The handshake initiation to send now, when a key is wanted and none is fresh.
    fn poll(&mut self, now: Now, wanted: bool) -> Option<Vec<u8>> {
        if self.current.as_ref().is_some_and(|session| now.millis.saturating_sub(session.since) >= REJECT_AFTER) {
            self.current = None;
        }
        let fresh = self.current.as_ref().is_some_and(|session| now.millis.saturating_sub(session.since) < REKEY_AFTER + if session.ours { 0 } else { REKEY_GRACE });
        if !wanted || fresh {
            return None;
        }
        if self.handshake.as_ref().is_some_and(|(_, sent)| now.millis.saturating_sub(*sent) < REKEY_TIMEOUT) {
            return None;
        }
        let since = *self.attempt_since.get_or_insert(now.millis);
        if now.millis.saturating_sub(since) >= REKEY_ATTEMPT_TIME {
            self.handshake = None;
            self.failed = self.current.is_none();
            return None;
        }
        let (initiation, handshake) = wg::build_initiation(&self.private, &self.public, &self.peer, wg::tai64n(now.unix_secs, now.unix_nanos), wg::random_index());
        self.handshake = Some((handshake, now.millis));
        Some(initiation.to_vec())
    }

    fn decrypt(&self, packet: &[u8]) -> Option<Vec<u8>> {
        let index = u32::from_le_bytes(packet.get(4..8)?.try_into().ok()?);
        let tunnel = self.current.as_ref().map(|session| &session.tunnel).into_iter().chain(&self.previous).find(|tunnel| tunnel.our_index() == index)?;
        tunnel.decrypt(packet).ok()
    }
}

/// smoltcp's device: the packets the tunnel delivered, and those to put in it.
struct Queue {
    received: VecDeque<Vec<u8>>,
    sent: Vec<Vec<u8>>,
    /// A key is up: until then nothing is sent, and smoltcp keeps the segment for its next poll.
    up: bool,
}

struct Received(Vec<u8>);
struct Sent<'a>(&'a mut Vec<Vec<u8>>);

impl RxToken for Received {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

impl TxToken for Sent<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, len: usize, f: F) -> R {
        let mut packet = vec![0; len];
        let result = f(&mut packet);
        self.0.push(packet);
        result
    }
}

impl Device for Queue {
    type RxToken<'a> = Received;
    type TxToken<'a> = Sent<'a>;

    fn receive(&mut self, _: Instant) -> Option<(Received, Sent<'_>)> {
        if !self.up {
            return None;
        }
        Some((Received(self.received.pop_front()?), Sent(&mut self.sent)))
    }

    fn transmit(&mut self, _: Instant) -> Option<Sent<'_>> {
        self.up.then_some(Sent(&mut self.sent))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ip;
        capabilities.max_transmission_unit = MTU;
        capabilities
    }
}

struct Link {
    handle: SocketHandle,
    shared: Arc<Shared>,
    port: u16,
}

pub struct Engine {
    wireguard: Wireguard,
    device: Queue,
    interface: Interface,
    sockets: SocketSet<'static>,
    links: Vec<Link>,
    /// Handshake answers made in `receive`, sent by the next `poll`.
    replies: Vec<Vec<u8>>,
    notify: Arc<Notify>,
}

impl Engine {
    /// `private` and `public` are this node's key pair, `address` its address in the tailnet, `peer` the machine's
    /// node key.
    pub fn new(private: [u8; 32], public: [u8; 32], address: Ipv4Addr, peer: [u8; 32], now: Now) -> Engine {
        let mut device = Queue { received: VecDeque::new(), sent: Vec::new(), up: false };
        let mut config = Config::new(HardwareAddress::Ip);
        config.random_seed = u64::from(wg::random_index()) << 32 | u64::from(wg::random_index());
        let mut interface = Interface::new(config, &mut device, Instant::from_millis(now.millis as i64));
        interface.update_ip_addrs(|addresses| {
            let _ = addresses.push(IpCidr::new(IpAddress::Ipv4(address), 32));
        });
        // Every address is through the tunnel; an IP medium asks no neighbor, so the gateway is never looked up.
        let _ = interface.routes_mut().add_default_ipv4_route(Ipv4Addr::new(100, 100, 100, 100));
        let wireguard = Wireguard { private, public, peer, current: None, previous: None, handshake: None, attempt_since: None, failed: false };
        Engine { wireguard, device, interface, sockets: SocketSet::new(Vec::new()), links: Vec::new(), replies: Vec::new(), notify: Arc::default() }
    }

    /// Wakes the task that polls the engine when a stream needs it.
    pub fn notify(&self) -> Arc<Notify> {
        self.notify.clone()
    }

    fn socket() -> tcp::Socket<'static> {
        let mut socket = tcp::Socket::new(tcp::SocketBuffer::new(vec![0; CAPACITY]), tcp::SocketBuffer::new(vec![0; CAPACITY / 4]));
        // A terminal's keys go out as they are typed.
        socket.set_nagle_enabled(false);
        socket.set_keep_alive(Some(Duration::from_secs(20)));
        socket.set_timeout(Some(Duration::from_secs(60)));
        socket
    }

    /// Starts a connection to `port` of `address`; the stream's `opened` tells how it went.
    pub fn connect(&mut self, address: Ipv4Addr, port: u16) -> TcpStream {
        let mut socket = Self::socket();
        let (stream, shared) = TcpStream::new(self.notify.clone());
        let local = 49152 + (wg::random_index() % 16000) as u16;
        if socket.connect(self.interface.context(), (IpAddress::Ipv4(address), port), local).is_err() {
            shared.state.lock().unwrap().close(Some(format!("{address}:{port} is not an address to connect to")));
            return stream;
        }
        let handle = self.sockets.add(socket);
        self.links.push(Link { handle, shared, port });
        self.notify.notify();
        stream
    }

    /// No connection is open.
    pub fn is_idle(&self) -> bool {
        self.links.is_empty()
    }

    /// Every connection ends with `reason`: the path to the machine is gone.
    pub fn fail(&mut self, reason: &str) {
        for link in self.links.drain(..) {
            link.shared.state.lock().unwrap().close(Some(reason.to_owned()));
            self.sockets.remove(link.handle);
        }
    }

    /// A packet the machine sent.
    pub fn receive(&mut self, packet: &[u8], now: Now) {
        match packet.first() {
            Some(&wg::MSG_INITIATION) => {
                let Ok((response, tunnel, from)) = wg::consume_initiation(&self.wireguard.private, &self.wireguard.public, packet, wg::random_index()) else { return };
                if from == self.wireguard.peer {
                    self.wireguard.adopt(tunnel, now.millis, false);
                    self.replies.push(response.to_vec());
                }
            }
            Some(&wg::MSG_RESPONSE) => {
                let Some((handshake, _)) = self.wireguard.handshake.take() else { return };
                let Ok(mut tunnel) = handshake.consume_response(packet) else { return };
                // The machine sends under the new key only after it saw a packet under it.
                self.replies.push(tunnel.keepalive());
                self.wireguard.adopt(tunnel, now.millis, true);
            }
            Some(&wg::MSG_TRANSPORT) => {
                let Some(inner) = self.wireguard.decrypt(packet) else { return };
                // The payload is padded to 16 bytes: the IP header has the packet's length.
                let Some(length) = inner.get(2..4).map(|length| usize::from(u16::from_be_bytes([length[0], length[1]]))) else { return };
                if inner[0] >> 4 == 4 && length <= inner.len() {
                    self.device.received.push_back(inner[..length].to_vec());
                }
            }
            _ => {}
        }
    }

    /// Runs the timers and the connections; returns the packets to send to the machine.
    pub fn poll(&mut self, now: Now) -> Vec<Vec<u8>> {
        let mut out = std::mem::take(&mut self.replies);
        out.extend(self.wireguard.poll(now, !self.links.is_empty()));
        if self.wireguard.failed {
            self.wireguard.failed = false;
            self.wireguard.attempt_since = None;
            self.fail("the machine did not answer");
        }
        self.device.up = self.wireguard.current.is_some();
        let instant = Instant::from_millis(now.millis as i64);
        for _ in 0..3 {
            self.send_written();
            self.interface.poll(instant, &mut self.device, &mut self.sockets);
            self.take_received();
        }
        if let Some(session) = self.wireguard.current.as_mut() {
            out.extend(self.device.sent.drain(..).map(|packet| session.tunnel.encrypt(&packet)));
        }
        out
    }

    /// The milliseconds the engine can go without a `poll`, unless a packet arrives or a stream notifies.
    pub fn delay(&mut self, now: Now) -> u64 {
        let delay = self.interface.poll_delay(Instant::from_millis(now.millis as i64), &self.sockets);
        delay.map_or(MAX_DELAY, |delay| delay.total_millis().min(MAX_DELAY))
    }

    fn send_written(&mut self) {
        for link in &self.links {
            let socket = self.sockets.get_mut::<tcp::Socket>(link.handle);
            let mut state = link.shared.state.lock().unwrap();
            if state.dropped {
                socket.abort();
                continue;
            }
            while !state.outgoing.is_empty() && socket.can_send() {
                let sent = socket.send_slice(state.outgoing.as_slices().0).unwrap_or(0);
                if sent == 0 {
                    break;
                }
                state.outgoing.drain(..sent);
                state.wake_writer();
            }
            if state.shutdown && state.outgoing.is_empty() && socket.may_send() {
                socket.close();
            }
        }
    }

    fn take_received(&mut self) {
        let sockets = &mut self.sockets;
        let keyed = self.wireguard.current.is_some();
        self.links.retain(|link| {
            let socket = sockets.get_mut::<tcp::Socket>(link.handle);
            let mut state = link.shared.state.lock().unwrap();
            if matches!(state.phase, Phase::Connecting) && socket.may_send() {
                state.phase = Phase::Open;
                state.wake_writer();
            }
            while socket.can_recv() && state.incoming.len() < CAPACITY {
                let room = CAPACITY - state.incoming.len();
                let incoming = &mut state.incoming;
                let taken = socket.recv(|bytes| {
                    let count = bytes.len().min(room);
                    incoming.extend(&bytes[..count]);
                    (count, count)
                });
                if taken.unwrap_or(0) == 0 {
                    break;
                }
                state.wake_reader();
            }
            if matches!(state.phase, Phase::Open) && !state.finished && !socket.may_recv() && !socket.can_recv() {
                state.finished = true;
                state.wake_reader();
            }
            if socket.state() != tcp::State::Closed {
                return true;
            }
            // Without a key the machine never heard of the connection.
            let reason = matches!(state.phase, Phase::Connecting).then(|| if keyed { format!("no answer on port {}", link.port) } else { "the machine did not answer".into() });
            state.close(reason);
            drop(state);
            sockets.remove(link.handle);
            false
        });
    }

    #[cfg(test)]
    fn listen(&mut self, port: u16) -> TcpStream {
        let mut socket = Self::socket();
        socket.listen(port).unwrap();
        let (stream, shared) = TcpStream::new(self.notify.clone());
        let handle = self.sockets.add(socket);
        self.links.push(Link { handle, shared, port });
        stream
    }
}

#[cfg(test)]
mod tests {
    use std::pin::Pin;
    use std::task::{Context, Poll, Waker};

    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    use super::*;

    const A: Ipv4Addr = Ipv4Addr::new(100, 64, 0, 1);
    const B: Ipv4Addr = Ipv4Addr::new(100, 64, 0, 2);

    fn at(millis: u64) -> Now {
        Now { millis, unix_secs: 1_800_000_000 + millis / 1000, unix_nanos: (millis % 1000) as u32 * 1_000_000 }
    }

    fn key(seed: u8) -> ([u8; 32], [u8; 32]) {
        let private = x25519_dalek::StaticSecret::from([seed; 32]);
        (private.to_bytes(), x25519_dalek::PublicKey::from(&private).to_bytes())
    }

    fn pair() -> (Engine, Engine) {
        let (a, b) = (key(1), key(2));
        (Engine::new(a.0, a.1, A, b.1, at(0)), Engine::new(b.0, b.1, B, a.1, at(0)))
    }

    /// Carries packets both ways until neither engine has more; returns how many went.
    fn settle(a: &mut Engine, b: &mut Engine, now: Now) -> usize {
        let mut carried = 0;
        loop {
            let (from_a, from_b) = (a.poll(now), b.poll(now));
            if from_a.is_empty() && from_b.is_empty() {
                return carried;
            }
            carried += from_a.len() + from_b.len();
            from_a.iter().for_each(|packet| b.receive(packet, now));
            from_b.iter().for_each(|packet| a.receive(packet, now));
        }
    }

    fn write(stream: &mut TcpStream, bytes: &[u8]) -> usize {
        match Pin::new(stream).poll_write(&mut Context::from_waker(Waker::noop()), bytes) {
            Poll::Ready(written) => written.unwrap(),
            Poll::Pending => 0,
        }
    }

    fn read(stream: &mut TcpStream) -> Vec<u8> {
        let mut bytes = vec![0; 64 * 1024];
        let mut buffer = ReadBuf::new(&mut bytes);
        let _ = Pin::new(stream).poll_read(&mut Context::from_waker(Waker::noop()), &mut buffer);
        let count = buffer.filled().len();
        bytes.truncate(count);
        bytes
    }

    #[test]
    fn a_connection_carries_bytes_both_ways() {
        let (mut a, mut b) = pair();
        let mut server = b.listen(22);
        let mut client = a.connect(B, 22);
        settle(&mut a, &mut b, at(10));
        assert_eq!(write(&mut client, b"hello"), 5);
        settle(&mut a, &mut b, at(20));
        assert_eq!(read(&mut server), b"hello");
        assert_eq!(write(&mut server, b"welcome"), 7);
        settle(&mut a, &mut b, at(30));
        assert_eq!(read(&mut client), b"welcome");
    }

    #[test]
    fn a_megabyte_arrives_whole_through_a_full_buffer() {
        let (mut a, mut b) = pair();
        let mut server = b.listen(22);
        let mut client = a.connect(B, 22);
        let sent: Vec<u8> = (0..1_000_000u32).map(|index| (index % 251) as u8).collect();
        let (mut written, mut received, mut millis) = (0, Vec::new(), 10);
        while received.len() < sent.len() {
            written += write(&mut client, &sent[written..]);
            settle(&mut a, &mut b, at(millis));
            received.extend(read(&mut server));
            millis += 5;
            assert!(millis < 60_000, "the transfer stalled at {} bytes", received.len());
        }
        assert!(received == sent, "the bytes arrived changed");
    }

    #[test]
    fn the_connection_outlives_its_first_key() {
        let (mut a, mut b) = pair();
        let mut server = b.listen(22);
        let mut client = a.connect(B, 22);
        settle(&mut a, &mut b, at(10));
        let first = a.wireguard.current.as_ref().unwrap().tunnel.our_index();
        // Past REJECT_AFTER: the first key is worth nothing by now.
        for second in 1..=200 {
            settle(&mut a, &mut b, at(second * 1000));
        }
        assert_ne!(a.wireguard.current.as_ref().unwrap().tunnel.our_index(), first, "a new key replaced the first");
        assert_eq!(write(&mut client, b"still here"), 10);
        settle(&mut a, &mut b, at(200_010));
        assert_eq!(read(&mut server), b"still here");
    }

    #[test]
    fn a_machine_that_never_answers_fails_the_connection() {
        let (mut a, _) = pair();
        let client = a.connect(B, 22);
        let mut initiations = 0;
        for second in 0..100 {
            initiations += a.poll(at(second * 1000)).len();
        }
        assert_eq!(initiations, 13, "one handshake each REKEY_TIMEOUT, until the connection's 60 seconds are over");
        let state = client.shared_phase();
        assert_eq!(state.as_deref(), Some("the machine did not answer"));
    }

    #[test]
    fn a_closed_port_fails_the_connection() {
        let (mut a, mut b) = pair();
        let client = a.connect(B, 22);
        settle(&mut a, &mut b, at(10));
        assert_eq!(client.shared_phase().as_deref(), Some("no answer on port 22"));
    }
}
