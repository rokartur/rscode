//! S3: a recorded transcript of a management connection to the real server (port/fixtures/remote/transcript.md), the
//! recorder that captures one, and a replay server that plays the server's side back to the client and keeps what the
//! client sent, for a test to compare with the recording.
//!
//! A transcript is the connection's byte streams cut into units: the upgrade request or response (up to `\r\n\r\n`),
//! then whole `PersistentProtocol` frames, each tagged with its sender, in the order they were complete. The values
//! that change on every connection (tokens, nonces, sign data, commit) are masked with placeholders of the same length,
//! so the frame lengths and the upgrade text stay the server's bytes.

use super::PipeEnd;
use crate::connection::{Address, Socket, SocketFactory};
use exthost::frame::{FrameType, HEADER_LENGTH};
use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Client,
    Server,
}

impl Side {
    fn tag(self) -> u8 {
        match self {
            Self::Client => b'C',
            Self::Server => b'S',
        }
    }
}

/// One upgrade header block or one frame, as its sender wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub from: Side,
    pub bytes: Vec<u8>,
}

impl Unit {
    /// A frame's type byte (`None` for the upgrade text).
    pub fn frame_type(&self) -> Option<u8> {
        (!self.bytes.starts_with(b"GET ") && !self.bytes.starts_with(b"HTTP/")).then(|| self.bytes[0])
    }

    /// A frame's data (after the 13-byte header).
    pub fn data(&self) -> &[u8] {
        &self.bytes[HEADER_LENGTH..]
    }

    /// Acks and keepalives: when they are sent depends on timers, not on the conversation.
    pub fn is_timer_frame(&self) -> bool {
        self.frame_type().is_some_and(|kind| kind == FrameType::Ack as u8 || kind == FrameType::KeepAlive as u8)
    }
}

/// The file format: per unit its side (`C` or `S`), its length (u32 big endian), its bytes.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Transcript {
    pub units: Vec<Unit>,
}

impl Transcript {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for unit in &self.units {
            out.push(unit.from.tag());
            out.extend_from_slice(&u32::try_from(unit.bytes.len()).expect("a unit is below 4 GiB").to_be_bytes());
            out.extend_from_slice(&unit.bytes);
        }
        out
    }

    pub fn decode(mut bytes: &[u8]) -> io::Result<Self> {
        let invalid = |what: &str| io::Error::new(io::ErrorKind::InvalidData, format!("transcript: {what}"));
        let mut units = Vec::new();
        while let [tag, rest @ ..] = bytes {
            let from = match tag {
                b'C' => Side::Client,
                b'S' => Side::Server,
                _ => return Err(invalid("unknown side")),
            };
            let (len, rest) = rest.split_first_chunk::<4>().ok_or_else(|| invalid("truncated length"))?;
            let len = u32::from_be_bytes(*len) as usize;
            if rest.len() < len {
                return Err(invalid("truncated unit"));
            }
            units.push(Unit { from, bytes: rest[..len].to_vec() });
            bytes = &rest[len..];
        }
        Ok(Self { units })
    }

    pub fn from(&self, side: Side) -> impl Iterator<Item = &Unit> {
        self.units.iter().filter(move |unit| unit.from == side)
    }

    /// Every unit with `values` masked.
    pub fn masked(&self, values: &Masks) -> Self {
        Self { units: self.units.iter().map(|unit| Unit { from: unit.from, bytes: values.apply(&unit.bytes) }).collect() }
    }
}

/// Values to mask and their placeholders, each placeholder as long as its value.
#[derive(Debug, Clone, Default)]
pub struct Masks {
    values: Vec<(String, String)>,
}

impl Masks {
    /// Masks `value` as `name` padded with `_` to its length; an empty value is not masked.
    pub fn add(&mut self, name: &str, value: &str) {
        if value.is_empty() || self.values.iter().any(|(known, _)| known == value) {
            return;
        }
        assert!(name.len() <= value.len(), "the placeholder {name} is longer than its value");
        self.values.push((value.to_owned(), format!("{name:_<width$}", width = value.len())));
    }

    pub fn apply(&self, bytes: &[u8]) -> Vec<u8> {
        let mut out = bytes.to_vec();
        for (value, placeholder) in &self.values {
            out = replace_all(&out, value.as_bytes(), placeholder.as_bytes());
        }
        out
    }

    /// The client's per-connection values in `unit`: the reconnection token and nonce of its upgrade request, the
    /// `data` of its auth message (a fresh uuid, `createNewMessage` without vsda).
    pub fn learn_client(&mut self, unit: &Unit) {
        if unit.frame_type().is_none() {
            let request = String::from_utf8_lossy(&unit.bytes);
            if let Some(token) = request.split(['?', '&', ' ']).find_map(|pair| pair.strip_prefix("reconnectionToken=")) {
                self.add("RECONNECTION_TOKEN", token);
            }
            if let Some(nonce) = header(&request, "Sec-WebSocket-Key") {
                self.add("NONCE", nonce);
            }
        } else if let Some(message) = control_json(unit)
            && message["type"] == "auth"
        {
            self.add("CLIENT_SIGN_DATA", message["data"].as_str().unwrap_or_default());
        }
    }

    /// The server's per-connection values in `unit`: `Sec-WebSocket-Accept` (derived from the nonce), the sign
    /// request's `data` and `signedData` (fresh uuids without vsda).
    pub fn learn_server(&mut self, unit: &Unit) {
        if unit.frame_type().is_none() {
            if let Some(accept) = header(&String::from_utf8_lossy(&unit.bytes), "Sec-WebSocket-Accept") {
                self.add("ACCEPT", accept);
            }
        } else if let Some(message) = control_json(unit)
            && message["type"] == "sign"
        {
            self.add("SERVER_SIGN_DATA", message["data"].as_str().unwrap_or_default());
            self.add("SERVER_SIGNED_DATA", message["signedData"].as_str().unwrap_or_default());
        }
    }
}

/// A header's value in an HTTP header block.
pub fn header<'a>(block: &'a str, name: &str) -> Option<&'a str> {
    block.split("\r\n").find_map(|line| line.split_once(':').filter(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.trim()))
}

/// A control frame's JSON.
pub fn control_json(unit: &Unit) -> Option<serde_json::Value> {
    (unit.frame_type() == Some(FrameType::Control as u8)).then(|| serde_json::from_slice(unit.data()).ok()).flatten()
}

fn replace_all(haystack: &[u8], needle: &[u8], with: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(haystack.len());
    let mut rest = haystack;
    while let Some(at) = rest.windows(needle.len()).position(|window| window == needle) {
        out.extend_from_slice(&rest[..at]);
        out.extend_from_slice(with);
        rest = &rest[at + needle.len()..];
    }
    out.extend_from_slice(rest);
    out
}

/// Cuts one direction's bytes into units: the header block, then frames.
#[derive(Default)]
struct Splitter {
    buffer: Vec<u8>,
    upgraded: bool,
}

impl Splitter {
    fn push(&mut self, chunk: &[u8]) -> Vec<Vec<u8>> {
        self.buffer.extend_from_slice(chunk);
        let mut units = Vec::new();
        loop {
            let end = if self.upgraded {
                let Some(len) = self.buffer.get(9..HEADER_LENGTH) else { break };
                let end = HEADER_LENGTH + u32::from_be_bytes(len.try_into().expect("4 bytes")) as usize;
                if self.buffer.len() < end {
                    break;
                }
                end
            } else {
                let Some(at) = self.buffer.windows(4).position(|window| window == b"\r\n\r\n") else { break };
                self.upgraded = true;
                at + 4
            };
            units.push(self.buffer.drain(..end).collect());
        }
        units
    }
}

#[derive(Default)]
struct Recording {
    client: Splitter,
    server: Splitter,
    transcript: Transcript,
}

impl Recording {
    fn record(&mut self, from: Side, chunk: &[u8]) {
        let splitter = match from {
            Side::Client => &mut self.client,
            Side::Server => &mut self.server,
        };
        let units = splitter.push(chunk);
        self.transcript.units.extend(units.into_iter().map(|bytes| Unit { from, bytes }));
    }
}

/// A socket that records what goes through it (writes are the client's, reads the server's).
struct RecordingSocket {
    inner: Box<dyn Socket>,
    recording: Arc<Mutex<Recording>>,
}

impl Read for RecordingSocket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.recording.lock().unwrap().record(Side::Server, &buf[..n]);
        Ok(n)
    }
}

impl Write for RecordingSocket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.recording.lock().unwrap().record(Side::Client, &buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

impl Socket for RecordingSocket {
    fn try_clone_socket(&self) -> io::Result<Box<dyn Socket>> {
        Ok(Box::new(Self { inner: self.inner.try_clone_socket()?, recording: self.recording.clone() }))
    }

    fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
        self.inner.set_read_timeout(timeout)
    }

    fn shutdown(&self) {
        self.inner.shutdown();
    }
}

/// A `SocketFactory` that records every connection `inner` makes.
pub struct RecordingSocketFactory {
    inner: Arc<dyn SocketFactory>,
    recordings: Mutex<Vec<Arc<Mutex<Recording>>>>,
}

impl RecordingSocketFactory {
    pub fn new(inner: Arc<dyn SocketFactory>) -> Self {
        Self { inner, recordings: Mutex::default() }
    }

    /// The transcript of each connection so far, unmasked.
    pub fn transcripts(&self) -> Vec<Transcript> {
        self.recordings.lock().unwrap().iter().map(|recording| recording.lock().unwrap().transcript.clone()).collect()
    }
}

impl SocketFactory for RecordingSocketFactory {
    fn connect(&self, address: &Address) -> io::Result<Box<dyn Socket>> {
        let recording = Arc::new(Mutex::new(Recording::default()));
        self.recordings.lock().unwrap().push(recording.clone());
        Ok(Box::new(RecordingSocket { inner: self.inner.connect(address)?, recording }))
    }
}

/// A `SocketFactory` whose one connection is served by replaying a masked transcript's server units: each client unit
/// of the transcript waits for the client's next unit (acks and keepalives skipped), which is masked with what the
/// client's earlier units revealed and kept in `received`. A unit that differs from the recording ends the replay.
pub struct ReplaySocketFactory {
    transcript: Transcript,
    pub received: Arc<Mutex<Vec<Unit>>>,
    server: Mutex<Option<JoinHandle<()>>>,
}

impl ReplaySocketFactory {
    pub fn new(transcript: Transcript) -> Self {
        Self { transcript, received: Arc::default(), server: Mutex::default() }
    }

    /// Waits until the replay ended: every unit replayed and the client closed, or a mismatch.
    pub fn join(&self) -> Vec<Unit> {
        if let Some(server) = self.server.lock().unwrap().take() {
            server.join().expect("the replay does not panic");
        }
        self.received.lock().unwrap().clone()
    }
}

impl SocketFactory for ReplaySocketFactory {
    fn connect(&self, _address: &Address) -> io::Result<Box<dyn Socket>> {
        let mut server = self.server.lock().unwrap();
        if server.is_some() {
            return Err(io::Error::new(io::ErrorKind::ConnectionRefused, "the replay serves one connection"));
        }
        let (client, socket) = super::pipe();
        let (transcript, received) = (self.transcript.clone(), self.received.clone());
        *server = Some(std::thread::Builder::new().name("remote-replay".into()).spawn(move || replay(socket, &transcript, &received)).expect("a test thread starts"));
        Ok(Box::new(client))
    }
}

fn replay(mut socket: PipeEnd, transcript: &Transcript, received: &Mutex<Vec<Unit>>) {
    socket.set_read_timeout(Some(Duration::from_secs(5)));
    let mut splitter = Splitter::default();
    let mut queue = std::collections::VecDeque::new();
    let mut masks = Masks::default();
    let mut buf = [0u8; 65536];
    for unit in &transcript.units {
        if unit.from == Side::Server {
            if socket.write_all(&unit.bytes).is_err() {
                break;
            }
            continue;
        }
        if unit.is_timer_frame() {
            continue;
        }
        let next = loop {
            if let Some(bytes) = queue.pop_front() {
                let next = Unit { from: Side::Client, bytes };
                if next.is_timer_frame() {
                    continue;
                }
                break Some(next);
            }
            match socket.read(&mut buf) {
                Ok(n) if n > 0 => queue.extend(splitter.push(&buf[..n])),
                _ => break None,
            }
        };
        let Some(next) = next else { break };
        masks.learn_client(&next);
        let next = Unit { from: Side::Client, bytes: masks.apply(&next.bytes) };
        let same = next == *unit;
        received.lock().unwrap().push(next);
        if !same {
            break;
        }
    }
    socket.close();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(kind: FrameType, data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        exthost::frame::encode_frame(&exthost::frame::Frame { kind, id: 7, ack: 3, data: data.to_vec() }, &mut out);
        out
    }

    #[test]
    fn a_stream_is_cut_into_the_header_block_and_whole_frames() {
        let mut splitter = Splitter::default();
        let mut stream = b"GET / HTTP/1.1\r\nA: b\r\n\r\n".to_vec();
        stream.extend(frame(FrameType::Control, b"{}"));
        stream.extend(frame(FrameType::Regular, b"xyz"));
        let mut units = splitter.push(&stream[..30]);
        units.extend(splitter.push(&stream[30..]));
        assert_eq!(units, vec![b"GET / HTTP/1.1\r\nA: b\r\n\r\n".to_vec(), frame(FrameType::Control, b"{}"), frame(FrameType::Regular, b"xyz")]);
        assert!(splitter.push(&frame(FrameType::Ack, b"")[..12]).is_empty());
    }

    #[test]
    fn a_transcript_round_trips_through_its_file_format() {
        let transcript = Transcript { units: vec![Unit { from: Side::Client, bytes: b"GET".to_vec() }, Unit { from: Side::Server, bytes: vec![1, 2] }] };
        assert_eq!(transcript.encode(), b"C\0\0\0\x03GETS\0\0\0\x02\x01\x02");
        assert_eq!(Transcript::decode(&transcript.encode()).unwrap(), transcript);
        assert_eq!(Transcript::decode(b"C\0\0\0\x05GET").unwrap_err().to_string(), "transcript: truncated unit");
        assert_eq!(Transcript::decode(b"X").unwrap_err().to_string(), "transcript: unknown side");
        assert_eq!(Transcript::decode(b"S\0\0").unwrap_err().to_string(), "transcript: truncated length");
    }

    #[test]
    fn masks_keep_the_length_and_learn_the_clients_values() {
        let mut masks = Masks::default();
        masks.learn_client(&Unit { from: Side::Client, bytes: b"GET ws://localhost/p?reconnectionToken=abcdefghijklmnopqrst&reconnection=false HTTP/1.1\r\nSec-WebSocket-Key: QUJDREVGR0g=\r\n\r\n".to_vec() });
        masks.learn_client(&Unit { from: Side::Client, bytes: frame(FrameType::Control, br#"{"type":"auth","auth":"t","data":"0123456789abcdefghij"}"#) });
        masks.add("X", "");
        let masked = masks.apply(b"abcdefghijklmnopqrst QUJDREVGR0g= 0123456789abcdefghij");
        assert_eq!(String::from_utf8(masked).unwrap(), "RECONNECTION_TOKEN__ NONCE_______ CLIENT_SIGN_DATA____");
    }

    #[test]
    fn masks_learn_the_servers_values() {
        let mut masks = Masks::default();
        masks.learn_server(&Unit { from: Side::Server, bytes: b"HTTP/1.1 101 Switching Protocols\r\nSec-WebSocket-Accept: ZYXWVUTS\r\n\r\n".to_vec() });
        masks.learn_server(&Unit { from: Side::Server, bytes: frame(FrameType::Control, br#"{"type":"sign","data":"0123456789abcdefghij","signedData":"klmnopqrstuvwxyz0123"}"#) });
        let masked = masks.apply(b"ZYXWVUTS 0123456789abcdefghij klmnopqrstuvwxyz0123");
        assert_eq!(String::from_utf8(masked).unwrap(), "ACCEPT__ SERVER_SIGN_DATA____ SERVER_SIGNED_DATA__");
    }

    #[test]
    fn acks_and_keepalives_are_timer_frames() {
        let unit = |bytes| Unit { from: Side::Client, bytes };
        assert!(unit(frame(FrameType::Ack, b"")).is_timer_frame());
        assert!(unit(frame(FrameType::KeepAlive, b"")).is_timer_frame());
        assert!(!unit(frame(FrameType::Regular, b"")).is_timer_frame());
        assert!(!unit(b"GET / HTTP/1.1\r\n\r\n".to_vec()).is_timer_frame());
        assert!(!unit(b"HTTP/1.1 101\r\n\r\n".to_vec()).is_timer_frame());
    }

    /// A socket that only counts what is asked of it.
    #[derive(Clone, Default)]
    struct Probe {
        calls: Arc<Mutex<Vec<String>>>,
    }

    impl Read for Probe {
        fn read(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
            Ok(0)
        }
    }

    impl Write for Probe {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Err(io::ErrorKind::BrokenPipe.into())
        }
    }

    impl Socket for Probe {
        fn try_clone_socket(&self) -> io::Result<Box<dyn Socket>> {
            Ok(Box::new(self.clone()))
        }

        fn set_read_timeout(&mut self, timeout: Option<Duration>) -> io::Result<()> {
            self.calls.lock().unwrap().push(format!("timeout {timeout:?}"));
            Err(io::ErrorKind::Unsupported.into())
        }

        fn shutdown(&self) {
            self.calls.lock().unwrap().push("shutdown".into());
        }
    }

    impl SocketFactory for Probe {
        fn connect(&self, _address: &Address) -> io::Result<Box<dyn Socket>> {
            Ok(Box::new(self.clone()))
        }
    }

    #[test]
    fn a_recording_socket_passes_flush_timeouts_and_shutdown_on() {
        let probe = Probe::default();
        let factory = RecordingSocketFactory::new(Arc::new(probe.clone()));
        let mut socket = factory.connect(&Address { host: "localhost".into(), port: 1, connection_token: None }).unwrap().try_clone_socket().unwrap();
        assert_eq!(socket.flush().unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(socket.set_read_timeout(Some(Duration::from_millis(3))).unwrap_err().kind(), io::ErrorKind::Unsupported);
        socket.shutdown();
        assert_eq!(*probe.calls.lock().unwrap(), ["timeout Some(3ms)", "shutdown"]);
    }

    /// A client that closes before sending what the recording expects ends the replay.
    #[test]
    fn the_replay_ends_when_the_client_closes() {
        let transcript = Transcript { units: vec![Unit { from: Side::Client, bytes: b"GET / HTTP/1.1\r\n\r\n".to_vec() }] };
        let factory = Arc::new(ReplaySocketFactory::new(transcript));
        let client = factory.connect(&Address { host: "localhost".into(), port: 1, connection_token: None }).unwrap();
        client.shutdown();
        let (done, joined) = std::sync::mpsc::channel();
        let replay = factory.clone();
        std::thread::spawn(move || drop(done.send(replay.join())));
        assert_eq!(joined.recv_timeout(Duration::from_secs(5)).expect("the replay ends within 5 s"), []);
    }
}
