//! A DERP relay, from the page: Tailscale's relays carry packets between two nodes by their keys, and a page, which
//! opens no UDP socket, has no other path to a machine. The frames are derp.go's: a type, a length in 4 bytes, big
//! endian, and the payload.

use std::task::Context;

use crypto_box::aead::Aead;
use crypto_box::{PublicKey, SalsaBox, SecretKey};

use crate::web::Socket;

const SERVER_KEY: u8 = 0x01;
const CLIENT_INFO: u8 = 0x02;
const SEND_PACKET: u8 = 0x04;
const RECV_PACKET: u8 = 0x05;
const NOTE_PREFERRED: u8 = 0x07;
const PING: u8 = 0x12;
const PONG: u8 = 0x13;
/// "DERP🔑": what a relay's first frame starts with.
const MAGIC: &[u8] = b"DERP\xf0\x9f\x94\x91";
/// No frame of a relay is longer.
const MAX_FRAME: usize = 64 * 1024;

pub struct Derp {
    socket: Socket,
    received: Vec<u8>,
}

fn frame(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = Vec::with_capacity(5 + payload.len());
    frame.push(kind);
    frame.extend((payload.len() as u32).to_be_bytes());
    frame.extend(payload);
    frame
}

/// The first whole frame of `bytes`, taken from it; `Err` when what is there cannot be a relay's.
fn take_frame(bytes: &mut Vec<u8>) -> Result<Option<(u8, Vec<u8>)>, ()> {
    let Some(header) = bytes.get(..5) else { return Ok(None) };
    let length = u32::from_be_bytes(header[1..5].try_into().unwrap()) as usize;
    if length > MAX_FRAME {
        return Err(());
    }
    if bytes.len() < 5 + length {
        return Ok(None);
    }
    let found = (header[0], bytes[5..5 + length].to_vec());
    bytes.drain(..5 + length);
    Ok(Some(found))
}

impl Derp {
    /// Joins the relay at `host` as the node of `private`.
    pub async fn connect(host: &str, private: &[u8; 32], public: &[u8; 32]) -> Result<Derp, String> {
        let mut derp = Derp { socket: Socket::connect(&format!("wss://{host}/derp"), "derp").await?, received: Vec::new() };
        let refused = || format!("{host} is not a relay");
        let key = loop {
            std::future::poll_fn(|cx| if derp.socket.poll_readable(cx) { std::task::Poll::Ready(()) } else { std::task::Poll::Pending }).await;
            derp.received.extend(derp.socket.take());
            match take_frame(&mut derp.received).map_err(|_| refused())? {
                Some((SERVER_KEY, payload)) if payload.len() >= MAGIC.len() + 32 && payload.starts_with(MAGIC) => break <[u8; 32]>::try_from(&payload[MAGIC.len()..MAGIC.len() + 32]).unwrap(),
                Some(_) => return Err(refused()),
                None if derp.socket.is_closed() => return Err(refused()),
                None => {}
            }
        };
        // The client's info, sealed to the relay's key: the node proves it holds its own.
        let mut nonce = [0; 24];
        getrandom::getrandom(&mut nonce).expect("the page has a random source");
        let sealed = SalsaBox::new(&PublicKey::from(key), &SecretKey::from(*private)).encrypt(&nonce.into(), &br#"{"version":2}"#[..]).map_err(|_| refused())?;
        derp.send_frame(CLIENT_INFO, &[&public[..], &nonce[..], &sealed[..]].concat())?;
        // This is the region the node told the control plane it listens on.
        derp.send_frame(NOTE_PREFERRED, &[1])?;
        Ok(derp)
    }

    fn send_frame(&self, kind: u8, payload: &[u8]) -> Result<(), String> {
        self.socket.send(&frame(kind, payload)).map_err(|_| "the relay closed the connection".to_owned())
    }

    /// Sends `packet` to the node of key `to`.
    pub fn send(&self, to: &[u8; 32], packet: &[u8]) -> Result<(), String> {
        self.send_frame(SEND_PACKET, &[&to[..], packet].concat())
    }

    /// The packets that arrived, each with its sender's key.
    pub fn take_packets(&mut self) -> Vec<([u8; 32], Vec<u8>)> {
        self.received.extend(self.socket.take());
        let mut packets = Vec::new();
        while let Ok(Some((kind, payload))) = take_frame(&mut self.received) {
            match kind {
                RECV_PACKET if payload.len() >= 32 => packets.push((payload[..32].try_into().unwrap(), payload[32..].to_vec())),
                PING => {
                    let _ = self.send_frame(PONG, &payload);
                }
                _ => {}
            }
        }
        packets
    }

    pub fn poll_readable(&self, cx: &mut Context<'_>) -> bool {
        self.socket.poll_readable(cx)
    }

    pub fn is_closed(&self) -> bool {
        self.socket.is_closed()
    }
}
