//! The browser's Full Screen View (View menu): the title bar and the status bar stay, and the activity bar, the side
//! bars and the panel give their room to the editor area. Not upstream's: a phone's screen has no room for the parts,
//! and zen mode also hides the two bars that hold the menus and the editor's status.

use gpui::{Context, Window};

use super::Workbench;
use super::layout::Part;
use crate::commands::Outcome;

/// The parts the view hides besides the activity bar, which `is_part_visible` hides while the view is on.
/// The height of the tab bar, and about the status bar's: a press this close to the top or the bottom is on a bar.
const BARS_HEIGHT: f32 = 35.;
/// What the tab bar takes from the editor's top when it shows, measured on the page.
const TAB_BAR_SHIFT: f32 = 32.;
const PARTS: [Part; 3] = [Part::SideBar, Part::Panel, Part::AuxiliaryBar];

impl Workbench {
    pub(super) fn register_editor_only_view_actions(&mut self) {
        self.commands.register("workbench.action.toggleEditorOnlyView", |workbench, _, window, cx| {
            workbench.toggle_editor_only_view(window, cx);
            Outcome::done()
        });
    }

    /// Full Screen View keeps the tab bar and the status bar away until the title bar brings them out.
    pub(super) fn editor_only_hides_bars(&self) -> bool {
        self.editor_only_view.is_some() && !self.editor_only_bars
    }

    /// The pointer in Full Screen View: over the title bar (or a press on it, a phone's tap on a menu) it brings the
    /// tab bar and the status bar out; a press in the editor puts them away again.
    pub(super) fn editor_only_pointer(&mut self, position: gpui::Point<gpui::Pixels>, pressed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let y = f32::from(position.y);
        let title_bar = self.title_bar_height(false);
        if y < title_bar {
            self.set_editor_only_bars(true, cx);
            return;
        }
        // A press on the bars themselves, or in a menu, a picker or a dialog over the editor, is not one in the document.
        let overlay = self.context_menu.is_some() || self.quick_inputs.current().is_some() || !self.dialogs.is_empty();
        let in_editor = y > title_bar + BARS_HEIGHT && y < f32::from(window.viewport_size().height) - BARS_HEIGHT;
        if pressed && in_editor && !overlay {
            self.set_editor_only_bars(false, cx);
        }
    }

    /// Shows or hides the bars. The tab bar takes its height from the top of the editor: the editor scrolls by as
    /// much, so the text stays where it is on the screen and the bar covers it instead of pushing it down.
    fn set_editor_only_bars(&mut self, shown: bool, cx: &mut Context<Self>) {
        if self.editor_only_view.is_none() || self.editor_only_bars == shown {
            return;
        }
        self.editor_only_bars = shown;
        let viewport = self.editors.viewport;
        if self.editors.editors.len() >= 2
            && let Some(editor) = self.editors.active_mut()
        {
            let top = (editor.scroll.top + if shown { TAB_BAR_SHIFT } else { -TAB_BAR_SHIFT }).max(0.);
            if editor.set_scroll(top, editor.scroll.left, viewport) {
                self.editor_scrolled(cx);
            }
        }
        cx.notify();
    }

    /// On: hides the parts and keeps which of them showed. Off: shows those again.
    fn toggle_editor_only_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editor_only_bars = false;
        match self.editor_only_view.take() {
            Some(shown) => {
                for (part, shown) in PARTS.into_iter().zip(shown) {
                    if shown {
                        self.set_part_hidden(part, false, cx);
                    }
                }
            }
            None => {
                let shown = PARTS.map(|part| self.is_part_visible(part));
                for (part, shown) in PARTS.into_iter().zip(shown) {
                    if shown {
                        self.set_part_hidden(part, true, cx);
                    }
                }
                self.editor_only_view = Some(shown);
                window.focus(&self.editor_focus.clone(), cx);
            }
        }
        cx.notify();
    }
}
