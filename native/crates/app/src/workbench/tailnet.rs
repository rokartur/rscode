//! The browser build's way to the user's own machines: Connect to Machine over Tailscale logs the page in to their
//! tailnet, lists its machines, asks for the user to be there and what a terminal runs, and opens an SSH session
//! (tailnet_remote.rs). From then on a new terminal is a shell on the machine.

use std::time::Duration;

use futures::FutureExt as _;

use gpui::{ClickEvent, Context, Div, Rgba, Stateful, Window, div, prelude::*};
use tailnet::netmap::Machine;
use tailnet::ssh::{Attempt, Login, read_key};

use super::Workbench;
use super::hover::{HoverContent, HoverOptions};
use crate::commands::Outcome;
use crate::main_thread_quick_open::Owner;
use crate::quick_input::{Button, Entry, Event, Item, Kind, QuickInput};
use crate::tailnet_remote::{self, Remote};

/// How often the control plane is asked whether the user logged in.
const LOGIN_POLL: Duration = Duration::from_secs(3);
/// Attaches to the machine's last tmux session, or starts one.
const TMUX: &str = "tmux attach || tmux new-session";
/// How long one login attempt may take before the next asks on a new connection.
const LOGIN_TIMEOUT: Duration = Duration::from_secs(15);
/// How often the page is asked whether the user picked a key file.
const KEY_POLL: Duration = Duration::from_millis(300);

/// A connection whose login the machine refused: what the next try needs.
pub struct Pending {
    login: Login,
    machine: String,
    user: String,
    /// What a terminal runs there.
    command: Option<String>,
}

/// The step a picker of the connection is at.
pub enum TailnetInput {
    /// Which machine, by handle.
    Machine(Vec<Machine>),
    /// Which user on the machine.
    User(Machine),
    /// What a terminal runs: the shell (handle 0) or tmux (1).
    Session(Machine, String),
    /// How to log in where Tailscale SSH did not: a password (handle 0) or a key file (1).
    Method(Pending),
    Password(Pending),
    /// The passphrase of the key file whose text this is.
    Passphrase(Pending, String),
    /// Accepted: its values were taken.
    Done,
}

impl Workbench {
    pub(super) fn register_tailnet_commands(&mut self) {
        self.commands.register("rscode.tailnet.connect", |workbench, _, window, cx| {
            workbench.tailnet_log_in(window, cx);
            Outcome::done()
        });
        self.commands.register("rscode.tailnet.logOut", |workbench, _, _, cx| {
            tailnet_remote::set_remote(None);
            let mut node = tailnet_remote::take_node();
            node.forget();
            tailnet_remote::keep_node(node);
            workbench.tailnet_status = None;
            cx.notify();
            Outcome::done()
        });
    }

    fn set_tailnet_status(&mut self, status: Option<String>, cx: &mut Context<Self>) {
        self.tailnet_status = status.or_else(|| tailnet_remote::remote_label().map(|label| format!("SSH: {label}")));
        cx.notify();
    }

    /// Logs the page in to the tailnet, waiting while the user does it in their browser, then lists the machines.
    pub(super) fn tailnet_log_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tailnet_status(Some("Tailscale: Logging In...".into()), cx);
        cx.spawn_in(window, async move |workbench, cx| {
            let mut node = tailnet_remote::take_node();
            let mut asked = false;
            let machines = loop {
                // A page left in the background while the user logs in may lose its connection without a word:
                // an attempt that does not answer is given up, and the next one asks on a new connection.
                let attempt = {
                    let login = std::pin::pin!(node.login().fuse());
                    let timeout = std::pin::pin!(cx.background_executor().timer(LOGIN_TIMEOUT).fuse());
                    match futures::future::select(login, timeout).await {
                        futures::future::Either::Left((answer, _)) => Some(answer),
                        futures::future::Either::Right(_) => None,
                    }
                };
                let Some(answer) = attempt else {
                    node.forget_connection();
                    if tailnet_remote::login_cancelled() {
                        break Err(String::new());
                    }
                    continue;
                };
                match answer {
                    Ok(tailnet::Login::Ready) => break node.machines().await,
                    Ok(tailnet::Login::Browser(url)) if !asked => tailnet_remote::show_login(&url, "Log in to Tailscale to reach your machines from this page. The page joins your tailnet as the machine rscode-web."),
                    Ok(tailnet::Login::Approval) if !asked => tailnet_remote::show_login("", "Waiting for an admin of your tailnet to approve the machine rscode-web."),
                    Ok(_) => {}
                    Err(error) => break Err(error),
                }
                asked = true;
                cx.background_executor().timer(LOGIN_POLL).await;
                if tailnet_remote::login_cancelled() {
                    break Err(String::new());
                }
            };
            tailnet_remote::hide_login();
            tailnet_remote::keep_node(node);
            let _ = workbench.update_in(cx, |workbench, window, cx| {
                workbench.set_tailnet_status(None, cx);
                match machines {
                    Ok(machines) => workbench.show_tailnet_machines(machines, window, cx),
                    Err(error) if error.is_empty() => {}
                    Err(error) => workbench.notify_error(format!("Tailscale: {error}")),
                }
            });
        })
        .detach();
    }

    fn show_tailnet_input(&mut self, mut input: QuickInput, step: TailnetInput, window: &mut Window, cx: &mut Context<Self>) {
        // Every step can be left: its title bar has a close button, as a press outside does not close it.
        input.title.get_or_insert_with(|| "Tailscale".into());
        input.buttons = vec![Button { handle: 0, codicon: Some("close".into()), tooltip: Some("Cancel".into()), always_visible: true, ..Button::default() }];
        let id = self.quick_inputs.add(input, Owner::Tailnet(step));
        self.show_quick_input(id, window, cx);
        self.flush_quick_input_events(window, cx);
    }

    fn show_tailnet_machines(&mut self, mut machines: Vec<Machine>, window: &mut Window, cx: &mut Context<Self>) {
        if machines.is_empty() {
            return self.notify_warning("Tailscale: your tailnet has no other machine to connect to.");
        }
        // Those online first, those with Tailscale SSH before the rest; then the others, the last seen first.
        machines.sort_by_key(|machine| (!machine.online, std::cmp::Reverse(machine.last_seen.unwrap_or(0)), machine.ssh_host_keys.is_empty(), machine.name.to_lowercase()));
        let now = tailnet::unix_seconds();
        let online = machines.iter().filter(|machine| machine.online).count();
        let mut entries = Vec::new();
        for (handle, machine) in machines.iter().enumerate() {
            if handle == 0 && online > 0 {
                entries.push(Entry::Separator(Some("Online".into())));
            }
            if handle == online {
                entries.push(Entry::Separator(Some("Offline".into())));
            }
            let ssh = if machine.ssh_host_keys.is_empty() { "" } else { ", Tailscale SSH" };
            let seen = match machine.last_seen.filter(|_| !machine.online) {
                Some(seen) => format!(", last seen {}", age(now.saturating_sub(seen))),
                None => String::new(),
            };
            entries.push(Entry::Item(Item { handle: handle as i64, label: machine.name.clone(), description: Some(format!("{} {}{ssh}{seen}", machine.address, machine.os)), ..Item::default() }));
        }
        let mut input = QuickInput::new(0, Kind::QuickPick);
        input.title = Some("Connect to Machine over Tailscale".into());
        input.placeholder = Some("Select the machine to open a terminal on".into());
        input.match_on_description = true;
        input.set_items(entries);
        self.show_tailnet_input(input, TailnetInput::Machine(machines), window, cx);
    }

    pub fn tailnet_input_event(&mut self, id: i64, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::TriggerButton(..) => self.hide_quick_input_by_id(id, window, cx),
            Event::Accept(_) => {
                let picked = self.quick_inputs.get(id).and_then(|input| input.selected_handles().first().copied().or_else(|| input.active_handles().first().copied()));
                let value = self.quick_inputs.get(id).map(|input| input.input_box.value.clone()).unwrap_or_default();
                let Some(Owner::Tailnet(step)) = self.quick_inputs.owner_mut(id) else { return };
                // A user is asked for until one is given.
                if matches!(step, TailnetInput::User(_)) && value.trim().is_empty() {
                    return;
                }
                // A list waits for one of its rows.
                if matches!(step, TailnetInput::Machine(_) | TailnetInput::Session(..) | TailnetInput::Method(_)) && picked.is_none() {
                    return;
                }
                let step = std::mem::replace(step, TailnetInput::Done);
                self.hide_quick_input_by_id(id, window, cx);
                match step {
                    TailnetInput::Machine(machines) => {
                        let Some(machine) = picked.and_then(|handle| machines.get(handle as usize)).cloned() else { return };
                        let mut input = QuickInput::new(0, Kind::InputBox);
                        input.title = Some(format!("User on {}", machine.name));
                        input.placeholder = Some("The user to log in as on the machine".into());
                        input.ignore_focus_out = true;
                        input.input_box.set_value(tailnet_remote::stored_user());
                        self.show_tailnet_input(input, TailnetInput::User(machine), window, cx);
                    }
                    TailnetInput::User(machine) => {
                        let user = value.trim().to_owned();
                        tailnet_remote::store_user(&user);
                        let mut input = QuickInput::new(0, Kind::QuickPick);
                        input.title = Some(format!("Terminals on {}", machine.name));
                        input.placeholder = Some("Select what a terminal runs on the machine".into());
                        let tmux = Item { handle: 1, label: "tmux".into(), description: Some("Attach to the last session, or start one".into()), ..Item::default() };
                        input.set_items(vec![Entry::Item(Item { handle: 0, label: "Shell".into(), description: Some(format!("The login shell of {user}")), ..Item::default() }), Entry::Item(tmux)]);
                        self.show_tailnet_input(input, TailnetInput::Session(machine, user), window, cx);
                    }
                    TailnetInput::Session(machine, user) => self.tailnet_connect(machine, user, (picked == Some(1)).then(|| TMUX.to_owned()), window, cx),
                    TailnetInput::Method(pending) if picked == Some(0) => {
                        let mut input = QuickInput::new(0, Kind::InputBox);
                        input.title = Some(format!("Password of {}@{}", pending.user, pending.machine));
                        input.placeholder = Some("Password".into());
                        input.password = true;
                        input.ignore_focus_out = true;
                        self.show_tailnet_input(input, TailnetInput::Password(pending), window, cx);
                    }
                    TailnetInput::Method(pending) => self.tailnet_pick_key(pending, window, cx),
                    TailnetInput::Password(pending) => self.tailnet_attempt(pending, "The machine did not take the password.", window, cx, async move |login, user| login.password(&user, &value).await),
                    TailnetInput::Passphrase(pending, text) => self.tailnet_use_key(pending, text, Some(value), window, cx),
                    TailnetInput::Done => {}
                }
            }
            Event::Hide => self.quick_inputs.remove(id),
            _ => {}
        }
    }

    /// Opens the tunnel and the SSH connection, and tries the login of Tailscale SSH.
    fn tailnet_connect(&mut self, machine: Machine, user: String, command: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tailnet_status(Some(format!("Tailscale: Connecting to {}...", machine.name)), cx);
        cx.spawn_in(window, async move |workbench, cx| {
            let mut node = tailnet_remote::take_node();
            let tunnel = node.connect(&machine).await;
            tailnet_remote::keep_node(node);
            let login = match tunnel {
                Ok(tunnel) => Login::open(&tunnel, &machine).await,
                Err(error) => Err(error),
            };
            let attempt = match login {
                // What the machine says while it decides: Tailscale SSH's check mode names the page to approve at.
                Ok(login) => {
                    let (banners, mut banner_cx) = (workbench.clone(), cx.clone());
                    let banner = |banner: String| {
                        let _ = banners.update(&mut banner_cx, |workbench, _| workbench.notify(crate::notifications::Notification::new(crate::notifications::Severity::Info, banner.trim().to_owned())));
                    };
                    login.none(&user, banner).await
                }
                Err(error) => Err(error),
            };
            let _ = workbench.update_in(cx, |workbench, window, cx| workbench.tailnet_attempted(attempt, machine.name, user, command, None, window, cx));
        })
        .detach();
    }

    /// A login ended: in, the first terminal opens on the machine; refused, the user picks another way in.
    #[allow(clippy::too_many_arguments, reason = "the attempt, and what the next one needs")]
    fn tailnet_attempted(&mut self, attempt: Attempt, machine: String, user: String, command: Option<String>, refused: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        self.set_tailnet_status(None, cx);
        match attempt {
            Ok(Ok(ssh)) => {
                tailnet_remote::set_remote(Some(Remote { ssh, label: format!("{user}@{machine}"), command }));
                self.set_tailnet_status(None, cx);
                drop(self.execute_command("workbench.action.terminal.new", Vec::new(), window, cx));
            }
            Ok(Err(login)) => {
                if let Some(refused) = refused {
                    self.notify_warning(format!("Tailscale: {refused}"));
                }
                let mut input = QuickInput::new(0, Kind::QuickPick);
                input.title = Some(format!("Log In to {machine} as {user}"));
                input.description = Some("Tailscale SSH did not let the user in. Select another way to log in.".into());
                // A list alone: an input box here reads as the place to type the password, in the clear.
                input.hide_input = true;
                input.ignore_focus_out = true;
                let key = Item { handle: 1, label: "Private Key File...".into(), description: Some("A key the machine's authorized_keys lists".into()), ..Item::default() };
                input.set_items(vec![Entry::Item(Item { handle: 0, label: "Password".into(), ..Item::default() }), Entry::Item(key)]);
                self.show_tailnet_input(input, TailnetInput::Method(Pending { login, machine, user, command }), window, cx);
            }
            Err(error) => self.notify_error(format!("Tailscale: {error}")),
        }
    }

    /// Runs one login on a refused connection.
    fn tailnet_attempt(&mut self, pending: Pending, refused: &'static str, window: &mut Window, cx: &mut Context<Self>, login: impl AsyncFnOnce(Login, String) -> Attempt + 'static) {
        self.set_tailnet_status(Some(format!("Tailscale: Logging In to {}...", pending.machine)), cx);
        cx.spawn_in(window, async move |workbench, cx| {
            let attempt = login(pending.login, pending.user.clone()).await;
            let _ = workbench.update_in(cx, |workbench, window, cx| workbench.tailnet_attempted(attempt, pending.machine, pending.user, pending.command, Some(refused), window, cx));
        })
        .detach();
    }

    /// Asks for the key file in the page, which alone may open the file chooser, and logs in with it.
    fn tailnet_pick_key(&mut self, pending: Pending, window: &mut Window, cx: &mut Context<Self>) {
        tailnet_remote::show_key_picker(&format!("Choose the private key file to log in to {} with. It is read here and sent nowhere.", pending.machine));
        cx.spawn_in(window, async move |workbench, cx| {
            let text = loop {
                cx.background_executor().timer(KEY_POLL).await;
                if tailnet_remote::login_cancelled() {
                    return;
                }
                if let Some(text) = tailnet_remote::picked_key() {
                    break text;
                }
            };
            tailnet_remote::hide_login();
            let _ = workbench.update_in(cx, |workbench, window, cx| workbench.tailnet_use_key(pending, text, None, window, cx));
        })
        .detach();
    }

    fn tailnet_use_key(&mut self, pending: Pending, text: String, passphrase: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        match read_key(&text, passphrase.as_deref()) {
            Ok(key) => self.tailnet_attempt(pending, "The machine did not take the key.", window, cx, async move |login, user| login.key(&user, key).await),
            // Unread without a passphrase: it may need one.
            Err(_) if passphrase.is_none() => {
                let mut input = QuickInput::new(0, Kind::InputBox);
                input.title = Some("Passphrase of the Key".into());
                input.password = true;
                input.ignore_focus_out = true;
                self.show_tailnet_input(input, TailnetInput::Passphrase(pending, text), window, cx);
            }
            Err(error) => {
                let Pending { login, machine, user, command } = pending;
                self.tailnet_attempted(Ok(Err(login)), machine, user, command, Some(&format!("the key could not be read ({error}).")), window, cx);
            }
        }
    }

    /// The connection as a status bar entry (`SSH: user@machine`), shown while there is one or one is being made;
    /// a press connects to another machine.
    pub(super) fn tailnet_status_item(&self, foreground: Rgba, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let status = self.tailnet_status.clone()?;
        let item = div()
            .id("status.tailnet")
            .h_full()
            .px(gpui::px(5.))
            .flex()
            .items_center()
            .text_color(foreground)
            .cursor_pointer()
            .child(status)
            .on_click(cx.listener(|workbench, _: &ClickEvent, window, cx| drop(workbench.execute_command("rscode.tailnet.connect", Vec::new(), window, cx))))
            .child(self.hover_target("status.tailnet", HoverContent::Text("Connect to Machine over Tailscale".into()), HoverOptions::status_bar()));
        Some(self.status_item_hover(item, None))
    }
}

/// How long ago, in the largest unit that is at least one.
fn age(seconds: u64) -> String {
    let (count, unit) = match seconds {
        0..60 => return "just now".into(),
        60..3600 => (seconds / 60, "minute"),
        3600..86_400 => (seconds / 3600, "hour"),
        86_400..2_592_000 => (seconds / 86_400, "day"),
        2_592_000..31_536_000 => (seconds / 2_592_000, "month"),
        _ => (seconds / 31_536_000, "year"),
    };
    format!("{count} {unit}{} ago", if count == 1 { "" } else { "s" })
}
