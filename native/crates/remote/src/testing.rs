//! Test seams: an in-memory duplex socket, a recording message protocol and a clock the
//! test advances. Behind `test-support` so the app's tests can drive a connection without a network.

use crate::clock::Clock;
use crate::ipc::MessagePassingProtocol;
use std::collections::VecDeque;
use std::io::{self, Read, Write};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

mod environment;
mod fake_server;
pub mod transcript;
pub use environment::{EnvironmentReply, FakeEnvironment};
pub use fake_server::{FakeServer, FakeServerConfig, FakeServerLog, FakeSocketFactory};

/// A clock that moves only when the test calls `advance`.
#[derive(Default)]
pub struct TestClock {
    now: Mutex<Duration>,
}

impl TestClock {
    pub fn advance(&self, by: Duration) {
        *self.now.lock().unwrap() += by;
    }
}

impl Clock for TestClock {
    fn now(&self) -> Duration {
        *self.now.lock().unwrap()
    }
}

/// A message protocol that keeps what is sent, for the test to assert its bytes and hand it to the other side.
#[derive(Default)]
pub struct Outbox {
    sent: Mutex<Vec<Vec<u8>>>,
}

impl Outbox {
    /// The messages sent since the last `take`, oldest first.
    pub fn take(&self) -> Vec<Vec<u8>> {
        std::mem::take(&mut *self.sent.lock().unwrap())
    }
}

impl MessagePassingProtocol for Outbox {
    fn send(&self, message: Vec<u8>) {
        self.sent.lock().unwrap().push(message);
    }
}

#[derive(Default)]
struct Direction {
    bytes: VecDeque<u8>,
    closed: bool,
}

#[derive(Default)]
struct Half {
    state: Mutex<Direction>,
    ready: Condvar,
}

impl Half {
    fn close(&self) {
        self.state.lock().unwrap().closed = true;
        self.ready.notify_all();
    }
}

/// One end of `pipe()`: a blocking `Read + Write` like a connected TCP socket. Reads return what the other end wrote,
/// `Ok(0)` once the other end closed and everything written before is read, and `TimedOut` after the read timeout.
#[derive(Clone)]
pub struct PipeEnd {
    incoming: Arc<Half>,
    outgoing: Arc<Half>,
    read_timeout: Option<Duration>,
}

/// An in-memory duplex socket: what one end writes, the other reads.
pub fn pipe() -> (PipeEnd, PipeEnd) {
    let (a, b) = (Arc::new(Half::default()), Arc::new(Half::default()));
    (PipeEnd { incoming: a.clone(), outgoing: b.clone(), read_timeout: None }, PipeEnd { incoming: b, outgoing: a, read_timeout: None })
}

impl PipeEnd {
    /// `TcpStream::set_read_timeout`.
    pub fn set_read_timeout(&mut self, timeout: Option<Duration>) {
        self.read_timeout = timeout;
    }

    /// Whether either end closed.
    pub fn is_closed(&self) -> bool {
        self.incoming.state.lock().unwrap().closed
    }

    /// `TcpStream::shutdown(Both)`: both ends read end of stream, writes fail.
    pub fn close(&self) {
        self.incoming.close();
        self.outgoing.close();
    }
}

impl Read for PipeEnd {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let mut state = self.incoming.state.lock().unwrap();
        while state.bytes.is_empty() && !state.closed {
            match self.read_timeout {
                None => state = self.incoming.ready.wait(state).unwrap(),
                Some(timeout) => {
                    let (next, result) = self.incoming.ready.wait_timeout(state, timeout).unwrap();
                    state = next;
                    if result.timed_out() && state.bytes.is_empty() && !state.closed {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
            }
        }
        let n = buf.len().min(state.bytes.len());
        for (slot, byte) in buf.iter_mut().zip(state.bytes.drain(..n)) {
            *slot = byte;
        }
        Ok(n)
    }
}

impl Write for PipeEnd {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let mut state = self.outgoing.state.lock().unwrap();
        if state.closed {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        state.bytes.extend(buf);
        self.outgoing.ready.notify_all();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A read that gives up after 5 s, so a broken pipe fails the test instead of hanging it.
    fn read_some(end: &mut PipeEnd) -> io::Result<Vec<u8>> {
        if end.read_timeout.is_none() {
            end.set_read_timeout(Some(Duration::from_secs(5)));
        }
        let mut buf = [0u8; 16];
        let n = end.read(&mut buf)?;
        Ok(buf[..n].to_vec())
    }

    #[test]
    fn each_end_reads_what_the_other_wrote() {
        let (mut a, mut b) = pipe();
        a.write_all(b"ping").unwrap();
        b.write_all(b"pong").unwrap();
        assert_eq!(read_some(&mut b).unwrap(), b"ping");
        assert_eq!(read_some(&mut a).unwrap(), b"pong");
    }

    #[test]
    fn a_read_returns_at_most_the_buffer_and_keeps_the_rest() {
        let (mut a, mut b) = pipe();
        a.write_all(b"abcdef").unwrap();
        let mut buf = [0u8; 4];
        assert_eq!(b.read(&mut buf).unwrap(), 4);
        assert_eq!(&buf, b"abcd");
        assert_eq!(read_some(&mut b).unwrap(), b"ef");
    }

    #[test]
    fn a_blocked_read_wakes_when_the_other_end_writes() {
        let (mut a, mut b) = pipe();
        let reader = std::thread::spawn(move || read_some(&mut b).unwrap());
        std::thread::sleep(Duration::from_millis(20));
        a.write_all(b"late").unwrap();
        assert_eq!(reader.join().unwrap(), b"late");
    }

    #[test]
    fn close_ends_the_stream_after_the_bytes_written_before_it() {
        let (mut a, mut b) = pipe();
        a.write_all(b"last").unwrap();
        a.close();
        assert_eq!(read_some(&mut b).unwrap(), b"last");
        assert_eq!(read_some(&mut b).unwrap(), b"");
        assert_eq!(read_some(&mut a).unwrap(), b"");
        assert_eq!(b.write(b"x").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(a.write(b"x").unwrap_err().kind(), io::ErrorKind::BrokenPipe);
    }

    /// A wakeup that brings no bytes (an empty write) is not the timeout: the read keeps waiting for data.
    #[test]
    fn a_read_with_a_timeout_waits_past_a_wakeup_without_data() {
        let (mut a, mut b) = pipe();
        let reader = std::thread::spawn(move || read_some(&mut b));
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(a.write(b"").unwrap(), 0);
        std::thread::sleep(Duration::from_millis(20));
        a.write_all(b"x").unwrap();
        assert_eq!(reader.join().unwrap().unwrap(), b"x");
    }

    #[test]
    fn a_read_times_out_without_data() {
        let (mut a, mut b) = pipe();
        b.set_read_timeout(Some(Duration::from_millis(10)));
        assert_eq!(read_some(&mut b).unwrap_err().kind(), io::ErrorKind::TimedOut);
        a.write_all(b"x").unwrap();
        assert_eq!(read_some(&mut b).unwrap(), b"x");
    }

    #[test]
    fn a_clone_shares_the_stream() {
        let (mut a, b) = pipe();
        let mut reader = b.clone();
        a.write_all(b"one").unwrap();
        assert_eq!(read_some(&mut reader).unwrap(), b"one");
        b.close();
        assert_eq!(read_some(&mut reader).unwrap(), b"");
    }

    #[test]
    fn the_test_clock_moves_only_when_advanced() {
        let clock = TestClock::default();
        assert_eq!(clock.now(), Duration::ZERO);
        clock.advance(Duration::from_millis(1500));
        clock.advance(Duration::from_millis(500));
        assert_eq!(clock.now(), Duration::from_secs(2));
    }

    #[test]
    fn the_outbox_hands_out_each_message_once() {
        let outbox = Outbox::default();
        outbox.send(vec![1]);
        outbox.send(vec![2, 3]);
        assert_eq!(outbox.take(), vec![vec![1], vec![2, 3]]);
        assert!(outbox.take().is_empty());
    }
}
