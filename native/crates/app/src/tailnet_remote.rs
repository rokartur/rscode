//! The browser build's connection to one of the user's machines: the page is a node of their Tailscale tailnet (the
//! `tailnet` crate) with an SSH session on the machine, and a terminal started while it is there runs on the machine
//! (terminal/pty/web.rs). The workbench's side, the commands and the pickers, is workbench/tailnet.rs.

use std::cell::RefCell;

use tailnet::Tailnet;
use tailnet::ssh::{Shell, ShellEvent, Ssh};
use wasm_bindgen::prelude::*;

#[wasm_bindgen(module = "/src/tailnet_remote.js")]
extern "C" {
    pub fn show_login(url: &str, message: &str);
    pub fn hide_login();
    pub fn login_cancelled() -> bool;
    pub fn stored_user() -> String;
    pub fn store_user(user: &str);
    pub fn show_key_picker(message: &str);
    pub fn picked_key() -> Option<String>;
}

/// The machine the terminals run on.
pub struct Remote {
    pub ssh: Ssh,
    /// `user@machine`.
    pub label: String,
    /// What a terminal runs there; the user's shell when None.
    pub command: Option<String>,
}

thread_local! {
    static NODE: RefCell<Option<Tailnet>> = const { RefCell::new(None) };
    static REMOTE: RefCell<Option<Remote>> = const { RefCell::new(None) };
}

/// The page's node, taken for the length of a request to it; `keep_node` puts it back.
pub fn take_node() -> Tailnet {
    NODE.take().unwrap_or_default()
}

pub fn keep_node(node: Tailnet) {
    NODE.set(Some(node));
}

pub fn set_remote(remote: Option<Remote>) {
    REMOTE.set(remote);
}

pub fn remote_label() -> Option<String> {
    REMOTE.with_borrow(|remote| remote.as_ref().map(|remote| remote.label.clone()))
}

/// A terminal of `columns` by `rows` on the machine; None while the page is connected to none.
pub fn shell(columns: u16, rows: u16, events: impl FnMut(ShellEvent) + 'static) -> Option<Shell> {
    REMOTE.with_borrow(|remote| remote.as_ref().map(|remote| remote.ssh.shell(remote.command.clone(), columns, rows, events)))
}
