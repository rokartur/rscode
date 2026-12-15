//! The tunnel to one machine, running: a task carries the engine's packets to and from the relay and wakes it for
//! its timers. Streams opened in the tunnel are plain byte streams to their owner.

use std::cell::RefCell;
use std::future::{Future, poll_fn};
use std::net::Ipv4Addr;
use std::rc::Rc;
use std::task::Poll;

use crate::control::{Identity, public};
use crate::derp::Derp;
use crate::engine::Engine;
use crate::netmap::Machine;
use crate::stream::TcpStream;
use crate::web;

#[derive(Clone)]
pub struct Tunnel {
    engine: Rc<RefCell<Engine>>,
    machine: Ipv4Addr,
}

impl Tunnel {
    /// Opens the tunnel to `machine` through the relay at `relay`; `address` is this node's in the tailnet.
    pub async fn open(identity: &Identity, address: Ipv4Addr, machine: &Machine, relay: &str) -> Result<Tunnel, String> {
        let node = public(&identity.node);
        let mut derp = Derp::connect(relay, &identity.node, &node).await?;
        let engine = Rc::new(RefCell::new(Engine::new(identity.node, node, address, machine.key, web::now())));
        let tunnel = Tunnel { engine: engine.clone(), machine: machine.address };
        let peer = machine.key;
        wasm_bindgen_futures::spawn_local(async move {
            let notify = engine.borrow().notify();
            loop {
                let now = web::now();
                let (out, delay) = {
                    let mut engine = engine.borrow_mut();
                    for (from, packet) in derp.take_packets() {
                        if from == peer {
                            engine.receive(&packet, now);
                        }
                    }
                    (engine.poll(now), engine.delay(now))
                };
                let sent = out.iter().try_for_each(|packet| derp.send(&peer, packet));
                if sent.is_err() || derp.is_closed() {
                    return engine.borrow_mut().fail("the relay closed the connection");
                }
                // The last handle is this task's: nothing can open a stream any more.
                if Rc::strong_count(&engine) == 1 && engine.borrow().is_idle() {
                    return;
                }
                let mut sleep = std::pin::pin!(web::sleep(delay.max(1)));
                poll_fn(|cx| if notify.poll_notified(cx) | derp.poll_readable(cx) { Poll::Ready(()) } else { sleep.as_mut().poll(cx) }).await;
            }
        });
        Ok(tunnel)
    }

    /// Starts a TCP connection to `port` of the machine.
    pub fn connect(&self, port: u16) -> TcpStream {
        self.engine.borrow_mut().connect(self.machine, port)
    }
}
