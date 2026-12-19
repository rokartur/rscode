//! Multi-session dashboard. Only visibility is shared across workspace views.
use super::interaction::Job;
use super::*;
use std::collections::{BTreeMap, HashMap};

const STORAGE_KEY: &str = "agents.dashboard_open";

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum GroupBy {
    #[default]
    State,
    Dir,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    pub(super) selected: Option<String>,
    pub(super) draft: crate::input_box::InputBox,
    pub(super) mission: dashboard_mission::Cache,
    group_by: GroupBy,
    directories: HashMap<String, PathBuf>,
    list: std::cell::OnceCell<gpui::ListState>,
    loading: std::collections::HashSet<String>,
    pub(super) cursor: Option<String>,
}

impl State {
    pub(super) fn sync(&mut self, w: &Workbench) {
        self.open = w.workspace_storage.lock().unwrap().get(STORAGE_KEY) == Some("true");
        if !self.open || w.agents.workspace_mode {
            self.mission = Default::default();
            return;
        }
        let active = w
            .agents
            .active_index()
            .map(|i| &w.agents.sessions[i])
            .filter(|e| !e.archived);
        if self.selected.as_ref() != active.map(|e| &e.id) {
            self.selected = active.map(|e| e.id.clone());
            self.cursor = None;
        }
    }

    fn toggle_group(&mut self, w: &Workbench) {
        self.directories.clear();
        self.group_by = match self.group_by {
            GroupBy::State => {
                // Read saved roots once on the gesture, not on every streaming frame.
                for entry in &w.agents.sessions {
                    if let Some(dir) = policy_store::session_directory(w, &entry.id) {
                        self.directories.insert(entry.id.clone(), dir);
                    }
                }
                GroupBy::Dir
            }
            GroupBy::Dir => GroupBy::State,
        };
        self.cursor = None;
        self.list.take();
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Bucket {
    NeedsInput,
    Working,
    Idle,
}

impl Bucket {
    fn label(self) -> &'static str {
        match self {
            Self::NeedsInput => "Needs Input",
            Self::Working => "Working",
            Self::Idle => "Idle",
        }
    }
}

pub(super) fn peek(session: &Session) -> String {
    session
        .messages
        .iter()
        .rev()
        .find_map(|message| {
            if !matches!(message.get("role")?.as_str()?, "user" | "assistant") {
                return None;
            }
            let text = match message.get("content")? {
                Value::String(s) => s.as_str(),
                Value::Array(parts) => parts.iter().find_map(|p| {
                    p.get("text")
                        .unwrap_or(p)
                        .as_str()
                        .filter(|s| !s.trim().is_empty())
                })?,
                _ => return None,
            }
            .trim();
            (!text.is_empty()).then(|| {
                text.chars()
                    .take(120)
                    .collect::<String>()
                    .replace(['\n', '\r'], " ")
            })
        })
        .unwrap_or_default()
}

fn bucket(job: Option<&Job>, running: bool) -> Bucket {
    if job.is_some_and(|j| j.approval.is_some()) {
        Bucket::NeedsInput
    } else if running || job.is_some() {
        Bucket::Working
    } else {
        Bucket::Idle
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum Group<'a> {
    State(Bucket),
    Dir(Option<&'a std::path::Path>),
}

enum Row {
    Heading(String),
    Session(usize, Bucket),
}

fn rows(w: &Workbench, jobs: &HashMap<String, Job>, state: &State) -> Vec<Row> {
    let workspace = w
        .workspace()
        .and_then(|ws| ws.folders.first()?.local_path().map(PathBuf::from));
    let mut groups = BTreeMap::<_, Vec<Row>>::new();
    for (index, entry) in w
        .agents
        .sessions
        .iter()
        .enumerate()
        .filter(|(_, e)| !e.archived)
    {
        let job = jobs.get(&entry.id);
        let running = w
            .agents
            .running
            .get(&entry.id)
            .and_then(WeakEntity::upgrade)
            .is_some();
        let status = bucket(job, running);
        let group = match state.group_by {
            GroupBy::State => Group::State(status),
            GroupBy::Dir => Group::Dir(
                entry
                    .working_directory
                    .as_deref()
                    .or_else(|| state.directories.get(&entry.id).map(PathBuf::as_path))
                    .or(workspace.as_deref()),
            ),
        };
        groups
            .entry(group)
            .or_default()
            .push(Row::Session(index, status));
    }
    let mut rows = Vec::with_capacity(w.agents.sessions.len() + groups.len());
    for (group, sessions) in groups {
        let title = match group {
            Group::State(status) => status.label().to_owned(),
            Group::Dir(Some(path)) => path.display().to_string(),
            Group::Dir(None) => "No Working Directory".to_owned(),
        };
        rows.push(Row::Heading(format!("{title} · {}", sessions.len())));
        rows.extend(sessions);
    }
    rows
}

impl AgentsWindow {
    pub(super) fn toggle_dashboard(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.workbench.update(cx, |w, cx| {
            self.dashboard.open = !self.dashboard.open;
            self.dashboard.cursor = None;
            w.workspace_storage
                .lock()
                .unwrap()
                .set(STORAGE_KEY, self.dashboard.open.to_string());
            cx.notify();
        });
        self.history = None;
        self.model_picker = None;
        self.modes.dismiss();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn request_peek(&mut self, root: PathBuf, id: String, cx: &mut Context<Self>) {
        self.dashboard.loading.insert(id.clone());
        let path = root.clone();
        let key = id.clone();
        let load = cx.background_executor().spawn(async move {
            rscode_agent::session::load(&path, &key)
                .ok()
                .map(|session| peek(&session))
                .unwrap_or_default()
        });
        cx.spawn(async move |weak, cx| {
            let snippet = load.await;
            let _ = weak.update(cx, |this, cx| {
                this.dashboard.loading.remove(&id);
                let _ = this.workbench.update(cx, |w, _| {
                    if w.agents.root.as_ref() == Some(&root)
                        && let Some(entry) = w.agents.sessions.iter_mut().find(|s| s.id == id)
                        && entry.body.is_none()
                        && entry.dashboard_peek.is_none()
                    {
                        entry.dashboard_peek = Some(snippet);
                    }
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn dispatch(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.workbench.upgrade() else {
            return;
        };
        let w = owner.read(cx);
        if !self.dashboard.open
            || self.dashboard.draft.value.trim().is_empty()
            || self.undo_busy
            || self.routes.busy
            || self.routes.edit.is_some()
            || w.agents.workspace_mode
        {
            return;
        }
        let active = w.agents.active_index().map(|i| &w.agents.sessions[i]);
        if self.dashboard.selected.as_ref() != active.filter(|e| !e.archived).map(|e| &e.id) {
            return;
        }
        if let Some(entry) = active {
            if entry.archived {
                owner.update(cx, |w, cx| {
                    w.agents.new_chat();
                    cx.notify();
                });
                self.routes.active = owner.read(cx).agents.active.clone().unwrap_or_default();
                self.sync_profile();
            } else if self.jobs.contains_key(&entry.id)
                || w.agents
                    .running
                    .get(&entry.id)
                    .and_then(WeakEntity::upgrade)
                    .is_some()
                || entry.body.is_none()
            {
                return;
            }
        }
        self.dashboard.cursor = None;
        // The synchronous submission clears its input only after accepting the turn.
        std::mem::swap(&mut self.draft, &mut self.dashboard.draft);
        self.send_turn(false, cx);
        std::mem::swap(&mut self.draft, &mut self.dashboard.draft);
        cx.notify();
    }

    pub(super) fn dashboard_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = &event.keystroke;
        match key.key.as_str() {
            "escape" => self.toggle_dashboard(window, cx),
            "up" | "down" if self.dashboard.draft.value.is_empty() => {
                let Some(owner) = self.workbench.upgrade() else {
                    return;
                };
                let w = owner.read(cx);
                let rows = rows(w, &self.jobs, &self.dashboard);
                let mut items = rows.iter().enumerate().filter_map(|(pos, row)| match row {
                    Row::Session(i, _) => Some((pos, &w.agents.sessions[*i].id)),
                    Row::Heading(_) => None,
                });
                let current = self
                    .dashboard
                    .cursor
                    .as_ref()
                    .or(self.dashboard.selected.as_ref());
                let pos = items
                    .clone()
                    .find(|(_, id)| Some(*id) == current)
                    .map(|(i, _)| i);
                let next = if key.key == "up" {
                    items.rfind(|(i, _)| pos.is_none_or(|p| *i < p))
                } else {
                    items.find(|(i, _)| pos.is_none_or(|p| *i > p))
                };
                if let Some((index, id)) = next {
                    self.dashboard.cursor = Some(id.clone());
                    if let Some(list) = self.dashboard.list.get() {
                        list.scroll_to_reveal_item(index);
                    }
                    cx.notify();
                }
            }
            "enter" if !key.modifiers.shift => {
                if !self.dashboard.draft.value.is_empty() {
                    self.dispatch(cx);
                } else if let Some(id) = self
                    .dashboard
                    .cursor
                    .take()
                    .or_else(|| self.dashboard.selected.clone())
                {
                    let select = self.select_handler(cx);
                    window.defer(cx, move |window, cx| select(&id, window, cx));
                    cx.notify();
                }
            }
            "v" if key.modifiers.control || key.modifiers.platform => {
                if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
                    self.dashboard.cursor = None;
                    self.dashboard.draft.insert(None, &text);
                    cx.notify();
                }
            }
            _ => {
                self.dashboard.cursor = None;
                std::mem::swap(&mut self.draft, &mut self.dashboard.draft);
                self.compose_key(event, window, cx);
                std::mem::swap(&mut self.draft, &mut self.dashboard.draft);
            }
        }
    }
}

fn button(
    id: &'static str,
    label: &'static str,
    c: AgentsColors,
    primary: bool,
) -> gpui::Stateful<Div> {
    div()
        .id(id)
        .role(Role::Button)
        .aria_label(label)
        .cursor_pointer()
        .flex_none()
        .rounded(px(6.))
        .px(px(9.))
        .py(px(5.))
        .text_size(px(12.))
        .bg(if primary {
            c.primary_bg
        } else {
            c.new_session_bg
        })
        .text_color(if primary {
            c.primary_fg
        } else {
            c.new_session_fg
        })
        .hover(move |d| {
            d.bg(if primary {
                c.primary_hover
            } else {
                c.new_session_hover
            })
        })
        .child(label)
}

fn session_row(
    entry: &AgentSession,
    index: usize,
    status: Bucket,
    c: AgentsColors,
    owner: &AgentsWindow,
    select: SelectHandler,
) -> AnyElement {
    let active = owner.dashboard.selected.as_ref() == Some(&entry.id);
    let focused = owner.dashboard.cursor.as_ref() == Some(&entry.id);
    let id = entry.id.clone();
    let focus = owner.focus.clone();
    let snippet = entry
        .body
        .as_ref()
        .map(peek)
        .or_else(|| entry.dashboard_peek.clone())
        .unwrap_or_else(|| "Loading…".into());
    let label = match owner.jobs.get(&id) {
        Some(job) => job.activity_label(),
        None if status == Bucket::Working => "Working in Another View".into(),
        None => status.label().to_owned(),
    };
    let muted = if active {
        c.active_selection_fg
    } else {
        c.description
    };
    div()
        .pb(px(5.))
        .child(
            div()
                .id(("dashboard-row", index))
                .role(Role::Button)
                .cursor_pointer()
                .rounded(px(SURFACE_RADIUS))
                .px(px(11.))
                .py(px(7.))
                .border_1()
                .border_color(if focused { c.primary_bg } else { c.stroke() })
                .when(active, |d| {
                    d.bg(c.active_selection_bg)
                        .text_color(c.active_selection_fg)
                })
                .when(!active, |d| d.hover(move |d| d.bg(c.hover)))
                .flex()
                .flex_col()
                .line_height(px(18.))
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(entry.listing_title()),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(px(11.))
                        .text_color(muted)
                        .child(label),
                )
                .child(div().truncate().text_size(px(12.)).text_color(muted).child(
                    if snippet.is_empty() {
                        "No Messages Yet".into()
                    } else {
                        snippet
                    },
                ))
                .on_click(move |_, window, cx| {
                    window.focus(&focus, cx);
                    select(&id, window, cx);
                }),
        )
        .into_any_element()
}

pub(super) fn render(
    w: &Workbench,
    c: AgentsColors,
    jobs: &HashMap<String, Job>,
    errors: &HashMap<String, String>,
    owner: &AgentsWindow,
    cx: &Context<AgentsWindow>,
) -> AnyElement {
    let state = &owner.dashboard;
    let group = match state.group_by {
        GroupBy::State => "Group: State",
        GroupBy::Dir => "Group: Working Directory",
    };
    let new_chat = owner.new_chat_handler(cx);
    let header = div()
        .flex()
        .flex_wrap()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .child(
            button("dashboard-new", "+ New Agent", c, true)
                .on_click(move |_, window, cx| new_chat(window, cx)),
        )
        .child(
            button("dashboard-group", group, c, false).on_click(cx.listener(
                |this, _, window, cx| {
                    if let Some(w) = this.workbench.upgrade() {
                        this.dashboard.toggle_group(w.read(cx));
                        window.focus(&this.focus, cx);
                        cx.notify();
                    }
                },
            )),
        )
        .child(div().flex_1())
        .child(
            button("dashboard-close", "Close Dashboard", c, false)
                .on_click(cx.listener(|this, _, window, cx| this.toggle_dashboard(window, cx))),
        );
    let rows = rows(w, jobs, state);
    let list = state
        .list
        .get_or_init(|| gpui::ListState::new(0, gpui::ListAlignment::Top, px(100.)));
    if list.item_count() != rows.len() {
        list.reset(rows.len());
    }
    let sessions = if rows.is_empty() {
        div()
            .flex_1()
            .flex()
            .items_center()
            .justify_center()
            .text_color(c.description)
            .child("No Sessions Yet")
            .into_any_element()
    } else {
        let select = owner.select_handler(cx);
        gpui::list(
            list.clone(),
            cx.processor(move |this, pos: usize, _, cx| match rows.get(pos) {
                Some(Row::Heading(title)) => div()
                    .h(px(30.))
                    .pt(px(6.))
                    .truncate()
                    .text_size(px(12.))
                    .text_color(c.description)
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title.clone())
                    .into_any_element(),
                Some(Row::Session(index, status)) => {
                    let Some(w) = this.workbench.upgrade() else {
                        return div().into_any_element();
                    };
                    let w = w.read(cx);
                    let Some(entry) = w.agents.sessions.get(*index) else {
                        return div().into_any_element();
                    };
                    let row = session_row(entry, *index, *status, c, this, select.clone());
                    if entry.body.is_none()
                        && entry.dashboard_peek.is_none()
                        && !this.dashboard.loading.contains(&entry.id)
                        && let Some(root) = w.agents.root.clone()
                    {
                        this.request_peek(root, entry.id.clone(), cx);
                    }
                    row
                }
                None => div().into_any_element(),
            }),
        )
        .flex_1()
        .min_h_0()
        .w_full()
        .into_any_element()
    };
    let mut panel = div()
        .id("agents-dashboard")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .overflow_hidden()
        .p(px(12.))
        .gap(px(8.))
        .bg(c.window_bg)
        .text_color(c.foreground)
        .text_size(px(13.))
        .child(header);
    if let Some(strip) = state.mission.render(w, c, cx) {
        panel = panel.child(strip);
    }
    let mut panel = panel.child(sessions);
    let selected = state.selected.as_deref();
    if let Some(id) = selected {
        if jobs.get(id).is_some_and(|job| job.approval.is_some()) {
            let bar = div().flex().flex_col().gap(px(6.)).text_size(px(12.));
            panel = panel.child(owner.approval_bar(bar, id, c, true, cx));
        }
        if let Some(err) = errors.get(id) {
            panel = panel.child(
                div()
                    .id("dashboard-error")
                    .max_h(px(60.))
                    .overflow_y_scroll()
                    .text_color(w.color("errorForeground"))
                    .child(err.clone()),
            );
        }
    }
    let busy = selected.is_some_and(|id| {
        jobs.contains_key(id)
            || w.agents
                .running
                .get(id)
                .and_then(WeakEntity::upgrade)
                .is_some()
    });
    let target = selected.and_then(|_| w.agents.active_session());
    let unavailable = selected.is_some() && target.is_none();
    let enabled = !busy
        && !unavailable
        && !state.draft.value.trim().is_empty()
        && !owner.routes.busy
        && !owner.undo_busy;
    let target = target
        .map(session_title)
        .unwrap_or_else(|| "New Agent".into());
    let input = div()
        .id("dashboard-draft")
        .cursor_text()
        .flex_1()
        .min_w_0()
        .min_h(px(28.))
        .max_h(px(100.))
        .overflow_y_scroll()
        .line_height(px(20.))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                window.focus(&this.focus, cx);
                this.dashboard.cursor = None;
                cx.notify();
            }),
        )
        .child(if state.draft.value.is_empty() {
            div()
                .text_color(c.description)
                .child("Describe a task…")
                .into_any_element()
        } else {
            owner.draft_element(
                true,
                c.foreground,
                w.color("editor.selectionBackground"),
                cx,
            )
        });
    panel
        .child(
            div()
                .flex_none()
                .flex()
                .flex_col()
                .gap(px(5.))
                .p(px(10.))
                .rounded(px(SURFACE_RADIUS))
                .border_1()
                .border_color(c.stroke())
                .bg(c.input)
                .child(
                    div()
                        .truncate()
                        .text_color(c.description)
                        .text_size(px(12.))
                        .child(if unavailable {
                            "Session Unavailable".to_owned()
                        } else if busy {
                            format!("Busy · {target}")
                        } else {
                            format!("To: {target}")
                        }),
                )
                .child(
                    div().flex().items_center().gap(px(8.)).child(input).child(
                        button("dashboard-dispatch", "Dispatch", c, true)
                            .when(!enabled, |d| d.opacity(0.5).cursor_default())
                            .when(enabled, |d| {
                                d.on_click(cx.listener(|this, _, _, cx| this.dispatch(cx)))
                            }),
                    ),
                ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn peek_skips_tool_output_and_empty_streaming_placeholders() {
        let mut session = Session {
            title: String::new(),
            messages: vec![
                json!({"role":"user","content":"Original prompt"}),
                json!({"role":"assistant","content":[{"text":"Latest\nanswer"}]}),
                json!({"role":"tool","content":"tool output"}),
                json!({"role":"assistant","content":"  "}),
            ],
        };
        assert_eq!(peek(&session), "Latest answer");
        session
            .messages
            .push(json!({"role":"user","content":"é".repeat(150)}));
        assert_eq!(peek(&session), "é".repeat(120));
    }

    #[test]
    fn other_windows_only_contribute_running_state() {
        assert_eq!(bucket(None, true), Bucket::Working);
        assert_eq!(bucket(None, false), Bucket::Idle);
        assert!(Bucket::NeedsInput < Bucket::Working && Bucket::Working < Bucket::Idle);
    }
}
