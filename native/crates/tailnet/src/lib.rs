//! A node of a Tailscale tailnet that runs in a web page, to reach the user's own machines from the browser build:
//! a terminal on a machine over SSH today.
//!
//! A page opens no TCP or UDP socket, so everything goes over WebSocket: the control plane, and a DERP relay that
//! carries the WireGuard packets (`control`, `derp`). Inside the tunnel, [`engine`] runs TCP, and `ssh` an SSH
//! session on a TCP stream. The protocol core (the control plane's Noise and HTTP/2, WireGuard) is the
//! `tailscale-core` crate; the layout follows Tailscale's own browser client, tsconnect.
//!
//! The engine, the netmap reader and the stream have no I/O and build for every target, where their tests run; what
//! touches the page builds for the browser only.

#![forbid(unsafe_code)]

pub mod engine;
pub mod netmap;
pub mod stream;

#[cfg(target_family = "wasm")]
mod control;
#[cfg(target_family = "wasm")]
mod derp;
#[cfg(target_family = "wasm")]
pub mod ssh;
#[cfg(target_family = "wasm")]
mod tunnel;
#[cfg(target_family = "wasm")]
mod web;

#[cfg(target_family = "wasm")]
pub use node::{Login, Tailnet};
#[cfg(target_family = "wasm")]
pub use tunnel::Tunnel;

#[cfg(target_family = "wasm")]
mod node {
    use std::cell::Cell;
    use std::rc::Rc;

    use crate::control::{Control, Identity, Registration};
    use crate::netmap::{Machine, Netmap};
    use crate::tunnel::Tunnel;
    use crate::web;

    /// The DERP region the node last listened on: the one it says it is on before a machine is picked.
    const HOME: &str = "rscode.tailnet.home";

    pub enum Login {
        /// The node's owner lets it into a tailnet at this page; `login` again tells when they did.
        Browser(String),
        /// In, but an admin of the tailnet has to approve the machine.
        Approval,
        Ready,
    }

    /// This page as a node of a tailnet.
    pub struct Tailnet {
        identity: Identity,
        control: Option<Control>,
        netmap: Netmap,
        /// Counts the `connect` calls: the one before stops keeping the node online at its region.
        connects: Rc<Cell<u64>>,
    }

    impl Default for Tailnet {
        fn default() -> Tailnet {
            Tailnet { identity: Identity::load(), control: None, netmap: Netmap::default(), connects: Rc::default() }
        }
    }

    impl Tailnet {
        async fn control(&mut self) -> Result<&mut Control, String> {
            if self.control.is_none() {
                self.control = Some(Control::open(&self.identity).await?);
            }
            Ok(self.control.as_mut().expect("opened above"))
        }

        /// Registers the node; call again after `Login::Browser` until the answer is another.
        pub async fn login(&mut self) -> Result<Login, String> {
            let registration = self.control().await?.register().await;
            // A connection that was told to log in keeps that answer: the next call asks on a new one.
            if !matches!(registration, Ok(Registration::Ready)) {
                self.control = None;
            }
            Ok(match registration? {
                Registration::Login(url) => Login::Browser(url),
                Registration::Approval => Login::Approval,
                Registration::Ready => Login::Ready,
            })
        }

        /// The tailnet's other machines, as they are now.
        pub async fn machines(&mut self) -> Result<Vec<Machine>, String> {
            let home = web::stored(HOME).and_then(|home| home.parse().ok()).unwrap_or(1);
            let netmap = self.control().await?.netmap(home).await;
            self.netmap = netmap.inspect_err(|_| self.control = None)?;
            Ok(self.netmap.machines.clone())
        }

        /// Opens the tunnel to `machine`, one of `machines`.
        pub async fn connect(&mut self, machine: &Machine) -> Result<Tunnel, String> {
            let address = self.netmap.address.ok_or("the tailnet gave this page no address")?;
            self.control().await?;
            let control = self.control.take().expect("opened above");
            // The node listens where the machine does: the relay is then one both are on.
            web::store(HOME, Some(&machine.derp.to_string()));
            let (connects, mine) = (self.connects.clone(), self.connects.get() + 1);
            connects.set(mine);
            control.stay_online(machine.derp, move || connects.get() != mine);
            Tunnel::open(&self.identity, address, machine, &self.netmap.relay(machine.derp)).await
        }

        /// Forgets the node: its keys, and with them its place in the tailnet.
        /// Drops the control connection: the next call opens a new one.
    pub fn forget_connection(&mut self) {
        self.control = None;
    }

    pub fn forget(&mut self) {
            Identity::forget();
            self.connects.set(self.connects.get() + 1);
            *self = Tailnet::default();
        }
    }
}

/// Now, in seconds since 1970: what a machine's `last_seen` is measured against.
#[cfg(target_family = "wasm")]
pub fn unix_seconds() -> u64 {
    (js_sys::Date::now() / 1000.) as u64
}
