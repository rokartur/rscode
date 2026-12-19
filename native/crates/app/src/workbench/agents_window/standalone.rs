//! Chrome for the standalone native agent window, independent of the editor's part grid.
use super::*;
use crate::workbench::title_bar_style;
use gpui::MouseButton;

#[derive(Default)]
pub(super) struct Frame {
    press: title_bar_style::TitleBarPress,
    collapsed: bool,
}

impl AgentsWindow {
    fn export_markdown(&self, cx: &mut Context<Self>) {
        use crate::file_dialog::{FileDialog, show_save_dialog};
        let Some(owner) = self.workspace_owner.as_ref() else {
            return;
        };
        let agents = &owner.read(cx).agents;
        let Some(session) = agents.active_session() else {
            return;
        };
        let id = agents.active_id().unwrap_or_default().to_owned();
        let text = rscode_agent::session_actions::markdown(&session.title, &session.messages);
        let picked = show_save_dialog(
            FileDialog {
                title: Some("Export chat as Markdown".into()),
                default_path: Some(PathBuf::from("chat.md")),
                filters: vec![("Markdown".into(), vec!["md".into()])],
                ..Default::default()
            },
            cx,
        );
        cx.spawn(async move |weak, cx| {
            let Ok(Some(path)) = picked.await else { return };
            let result = cx
                .background_executor()
                .spawn(async move {
                    use std::io::Write;
                    let mut options = std::fs::OpenOptions::new();
                    options.create_new(true).write(true);
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::OpenOptionsExt;
                        options.mode(0o600);
                    }
                    options
                        .open(path)
                        .and_then(|mut f| f.write_all(text.as_bytes()))
                })
                .await;
            if let Err(err) = result {
                let _ = weak.update(cx, |this, cx| {
                    this.errors
                        .insert(id, format!("Export failed: {err}. Choose a new file."));
                    cx.notify();
                });
            }
        })
        .detach();
    }
}

impl Frame {
    pub(super) fn visible(&self, width: f32, rail_width: f32) -> bool {
        !self.collapsed && width >= rail_width + 340.
    }

    pub(super) fn toggle_collapsed(&mut self) {
        self.collapsed = !self.collapsed;
    }

    pub(super) fn title(
        &self,
        w: &Workbench,
        window: &Window,
        cx: &Context<AgentsWindow>,
        new_chat: &NewChatHandler,
        width: f32,
        rail_width: f32,
        active: Option<dock::Pane>,
    ) -> Div {
        let c = AgentsColors::from_workbench(w);
        let compact = f32::from(window.viewport_size().width) < 480.;
        let visible = self.visible(width, rail_width);
        let button = |id: &'static str, label: &'static str, icon: &'static str| {
            div()
                .id(id)
                .role(Role::Button)
                .aria_label(label)
                .tooltip(w.title_tooltip(label.to_owned()))
                .cursor_pointer()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(24.))
                .rounded(px(6.))
                .hover(move |d| {
                    d.bg(if id == "agent-close" {
                        gpui::rgb(0xc42b1c)
                    } else {
                        c.hover
                    })
                })
                .child(w.icon(icon, 16., 16., c.foreground))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        };
        let project = w
            .workspace()
            .and_then(|ws| {
                ws.file
                    .as_deref()
                    .and_then(|p| p.file_stem())
                    .map(|s| s.to_string_lossy().into_owned())
                    .or_else(|| ws.folders.first().map(|f| f.name.clone()))
            })
            .unwrap_or_else(|| "Open folder".to_owned());
        let create = new_chat.clone();
        let left = div()
            .flex()
            .h_full()
            .items_center()
            .flex_none()
            .gap(px(8.))
            .px(px(8.))
            .when(visible, |d| d.w(px(rail_width)))
            .child(
                div()
                    .id("agent-app-logo")
                    .role(Role::Button)
                    .aria_label("Toggle sessions")
                    .tooltip(w.title_tooltip("Toggle sessions".to_owned()))
                    .cursor_pointer()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(24.))
                    .rounded(px(6.))
                    .hover(move |d| d.bg(c.hover))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(gpui::img(w.app_logo.clone()).size(px(18.)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if width < rail_width + 340. {
                            this.history = Some(Default::default());
                            window.focus(&this.focus, cx);
                        } else {
                            this.frame.collapsed = !this.frame.collapsed;
                        }
                        cx.notify();
                    })),
            )
            .child(
                button("agent-projects", "Open or switch project", "folder-opened")
                    .when(visible, |d| {
                        d.w(px((rail_width - 52.).max(120.)))
                            .px(px(6.))
                            .gap(px(6.))
                            .text_size(px(12.))
                            .child(div().flex_1().min_w_0().truncate().child(project))
                            .child(w.icon("chevron-down", 12., 12., c.description))
                    })
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_projects(window, cx))),
            )
            .when(!visible && !compact, |d| {
                d.child(
                    button("agent-window-new", "New Agent", "edit")
                        .on_click(move |_, window, cx| create(window, cx)),
                )
            });
        let title = w
            .agents
            .active_session()
            .map(session_title)
            .unwrap_or_else(new_chat_label);
        let mut bar = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(35.))
            .bg(c.sidebar_bg)
            .text_color(c.foreground)
            .child(left)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .px(px(14.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(title),
            )
            .when(!visible && !w.agents.workspace_mode, |bar| {
                bar.child(button("agent-window-dashboard", "Dashboard", "dashboard")
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_dashboard(window, cx))))
            })
            .when(!visible, |bar| {
                bar.child(
                    button("agent-window-search", "Search chats", "search").on_click(cx.listener(
                        |this, _, window, cx| {
                            this.model_picker = None;
                            this.history = Some(Default::default());
                            window.focus(&this.focus, cx);
                            cx.notify();
                        },
                    )),
                )
            })
            .child(div().w(px(8.)));
        if !compact
            && w.agents
                .active_session()
                .is_some_and(|s| !s.messages.is_empty())
        {
            bar = bar.child(
                button("agents-export", "Export chat as Markdown", "export")
                    .on_click(cx.listener(|this, _, _, cx| this.export_markdown(cx))),
            );
        }
        for (pane, id, label, icon) in [
            (dock::Pane::Files, "agents-editor", "Toggle editor", "files"),
            (
                dock::Pane::Changes,
                "agents-changes",
                "Review changes",
                "diff",
            ),
            (
                dock::Pane::Terminal,
                "agents-shell",
                "Toggle terminal",
                "terminal",
            ),
        ] {
            bar = bar.child(
                button(id, label, icon)
                    .when(active == Some(pane), |d| d.bg(c.hover))
                    .on_click(
                        cx.listener(move |this, _, window, cx| this.toggle_pane(pane, window, cx)),
                    ),
            );
        }
        bar = bar.child(div().w(px(6.)));
        if title_bar_style::draws_window_frame(window) && !window.is_fullscreen() {
            let maximize = if window.is_maximized() {
                "chrome-restore"
            } else {
                "chrome-maximize"
            };
            bar = bar
                .child(
                    button("agent-minimize", "Minimize", "chrome-minimize")
                        .w(px(40.))
                        .h_full()
                        .on_click(|_, window, _| window.minimize_window()),
                )
                .child(
                    button("agent-maximize", "Maximize or restore", maximize)
                        .w(px(40.))
                        .h_full()
                        .on_click(|_, window, _| window.zoom_window()),
                )
                .child(
                    button("agent-close", "Close Agents window", "chrome-close")
                        .w(px(40.))
                        .h_full()
                        .on_click(cx.listener(|this, _, window, cx| {
                            if this.can_close(window, cx) {
                                window.remove_window();
                            }
                        })),
                );
            bar = title_bar_style::drag_region(bar, &self.press);
        }
        bar
    }
}
