//! Local schedules live beside sessions. Only a live standalone window drives the clock.
use super::*;
use std::{fs, path::Path, time::Duration};

#[derive(Clone, PartialEq, serde::Serialize, serde::Deserialize)]
struct Schedule {
    prompt: String,
    minutes: u64,
    public: bool,
    enabled: bool,
    next: u64,
    last_chat: Option<String>,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) open: bool,
    started: bool,
    file: Option<PathBuf>,
    rows: Vec<Schedule>,
    prompt: crate::input_box::InputBox,
    interval: usize,
    error: Option<String>,
}

const INTERVALS: [(u64, &str); 6] = [
    (60, "Hourly"),
    (1440, "Daily"),
    (10080, "Weekly"),
    (1, "1 min"),
    (5, "5 min"),
    (30, "30 min"),
];

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn location(w: &Workbench) -> Option<PathBuf> {
    let root = w.agents.root.as_ref()?;
    if w.agents_storage_root().as_ref() != Some(root) {
        return None;
    }
    Some(root.parent()?.join("automations.json"))
}

fn trusted(w: &Workbench) -> bool {
    w.workspace_trust.is_trusted()
        && w.workspace()
            .and_then(|ws| ws.folders.first()?.local_path().map(|_| ()))
            .is_some()
}

fn load(file: &Path) -> anyhow::Result<Vec<Schedule>> {
    let bytes = match fs::read(file) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e.into()),
    };
    let rows: Vec<Schedule> = serde_json::from_slice(&bytes)?;
    anyhow::ensure!(
        rows.iter()
            .all(|s| !s.prompt.trim().is_empty() && (1..=10080).contains(&s.minutes)),
        "Invalid automation prompt or interval"
    );
    Ok(rows)
}

impl State {
    fn refresh(&mut self, file: Option<PathBuf>) -> anyhow::Result<()> {
        if self.file != file {
            self.file = file;
            self.rows.clear();
            self.prompt = Default::default();
            self.error = None;
        }
        if let Some(file) = &self.file {
            self.rows = load(file)?;
        }
        Ok(())
    }

    // Claim a due occurrence on disk before enqueueing. A second window with an old
    // snapshot must refresh rather than run the same occurrence or undo a pause.
    fn save(&mut self, rows: Vec<Schedule>) -> anyhow::Result<()> {
        let file = self
            .file
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("No workspace storage"))?;
        fs::create_dir_all(file.parent().unwrap())?;
        let lock = fs::File::options()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(file.with_extension("lock"))?;
        lock.try_lock()?;
        anyhow::ensure!(
            load(file)? == self.rows,
            "Schedules changed in another window. Reopen Automations and try again."
        );
        let tmp = file.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&rows)?)?;
        fs::rename(tmp, file)?;
        self.rows = rows;
        self.error = None;
        Ok(())
    }
}

#[derive(Clone, Copy)]
enum Action {
    Create,
    Toggle(usize),
    Delete(usize),
    Run(usize),
}

impl AgentsWindow {
    pub(super) fn open_automations(&mut self, cx: &mut Context<Self>) {
        let file = self.workbench.upgrade().and_then(|w| location(w.read(cx)));
        self.automations.open = true;
        if let Err(e) = self.automations.refresh(file) {
            self.automations.error = Some(e.to_string());
        }
        cx.notify();
    }

    pub(super) fn start_automations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::replace(&mut self.automations.started, true) {
            return;
        }
        cx.spawn_in(window, async move |weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(10))
                    .await;
                if weak
                    .update_in(cx, |this, window, cx| {
                        let Some(owner) = this.workbench.upgrade() else {
                            return false;
                        };
                        let w = owner.read(cx);
                        let file = location(w);
                        let can_run = trusted(w);
                        if file != this.automations.file || this.automations.open {
                            cx.notify();
                        }
                        if let Err(e) = this.automations.refresh(file) {
                            this.automations.error = Some(e.to_string());
                            return true;
                        }
                        if !can_run
                            || this.routes.busy
                            || this.routes.edit.is_some()
                            || this.undo_busy
                        {
                            return true;
                        }
                        // At most one launch per tick. Skip pending approvals and long-running
                        // jobs, then schedule from the actual dispatch time, never replay a backlog.
                        let time = now();
                        let due = this
                            .automations
                            .rows
                            .iter()
                            .enumerate()
                            .filter(|(_, s)| {
                                s.enabled
                                    && s.next <= time
                                    && !s
                                        .last_chat
                                        .as_ref()
                                        .is_some_and(|id| this.jobs.contains_key(id))
                            })
                            .min_by_key(|(_, s)| s.next)
                            .map(|(i, _)| i);
                        if let Some(i) = due {
                            this.automation_action(Action::Run(i), window, cx);
                        }
                        true
                    })
                    .unwrap_or(false)
                    == false
                {
                    break;
                }
            }
        })
        .detach();
    }

    fn automation_action(&mut self, action: Action, window: &mut Window, cx: &mut Context<Self>) {
        if let Err(e) = self.apply_automation(action, window, cx) {
            self.automations.error = Some(e.to_string());
        }
        cx.notify();
    }

    fn apply_automation(
        &mut self,
        action: Action,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) -> anyhow::Result<()> {
        let owner = self
            .workbench
            .upgrade()
            .ok_or_else(|| anyhow::anyhow!("Workspace closed"))?;
        let w = owner.read(cx);
        anyhow::ensure!(
            self.automations.file.is_some() && location(w) == self.automations.file,
            "Reopen Automations in a saved workspace"
        );
        let mut rows = self.automations.rows.clone();
        let time = now();
        match action {
            Action::Create => {
                anyhow::ensure!(
                    trusted(w),
                    "Trust a local workspace before scheduling prompts"
                );
                let prompt = self.automations.prompt.value.trim().to_owned();
                anyhow::ensure!(!prompt.is_empty(), "Enter a prompt first");
                let minutes = INTERVALS[self.automations.interval].0;
                let public = self
                    .routes
                    .untrusted_session(w.agents.active_id().unwrap_or_default());
                rows.push(Schedule {
                    prompt,
                    public,
                    minutes,
                    enabled: true,
                    next: time + minutes * 60,
                    last_chat: None,
                });
                self.automations.save(rows)?;
                self.automations.prompt = Default::default();
            }
            Action::Delete(i) => {
                anyhow::ensure!(i < rows.len(), "Schedule no longer exists");
                rows.remove(i);
                self.automations.save(rows)?;
            }
            Action::Toggle(i) => {
                let row = rows
                    .get_mut(i)
                    .ok_or_else(|| anyhow::anyhow!("Schedule no longer exists"))?;
                anyhow::ensure!(row.enabled || trusted(w), "Workspace trust required");
                row.enabled = !row.enabled;
                row.next = time + row.minutes * 60;
                self.automations.save(rows)?;
            }
            Action::Run(i) => {
                anyhow::ensure!(trusted(w), "Workspace trust required");
                let row = rows
                    .get_mut(i)
                    .ok_or_else(|| anyhow::anyhow!("Schedule no longer exists"))?;
                anyhow::ensure!(
                    !row.last_chat
                        .as_ref()
                        .is_some_and(|id| self.jobs.contains_key(id)),
                    "Already running — check the chat for approvals"
                );
                anyhow::ensure!(
                    !self.routes.busy && self.routes.edit.is_none() && !self.undo_busy,
                    "Finish provider setup or undo before running"
                );
                let public = row.public;
                let prompt = row.prompt.clone();
                row.next = time + row.minutes * 60;
                self.automations.save(rows)?;
                self.routes.resolve(public).map_err(anyhow::Error::msg)?;
                // A scheduled run only depends on its own provider group.
                let (previous, id, saved) = owner.update(cx, |w, _| {
                    let previous = w.agents.active.clone();
                    w.agents
                        .new_profile_chat(if public { "public" } else { "trusted" });
                    let entry = &w.agents.sessions[0];
                    (previous, entry.id.clone(), entry.persisted)
                });
                if saved {
                    // submit is synchronous up to enqueue; restore the editor and active
                    // session before any view renders. Normal approval handling is unchanged.
                    let draft = std::mem::take(&mut self.draft);
                    let picker = self.model_picker.take();
                    let model = self.model.clone();
                    self.draft.insert(None, &prompt);
                    self.send_turn(false, cx);
                    self.draft = draft;
                    self.model_picker = picker;
                    self.model = model;
                }
                owner.update(cx, |w, cx| {
                    w.agents.active = previous;
                    if !saved {
                        w.agents.sessions.retain(|s| s.id != id);
                    }
                    w.agents.drop_idle_bodies();
                    cx.notify();
                });
                anyhow::ensure!(
                    saved,
                    "Could not save a new chat; check workspace storage permissions"
                );
                anyhow::ensure!(
                    self.jobs.contains_key(&id),
                    "{}",
                    self.errors
                        .get(&id)
                        .map(String::as_str)
                        .unwrap_or("Could not start automation")
                );
                let mut rows = self.automations.rows.clone();
                rows[i].last_chat = Some(id);
                self.automations.save(rows)?;
            }
        }
        Ok(())
    }

    pub(super) fn automation_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        cx.stop_propagation();
        match event.keystroke.key.as_str() {
            "escape" => self.automations.open = false,
            "enter" if !event.keystroke.modifiers.shift => {
                self.automation_action(Action::Create, window, cx)
            }
            "tab" => self.automations.interval = (self.automations.interval + 1) % INTERVALS.len(),
            _ => {
                // Reuse the native editor's selection, paste, undo and Unicode handling.
                std::mem::swap(&mut self.draft, &mut self.automations.prompt);
                self.compose_key(event, window, cx);
                std::mem::swap(&mut self.draft, &mut self.automations.prompt);
            }
        }
        cx.notify();
    }

    pub(super) fn automation_panel(
        &self,
        w: &Workbench,
        c: AgentsColors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let state = &self.automations;
        let button = |name: &'static str, i: usize, label: &'static str| {
            div()
                .id((name, i))
                .role(Role::Button)
                .cursor_pointer()
                .rounded(px(5.))
                .px(px(9.))
                .py(px(4.))
                .bg(c.new_session_bg)
                .text_color(c.new_session_fg)
                .hover(move |b| b.bg(c.new_session_hover))
                .child(label)
        };
        let profile = self.routes.group_name(self.routes.untrusted_session(w.agents.active_id().unwrap_or_default()));
        let mut panel = div().id("automations-panel").w_full().max_w(px(640.)).max_h(gpui::relative(0.9))
            .overflow_y_scroll().p(px(20.)).rounded(px(SURFACE_RADIUS)).bg(c.window_bg)
            .border_1().border_color(c.border).text_color(c.foreground).text_size(px(13.)).line_height(px(20.))
            .on_click(|_, _, cx| cx.stop_propagation())
            .child(div().flex().items_center().justify_between()
                .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child("Automations"))
                .child(button("automation-close", 0, "Close · Esc").on_click(cx.listener(|this, _, _, cx| {
                    this.automations.open = false; cx.notify();
                }))))
            .child(div().my(px(10.)).text_color(c.description).child("Runs locally while this window is open. Each run starts a new chat. Open that chat to approve tool calls."));
        if location(w).is_none() || !trusted(w) {
            panel = panel.child(
                div()
                    .text_color(w.color("errorForeground"))
                    .child("Scheduling requires a trusted local workspace with storage."),
            );
        }
        let mut text = state.prompt.value.clone();
        let caret = text
            .char_indices()
            .nth(state.prompt.selection.1)
            .map_or(text.len(), |(i, _)| i);
        text.insert(caret, '▏');
        if state.prompt.value.is_empty() {
            text.push_str("Enter a recurring prompt…");
        }
        panel = panel
            .child(
                div()
                    .id("automation-prompt")
                    .bg(c.input)
                    .rounded(px(7.))
                    .p(px(10.))
                    .min_h(px(64.))
                    .border_1()
                    .border_color(c.primary_bg)
                    .child(text)
                    .on_click(cx.listener(|this, _, window, cx| window.focus(&this.focus, cx))),
            )
            .child(
                div()
                    .mt(px(10.))
                    .flex()
                    .flex_wrap()
                    .gap(px(5.))
                    .items_center()
                    .children(INTERVALS.iter().enumerate().map(|(i, &(_, label))| {
                        button("automation-interval", i, label)
                            .when(state.interval == i, |b| {
                                b.bg(c.active_selection_bg)
                                    .text_color(c.active_selection_fg)
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.automations.interval = i;
                                cx.notify();
                            }))
                    }))
                    .child(
                        button("automation-create", 0, "Create")
                            .bg(c.primary_bg)
                            .text_color(c.primary_fg)
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.automation_action(Action::Create, window, cx)
                            })),
                    ),
            )
            .child(div().my(px(8.)).text_color(c.description).child(format!(
                "{profile} profile · Enter to create · Shift+Enter for a new line"
            )));
        if let Some(error) = &state.error {
            panel = panel.child(
                div()
                    .text_color(w.color("errorForeground"))
                    .child(error.clone()),
            );
        }
        if state.rows.is_empty() {
            panel = panel.child(
                div()
                    .py(px(12.))
                    .text_color(c.description)
                    .child("No automations in this workspace."),
            );
        }
        for (i, row) in state.rows.iter().enumerate() {
            let profile = self.routes.group_name(row.public);
            let status = if row.enabled {
                format!(
                    "Next in {} min",
                    row.next.saturating_sub(now()).div_ceil(60)
                )
            } else {
                "Paused".into()
            };
            let mut item = div()
                .mt(px(10.))
                .pt(px(10.))
                .border_t_1()
                .border_color(c.border)
                .child(row.prompt.clone())
                .child(
                    div()
                        .text_color(c.description)
                        .child(format!("Every {} min · {profile} · {status}", row.minutes)),
                );
            if let Some(id) = &row.last_chat {
                if let Some(e) = self.errors.get(id) {
                    item = item.child(
                        div()
                            .text_color(w.color("errorForeground"))
                            .child(e.clone()),
                    );
                }
                let label = if self.jobs.contains_key(id) {
                    "Running · Open chat"
                } else {
                    "Open last chat"
                };
                let id = id.clone();
                item = item.child(button("automation-chat", i, label).on_click(cx.listener(
                    move |this, _, _, cx| {
                        let found = this
                            .workbench
                            .update(cx, |w, cx| {
                                let found = w.agents.active_id() == Some(id.as_str())
                                    || w.agents.select(&id);
                                cx.notify();
                                found
                            })
                            .unwrap_or(false);
                        if found {
                            this.automations.open = false;
                        } else {
                            this.automations.error = Some("Chat no longer available".into());
                        }
                        cx.notify();
                    },
                )));
            }
            let mut controls = div().mt(px(6.)).flex().gap(px(6.));
            for (key, label, action) in [
                ("automation-run", "Run now", Action::Run(i)),
                (
                    "automation-toggle",
                    if row.enabled { "Pause" } else { "Enable" },
                    Action::Toggle(i),
                ),
                ("automation-delete", "Delete", Action::Delete(i)),
            ] {
                controls = controls.child(button(key, i, label).on_click(cx.listener(
                    move |this, _, window, cx| this.automation_action(action, window, cx),
                )));
            }
            panel = panel.child(item.child(controls));
        }
        div()
            .id("automations-overlay")
            .absolute()
            .inset_0()
            .size_full()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000080))
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.automations.open = false;
                cx.notify();
            }))
            .child(panel)
            .into_any_element()
    }
}
