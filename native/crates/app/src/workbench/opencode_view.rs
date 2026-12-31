//! Native OpenCode AI agent view (port/notes.md, "OpenCode integration"): hosts an ACP (`opencode acp`)
//! chat session in the Secondary Side Bar or Panel, with streaming Markdown responses, tool-call cards,
//! permission prompts, `@file#Lstart-end` context chips, and integrated terminal quick-launch.

use std::path::{Path, PathBuf};

use futures::StreamExt;
use gpui::{
    ClickEvent, Context, Div, FocusHandle, InteractiveElement, IntoElement, ParentElement, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Task, Window, div,
    prelude::FluentBuilder, px,
};
use serde_json::json;

use super::Workbench;
use super::hover::HoverOptions;
use super::input_box_view::{InputId, InputLook, InputView};
use super::markdown_view::MarkdownStyle;
use super::panel::{NumberBadge, PanelView};
use super::part_view::CachedPart;
use crate::commands::Outcome;
use crate::input_box::InputBox;
use crate::opencode::{ConnectionState, ContextChip, MessageRole, OpenCodeClient, OpenCodeEvent, OpenCodeModel, SessionUpdate, build_prompt_blocks};

pub const OPENCODE_PANEL_ID: &str = "workbench.panel.opencode";
pub const OPENCODE_VIEW_ID: &str = "workbench.view.opencode";

pub struct OpenCodePanel {
    pub focus: FocusHandle,
    pub input_focus: FocusHandle,
    pub input: InputBox,
    pub input_view: InputView,
    pub scroll: ScrollHandle,
    pub model: OpenCodeModel,
    pub client: Option<OpenCodeClient>,
    event_task: Option<Task<()>>,
}

impl OpenCodePanel {
    pub fn new(cx: &mut gpui::App) -> Self {
        Self {
            focus: cx.focus_handle(),
            input_focus: cx.focus_handle(),
            input: InputBox::default(),
            input_view: InputView::default(),
            scroll: ScrollHandle::new(),
            model: OpenCodeModel::default(),
            client: None,
            event_task: None,
        }
    }
}

impl Workbench {
    pub(super) fn register_opencode_panel_view(&mut self) {
        self.register_panel_view(PanelView {
            id: OPENCODE_PANEL_ID,
            view_id: OPENCODE_VIEW_ID,
            title: "OpenCode",
            open: |workbench, window, cx| workbench.open_opencode_view(true, window, cx),
            render: |workbench, window, cx| workbench.opencode_panel_body(window, cx).into_any_element(),
            actions: |workbench, _window, cx| {
                let new_session = workbench.search_action("add", "opencode.newSession", true, cx);
                let terminal = workbench.search_action("terminal", "opencode.openTerminal", true, cx);
                let reconnect = workbench.search_action("refresh", "opencode.connect", true, cx);
                let clear = workbench.search_action("clear-all", "opencode.clear", true, cx);
                div()
                    .flex()
                    .items_center()
                    .child(workbench.action_bar_item(OPENCODE_VIEW_ID, "new-session", new_session, cx).debug_selector(|| "opencode-title-new".into()))
                    .child(workbench.action_bar_item(OPENCODE_VIEW_ID, "terminal", terminal, cx).debug_selector(|| "opencode-title-terminal".into()))
                    .child(workbench.action_bar_item(OPENCODE_VIEW_ID, "reconnect", reconnect, cx).debug_selector(|| "opencode-title-reconnect".into()))
                    .child(workbench.action_bar_item(OPENCODE_VIEW_ID, "clear", clear, cx).debug_selector(|| "opencode-title-clear".into()))
                    .into_any_element()
            },
            visible: |_| true,
            badge: |workbench| {
                let count = workbench.opencode.model.pending_permissions.len();
                (count > 0).then(|| NumberBadge {
                    number: count,
                    description: format!("{count} pending OpenCode permission request(s)"),
                })
            },
        });
    }

    pub(super) fn register_opencode_commands(&mut self) {
        self.commands.register("opencode.open", |workbench, _, window, cx| {
            workbench.open_opencode_view(true, window, cx);
            Outcome::done()
        });
        self.commands.register("opencode.connect", |workbench, _, window, cx| {
            workbench.open_opencode_view(true, window, cx);
            workbench.connect_opencode(cx);
            Outcome::done()
        });
        self.commands.register("opencode.newSession", |workbench, _, window, cx| {
            workbench.open_opencode_view(true, window, cx);
            workbench.new_opencode_session(cx);
            Outcome::done()
        });
        self.commands.register("opencode.cancel", |workbench, _, _, cx| {
            workbench.cancel_opencode_prompt(cx);
            Outcome::done()
        });
        self.commands.register("opencode.clear", |workbench, _, _, cx| {
            workbench.opencode.model.clear_conversation();
            workbench.notify_opencode_part(cx);
            Outcome::done()
        });
        self.commands.register("opencode.openTerminal", |workbench, _, window, cx| {
            workbench.open_opencode_in_terminal(window, cx);
            Outcome::done()
        });
        self.commands.register("opencode.addSelectionToChat", |workbench, _, window, cx| {
            workbench.add_selection_to_opencode(window, cx);
            Outcome::done()
        });
    }

    pub(crate) fn opencode_view_visible(&self) -> bool {
        self.panel_view_visible(OPENCODE_VIEW_ID)
    }

    pub(super) fn opencode_focused(&self, window: &Window) -> bool {
        self.opencode.focus.is_focused(window) || self.opencode.input_focus.is_focused(window)
    }

    fn notify_opencode_part(&self, cx: &mut Context<Self>) {
        let part = self.container_location(OPENCODE_PANEL_ID);
        self.notify_parts(&[CachedPart::Grid(part)], cx);
    }

    pub(super) fn open_opencode_view(&mut self, focus: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.open_panel_view(OPENCODE_PANEL_ID, cx);
        if focus {
            self.opencode.input_focus.focus(window, cx);
        }
        if self.opencode.model.state == ConnectionState::Disconnected && self.setting("opencode.autoConnect") != false {
            self.connect_opencode(cx);
        }
        self.notify_opencode_part(cx);
    }

    fn opencode_command_and_args(&self) -> (String, Vec<String>) {
        let command = self
            .setting("opencode.command")
            .as_str()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .unwrap_or("opencode")
            .to_owned();
        let args = self
            .setting("opencode.args")
            .as_array()
            .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect())
            .unwrap_or_default();
        (command, args)
    }

    fn opencode_cwd(&self) -> PathBuf {
        if let Some(folder) = self.workspace().and_then(|ws| ws.folders.first()) {
            return PathBuf::from(&folder.uri.path);
        }
        std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
    }

    pub(super) fn connect_opencode(&mut self, cx: &mut Context<Self>) {
        self.opencode.client = None;
        self.opencode.event_task = None;
        self.opencode.model.state = ConnectionState::Connecting;
        self.opencode.model.status_detail = Some("Starting opencode acp...".to_owned());
        self.opencode.model.session_id = None;
        self.opencode.model.streaming = false;
        self.opencode.model.last_stderr.clear();

        let (command, args) = self.opencode_command_and_args();
        let cwd = self.opencode_cwd();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<OpenCodeEvent>();

        match OpenCodeClient::spawn(&command, &args, &cwd, tx) {
            Ok(client) => {
                if let Err(err) = client.initialize() {
                    self.opencode.model.state = ConnectionState::Error;
                    self.opencode.model.status_detail = Some(err);
                    self.notify_opencode_part(cx);
                    return;
                }
                self.opencode.client = Some(client);
                self.opencode.event_task = Some(cx.spawn(async move |workbench, cx| {
                    while let Some(event) = rx.next().await {
                        let ok = workbench.update(cx, |workbench, cx| {
                            workbench.handle_opencode_event(event, cx);
                        });
                        if ok.is_err() {
                            break;
                        }
                    }
                }));
            }
            Err(err) => {
                self.opencode.model.state = ConnectionState::Error;
                self.opencode.model.status_detail = Some(err);
            }
        }
        self.notify_opencode_part(cx);
    }

    fn new_opencode_session(&mut self, cx: &mut Context<Self>) {
        self.opencode.model.clear_conversation();
        self.opencode.model.session_id = None;
        self.opencode.model.session_title = None;
        if let Some(client) = &self.opencode.client {
            let cwd = self.opencode_cwd();
            if let Err(err) = client.new_session(&cwd) {
                self.opencode.model.state = ConnectionState::Error;
                self.opencode.model.status_detail = Some(err);
            }
            self.notify_opencode_part(cx);
        } else {
            self.connect_opencode(cx);
        }
    }

    fn handle_opencode_event(&mut self, event: OpenCodeEvent, cx: &mut Context<Self>) {
        match event {
            OpenCodeEvent::Initialized => {
                self.opencode.model.status_detail = Some("Creating session...".to_owned());
                let cwd = self.opencode_cwd();
                if let Some(client) = &self.opencode.client
                    && let Err(err) = client.new_session(&cwd)
                {
                    self.opencode.model.state = ConnectionState::Error;
                    self.opencode.model.status_detail = Some(err);
                }
            }
            OpenCodeEvent::SessionReady { session_id, config_options } => {
                self.opencode.model.state = ConnectionState::Connected;
                self.opencode.model.session_id = Some(session_id);
                self.opencode.model.config_options = config_options;
                self.opencode.model.status_detail = None;
            }
            OpenCodeEvent::Update(update) => match update {
                SessionUpdate::AgentMessageChunk(chunk) => {
                    self.opencode.model.append_chunk(MessageRole::Assistant, &chunk);
                }
                SessionUpdate::AgentThoughtChunk(chunk) => {
                    self.opencode.model.append_chunk(MessageRole::Thought, &chunk);
                }
                SessionUpdate::UserMessageChunk(chunk) => {
                    self.opencode.model.append_chunk(MessageRole::User, &chunk);
                }
                SessionUpdate::ToolCall { id, title, kind, status, output } => {
                    self.opencode.model.upsert_tool_call(id, title, kind, status, output);
                }
                SessionUpdate::AvailableCommands(commands) => {
                    self.opencode.model.available_commands = commands;
                }
                SessionUpdate::ConfigOptions(options) => {
                    self.opencode.model.config_options = options;
                }
                SessionUpdate::SessionTitle(title) => {
                    self.opencode.model.session_title = Some(title);
                }
                SessionUpdate::RetryStatus(status) => {
                    self.opencode.model.retry_status = status;
                }
                SessionUpdate::Usage(usage) => {
                    self.opencode.model.usage = Some(usage);
                }
            },
            OpenCodeEvent::PermissionRequest(req) => {
                self.opencode.model.pending_permissions.push(req);
            }
            OpenCodeEvent::PromptFinished { stop_reason, error } => {
                self.opencode.model.streaming = false;
                self.opencode.model.retry_status = None;
                if let Some(err) = error {
                    self.opencode.model.messages.push(crate::opencode::OpenCodeMessage {
                        role: MessageRole::System,
                        text: format!("Prompt failed ({stop_reason}): {err}"),
                        chips: Vec::new(),
                    });
                }
            }
            OpenCodeEvent::RpcError { message, auth_required } => {
                self.opencode.model.streaming = false;
                if auth_required {
                    self.opencode.model.state = ConnectionState::Error;
                    self.opencode.model.status_detail = Some(format!("Authentication required: run `opencode auth login` in terminal ({message})"));
                } else {
                    self.opencode.model.messages.push(crate::opencode::OpenCodeMessage {
                        role: MessageRole::System,
                        text: message,
                        chips: Vec::new(),
                    });
                }
            }
            OpenCodeEvent::StderrLine(line) => {
                if self.opencode.model.last_stderr.len() >= 20 {
                    self.opencode.model.last_stderr.remove(0);
                }
                self.opencode.model.last_stderr.push(line);
            }
            OpenCodeEvent::Exited { code, error } => {
                self.opencode.client = None;
                self.opencode.model.streaming = false;
                if self.opencode.model.state != ConnectionState::Error {
                    self.opencode.model.state = ConnectionState::Disconnected;
                }
                if let Some(err) = error {
                    self.opencode.model.status_detail = Some(err);
                } else if self.opencode.model.status_detail.is_none() {
                    self.opencode.model.status_detail = Some(match code {
                        Some(code) => format!("OpenCode exited with status {code}"),
                        None => "OpenCode ACP process disconnected".to_owned(),
                    });
                }
            }
        }
        self.notify_opencode_part(cx);
    }

    pub(super) fn edit_opencode_prompt(&mut self, edit: impl FnOnce(&mut InputBox), cx: &mut Context<Self>) {
        edit(&mut self.opencode.input);
        self.notify_opencode_part(cx);
    }

    pub(super) fn submit_opencode_prompt(&mut self, cx: &mut Context<Self>) {
        let text = self.opencode.input.value().trim().to_owned();
        if text.is_empty() && self.opencode.model.chips.is_empty() {
            return;
        }
        if self.opencode.model.streaming {
            return;
        }
        let Some(session_id) = self.opencode.model.session_id.clone() else {
            self.connect_opencode(cx);
            return;
        };
        let chips = std::mem::take(&mut self.opencode.model.chips);
        let chip_labels: Vec<String> = chips.iter().map(ContextChip::label).collect();
        let blocks = build_prompt_blocks(&text, &chips);
        self.opencode.input.set_value(String::new());
        self.opencode.model.push_user_message(text, chip_labels);

        if let Some(client) = &self.opencode.client
            && let Err(err) = client.send_prompt(&session_id, blocks)
        {
            self.opencode.model.streaming = false;
            self.opencode.model.messages.push(crate::opencode::OpenCodeMessage {
                role: MessageRole::System,
                text: err,
                chips: Vec::new(),
            });
        }
        self.notify_opencode_part(cx);
    }

    fn cancel_opencode_prompt(&mut self, cx: &mut Context<Self>) {
        if let (Some(client), Some(session_id)) = (&self.opencode.client, self.opencode.model.session_id.as_deref()) {
            let _ = client.cancel(session_id);
        }
        self.opencode.model.streaming = false;
        self.notify_opencode_part(cx);
    }

    fn respond_opencode_permission(&mut self, index: usize, option_id: Option<String>, cx: &mut Context<Self>) {
        if index >= self.opencode.model.pending_permissions.len() {
            return;
        }
        let req = self.opencode.model.pending_permissions.remove(index);
        if let Some(client) = &self.opencode.client {
            let _ = client.respond_permission(req.request_id, option_id.as_deref());
        }
        self.notify_opencode_part(cx);
    }

    fn open_opencode_in_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (command, _) = self.opencode_command_and_args();
        self.create_terminal(None, false, window, cx);
        self.execute_command("workbench.action.terminal.sendSequence", vec![json!({ "text": format!("{command}\n") })], window, cx);
    }

    fn add_selection_to_opencode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(editor) = self.editors.active() else {
            self.open_opencode_view(true, window, cx);
            return;
        };
        let document = editor.document();
        let uri = document.uri.clone();
        let path = if document.scheme == "file" {
            crate::quick_input::path_label(Path::new(&document.path), self.workspace())
        } else {
            document.path.clone()
        };
        let selection = editor.selections.first().copied();
        let (start_line, end_line, snippet) = match selection {
            Some(sel) if !sel.is_empty() => {
                let start = sel.start();
                let end = sel.end();
                let text = extract_selected_lines(&document.lines, start.line, start.column, end.line, end.column);
                (Some(start.line + 1), Some(end.line + 1), Some(text))
            }
            Some(sel) => {
                let pos = sel.start();
                (Some(pos.line + 1), None, None)
            }
            None => (None, None, None),
        };
        self.opencode.model.add_chip(ContextChip {
            path,
            uri,
            start_line,
            end_line,
            text: snippet,
        });
        self.open_opencode_view(true, window, cx);
    }

    fn opencode_panel_body(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> Div {
        let foreground = self.color("foreground");
        let muted = self.color("descriptionForeground");
        let border = self.color("panel.border");
        let surface = self.color("editorWidget.background");
        let badge_bg = self.color("badge.background");
        let badge_fg = self.color("badge.foreground");
        let button_bg = self.color("button.background");
        let button_fg = self.color("button.foreground");
        let secondary_bg = self.color("button.secondaryBackground");
        let secondary_fg = self.color("button.secondaryForeground");
        let error_fg = self.color("errorForeground");

        let (status_label, status_color) = match self.opencode.model.state {
            ConnectionState::Connected => ("Connected", self.color("testing.iconPassed")),
            ConnectionState::Connecting => ("Connecting", self.color("charts.yellow")),
            ConnectionState::Disconnected => ("Disconnected", muted),
            ConnectionState::Error => ("Error", error_fg),
        };

        let model_label = self.opencode.model.current_model_label().unwrap_or("Default model").to_owned();
        let usage_label = self.opencode.model.usage.as_ref().map(|u| {
            let cost = u.cost_usd.map(|c| format!(" · ${c:.3}")).unwrap_or_default();
            format!("{} tok{}", u.used, cost)
        });

        let header = div()
            .px(px(10.))
            .py(px(6.))
            .border_b_1()
            .border_color(border)
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(div().size(px(8.)).rounded_full().bg(status_color))
                    .child(div().text_size(px(12.)).text_color(foreground).child(status_label))
                    .child(div().text_size(px(11.)).text_color(muted).child(format!("· {model_label}"))),
            )
            .when_some(usage_label, |el, label| {
                el.child(div().text_size(px(11.)).text_color(muted).child(label))
            });

        let messages_count = self.opencode.model.messages.len();
        let tool_calls = self.opencode.model.tool_calls.clone();
        let pending_permissions = self.opencode.model.pending_permissions.clone();
        let chips = self.opencode.model.chips.clone();
        let state = self.opencode.model.state;
        let status_detail = self.opencode.model.status_detail.clone();
        let retry_status = self.opencode.model.retry_status.clone();
        let streaming = self.opencode.model.streaming;
        let has_active_editor = self.editors.active().is_some();

        let mut content = div().flex().flex_col().gap(px(8.)).p(px(10.));

        if messages_count == 0 && tool_calls.is_empty() {
            let empty_title = match state {
                ConnectionState::Connected => "OpenCode is ready",
                ConnectionState::Connecting => "Connecting to OpenCode...",
                ConnectionState::Disconnected => "OpenCode is disconnected",
                ConnectionState::Error => "Could not start OpenCode",
            };
            let detail = status_detail.unwrap_or_else(|| "Ask a question, attach code with Add File/Selection, or launch the OpenCode TUI in a terminal.".to_owned());
            content = content.child(
                div()
                    .p(px(12.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(border)
                    .bg(surface)
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(13.)).text_color(foreground).child(empty_title))
                    .child(div().text_size(px(12.)).text_color(if state == ConnectionState::Error { error_fg } else { muted }).child(detail))
                    .when(state != ConnectionState::Connected, |card| {
                        card.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(
                                    div()
                                        .id("opencode-connect-btn")
                                        .role(Role::Button)
                                        .aria_label("Connect OpenCode")
                                        .px(px(10.))
                                        .py(px(4.))
                                        .rounded(px(4.))
                                        .bg(button_bg)
                                        .text_color(button_fg)
                                        .text_size(px(12.))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|workbench, _: &ClickEvent, window, cx| {
                                            workbench.execute_command("opencode.connect", Vec::new(), window, cx);
                                        }))
                                        .child("Connect"),
                                )
                                .child(
                                    div()
                                        .id("opencode-terminal-btn")
                                        .role(Role::Button)
                                        .aria_label("Open OpenCode in Terminal")
                                        .px(px(10.))
                                        .py(px(4.))
                                        .rounded(px(4.))
                                        .bg(secondary_bg)
                                        .text_color(secondary_fg)
                                        .text_size(px(12.))
                                        .cursor_pointer()
                                        .on_click(cx.listener(|workbench, _: &ClickEvent, window, cx| {
                                            workbench.execute_command("opencode.openTerminal", Vec::new(), window, cx);
                                        }))
                                        .child("Open in Terminal"),
                                ),
                        )
                    }),
            );
        }

        for (idx, msg) in self.opencode.model.messages.iter().enumerate() {
            let (role_label, card_bg) = match msg.role {
                MessageRole::User => ("You", surface),
                MessageRole::Assistant => ("OpenCode", self.color("sideBar.background")),
                MessageRole::Thought => ("Thinking", self.color("sideBar.background")),
                MessageRole::System => ("System", surface),
            };
            let mut card = div()
                .id(("opencode-msg", idx))
                .role(Role::Group)
                .aria_label(format!("{role_label} message"))
                .p(px(10.))
                .rounded(px(6.))
                .border_1()
                .border_color(border)
                .bg(card_bg)
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().text_size(px(11.)).text_color(muted).child(role_label));

            if !msg.chips.is_empty() {
                let mut chip_row = div().flex().flex_wrap().gap(px(4.));
                for label in &msg.chips {
                    chip_row = chip_row.child(
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(badge_bg)
                            .text_color(badge_fg)
                            .text_size(px(11.))
                            .child(label.clone()),
                    );
                }
                card = card.child(chip_row);
            }

            if msg.role == MessageRole::Assistant {
                let blocks = crate::markdown::parse(&msg.text);
                let style = MarkdownStyle {
                    font_size: 13.,
                    line_height: 19.,
                    foreground,
                    link_foreground: self.color("textLink.foreground"),
                    action_handler: None,
                    code_foreground: Some(self.color("textPreformat.foreground")),
                    code_background: Some(self.color("textCodeBlock.background")),
                    selectable: true,
                    code_font: None,
                };
                card = card.child(self.markdown_blocks(&format!("opencode-md-{idx}"), &blocks, style, "markdown", cx));
            } else {
                card = card.child(
                    div()
                        .text_size(px(13.))
                        .text_color(if msg.role == MessageRole::Thought { muted } else { foreground })
                        .child(msg.text.clone()),
                );
            }
            content = content.child(card);
        }

        for (idx, call) in tool_calls.iter().enumerate() {
            let mut card = div()
                .id(("opencode-tool", idx))
                .role(Role::Group)
                .aria_label(format!("Tool call {}", call.title))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(4.))
                .border_1()
                .border_color(border)
                .bg(surface)
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(px(8.))
                        .child(div().text_size(px(12.)).text_color(foreground).child(call.title.clone()))
                        .child(div().text_size(px(11.)).text_color(muted).child(call.status.clone())),
                );
            if let Some(output) = &call.output {
                let preview: String = output.chars().take(280).collect();
                card = card.child(div().text_size(px(11.)).text_color(muted).child(preview));
            }
            content = content.child(card);
        }

        for (idx, perm) in pending_permissions.iter().enumerate() {
            let mut buttons = div().flex().flex_wrap().gap(px(6.));
            for (opt_idx, opt) in perm.options.iter().enumerate() {
                let option_id = opt.option_id.clone();
                let is_reject = opt.kind.contains("reject");
                buttons = buttons.child(
                    div()
                        .id(("opencode-perm-opt", idx * 16 + opt_idx))
                        .role(Role::Button)
                        .aria_label(opt.name.clone())
                        .px(px(8.))
                        .py(px(4.))
                        .rounded(px(4.))
                        .bg(if is_reject { secondary_bg } else { button_bg })
                        .text_color(if is_reject { secondary_fg } else { button_fg })
                        .text_size(px(12.))
                        .cursor_pointer()
                        .on_click(cx.listener(move |workbench, _: &ClickEvent, _, cx| {
                            workbench.respond_opencode_permission(idx, Some(option_id.clone()), cx);
                        }))
                        .child(opt.name.clone()),
                );
            }
            content = content.child(
                div()
                    .id(("opencode-perm", idx))
                    .role(Role::Group)
                    .aria_label(format!("Permission request: {}", perm.title))
                    .p(px(10.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(self.color("focusBorder"))
                    .bg(surface)
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(div().text_size(px(12.)).text_color(foreground).child(format!("Permission required: {}", perm.title)))
                    .child(buttons),
            );
        }

        if let Some(retry) = retry_status {
            content = content.child(div().text_size(px(11.)).text_color(muted).child(retry));
        }

        let scroll_area = self.scrollable(
            "opencode-messages",
            Some(&self.opencode.scroll),
            div().id("opencode-messages-scroll").flex_1().min_h_0().overflow_y_scroll().child(content),
            cx,
        );

        let chips_bar = div()
            .px(px(10.))
            .pt(px(6.))
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .when(has_active_editor, |bar| {
                bar.child(
                    div()
                        .id("opencode-add-context")
                        .role(Role::Button)
                        .aria_label("Add current file or selection to OpenCode")
                        .px(px(6.))
                        .py(px(2.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(border)
                        .text_size(px(11.))
                        .text_color(muted)
                        .cursor_pointer()
                        .on_click(cx.listener(|workbench, _: &ClickEvent, window, cx| {
                            workbench.execute_command("opencode.addSelectionToChat", Vec::new(), window, cx);
                        }))
                        .child("+ Add Selection"),
                )
            })
            .children(chips.into_iter().enumerate().map(|(idx, chip)| {
                let label = chip.label();
                div()
                    .id(("opencode-chip", idx))
                    .role(Role::Button)
                    .aria_label(format!("Remove context {label}"))
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(4.))
                    .bg(badge_bg)
                    .text_color(badge_fg)
                    .text_size(px(11.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |workbench, _: &ClickEvent, _, cx| {
                        workbench.opencode.model.remove_chip(idx);
                        workbench.notify_opencode_part(cx);
                    }))
                    .child(format!("{label} ×"))
            }));

        let focused = self.opencode.input_focus.is_focused(_window);
        let input_box = div()
            .flex_1()
            .min_w_0()
            .px(px(8.))
            .py(px(6.))
            .rounded(px(4.))
            .border_1()
            .border_color(if focused { self.color("focusBorder") } else { border })
            .bg(self.color("input.background"))
            .child(self.input_text(
                InputId::OpenCodePrompt,
                InputLook {
                    password: false,
                    placeholder: Some(SharedString::from("Ask OpenCode... (Enter to send)")),
                    focused,
                },
                cx,
            ));

        let action_button = if streaming {
            div()
                .id("opencode-stop-btn")
                .role(Role::Button)
                .aria_label("Cancel OpenCode prompt")
                .px(px(10.))
                .py(px(6.))
                .rounded(px(4.))
                .bg(secondary_bg)
                .text_color(secondary_fg)
                .text_size(px(12.))
                .cursor_pointer()
                .on_click(cx.listener(|workbench, _: &ClickEvent, window, cx| {
                    workbench.execute_command("opencode.cancel", Vec::new(), window, cx);
                }))
                .child("Stop")
        } else {
            div()
                .id("opencode-send-btn")
                .role(Role::Button)
                .aria_label("Send prompt to OpenCode")
                .px(px(10.))
                .py(px(6.))
                .rounded(px(4.))
                .bg(button_bg)
                .text_color(button_fg)
                .text_size(px(12.))
                .cursor_pointer()
                .on_click(cx.listener(|workbench, _: &ClickEvent, _, cx| {
                    workbench.submit_opencode_prompt(cx);
                }))
                .child("Send")
        };

        let composer = div()
            .border_t_1()
            .border_color(border)
            .flex()
            .flex_col()
            .child(chips_bar)
            .child(
                div()
                    .p(px(10.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(input_box)
                    .child(action_button),
            );

        div()
            .id("opencode-view")
            .track_focus(&self.opencode.focus)
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .child(header)
            .child(scroll_area)
            .child(composer)
    }
}

fn extract_selected_lines(lines: &[String], start_line: usize, start_col: usize, end_line: usize, end_col: usize) -> String {
    if lines.is_empty() || start_line >= lines.len() {
        return String::new();
    }
    let last = end_line.min(lines.len().saturating_sub(1));
    let mut out = String::new();
    for (idx, line) in lines.iter().enumerate().take(last + 1).skip(start_line) {
        if idx > start_line {
            out.push('\n');
        }
        let from = if idx == start_line { start_col } else { 0 };
        let to = if idx == last { end_col } else { line.chars().count() };
        let slice: String = line.chars().skip(from).take(to.saturating_sub(from)).collect();
        out.push_str(&slice);
    }
    out
}
