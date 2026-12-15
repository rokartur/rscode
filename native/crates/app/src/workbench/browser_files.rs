//! The browser build's own pieces of the workbench: its files are kept in the browser's storage (web_storage.rs),
//! Save to Device hands one to the phone, and the status bar switches the display language.

use std::time::Duration;

use gpui::{ClickEvent, Context, Div, Rgba, Stateful, div, prelude::*};

use super::Workbench;
use super::hover::{HoverContent, HoverOptions};
use crate::commands::Outcome;
use crate::web_storage;

/// How often the files folder is compared with the storage.
const STORE_INTERVAL: Duration = Duration::from_secs(2);

/// The browser build's bindings are the ones that name Control. On an Apple keyboard the shortcut modifier is Command:
/// its keystroke is read as Control's, so Command+Z undoes. Copy, cut and paste are left to the browser's own
/// clipboard events, which the editor already takes.
pub(super) fn apple_keystroke(keystroke: &gpui::Keystroke) -> Option<gpui::Keystroke> {
    let modifiers = keystroke.modifiers;
    if !web_storage::is_apple() || !modifiers.platform || modifiers.control || matches!(keystroke.key.as_str(), "c" | "x" | "v") {
        return None;
    }
    let mut mapped = keystroke.clone();
    mapped.modifiers.platform = false;
    mapped.modifiers.control = true;
    Some(mapped)
}

impl Workbench {
    pub(super) fn register_browser_file_actions(&mut self, cx: &mut Context<Self>) {
        self.commands.register("workbench.action.files.saveToDevice", |workbench, _, window, cx| {
            let Some((scheme, path)) = workbench.editors.active().map(|editor| (editor.document().scheme.clone(), editor.document().path.clone())) else { return Outcome::done() };
            // A file that was never saved has no bytes in the tree: Save As names it, and downloads it.
            if scheme != "file" {
                return workbench.execute_command("workbench.action.files.saveAs", Vec::new(), window, cx);
            }
            match web_storage::share_file(&path) {
                Ok(()) => Outcome::done(),
                Err(error) => Outcome::error(error.to_string()),
            }
        });
        // The tree has no file watcher in the browser: the Explorer reads the folder again when a file came or went.
        cx.spawn(async move |workbench, cx| {
            // On a phone the side bar would take half the screen: it closes once the first frame laid the parts out,
            // and the activity bar opens it.
            if web_storage::is_narrow() {
                cx.background_executor().timer(Duration::from_millis(100)).await;
                let _ = workbench.update(cx, |workbench, cx| workbench.set_part_hidden(super::layout::Part::SideBar, true, cx));
            }
            web_storage::watch_storage();
            loop {
                cx.background_executor().timer(STORE_INTERVAL).await;
                // A write the browser refused (a full quota, private browsing): the file is only in the page.
                if let Some(failure) = web_storage::take_failure() {
                    let told = workbench.update(cx, |workbench, cx| {
                        workbench.notify_error(failure);
                        cx.notify();
                    });
                    if told.is_err() {
                        break;
                    }
                }
                if !web_storage::sync() {
                    continue;
                }
                let refreshed = workbench.update(cx, |workbench, cx| {
                    if let Some(tree) = workbench.folder.as_ref().filter(|tree| !tree.is_filtering()) {
                        tree.forget_provider_children();
                        cx.notify();
                    }
                });
                if refreshed.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// The display language as a status bar entry (`EN`), which opens Configure Display Language.
    pub(super) fn display_language_status_item(&self, foreground: Rgba, cx: &mut Context<Self>) -> Stateful<Div> {
        let language = exthost::language_packs::nls().language.to_uppercase();
        let item = div()
            .id("status.displayLanguage")
            .h_full()
            .px(gpui::px(5.))
            .flex()
            .items_center()
            .text_color(foreground)
            .cursor_pointer()
            .child(language)
            .on_click(cx.listener(|workbench, _: &ClickEvent, window, cx| drop(workbench.execute_command("workbench.action.configureLocale", Vec::new(), window, cx))))
            .child(self.hover_target("status.displayLanguage", HoverContent::Text("Configure Display Language".into()), HoverOptions::status_bar()));
        self.status_item_hover(item, None)
    }
}
