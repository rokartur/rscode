use super::*;
use crate::input_box::{InputBox, Motion};

#[derive(Default)]
pub(super) struct History {
    input: InputBox,
    selected: usize,
    rename: Option<String>,
    error: Option<String>,
}

impl History {
    pub(super) fn rename(id: String, title: String) -> Self {
        let mut input = InputBox::new(title);
        input.select_all();
        Self {
            input,
            rename: Some(id),
            ..Default::default()
        }
    }

    fn matches(&self, w: &Workbench) -> Vec<usize> {
        let items: Vec<_> = w
            .agents
            .sessions
            .iter()
            .map(|entry| (entry.listing_title(), entry.preview.clone()))
            .collect();
        let ids: Vec<_> = w.agents.sessions.iter().map(|e| e.id.clone()).collect();
        let archived = self.input.value.split_whitespace().any(|t| t == "is:archived");
        let query = self
            .input
            .value
            .split_whitespace()
            .filter(|t| *t != "is:archived")
            .collect::<Vec<_>>()
            .join(" ");
        rscode_agent::session_filter::filter(&items, &ids, &query)
            .into_iter()
            .filter(|&i| w.agents.sessions[i].archived == archived)
            .collect()
    }
}

impl AgentsWindow {
    fn select_history(&mut self, id: &str, cx: &mut Context<Self>) {
        let _ = self.workbench.update(cx, |w, cx| {
            w.agents.select(id);
            cx.notify();
        });
        self.history = None;
        self.transcript_scroll.scroll_to_bottom();
        cx.notify();
    }

    pub(super) fn history_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(owner) = self.workbench.upgrade() else {
            return;
        };
        let Some(history) = self.history.as_mut() else {
            return;
        };
        let key = &event.keystroke;
        let ctrl = key.modifiers.control || key.modifiers.platform;
        history.error = None;
        match key.key.as_str() {
            "escape" => self.history = None,
            "up" => history.selected = history.selected.saturating_sub(1),
            "down" => history.selected = (history.selected + 1).min(history.matches(owner.read(cx)).len().saturating_sub(1)),
            "enter" => {
                if let Some(id) = history.rename.clone() {
                    let result = rscode_agent::session_actions::rename(&history.input.value).and_then(|title| {
                        owner.update(cx, |w, cx| {
                            if w.agents.running.get(&id).and_then(|e| e.upgrade()).is_some() {
                                return Err("Wait for this turn to finish".into());
                            }
                            if !w.agents.ensure_body(&id) && w.agents.root.is_some() {
                                return Err("Session no longer available".into());
                            }
                            let entry = w
                                .agents
                                .sessions
                                .iter_mut()
                                .find(|s| s.id == id)
                                .ok_or("Session no longer available")?;
                            entry.title = title.clone();
                            if let Some(session) = entry.body.as_mut() {
                                session.title = title.clone();
                            }
                            if let Some(root) = &w.agents.root {
                                let session = entry.body.clone().unwrap_or(Session {
                                    title: title.clone(),
                                    messages: Vec::new(),
                                });
                                rscode_agent::session::save(root, &id, &session).map_err(|e| e.to_string())?;
                                entry.persisted = true;
                                entry.body = Some(session);
                            }
                            entry.sync_meta_from_body();
                            w.agents.drop_idle_bodies();
                            cx.notify();
                            Ok(())
                        })
                    });
                    match result {
                        Ok(()) => self.history = None,
                        Err(e) => history.error = Some(e),
                    }
                } else if let Some(&index) = history.matches(owner.read(cx)).get(history.selected) {
                    let id = owner.read(cx).agents.sessions[index].id.clone();
                    self.select_history(&id, cx);
                }
            }
            "backspace" => {
                history.input.delete(Motion::Left);
                history.selected = 0;
            }
            "a" if ctrl => history.input.select_all(),
            _ => {
                let text = if ctrl && key.key == "v" {
                    cx.read_from_clipboard().and_then(|v| v.text())
                } else if !ctrl {
                    key.key_char.clone()
                } else {
                    None
                };
                if let Some(text) = text
                    && !text.chars().any(char::is_control)
                    && history.input.value.len() + text.len() < 512
                {
                    history.input.insert(None, &text);
                    history.selected = 0;
                }
            }
        }
        cx.notify();
    }

    pub(super) fn history_bar(&self, w: &Workbench, c: AgentsColors, cx: &Context<Self>) -> Div {
        let mut panel = div().flex().flex_col().gap(px(6.)).text_size(px(12.));
        let Some(history) = &self.history else {
            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(10.))
                .text_color(c.description)
                .child(
                    div()
                        .id("session-history")
                        .cursor_pointer()
                        .hover(move |d| d.text_color(c.foreground))
                        .child("Search chats")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.history = Some(History::default());
                            this.model_picker = None;
                            cx.notify();
                        })),
                );
            if let Some(session) = w.agents.active_session()
                && !session.messages.is_empty()
            {
                let title = session.title.clone();
                let id = w.agents.active.clone();
                row = row.child(
                    div()
                        .id("session-rename")
                        .cursor_pointer()
                        .hover(move |d| d.text_color(c.foreground))
                        .child("Rename")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let mut input = InputBox::new(title.clone());
                            input.select_all();
                            this.history = Some(History {
                                input,
                                rename: id.clone(),
                                ..Default::default()
                            });
                            cx.notify();
                        })),
                );
            }
            if let Some(index) = w.agents.active_index() {
                let id = w.agents.sessions[index].id.clone();
                let archived = w.agents.sessions[index].archived;
                row = row.child(
                    div()
                        .id("archive-chat")
                        .cursor_pointer()
                        .hover(move |d| d.text_color(c.foreground))
                        .child(if archived { "Restore" } else { "Archive" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            let result = this.workbench.update(cx, |w, cx| -> Result<(), String> {
                                if w.agents.running.get(&id).and_then(|e| e.upgrade()).is_some() {
                                    return Err("Wait for this turn to finish".into());
                                }
                                let Some(entry) = w.agents.sessions.iter_mut().find(|e| e.id == id) else {
                                    return Ok(());
                                };
                                if let Some(root) = &w.agents.root {
                                    rscode_agent::archive::set(root, &id, !archived).map_err(|e| e.to_string())?;
                                }
                                entry.archived = !archived;
                                if !archived {
                                    w.agents.active = w.agents.sessions.iter().find(|e| !e.archived).map(|e| e.id.clone());
                                    if let Some(active) = w.agents.active.clone() {
                                        let _ = w.agents.ensure_body(&active);
                                    }
                                    w.agents.drop_idle_bodies();
                                }
                                cx.notify();
                                Ok(())
                            });
                            if let Ok(Err(e)) = result {
                                this.errors.insert(id.clone(), e);
                            }
                            cx.notify();
                        })),
                );
            }
            if w.agents.sessions.iter().any(|e| e.archived) {
                row = row.child(
                    div()
                        .id("archived-chats")
                        .cursor_pointer()
                        .child("Archived")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.history = Some(History {
                                input: InputBox::new("is:archived ".into()),
                                ..Default::default()
                            });
                            cx.notify();
                        })),
                );
            }
            return panel.child(row);
        };
        let rename = history.rename.is_some();
        panel = panel
            .child(if rename {
                "Rename chat · Enter to save"
            } else {
                "Search chats · ↑ ↓ Enter · Esc to close"
            })
            .child(
                div()
                    .border_1()
                    .border_color(c.primary_bg)
                    .rounded(px(5.))
                    .p(px(7.))
                    .child(if history.input.value.is_empty() {
                        if rename {
                            "Chat title".to_owned()
                        } else {
                            "Title, prompt or is:untrusted".to_owned()
                        }
                    } else {
                        format!("{}│", history.input.value)
                    }),
            );
        if let Some(e) = &history.error {
            panel = panel.child(e.clone());
        }
        if rename {
            return panel;
        }
        let matches = history.matches(w);
        if matches.is_empty() {
            return panel.child("No matching chats");
        }
        let mut list = div().id("session-results").max_h(px(220.)).overflow_y_scroll();
        for (position, &index) in matches.iter().enumerate().skip(history.selected.saturating_sub(5)).take(50) {
            let entry = &w.agents.sessions[index];
            let id = entry.id.clone();
            let label = self.routes.group_name(self.routes.untrusted_session(&id));
            list = list.child(
                div()
                    .id(("history-item", index))
                    .cursor_pointer()
                    .p(px(6.))
                    .rounded(px(4.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .when(position == history.selected, |d| {
                        d.bg(c.active_selection_bg).text_color(c.active_selection_fg)
                    })
                    .hover(move |d| d.bg(c.hover))
                    .child(format!("{label}  ·  {}", entry.listing_title()))
                    .on_click(cx.listener(move |this, _, _, cx| this.select_history(&id, cx))),
            );
        }
        panel.child(list)
    }
}
