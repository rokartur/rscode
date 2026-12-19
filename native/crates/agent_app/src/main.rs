//! AgentRust binary: GPUI shell without RSCode workbench, extension host or `VSCODE_SRC`.
#![forbid(unsafe_code)]
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::path::PathBuf;

use gpui::{
    div, prelude::*, px, App, Bounds, Context, FontWeight, Render, TitlebarOptions, Window,
    WindowBounds, WindowOptions, rgb, size,
};
use gpui_platform::application;

struct AgentRustShell {
    folder: Option<PathBuf>,
}

impl AgentRustShell {
    fn new(folder: Option<PathBuf>, _window: &mut Window, _cx: &mut Context<Self>) -> Self {
        Self { folder }
    }
}

impl Render for AgentRustShell {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let folder = self
            .folder
            .as_ref()
            .map(|path| path.display().to_string())
            .unwrap_or_else(|| "Pass a project folder: agentrust /path/to/repo".into());
        div()
            .flex()
            .flex_col()
            .size_full()
            .p(px(24.))
            .gap(px(12.))
            .bg(rgb(0x1e1e1e))
            .text_color(rgb(0xcccccc))
            .child(
                div()
                    .text_size(px(22.))
                    .font_weight(FontWeight::BOLD)
                    .child("AgentRust"),
            )
            .child(div().child(format!("Phase 0 shell · v{}", env!("CARGO_PKG_VERSION"))))
            .child(div().child(folder))
            .child(
                div()
                    .text_color(rgb(0x888888))
                    .child("Agents UI ports from workbench/agents_window in later steps. No RSCode install required."),
            )
    }
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).is_some_and(|arg| arg == "cli") {
        return rscode_agent::cli::run(&args[2..]).map_err(anyhow::Error::msg);
    }
    if args.iter().any(|arg| matches!(arg.as_str(), "--version" | "-v" | "-V")) {
        println!("agentrust {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|arg| matches!(arg.as_str(), "--help" | "-h")) {
        println!(
            "Usage: agentrust [folder]\n\n\
             AgentRust desktop entry (Phase 0). Does not load RSCode or upstream/."
        );
        return Ok(());
    }
    let folder = args
        .get(1)
        .filter(|arg| !arg.starts_with('-'))
        .map(PathBuf::from);
    if let Some(path) = folder.as_ref().filter(|path| !path.is_dir()) {
        anyhow::bail!("not a directory: {}", path.display());
    }

    let application = application();
    application.run(move |cx: &mut App| {
        let folder = folder.clone();
        let bounds = Bounds::centered(None, size(px(960.), px(640.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some("AgentRust".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| AgentRustShell::new(folder.clone(), window, cx)),
        )
        .expect("open AgentRust window");
    });
    Ok(())
}