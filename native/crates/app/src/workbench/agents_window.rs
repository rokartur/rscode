//! A native Agents window opened from the workbench: a compact session list from the shared
//! session controller on the left, the selected conversation (or its empty state) on the right.
//! The window holds a weak reference to its owning workbench and closes with it.

mod composer;
mod composer_context;
mod history;
mod markdown;
mod profiles;
mod interaction;
mod sidebar;
mod rail;
mod workspace;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui::{
    AnyElement, App, Bounds, Context, Div, FocusHandle, FontWeight, KeyDownEvent, Rgba, Role, ScrollHandle, ScrollStrategy, Subscription, TitlebarOptions,
    UniformListScrollHandle, WeakEntity, Window, WindowBounds, WindowKind, WindowOptions, div, prelude::*, px, size, uniform_list,
};
use rscode_agent::session::Session;
use serde_json::Value;

use super::Workbench;
use crate::commands::Outcome;

mod standalone;
mod dock;
mod review;
mod files;
mod shell;
mod changes;
mod attachments;
mod automations;
mod browser_mirror;
mod dashboard;
mod dashboard_mission;
mod plan;
mod browser_prefs;
mod policy_store;
mod customize;
mod modes;
mod tool_cards;
const DEFAULT_WIDTH: f32 = 1280.;
const DEFAULT_HEIGHT: f32 = 840.;
const SIDEBAR_WIDTH: f32 = 228.;
const MIN_RAIL_WIDTH: f32 = 160.;
const MAX_RAIL_WIDTH: f32 = 480.;
const HEADER_HEIGHT: f32 = 36.;
const SESSION_ROW_HEIGHT: f32 = 26.;
const AGENTS_DIR: &str = "agents";
const SESSIONS_DIR: &str = "sessions";

pub(crate) type SelectHandler = Rc<dyn Fn(&str, &mut Window, &mut App) + 'static>;
pub(crate) type NewChatHandler = Rc<dyn Fn(&mut Window, &mut App) + 'static>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionSummary {
    pub id: String,
    pub title: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionStep {
    Next,
    Previous,
    First,
    Last,
}

struct AgentSession {
    id: String,
    title: String,
    preview: String,
    dashboard_peek: Option<String>,
    working_directory: Option<PathBuf>,
    /// Full transcript. Kept for drafts, the active chat, and any running session.
    body: Option<Session>,
    persisted: bool,
    archived: bool,
}

impl AgentSession {
    fn listing_title(&self) -> String {
        let title = self
            .body
            .as_ref()
            .map(|session| session.title.as_str())
            .unwrap_or(self.title.as_str())
            .trim();
        if title.is_empty() {
            crate::nls::localize_key(None, "Untitled").into_owned()
        } else {
            title.to_owned()
        }
    }

    fn sync_meta_from_body(&mut self) {
        if let Some(session) = &self.body {
            self.title = session.title.clone();
            self.preview = rscode_agent::session::preview_text(session);
            self.dashboard_peek = Some(dashboard::peek(session));
        }
    }
}

/// Workspace-scoped session state shared by the Agents window and future sidebar views.
#[derive(Default)]
pub struct AgentsController {
    pub(super) workspace_mode: bool,
    editor_open: bool,
    rail_hidden: bool,
    root: Option<PathBuf>,
    sessions: Vec<AgentSession>,
    active: Option<String>,
    next_id: u64,
    embedded: Option<gpui::Entity<AgentsWindow>>,
    running: std::collections::HashMap<String, WeakEntity<AgentsWindow>>,
}

impl AgentsController {
    pub fn set_root(&mut self, root: Option<PathBuf>) {
        if self.root == root {
            return;
        }
        self.root = root;
        self.reload();
    }

    pub fn reload(&mut self) {
        let mut drafts: Vec<AgentSession> = std::mem::take(&mut self.sessions)
            .into_iter()
            .filter(|entry| !entry.persisted)
            .collect();
        if let Some(root) = self.root.as_deref() {
            let mut loaded: Vec<(SystemTime, AgentSession)> = Vec::new();
            match std::fs::read_dir(root) {
                Ok(entries) => {
                    for entry in entries.flatten() {
                        let path = entry.path();
                        if path.extension().and_then(|extension| extension.to_str()) != Some("json") {
                            continue;
                        }
                        let Some(id) = path
                            .file_stem()
                            .and_then(|stem| stem.to_str())
                            .filter(|id| !id.starts_with('.'))
                        else {
                            continue;
                        };
                        match rscode_agent::session::load_listing(root, id) {
                            Ok(listing) => {
                                let modified = entry
                                    .metadata()
                                    .and_then(|metadata| metadata.modified())
                                    .unwrap_or(UNIX_EPOCH);
                                loaded.push((
                                    modified,
                                    AgentSession {
                                        id: id.to_owned(),
                                        title: listing.title,
                                        preview: listing.preview,
                                        dashboard_peek: None,
                                        working_directory: None,
                                        body: None,
                                        persisted: true,
                                        archived: rscode_agent::archive::contains(root, id),
                                    },
                                ));
                            }
                            Err(error) => eprintln!("[agents] skipping {id}: {error}"),
                        }
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => eprintln!("[agents] {}: {error}", root.display()),
            }
            loaded.sort_by(|(left_time, left), (right_time, right)| {
                right_time
                    .cmp(left_time)
                    .then_with(|| left.id.cmp(&right.id))
            });
            drafts.extend(loaded.into_iter().map(|(_, entry)| entry));
        }
        self.sessions = drafts;
        if !self
            .active
            .as_ref()
            .is_some_and(|active| self.sessions.iter().any(|entry| &entry.id == active))
        {
            self.active = self
                .sessions
                .iter()
                .find(|entry| !entry.archived)
                .map(|entry| entry.id.clone());
        }
        let warm: Vec<String> = self
            .active
            .iter()
            .cloned()
            .chain(
                self.running
                    .iter()
                    .filter_map(|(id, weak)| weak.upgrade().map(|_| id.clone())),
            )
            .collect();
        for id in warm {
            let _ = self.ensure_body(&id);
        }
        self.drop_idle_bodies();
    }

    pub fn summaries(&self) -> Vec<SessionSummary> {
        self.sessions
            .iter()
            .filter(|entry| !entry.archived)
            .map(|entry| SessionSummary {
                id: entry.id.clone(),
                title: entry.listing_title(),
            })
            .collect()
    }

    pub fn active_id(&self) -> Option<&str> {
        self.active.as_deref()
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
            .as_deref()
            .and_then(|id| self.sessions.iter().position(|entry| entry.id == id))
    }

    pub fn active_session(&self) -> Option<&Session> {
        self.active_index()
            .and_then(|index| self.sessions[index].body.as_ref())
    }

    pub fn ensure_body(&mut self, id: &str) -> bool {
        let Some(index) = self.sessions.iter().position(|entry| entry.id == id) else {
            return false;
        };
        if self.sessions[index].body.is_some() {
            return true;
        }
        let Some(root) = self.root.clone() else {
            return false;
        };
        match rscode_agent::session::load(&root, id) {
            Ok(session) => {
                let entry = &mut self.sessions[index];
                entry.title = session.title.clone();
                entry.preview = rscode_agent::session::preview_text(&session);
                entry.body = Some(session);
                true
            }
            Err(error) => {
                eprintln!("[agents] loading {id}: {error}");
                false
            }
        }
    }

    pub fn drop_idle_bodies(&mut self) {
        let active = self.active.clone();
        let running: std::collections::HashSet<String> = self
            .running
            .iter()
            .filter_map(|(id, weak)| weak.upgrade().map(|_| id.clone()))
            .collect();
        for entry in &mut self.sessions {
            if !entry.persisted || entry.body.is_none() {
                continue;
            }
            if active.as_deref() == Some(entry.id.as_str()) || running.contains(&entry.id) {
                continue;
            }
            entry.sync_meta_from_body();
            entry.body = None;
        }
    }

    pub fn select(&mut self, id: &str) -> bool {
        if !self.sessions.iter().any(|entry| entry.id == id) || self.active.as_deref() == Some(id) {
            return false;
        }
        self.active = Some(id.to_owned());
        let _ = self.ensure_body(id);
        self.drop_idle_bodies();
        true
    }

    pub fn step_selection(&mut self, step: SessionStep) -> bool {
        let visible: Vec<_> = self.sessions.iter().filter(|s| !s.archived).collect();
        let count = visible.len();
        if count == 0 {
            return false;
        }
        let current = visible
            .iter()
            .position(|s| Some(&s.id) == self.active.as_ref());
        let next = match step {
            SessionStep::Next => current.map_or(0, |index| (index + 1).min(count - 1)),
            SessionStep::Previous => current.map_or(count - 1, |index| index.saturating_sub(1)),
            SessionStep::First => 0,
            SessionStep::Last => count - 1,
        };
        let id = visible[next].id.clone();
        self.select(&id)
    }

    pub fn new_chat(&mut self) -> bool {
        let profile = if self.active_id().is_some_and(profiles::is_untrusted) {
            "public"
        } else {
            "trusted"
        };
        self.new_profile_chat(profile)
    }

    fn new_profile_chat(&mut self, profile: &str) -> bool {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis());
        let id = loop {
            self.next_id = self.next_id.wrapping_add(1);
            let candidate = format!(
                "session-{profile}-{}-{stamp}-{}",
                std::process::id(),
                self.next_id
            );
            let taken = self.sessions.iter().any(|entry| entry.id == candidate)
                || self
                    .root
                    .as_deref()
                    .is_some_and(|root| root.join(format!("{candidate}.json")).exists());
            if !taken {
                break candidate;
            }
        };
        let title = new_chat_label();
        let session = Session {
            title: title.clone(),
            messages: Vec::new(),
        };
        let persisted = match self.root.as_deref() {
            Some(root) => match rscode_agent::session::save(root, &id, &session) {
                Ok(()) => true,
                Err(error) => {
                    eprintln!("[agents] saving {id}: {error}");
                    false
                }
            },
            None => false,
        };
        self.sessions.insert(
            0,
            AgentSession {
                id: id.clone(),
                title,
                preview: String::new(),
                dashboard_peek: None,
                working_directory: None,
                body: Some(session),
                persisted,
                archived: false,
            },
        );
        self.active = Some(id);
        self.drop_idle_bodies();
        true
    }
}

#[derive(Clone, Copy)]
struct AgentsColors {
    window_bg: Rgba,
    sidebar_bg: Rgba,
    input: Rgba,
    border: Rgba,
    foreground: Rgba,
    description: Rgba,
    hover: Rgba,
    active_selection_bg: Rgba,
    active_selection_fg: Rgba,
    inactive_selection_bg: Rgba,
    inactive_selection_fg: Rgba,
    new_session_bg: Rgba,
    new_session_border: Rgba,
    new_session_fg: Rgba,
    new_session_hover: Rgba,
    primary_bg: Rgba,
    primary_fg: Rgba,
    primary_hover: Rgba,
}

// Glass workbench conversation metrics, in logical pixels. Keep colors theme-relative.
const TRANSCRIPT_SIZE: f32 = 15.;
const TRANSCRIPT_LINE: f32 = 24.;
const SURFACE_RADIUS: f32 = 12.;
const PROMPT_RADIUS: f32 = 14.;
const COLUMN_WIDTH: f32 = 840.;

impl AgentsColors {
    fn stroke(self) -> Rgba {
        Rgba { a: 0.12, ..self.foreground }
    }
    fn from_workbench(workbench: &Workbench) -> Self {
        let theme = &workbench.theme;
        let fallback_foreground = workbench.color("foreground");
        let pick = |keys: &[&str], fallback: Rgba| keys.iter().find_map(|key| theme.color(key)).unwrap_or(fallback);
        let window_bg = pick(&["agents.background", "editor.background", "panel.background"], fallback_foreground);
        let sidebar_bg = pick(&["agentsPanel.background", "surface.background", "sideBar.background"], window_bg);
        let border = pick(&["agentsPanel.border", "panel.border", "surface.border"], fallback_foreground);
        let foreground = pick(&["agentsPanel.foreground", "foreground"], fallback_foreground);
        let description = pick(&["descriptionForeground", "foreground"], foreground);
        let hover = pick(&["list.hoverBackground"], sidebar_bg);
        let active_selection_bg = pick(&["activeSessionView.background", "list.activeSelectionBackground"], hover);
        let active_selection_fg = pick(&["activeSessionView.foreground", "list.activeSelectionForeground", "foreground"], foreground);
        let inactive_selection_bg = pick(&["inactiveSessionView.background", "list.inactiveSelectionBackground"], active_selection_bg);
        let inactive_selection_fg = pick(&["inactiveSessionView.foreground", "list.inactiveSelectionForeground", "foreground"], foreground);
        let new_session_bg = pick(&["agentsNewSessionButton.background", "button.secondaryBackground"], sidebar_bg);
        let new_session_border = pick(&["agentsNewSessionButton.border", "button.secondaryBorder", "panel.border"], border);
        let new_session_fg = pick(&["agentsNewSessionButton.foreground", "button.secondaryForeground", "foreground"], foreground);
        let new_session_hover = pick(&["agentsNewSessionButton.hoverBackground", "button.secondaryHoverBackground", "list.hoverBackground"], hover);
        let primary_bg = pick(&["button.background", "focusBorder"], active_selection_bg);
        let primary_fg = pick(&["button.foreground", "foreground"], foreground);
        let primary_hover = pick(&["button.hoverBackground", "button.background"], primary_bg);
        Self {
            window_bg,
            input: pick(&["input.background"],sidebar_bg),
            sidebar_bg,
            border,
            foreground,
            description,
            hover,
            active_selection_bg,
            active_selection_fg,
            inactive_selection_bg,
            inactive_selection_fg,
            new_session_bg,
            new_session_border,
            new_session_fg,
            new_session_hover,
            primary_bg,
            primary_fg,
            primary_hover,
        }
    }
}

fn new_chat_label() -> String {
    crate::nls::localize_key(Some("vs/workbench/contrib/chat/browser/actions/chatNewActions#chat.newEdits.label"), "New Chat").into_owned()
}

fn session_title(session: &Session) -> String {
    let title = session.title.trim();
    if title.is_empty() { crate::nls::localize_key(None, "Untitled").into_owned() } else { title.to_owned() }
}

fn message_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| part.get("text").and_then(Value::as_str).or_else(|| part.as_str()))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The compact session list: a header with the title and New Chat action, then uniform session rows
/// or a short empty message.
pub(crate) fn render_session_list(
    workbench: &Workbench,
    scroll: &UniformListScrollHandle,
    window_active: bool,
    select: &SelectHandler,
    new_chat: &NewChatHandler,
) -> Div {
    let colors = AgentsColors::from_workbench(workbench);
    let summaries = Rc::new(workbench.agents.summaries());
    let active = workbench.agents.active_id().map(str::to_owned);
    let title = crate::nls::localize_key(None, "Agents").into_owned();
    let button_label = new_chat_label();
    let click_new_chat = Rc::clone(new_chat);
    let button = div()
        .id("agents-new-chat")
        .role(Role::Button)
        .aria_label(button_label.clone())
        .cursor_pointer()
        .h(px(24.))
        .px(px(6.))
        .rounded(px(4.))
        .flex()
        .items_center()
        .gap(px(4.))
        .bg(colors.new_session_bg)
        .border_1()
        .border_color(colors.new_session_border)
        .text_color(colors.new_session_fg)
        .hover(move |button| button.bg(colors.new_session_hover))
        .on_click(move |_, window, cx| click_new_chat(window, cx))
        .child(workbench.icon("add", 16., 12., colors.new_session_fg))
        .child(div().line_height(px(16.)).child(button_label));
    let header = div()
        .h(px(HEADER_HEIGHT))
        .flex_none()
        .px(px(12.))
        .flex()
        .items_center()
        .gap(px(8.))
        .border_b_1()
        .border_color(colors.border)
        .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::SEMIBOLD).child(title))
        .child(button);
    let list: AnyElement = if summaries.is_empty() {
        div()
            .flex_1()
            .min_h_0()
            .px(px(12.))
            .py(px(8.))
            .text_size(px(12.))
            .text_color(colors.description)
            .child(crate::nls::localize_key(None, "No sessions yet").into_owned())
            .into_any_element()
    } else {
        let rows = Rc::clone(&summaries);
        let select = Rc::clone(select);
        let list = uniform_list("agents-session-list", rows.len(), move |range: std::ops::Range<usize>, _window, _cx| {
            range
                .map(|index| {
                    let summary = &rows[index];
                    let selected = active.as_deref() == Some(summary.id.as_str());
                    let select = Rc::clone(&select);
                    let id = summary.id.clone();
                    let (selection_bg, selection_fg) = if window_active {
                        (colors.active_selection_bg, colors.active_selection_fg)
                    } else {
                        (colors.inactive_selection_bg, colors.inactive_selection_fg)
                    };
                    div().w_full().h(px(SESSION_ROW_HEIGHT)).px(px(4.)).flex().items_center().child(
                        div()
                            .id(("agents-session-row", index))
                            .role(Role::ListItem)
                            .aria_selected(selected)
                            .aria_label(summary.title.clone())
                            .cursor_pointer()
                            .flex_1()
                            .min_w_0()
                            .h(px(22.))
                            .px(px(8.))
                            .rounded(px(4.))
                            .flex()
                            .items_center()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(12.))
                            .when(selected, |row| row.bg(selection_bg).text_color(selection_fg))
                            .when(!selected, |row| row.hover(move |row| row.bg(colors.hover)))
                            .child(summary.title.clone())
                            .on_click(move |_, window, cx| select(&id, window, cx)),
                    )
                })
                .collect::<Vec<_>>()
        })
        .track_scroll(scroll)
        .size_full()
        .into_any_element();
        div().relative().flex_1().min_h_0().child(list).into_any_element()
    };
    div().size_full().flex().flex_col().child(header).child(list)
}

/// The selected conversation: its title, then the transcript or the empty state. No fake messages.
struct Disclosure<'a> {
    rail: &'a rail::State,
    standalone: bool,
    streaming: bool,
    expanded: &'a std::collections::HashSet<(String, usize)>,
    owner: WeakEntity<AgentsWindow>,
    can_back: bool,
    can_forward: bool,
}
fn render_conversation(workbench: &Workbench, transcript_scroll: &ScrollHandle, new_chat: &NewChatHandler, disclosure: &Disclosure<'_>) -> Div {
    let colors = AgentsColors::from_workbench(workbench);
    let Some(session) = workbench.agents.active_session() else {
        return div().flex_1().min_w_0().min_h_0().h_full().flex().flex_col().child(render_empty_state(workbench, colors, new_chat));
    };
    let title = session_title(session);
    let header = div()
        .h(px(HEADER_HEIGHT))
        .flex_none()
        .px(px(16.))
        .flex()
        .items_center()
        .border_b_1()
        .border_color(colors.border)
        .child(div().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child(title));
    let body: AnyElement = if session.messages.is_empty() {
        render_empty_state(workbench, colors, new_chat).into_any_element()
    } else {
        render_transcript(colors, session, transcript_scroll, workbench.agents.active_id().unwrap_or_default(), disclosure)
    };
    div().flex_1().min_w_0().min_h_0().h_full().flex().flex_col().when(!disclosure.standalone, |d| d.child(header)).child(body)
}

fn render_empty_state(workbench: &Workbench, colors: AgentsColors, new_chat: &NewChatHandler) -> Div {
    let title = "What should we build?";
    let description = if interaction::trusted_root(workbench).is_some() {
        "Type @ to add files or symbols. Choose Plan to investigate without editing."
    } else {
        "Chat only. Open a trusted folder to edit files and run tools."
    };
    let button_label = new_chat_label();
    let click_new_chat = Rc::clone(new_chat);
    div()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .child(
            div()
                .max_w(px(360.))
                .flex()
                .flex_col()
                .items_center()
                .text_center()
                .child(workbench.icon("comment-discussion-sparkle", 40., 32., colors.description))
                .child(div().mt(px(12.)).text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title))
                .child(div().mt(px(4.)).text_size(px(12.)).line_height(px(18.)).text_color(colors.description).child(description))
                .child(
                    div()
                        .id("agents-empty-new-chat")
                        .role(Role::Button)
                        .aria_label(button_label.clone())
                        .cursor_pointer()
                        .mt(px(16.))
                        .h(px(26.))
                        .px(px(12.))
                        .rounded(px(4.))
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .bg(colors.primary_bg)
                        .text_color(colors.primary_fg)
                        .hover(move |button| button.bg(colors.primary_hover))
                        .on_click(move |_, window, cx| click_new_chat(window, cx))
                        .child(workbench.icon("add", 16., 12., colors.primary_fg))
                        .child(div().line_height(px(16.)).child(button_label)),
                ),
        )
}

fn render_transcript(colors: AgentsColors, session: &Session, scroll: &ScrollHandle, session_id: &str, disclosure: &Disclosure<'_>) -> AnyElement {
    let mut calls = std::collections::HashMap::new();
    let messages: Vec<AnyElement> = session
        .messages
        .iter()
        .enumerate()
        .filter_map(|(index, message)| {
            let role = message.get("role").and_then(Value::as_str)?;
            if role == "assistant" {
                for call in message["tool_calls"].as_array().into_iter().flatten() {
                    if let Some(id) = call["id"].as_str() {
                        calls.insert(id, &call["function"]);
                    }
                }
            }
            let text = message.get("content").map(message_text).unwrap_or_default();
            if role == "tool" {
                let function = message["tool_call_id"].as_str().and_then(|id| calls.remove(id));
                let name = function.and_then(|f| f["name"].as_str()).unwrap_or("tool");
                let args = function.and_then(|f| f["arguments"].as_str()).and_then(|s| serde_json::from_str::<Value>(s).ok()).unwrap_or(Value::Null);
                let plan_turn = message.get("metadata").and_then(|m| m.get("plan_mode")).and_then(Value::as_bool).unwrap_or(false);
                let summary = tool_cards::header_label(name, &args, &text, plan_turn);
                let key = (session_id.to_owned(), index);
                let expanded = disclosure.expanded.contains(&key);
                let owner = disclosure.owner.clone();
                let header = div().id(("agent-tool-toggle", index)).role(Role::Button)
                    .aria_label(summary.clone()).cursor_pointer().py(px(8.)).px(px(10.))
                    .rounded(px(SURFACE_RADIUS)).hover(move|d|d.bg(colors.hover))
                    .text_size(px(TRANSCRIPT_SIZE)).line_height(px(TRANSCRIPT_LINE)).text_color(colors.description)
                    .child(format!("{}  {summary}", if expanded { "▾" } else { "▸" }))
                    .on_click(move |_, _, cx| {
                        let _ = owner.update(cx, |window, cx| {
                            if !window.expanded.remove(&key) { window.expanded.insert(key.clone()); }
                            cx.notify();
                        });
                    });
                let mut card = div().flex().flex_col().flex_none().gap(px(6.)).border_1().border_color(colors.stroke()).rounded(px(SURFACE_RADIUS)).child(header);
                if expanded {
                    let detail = serde_json::from_str::<Value>(&text).ok().and_then(|v| serde_json::to_string_pretty(&v).ok()).unwrap_or(text);
                    card = card.child(div().id(("agent-tool-output", index)).max_h(px(240.)).overflow_y_scroll().p(px(8.)).text_size(px(12.)).child(detail));
                }
                return Some(card.into_any_element());
            }
            if text.trim().is_empty() {
                return None;
            }
            let label = match role {
                "user" => crate::nls::localize_key(None, "You").into_owned(),
                "assistant" => crate::nls::localize_key(None, "Assistant").into_owned(),
                "tool" => crate::nls::localize_key(None, "Tool").into_owned(),
                "system" => crate::nls::localize_key(None, "System").into_owned(),
                other => other.to_owned(),
            };
            Some(
                div()
                    .id(("agents-message", index))
                    .flex()
                    .flex_col()
                    .gap(px(5.))
                    .min_w_0().flex_none()
                    .when(role=="user",|d|d.self_end().min_w(px(150.)).max_w(gpui::relative(0.92)).bg(colors.input).border_1().border_color(colors.stroke()).rounded(px(SURFACE_RADIUS)).px(px(12.)).py(px(8.)))
                    .when(role!="user",|d|d.child(div().text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(colors.description).child(if role=="assistant"{"RustCoder".to_owned()}else{label})))
                    .child(if role=="assistant" {markdown::render(text,colors,index)} else {div().text_size(px(TRANSCRIPT_SIZE)).line_height(px(TRANSCRIPT_LINE)).whitespace_normal().child(text)})
                    .when(disclosure.streaming && role=="assistant" && index+1==session.messages.len(),|row|{
                        use gpui::AnimationExt;
                        row.child(div().w(px(6.)).h(px(14.)).rounded(px(2.)).bg(colors.foreground).with_animation(("stream-caret",index),gpui::Animation::new(std::time::Duration::from_millis(1200)).repeat(),|d,phase|d.opacity(rscode_agent::pulse::alpha((phase*1200.) as u64))))
                    })
                    .into_any_element(),
            )
        })
        .collect();
    let content: AnyElement = if messages.is_empty() {
        div()
            .p(px(16.))
            .text_size(px(12.))
            .text_color(colors.description)
            .child(crate::nls::localize_key(None, "This conversation has no text yet.").into_owned())
            .into_any_element()
    } else {
        div().w_full().max_w(px(COLUMN_WIDTH)).mx_auto().px(px(12.)).py(px(16.)).flex().flex_col().gap(px(18.)).children(messages).into_any_element()
    };
    div().id("agents-transcript").flex_1().min_h_0().overflow_y_scroll().track_scroll(scroll).child(content).into_any_element()
}

/// The reusable Agents presentation: compact session sidebar and conversation pane, shared with a
/// future side-bar view.
fn render_agents_panel(
    workbench: &Workbench,
    show_sidebar: bool,
    rail_width: f32,
    sash: AnyElement,
    select: &SelectHandler,
    new_chat: &NewChatHandler,
    conversation: AnyElement,
    composer: Option<AnyElement>,
    disclosure: &Disclosure<'_>,
    menu: Option<AnyElement>,
    cx: &gpui::App,
) -> AnyElement {
    let colors = AgentsColors::from_workbench(workbench);
    let sidebar = div()
        .flex()
        .h_full()
        .flex_none()
        .when(show_sidebar, |d| {
            d.child(
                div()
                    .w(px(rail_width))
                    .h_full()
                    .flex()
                    .flex_col()
                    .bg(colors.sidebar_bg)
                    .text_color(colors.foreground)
                    .child(rail::render(workbench, colors, select, new_chat, disclosure, cx)),
            )
            .child(sash)
        });
    div()
        .relative()
        .size_full()
        .flex()
        .bg(colors.window_bg)
        .text_color(colors.foreground)
        .text_size(px(13.))
        .when(show_sidebar, |d| d.child(sidebar))
        .bg(colors.sidebar_bg).pr(px(6.)).pb(px(6.)).when(!show_sidebar, |d| d.pl(px(6.)))
        .child(div().flex_1().min_w_0().h_full().flex().flex_col().overflow_hidden().bg(colors.window_bg).rounded(px(SURFACE_RADIUS)).border_1().border_color(colors.stroke())
            .child(conversation).children(composer))
        .when_some(menu, |root, menu| root.child(menu))
        .into_any_element()
}

pub struct AgentsWindow {
    frame: standalone::Frame,
    dock: dock::State,
    files: files::State,
    changes: changes::State,
    shell: shell::State,
    context: composer_context::State,
    next_mcp: Option<(String, PathBuf, String)>,
    browser_pending: std::collections::HashMap<String, String>,
    browser_last_mirrored: std::collections::HashMap<String, String>,
    rail: rail::State,
    rail_width: f32,
    rail_drag: Option<(f32, f32, f32)>,
    nav_back: Vec<String>,
    nav_forward: Vec<String>,
    workbench: WeakEntity<Workbench>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    transcript_scroll: ScrollHandle,
    // Only the detached window owns the model. Embedded views must not form a cycle.
    workspace_owner: Option<gpui::Entity<Workbench>>,
    attachments: attachments::Attachments,
    automations: automations::State,
    automation_started: bool,
    customize: Option<customize::State>,
    modes: modes::State,
    dashboard: dashboard::State,
    _activation: Subscription,
    draft: crate::input_box::InputBox,
    drafts: rscode_agent::draft_store::DraftStore<crate::input_box::InputBox>,
    jobs: std::collections::HashMap<String, interaction::Job>,
    scheduler: rscode_agent::scheduler::Scheduler,
    undo: review::Reviews,
    undo_busy: bool,
    expanded: std::collections::HashSet<(String, usize)>,
    errors: std::collections::HashMap<String, String>,
    model: String,
    history: Option<history::History>,
    routes: profiles::Routing,
    model_picker: Option<Result<(String, Vec<String>), String>>,
    loading_models: bool,
    _observer: Option<Subscription>,
}

impl AgentsWindow {
    fn new(workbench: WeakEntity<Workbench>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::create(workbench,window,cx,false)
    }
    fn create(workbench: WeakEntity<Workbench>, window: &mut Window, cx: &mut Context<Self>, embedded:bool) -> Self {
        let focus = cx.focus_handle();
        if !embedded {
            window.focus(&focus, cx);
            let view = cx.weak_entity();
            window.on_window_should_close(cx, move |window,cx| {
                view.update(cx, |this,cx|this.can_close(window,cx)).unwrap_or(true)
            });
        }
        let workspace_owner = workbench.upgrade().filter(|_| !embedded);
        let activation = cx.observe_window_activation(window, |_, _, cx| cx.notify());
        let observer = workbench.upgrade().map(|entity| cx.observe(&entity, |_, _, cx| cx.notify()));
        Self {
            frame: Default::default(),
            dock: Default::default(), files: Default::default(), changes: Default::default(),
            shell: Default::default(), context: Default::default(), next_mcp: None,
            browser_pending: Default::default(), browser_last_mirrored: Default::default(),
            rail: Default::default(),
            rail_width: SIDEBAR_WIDTH,
            rail_drag: None,
            nav_back: Vec::new(),
            nav_forward: Vec::new(),
            drafts: Default::default(), draft: Default::default(), jobs: Default::default(), errors: Default::default(),
            scheduler: rscode_agent::scheduler::Scheduler::new(3),
            undo: Default::default(), undo_busy: false,
            model_picker: None, loading_models: false,
            expanded: Default::default(),
            history: None,
            routes: profiles::Routing::load(cx),
            model: "Loading providers…".into(),
            _observer: observer,
            workbench,
            focus,
            scroll: UniformListScrollHandle::new(),
            transcript_scroll: ScrollHandle::new(),
            workspace_owner,
            attachments: Default::default(),
            automations: Default::default(), automation_started: false,
            customize: None, modes: Default::default(),
            dashboard: Default::default(),
            _activation: activation,
        }
    }

    fn toggle_rail(&mut self, standalone: bool, cx: &mut Context<Self>) {
        if standalone {
            self.frame.toggle_collapsed();
        } else if let Some(owner) = self.workbench.upgrade() {
            let _ = owner.update(cx, |w, cx| {
                w.agents.rail_hidden = !w.agents.rail_hidden;
                cx.notify();
            });
        }
        cx.notify();
    }

    fn apply_navigation(&mut self, target: String, back: bool, cx: &mut Context<Self>) {
        let Some(owner) = self.workbench.upgrade() else {
            self.nav_back.clear();
            self.nav_forward.clear();
            return;
        };
        let current = owner.update(cx, |w, cx| {
            w.ensure_agents_loaded();
            let current = w.agents.active_id().map(str::to_owned);
            if w.agents.select(&target) {
                cx.notify();
            }
            current
        });
        if let Some(current) = current
            && current != target
        {
            if back {
                self.nav_forward.push(current);
            } else {
                self.nav_back.push(current);
            }
        }
        cx.notify();
    }

    fn go_back(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.nav_back.pop() else {
            return;
        };
        self.apply_navigation(target, true, cx);
    }

    fn go_forward(&mut self, cx: &mut Context<Self>) {
        let Some(target) = self.nav_forward.pop() else {
            return;
        };
        self.apply_navigation(target, false, cx);
    }

    fn rail_sash(&self, colors: AgentsColors, max_width: f32, cx: &Context<Self>) -> AnyElement {
        let active = self.rail_drag.is_some();
        let max_width = max_width.clamp(MIN_RAIL_WIDTH, MAX_RAIL_WIDTH);
        div()
            .id("agents-rail-sash")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .w(px(5.))
            .h_full()
            .cursor(gpui::CursorStyle::ResizeColumn)
            .group("agents-rail-sash")
            .hover(move |d| d.bg(colors.hover))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(move |this, event: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.rail_drag =
                        Some((f32::from(event.position.x), this.rail_width, max_width));
                    cx.notify();
                }),
            )
            .child(
                div()
                    .w(px(if active { 2. } else { 1. }))
                    .h_full()
                    .rounded(px(1.))
                    .bg(if active { colors.primary_bg } else { gpui::rgba(0x00000000) })
                    .group_hover("agents-rail-sash", move |d| d.bg(colors.primary_bg)),
            )
            .into_any_element()
    }

    fn rail_sash_drag(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (start_x, start_width, max_width) = self.rail_drag?;
        let entity = cx.entity();
        let moved = entity.clone();
        let released = entity;
        Some(
            gpui::canvas(
                |_, _, _| (),
                move |_, _, window, _| {
                    let moved = moved.clone();
                    window.on_mouse_event(move |event: &gpui::MouseMoveEvent, _, _, cx| {
                        if event.pressed_button != Some(gpui::MouseButton::Left)
                            && event.pressed_button.is_some()
                        {
                            return;
                        }
                        let delta = f32::from(event.position.x) - start_x;
                        moved.update(cx, |this, cx| {
                            let width =
                                (start_width + delta).clamp(MIN_RAIL_WIDTH, max_width);
                            if this.rail_width != width {
                                this.rail_width = width;
                                cx.notify();
                            }
                        });
                    });
                    let released = released.clone();
                    window.on_mouse_event(move |_: &gpui::MouseUpEvent, _, _, cx| {
                        released.update(cx, |this, cx| {
                            if this.rail_drag.take().is_some() {
                                cx.notify();
                            }
                        });
                    });
                },
            )
            .size_0()
            .into_any_element(),
        )
    }

    fn open_customize(&mut self, cx: &mut Context<Self>) {
        if let Some(owner) = self.workspace_owner.as_ref() {
            self.customize = Some(customize::open(owner.read(cx)));
            self.modes.dismiss();
            self.model_picker = None;
            cx.notify();
        }
    }

    fn select_handler(&self, cx: &Context<Self>) -> SelectHandler {
        Rc::new({
            let workbench = self.workbench.clone();
            let agents = cx.weak_entity();
            move |id: &str, window: &mut Window, cx: &mut App| {
                let outcome = workbench
                    .update(cx, |workbench, cx| {
                        workbench.ensure_agents_loaded();
                        let previous = workbench.agents.active_id().map(str::to_owned);
                        let changed = workbench.agents.select(id);
                        if changed {
                            cx.notify();
                        }
                        (changed, previous)
                    })
                    .ok();
                if let Some((changed, previous)) = outcome {
                    let _ = agents.update(cx, |this, cx| {
                        if this.dashboard.open {
                            this.dashboard.cursor = None;
                            window.focus(&this.focus, cx);
                        }
                        if changed && let Some(previous) = previous
                            && previous != id
                        {
                            this.nav_back.push(previous);
                            this.nav_forward.clear();
                        }
                        this.rail.menu = None;
                        cx.notify();
                    });
                }
            }
        })
    }

    fn new_chat_handler(&self, cx: &Context<Self>) -> NewChatHandler {
        Rc::new({
            let workbench = self.workbench.clone();
            let agents = cx.weak_entity();
            move |window: &mut Window, cx: &mut App| {
                let changed = workbench
                    .update(cx, |workbench, cx| {
                        workbench.ensure_agents_loaded();
                        let changed = workbench.agents.new_chat();
                        if changed {
                            cx.notify();
                        }
                        changed
                    })
                    .unwrap_or(false);
                if changed {
                    let _ = agents.update(cx, |this, cx| {
                        if this.dashboard.open { window.focus(&this.focus, cx); }
                        cx.notify();
                    });
                }
            }
        })
    }

    fn key_down(&mut self, event: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && self.rail.menu.take().is_some() {
            cx.notify();
            cx.stop_propagation();
            return;
        }
        if self.dock.confirm_close {
            if event.keystroke.key=="escape" {self.dock.confirm_close=false;cx.notify();}
            cx.stop_propagation();return;
        }
        if self.automations.open {
            self.automation_key(event, _window, cx);
            cx.stop_propagation();
            return;
        }
        let escape = event.keystroke.key == "escape";
        if self.customize.is_some() {
            if escape { self.customize = None; cx.notify(); }
            cx.stop_propagation();
            return;
        }
        if escape && self.modes.dismiss() { cx.notify(); cx.stop_propagation(); return; }
        if self.history.is_some() {self.history_key(event,cx);cx.stop_propagation();return;}
        if self.routes.edit.is_some() { self.profile_key(event,cx); cx.stop_propagation(); return; }
        if self.dock.projects.is_some() {
            if escape { self.dock.projects = None; cx.notify(); }
            cx.stop_propagation(); return;
        }
        if !self.focus.is_focused(_window) { return; }
        if self.dashboard.open && self.workbench.upgrade().is_some_and(|w| !w.read(cx).agents.workspace_mode) {
            self.dashboard_key(event, _window, cx);
            cx.stop_propagation();
            return;
        }
        if self.context_key(event, _window, cx) { cx.stop_propagation(); return; }
        if self.compose_key(event, _window, cx) { cx.stop_propagation(); return; }
        if event.keystroke.modifiers.modified() {
            return;
        }
        let step = match event.keystroke.key.as_str() {
            "down" => SessionStep::Next,
            "up" => SessionStep::Previous,
            "home" => SessionStep::First,
            "end" => SessionStep::Last,
            _ => return,
        };
        let outcome = self.workbench.update(cx, |workbench, cx| {
            workbench.ensure_agents_loaded();
            let changed = workbench.agents.step_selection(step);
            if changed {
                cx.notify();
            }
            (changed, workbench.agents.active_index())
        });
        if let Ok((changed, index)) = outcome {
            if let Some(index) = index {
                self.scroll.scroll_to_item(index, ScrollStrategy::Nearest);
            }
            cx.stop_propagation();
            if changed {
                cx.notify();
            }
        }
    }
}

impl Render for AgentsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.workspace_owner.is_some() && !self.automation_started {
            self.automation_started = true;
            self.start_automations(window, cx);
        }
        let Some(workbench_entity) = self.workbench.upgrade() else {
            return div().size_full().into_any_element();
        };
        let _ = workbench_entity.update(cx, |workbench, _| {
            if let Some(id) = workbench.agents.active.clone() {
                let _ = workbench.agents.ensure_body(&id);
            }
        });
        if let Some(active) = workbench_entity.read(cx).agents.active_id().map(str::to_owned) {
            if let Some(url) = self.browser_pending.remove(&active) {
                let repeat = self
                    .browser_last_mirrored
                    .get(&active)
                    .is_some_and(|last| last == &url);
                if !repeat {
                    let open = url.clone();
                    let _ = workbench_entity.update(cx, |workbench, cx| {
                        browser_mirror::open_url(workbench, window, cx, &open);
                    });
                    self.browser_last_mirrored.insert(active, url);
                }
            }
        }
        let workbench = workbench_entity.read(cx);
        let active=workbench.agents.active_id().unwrap_or("");
        if self.routes.active!=active {
            self.history=None;
            self.routes.active=active.into();
            self.sync_profile();
        }
        self.dashboard.sync(workbench);
        let first_draft = (self.dashboard.open && !workbench.agents.workspace_mode && self.drafts.current().is_none()
            && workbench.agents.active_id().is_some() && !self.draft.value.is_empty())
            .then(|| std::mem::take(&mut self.draft));
        self.drafts.switch(workbench.agents.active_id(), &mut self.draft);
        if let Some(draft) = first_draft && self.draft.value.is_empty() {
            self.draft = draft;
        }
        let colors = AgentsColors::from_workbench(workbench);
        let select = self.select_handler(cx);
        let new_chat = self.new_chat_handler(cx);
        let streaming=workbench.agents.active_id().and_then(|id|self.jobs.get(id)).is_some_and(|job|job.streaming);
        let standalone=self.workspace_owner.is_some();
        let show_dashboard = self.dashboard.open && !workbench.agents.workspace_mode
            && self.history.is_none() && self.routes.edit.is_none();
        let composer = (!show_dashboard).then(|| self.composer(workbench, colors, cx));
        let disclosure=Disclosure { standalone, rail:&self.rail, streaming, expanded: &self.expanded, owner: cx.weak_entity(), can_back:!self.nav_back.is_empty(), can_forward:!self.nav_forward.is_empty() };
        let menu = rail::context_menu(&disclosure, colors, workbench);
        let drag_overlay = self.rail_sash_drag(cx);
        let embedded=self.workspace_owner.is_none();
        let width=f32::from(window.viewport_size().width);
        if embedded && workbench.agents.workspace_mode {
            let focus=self.focus.clone();
            let (rail_default,_)=rscode_agent::agent_layout::panes(width,!workbench.agents.rail_hidden,workbench.agents.editor_open);
            let mut shell=div().id("agent-workspace").relative().size_full().flex().overflow_hidden().track_focus(&self.focus)
                .bg(colors.window_bg).text_color(colors.foreground).text_size(px(14.))
                .on_mouse_down(gpui::MouseButton::Left,move|_,window,cx|window.focus(&focus,cx))
                .on_key_down(cx.listener(|agents,event:&KeyDownEvent,window,cx|agents.key_down(event,window,cx)));
            if rail_default>0. {
                let rail_width=self.rail_width.clamp(MIN_RAIL_WIDTH,MAX_RAIL_WIDTH);
                shell=shell
                    .child(div().w(px(rail_width)).h_full().flex_none().flex().flex_col().bg(colors.sidebar_bg).child(rail::render(workbench,colors,&select,&new_chat,&disclosure,cx)))
                    .child(self.rail_sash(colors,(width-340.).min(MAX_RAIL_WIDTH),cx));
            }
            let shell = shell.child(div().flex_1().min_w_0().h_full().flex().flex_col()
                .child(workspace::toolbar(workbench,colors,width,cx.weak_entity(),&new_chat))
                .child(render_conversation(workbench,&self.transcript_scroll,&new_chat,&disclosure))
                .children(composer));
            return shell
                .children(drag_overlay)
                .when_some(menu, |shell, menu| shell.child(menu))
                .when_some(self.provider_popup(workbench, colors, cx), |shell, popup| shell.child(popup)).into_any_element();
        }
        let conversation = if show_dashboard {
            dashboard::render(workbench, colors, &self.jobs, &self.errors, self, cx)
        } else {
            render_conversation(workbench, &self.transcript_scroll, &new_chat, &disclosure).into_any_element()
        };
        let panel = if embedded {
            let create=new_chat.clone();
            let focus=self.focus.clone();
            return div().id("embedded-agents").relative().size_full().flex().flex_col().overflow_hidden().track_focus(&self.focus)
                .children(drag_overlay)
                .when_some(menu, |root, menu| root.child(menu))
                .on_mouse_down(gpui::MouseButton::Left,move|_,window,cx|window.focus(&focus,cx))
                .on_key_down(cx.listener(|agents,event:&KeyDownEvent,window,cx|agents.key_down(event,window,cx)))
                .child(div().flex().flex_wrap().justify_between().items_center().gap(px(6.)).px(px(12.)).py(px(8.)).text_size(px(12.)).when(!show_dashboard, |row| row.child(div().id("inline-new").cursor_pointer().rounded(px(6.)).bg(colors.primary_bg).text_color(colors.primary_fg).px(px(10.)).py(px(5.)).hover(move|d|d.bg(colors.primary_hover)).child("+ New Chat").on_click(move|_,window,cx|create(window,cx))))
                .when(!show_dashboard, |row| row.child(div().id("inline-dashboard").role(Role::Button)
                    .cursor_pointer().text_color(colors.description).hover(move |d| d.text_color(colors.foreground))
                    .child("Dashboard").on_click(cx.listener(|this, _, window, cx| this.toggle_dashboard(window, cx)))))
                .child(div().id("agent-workspace-open").cursor_pointer().text_color(colors.description).hover(move|d|d.text_color(colors.foreground)).child("Workspace").on_click(cx.listener(|this,_,window,cx|{
                    let owner=this.workbench.clone();
                    window.defer(cx,move|window,cx|{let _=owner.update(cx,|w,cx|w.set_agent_workspace(true,window,cx));});
                })))
                .child(div().id("inline-window").cursor_pointer().text_color(colors.description).hover(move|d|d.text_color(colors.foreground)).child("Pop out ↗").on_click(cx.listener(|this,_,_,cx|{let owner=this.workbench.clone();cx.defer(move|cx|{open_agents_window(owner,cx);});}))))
                .child(conversation).children(composer)
                .when_some(self.provider_popup(workbench, colors, cx), |root, popup| root.child(popup)).into_any_element();
        } else {
            let chat_width = self.dock.chat_width(width);
            let rail_visible = self.frame.visible(chat_width, self.rail_width);
            let sash = self.rail_sash(colors, (chat_width - 340.).min(MAX_RAIL_WIDTH), cx);
            let body = render_agents_panel(
                workbench,
                rail_visible,
                self.rail_width,
                sash,
                &select,
                &new_chat,
                conversation,
                composer,
                &disclosure,
                None,
                cx,
            );
            div().relative().size_full().flex().flex_col().bg(colors.sidebar_bg)
                .child(self.frame.title(workbench, window, cx, &new_chat, chat_width, self.rail_width, self.dock.active))
                .child(div().flex_1().min_h_0().child(self.workspace_split(body,width,workbench,colors,cx)))
                .children(drag_overlay)
                .when(self.dock.projects.is_some(), |root|root.child(self.project_menu(colors,cx)))
                .when_some(self.customize.as_ref(), |root, state| root.child(customize::render(state, workbench, colors, self.routes.untrusted_session(workbench.agents.active_id().unwrap_or_default()), cx)))
                .when(self.automations.open, |root| root.child(self.automation_panel(workbench, colors, cx)))
                .when_some(menu, |root, menu| root.child(menu))
                .when_some(self.provider_popup(workbench, colors, cx), |root, popup| root.child(popup))
                .when(self.dock.confirm_close, |root|root.child(self.close_dialog(colors,cx)))
                .children(super::title_bar_style::resize_edges(window)).into_any_element()
        };
        div()
            .id("agents-window")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|agents, event: &KeyDownEvent, window, cx| agents.key_down(event, window, cx)))
            .size_full()
            .bg(colors.window_bg)
            .text_color(colors.foreground)
            .text_size(px(13.))
            .child(panel)
            .into_any_element()
    }
}

impl Workbench {
    pub(super) fn register_agents_window_commands(&mut self) {
        self.register_agents_sidebar();
        for id in ["workbench.action.openAgentsWindow"] {
            self.commands.register(id, |_, _, _, cx| {
                let workbench = cx.entity().downgrade();
                cx.defer(move |cx| { open_agents_window(workbench, cx); });
                Outcome::done()
            });
        }
        self.commands.register("workbench.action.chat.newChat", |_, _, _, cx| {
            let workbench = cx.entity().downgrade();
            cx.defer(move |cx| {
                let changed = workbench
                    .update(cx, |workbench, cx| {
                        workbench.ensure_agents_loaded();
                        let changed = workbench.agents.new_chat();
                        if changed {
                            cx.notify();
                        }
                        changed
                    })
                    .unwrap_or(false);
                if changed {
                    open_agents_window(workbench, cx);
                }
            });
            Outcome::done()
        });
    }

    fn ensure_agents_loaded(&mut self) {
        let root = self.agents_storage_root();
        self.agents.set_root(root);
    }

    fn agents_storage_root(&self) -> Option<PathBuf> {
        let storage = self.workspace_storage.lock().unwrap();
        storage.path().and_then(|path| path.parent()).map(|home| home.join(AGENTS_DIR).join(SESSIONS_DIR))
    }
}

/// Opens the Agents window for `workbench`, or reveals and focuses its existing window.
pub(crate) fn open_agents_window(workbench: WeakEntity<Workbench>, cx: &mut App) -> bool {
    if workbench.update(cx, |workbench, _| workbench.ensure_agents_loaded()).is_err() {
        return false;
    }
    let owner = workbench.entity_id();
    let existing = cx
        .windows()
        .into_iter()
        .filter_map(|window| window.downcast::<AgentsWindow>())
        .find(|window| window.read(cx).is_ok_and(|agents| agents.workbench.entity_id() == owner));
    if let Some(existing) = existing {
        let _ = existing.update(cx, |agents, window, cx| {
            window.activate_window();
            window.focus(&agents.focus, cx);
            cx.notify();
        });
        return true;
    }
    let window_size = size(px(DEFAULT_WIDTH), px(DEFAULT_HEIGHT));
    let bounds = Bounds::centered(None, window_size, cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        titlebar: Some(TitlebarOptions {
            title: Some(crate::nls::localize_key(None, "Agents").into()),
            appears_transparent: true,
            traffic_light_position: None,
        }),
        kind: WindowKind::Normal,
        app_owns_titlebar_drag: true,
        window_decorations: super::title_bar_style::window_options_decorations(false),
        window_min_size: Some(size(px(360.), px(320.))),
        app_id: crate::app_icon::window_app_id(),
        icon: crate::app_icon::window_icon(),
        ..Default::default()
    };
    let Some(entity) = workbench.upgrade() else { return false };
    let location = crate::windows_state::WindowState::of(entity.read(cx).workspace(), None, None);
    match cx.open_window_sync(options, |window, cx| cx.new(|cx| AgentsWindow::new(workbench, window, cx))) {
        Ok(handle) => {
            crate::windows_state::track(cx, handle.window_id(), true, location);
            true
        }
        Err(error) => {
            eprintln!("[agents] {error:#}");
            false
        }
    }
}
