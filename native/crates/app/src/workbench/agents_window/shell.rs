//! A local terminal owned by the Agents window, not the IDE's terminal service.
use super::super::terminal_view::grid::{self, CellMetrics, Look};
use super::*;
use crate::terminal::{
    self, ShellLaunchConfig, TerminalInstance,
    colors::TerminalColors,
    keys::{self, KeyResult},
    pty::PtyEvent,
};
use futures::StreamExt;
use ghostty_vt::{Scroll, SelectionType, TermMode};
use gpui::{Bounds, MouseButton, Pixels};

mod ime;

fn safe_paste(text: &str) -> bool {
    text.len() <= 256 * 1024
        && !text
            .chars()
            .any(|ch| ch.is_control() && !matches!(ch, '\n' | '\r' | '\t'))
}

#[derive(Default)]
pub(super) struct State {
    focus: Option<FocusHandle>,
    instance: Option<TerminalInstance>,
    reader: Option<gpui::Task<()>>,
    trust: Option<Subscription>,
    wheel: f32,
    grid: Option<(Bounds<Pixels>, CellMetrics)>,
    selecting: bool,
    pending: Option<String>,
    blur: Option<Subscription>,
    generation: u64,
}

impl State {
    fn matches(&self, w: &Workbench) -> bool {
        self.instance
            .as_ref()
            .is_some_and(|t| interaction::trusted_root(w).as_ref() == Some(&t.launch.cwd))
    }

    fn stop(&mut self) {
        self.reader = None;
        if let Some(mut instance) = self.instance.take() {
            instance.kill();
        }
        self.wheel = 0.;
        self.grid = None;
        self.clear_interaction();
    }

    fn clear_interaction(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.pending = None;
        self.selecting = false;
    }
}

impl AgentsWindow {
    pub(super) fn open_shell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let focus = self.shell.focus.get_or_insert_with(|| cx.focus_handle());
        self.shell.blur = Some(cx.on_blur(focus, window, |this, _, cx| {
            this.shell.clear_interaction();
            cx.notify();
        }));
        window.focus(focus, cx);
        cx.notify();
        let Some(owner) = self.workspace_owner.clone() else {
            return;
        };
        let w = owner.read(cx);
        if self.shell.matches(w) {
            return;
        }
        self.shell.stop();
        let Some(cwd) = interaction::trusted_root(w) else {
            return;
        };
        let config = w.terminal_config();
        // No workspace profile arguments, integration scripts, initial text or auto-replies.
        let env =
            terminal::create_environment(std::env::vars(), &[], &crate::VERSION, "en", "auto");
        let launch = ShellLaunchConfig {
            executable: terminal::profiles::system_shell(&env).into(),
            cwd,
            env,
            ..Default::default()
        };
        let (instance, events) = TerminalInstance::new(1, launch, 80, 24, config);
        self.shell.instance = Some(instance);
        self.shell.trust = Some(cx.observe(&owner, |this, owner, cx| {
            if !this.shell.matches(owner.read(cx)) {
                this.shell.stop();
                cx.notify();
            }
        }));
        let Some(mut receiver) = events else { return };
        // The reader holds only a weak view. Dropping State cancels it and drops the PTY.
        self.shell.reader = Some(cx.spawn(async move |weak, cx| {
            while let Some(first) = receiver.events.next().await {
                let keep = weak.update(cx, |this, cx| {
                    let Some(owner) = &this.workspace_owner else {
                        return false;
                    };
                    let w = owner.read(cx);
                    if !this.shell.matches(w) {
                        this.shell.stop();
                        cx.notify();
                        return false;
                    }
                    let colors = TerminalColors::new(&w.theme);
                    let Some(t) = this.shell.instance.as_mut() else {
                        return false;
                    };
                    cx.notify();
                    for event in std::iter::once(first)
                        .chain(std::iter::from_fn(|| receiver.events.try_recv().ok()))
                        .take(32)
                    {
                        match event {
                            PtyEvent::Data(bytes) => {
                                t.process(&bytes, &colors);
                                receiver.flow.ack(bytes.len());
                                // Don't honor shell requests to read/write the system clipboard.
                                t.clipboard_loads.clear();
                                t.clipboard_requests.clear();
                                t.osc99_sequences.clear();
                            }
                            PtyEvent::Exit(code) => {
                                t.exited(code);
                                this.shell.clear_interaction();
                                return false;
                            }
                        }
                    }
                    true
                });
                if !matches!(keep, Ok(true)) {
                    break;
                }
                cx.background_executor()
                    .timer(std::time::Duration::from_millis(4))
                    .await;
            }
        }));
    }

    fn shell_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        if !self
            .shell
            .focus
            .as_ref()
            .is_some_and(|f| f.is_focused(window))
        {
            return;
        }
        let Some(owner) = &self.workspace_owner else {
            return;
        };
        if !self.shell.matches(owner.read(cx)) {
            self.shell.stop();
            cx.notify();
            return;
        }
        let Some(t) = self.shell.instance.as_mut() else {
            return;
        };
        if t.exit_code.is_some() || t.spawn_error.is_some() {
            return;
        }
        let key = &event.keystroke;
        if self.shell.pending.is_some() {
            if key.key == "escape" {
                self.shell.pending = None;
                cx.notify();
            }
            return;
        }
        if (key.modifiers.control && key.modifiers.shift || key.modifiers.platform)
            && !key.modifiers.alt
        {
            match key.key.as_str() {
                "c" | "C" => {
                    if let Some(text) = t.selection_text() {
                        cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    }
                    return;
                }
                "v" | "V" => {
                    if let Some(text) = cx
                        .read_from_clipboard()
                        .and_then(|item| item.text())
                        .filter(|s| safe_paste(s))
                    {
                        if text.contains(['\r', '\n', '\t']) {
                            self.shell.pending = Some(text);
                        } else {
                            t.paste(&text, false);
                        }
                        cx.notify();
                    }
                    return;
                }
                _ => {}
            }
        }
        let app_cursor = t.term.mode().contains(TermMode::APP_CURSOR);
        match keys::evaluate(&event.keystroke, app_cursor, false) {
            KeyResult::Send(data) => t.input(&data),
            KeyResult::PageUp => t.scroll(Scroll::PageUp),
            KeyResult::PageDown => t.scroll(Scroll::PageDown),
            KeyResult::SelectAll => t.select_all(),
            KeyResult::None => return,
        }
        cx.notify();
    }

    pub(super) fn render_shell(
        &self,
        w: &Workbench,
        c: AgentsColors,
        cx: &Context<Self>,
    ) -> AnyElement {
        let mut pane = div()
            .id("agents-terminal")
            .size_full()
            .flex()
            .flex_col()
            .overflow_hidden()
            .bg(c.window_bg)
            .text_color(c.foreground)
            .text_size(px(13.))
            .on_key_down(cx.listener(Self::shell_key));
        if let Some(focus) = self.shell.focus.clone() {
            pane = pane.track_focus(&focus).on_mouse_down(
                gpui::MouseButton::Left,
                move |_, window, cx| {
                    cx.stop_propagation();
                    window.focus(&focus, cx);
                },
            );
        }
        if self.workspace_owner.is_none() || interaction::trusted_root(w).is_none() {
            return pane
                .p(px(16.))
                .child("Open a trusted local folder in the Agents window to use the terminal.")
                .into_any_element();
        }
        let instance = self
            .shell
            .instance
            .as_ref()
            .filter(|_| self.shell.matches(w));
        let mut header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(14.))
            .h(px(36.))
            .flex_none()
            .border_b_1()
            .border_color(c.stroke())
            .child("Terminal");
        if let Some(t) = instance {
            let status = match t.exit_code {
                Some(Some(code)) => format!("Exited with code {code}"),
                Some(None) => "Process ended".to_owned(),
                None => format!(
                    "{} · {}",
                    t.launch.executable.display(),
                    t.launch.cwd.display()
                ),
            };
            header = header.child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(c.description)
                    .child(status),
            );
        }
        let running = instance.is_some_and(|t| t.exit_code.is_none() && t.spawn_error.is_none());
        header = header.child(
            div()
                .id("agents-terminal-toggle")
                .cursor_pointer()
                .rounded(px(4.))
                .px(px(8.))
                .py(px(4.))
                .hover(move |d| d.bg(c.hover))
                .child(if running {
                    "End session"
                } else {
                    "Start shell"
                })
                .on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.shell.stop();
                    if !running {
                        this.open_shell(window, cx);
                    }
                    cx.notify();
                })),
        );
        pane = pane.child(header);
        if let Some(text) = &self.shell.pending {
            let generation = self.shell.generation;
            let mut warning = div()
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(8.))
                .bg(c.sidebar_bg)
                .child(div().flex_1().min_w_0().truncate().child(format!(
                    "Paste may run commands: {:?}",
                    text.chars().take(100).collect::<String>()
                )));
            for (label, accept) in [("Paste", true), ("Cancel", false)] {
                warning = warning.child(div().id(label).cursor_pointer().child(label).on_click(
                    cx.listener(move |this, _, window, cx| {
                        if generation != this.shell.generation {
                            return;
                        }
                        if let Some(text) = this.shell.pending.take()
                            && accept
                            && this
                                .shell
                                .focus
                                .as_ref()
                                .is_some_and(|f| f.is_focused(window))
                            && this
                                .workspace_owner
                                .as_ref()
                                .is_some_and(|owner| this.shell.matches(owner.read(cx)))
                            && let Some(t) = this.shell.instance.as_mut()
                        {
                            t.paste(&text, false);
                        }
                        cx.notify();
                    }),
                ));
            }
            pane = pane.child(warning);
        }
        let Some(t) = instance else {
            return pane.into_any_element();
        };
        if let Some(error) = &t.spawn_error {
            return pane
                .child(div().p(px(14.)).child(error.clone()))
                .into_any_element();
        }
        let entity = cx.entity();
        let colors = TerminalColors::new(&w.theme);
        pane.bg(colors.background)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    let Some((bounds, metrics)) = &this.shell.grid else {
                        return;
                    };
                    if !bounds.contains(&event.position) {
                        return;
                    }
                    if let Some(t) = this.shell.instance.as_mut() {
                        let (row, col, side) = grid::cell_at(*bounds, event.position, t, metrics);
                        let kind = match event.click_count {
                            2 => SelectionType::Semantic,
                            3.. => SelectionType::Lines,
                            _ => SelectionType::Simple,
                        };
                        t.start_selection(kind, row, col, side);
                        this.shell.selecting = true;
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &gpui::MouseMoveEvent, _, cx| {
                if this.shell.selecting
                    && event.pressed_button == Some(MouseButton::Left)
                    && let Some((bounds, metrics)) = &this.shell.grid
                    && let Some(t) = this.shell.instance.as_mut()
                {
                    let (row, col, side) = grid::cell_at(*bounds, event.position, t, metrics);
                    t.extend_selection(row, col, side);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| this.shell.selecting = false),
            )
            .on_scroll(cx.listener(|this, event: &gpui::ScrollEvent, _, cx| {
                cx.stop_propagation();
                if let Some(t) = this.shell.instance.as_mut() {
                    let height = t.cell_size.1.max(1.);
                    this.shell.wheel += f32::from(event.delta.pixel_delta(px(height)).y) / height;
                    let lines = this.shell.wheel.trunc() as i32;
                    if lines != 0 {
                        this.shell.wheel -= lines as f32;
                        t.scroll(Scroll::Delta(lines));
                        cx.notify();
                    }
                }
            }))
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        entity.update(cx, |this, cx| {
                            let Some(t) = this.shell.instance.as_mut() else {
                                return;
                            };
                            let metrics = CellMetrics::measure(
                                window,
                                "monospace".into(),
                                None,
                                14.,
                                1.15,
                                0.,
                                FontWeight::NORMAL,
                                FontWeight::BOLD,
                            );
                            let (cols, rows) = metrics.grid_size(
                                f32::from(bounds.size.width) - grid::GUTTER - 8.,
                                f32::from(bounds.size.height) - 16.,
                            );
                            this.shell.grid = Some((bounds, metrics.clone()));
                            t.cell_size = (metrics.cell_width, metrics.cell_height);
                            t.grid_top = 8.;
                            t.resize(cols, rows);
                            if let Some(focus) = &this.shell.focus
                                && focus.is_focused(window)
                                && this.shell.pending.is_none()
                                && t.exit_code.is_none()
                            {
                                let handler = ime::Commit::new(
                                    cx.weak_entity(),
                                    this.shell.generation,
                                    t,
                                    bounds,
                                );
                                window.handle_input(focus, handler, cx);
                            }
                            let look = Look {
                                colors: &colors,
                                metrics: &metrics,
                                focused: this
                                    .shell
                                    .focus
                                    .as_ref()
                                    .is_some_and(|f| f.is_focused(window)),
                                cursor_initialized: t.exit_code.is_none(),
                                cursor_blink_off: false,
                                cursor_inactive_style: "outline",
                                cursor_width: 1.,
                                minimum_contrast_ratio: 4.5,
                                custom_glyphs: true,
                                draw_bold_text_in_bright_colors: true,
                                scrollbar_width: 0.,
                                hovered: false,
                                scrollbar_slider: c.description,
                                overview_ruler: None,
                                link_underline: &[],
                                find_matches: &[],
                                find_current: None,
                                find_match: c.hover,
                                find_highlight: c.hover,
                            };
                            window
                                .with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
                                    grid::paint(bounds, t, &look, window)
                                });
                        });
                    },
                )
                .flex_1()
                .min_h_0()
                .w_full(),
            )
            .into_any_element()
    }
}
