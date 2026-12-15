//! The browser build's search of the menu bar: every enabled item of every menu in one picker, named by its path
//! (`Edit → Replace`). The Help menu opens it: a tap on Help on a phone, a typed character while Help is open, or its
//! Search Menus item. The item the picker is on, or the pointer, shows where it lives: its menu's title highlighted and the menu below the bar
//! with the item focused. Accepting opens that menu on the item, one press from running it.

use gpui::{Context, Window};

use super::focus::MenubarState;
use super::{Menubar, custom_menu_actions};
use crate::commands::Outcome;
use crate::main_thread_quick_open::Owner;
use crate::menus::{MenuAction, mnemonic_menu_label};
use crate::quick_input::{Entry, Event, Item, Kind, QuickInput};
use crate::workbench::Workbench;

/// Between the menus of a path.
const STEP: &str = " \u{2192} ";

impl Workbench {
    pub(in crate::workbench) fn register_menu_search_commands(&mut self) {
        self.commands.register("workbench.action.searchMenus", |workbench, _, window, cx| {
            workbench.show_menu_search(String::new(), window, cx);
            Outcome::done()
        });
    }

    /// The Help menu's place in the bar: the last menu.
    fn help_menu_index(&self, window: &Window) -> Option<usize> {
        self.menubar(window).menus.len().checked_sub(1)
    }

    /// A press on title `index` that opens the search in place of the menu: Help's.
    pub(in crate::workbench) fn menu_search_takes_title(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.help_menu_index(window) != Some(index) {
            return false;
        }
        self.hide_context_menu(window, cx);
        self.show_menu_search(String::new(), window, cx);
        true
    }

    /// A character typed while the Help menu is open starts the search with it; true when it did.
    pub(in crate::workbench) fn menu_search_takes_key(&mut self, keystroke: &gpui::Keystroke, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let modifiers = keystroke.modifiers;
        let typed = keystroke.key_char.as_deref().filter(|typed| typed.chars().count() == 1 && typed.chars().all(char::is_alphanumeric));
        let Some(typed) = typed.filter(|_| !modifiers.control && !modifiers.alt && !modifiers.platform) else { return false };
        if self.menubar_focus.state != MenubarState::Open || self.menubar_focus.focused != self.help_menu_index(window) {
            return false;
        }
        let typed = typed.to_owned();
        self.hide_context_menu(window, cx);
        self.show_menu_search(typed, window, cx);
        true
    }

    /// Every enabled item of the menus as `(command, label, menu, path)`, Help's own first and without a path in
    /// their labels: where the search drops from Help, the list is its menu.
    pub(in crate::workbench) fn menu_search_items(&self, window: &Window) -> Vec<(String, String, usize, Vec<usize>)> {
        let menubar = self.menubar(window);
        let mut found = Vec::new();
        let order = (0..menubar.menus.len()).rev().take(1).chain(0..menubar.menus.len().saturating_sub(1));
        for index in order {
            let (title, actions) = &menubar.menus[index];
            let mut labels = if index + 1 == menubar.menus.len() { Vec::new() } else { vec![mnemonic_menu_label(title)] };
            collect(&custom_menu_actions(&menubar, actions), &menubar, &mut labels, &mut Vec::new(), index, &mut found);
        }
        found
    }

    /// A pick of a menu item runs it: its place in the menus showed beside the list while it was the target.
    pub(in crate::workbench) fn show_menu_item(&mut self, command: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.menu_search_highlight = None;
        self.menu_search_preview = None;
        self.run_menu_command(command, window, cx);
    }

    fn show_menu_search(&mut self, value: String, window: &mut Window, cx: &mut Context<Self>) {
        let context = self.key_context(window);
        let found = self.menu_search_items(window);
        let entries = found
            .iter()
            .enumerate()
            .map(|(handle, (id, label, ..))| {
                let keybinding = self.keybindings.resolver.lookup_primary_keybinding(id, &context);
                let keybinding = keybinding.map(|item| item.keybinding.iter().map(|chord| chord.key_caps()).collect()).unwrap_or_default();
                Entry::Item(Item { handle: handle as i64, label: label.clone(), keybinding, ..Item::default() })
            })
            .collect();
        let mut input = QuickInput::new(0, Kind::QuickPick);
        input.placeholder = Some("Search the Menus".into());
        input.set_items(entries);
        if !value.is_empty() {
            // The caret after the typed character, so the next one follows it.
            let end = value.len();
            input.set_value(value);
            input.set_value_selection(Some((end, end)));
        }
        let bar = self.help_menu_index(window).map(|index| self.menubar_focus.title_bounds(index).get());
        self.menu_search_anchor = bar.map_or((0., 0.), |bar| (f32::from(bar.left()), f32::from(bar.bottom())));
        let id = self.quick_inputs.add(input, Owner::MenuSearch(found.into_iter().map(|(id, _, menu, path)| (id, menu, path)).collect()));
        self.show_quick_input(id, window, cx);
        self.flush_quick_input_events(window, cx);
        self.update_menu_search_preview(window, cx);
    }

    /// Where the picker shows while it is the menu search: where Help's menu drops, as that menu with a search
    /// field on top.
    pub(in crate::workbench) fn menu_search_place(&self, viewport_width: f32) -> Option<Place> {
        let input = self.quick_inputs.current()?;
        let Some(Owner::MenuSearch(_)) = self.quick_inputs.owner(input.id) else { return None };
        let (help, top) = self.menu_search_anchor;
        let width = WIDTH.min(viewport_width - 2. * MARGIN);
        let left = help.min(viewport_width - width - MARGIN).max(MARGIN);
        Some(Place { left: left.round(), top, width })
    }

    /// The item the search shows the way to: the row under the pointer, else the active one.
    fn menu_search_target(&self) -> Option<(i64, String, usize, Vec<usize>)> {
        let input = self.quick_inputs.current()?;
        let handle = self.quick_inputs.hovered_row().and_then(|row| input.row_handle(row)).or_else(|| input.active_handles().first().copied())?;
        let (command, menu, path) = match self.quick_inputs.owner(input.id)? {
            Owner::MenuSearch(found) => found.get(handle as usize)?.clone(),
            // The title bar's search field lists menu items after its files.
            Owner::QuickAccess(picks) => match picks.get(handle as usize)? {
                crate::workbench::quick_access::Accept::Menu { command, menu, path } => (command.clone(), *menu, path.clone()),
                _ => return None,
            },
            _ => return None,
        };
        Some((input.id, command, menu, path))
    }

    /// Shows where the target lives: its menu's title highlighted in the bar, and the menu itself beside the search,
    /// as a submenu opens beside its item, with the item focused. Help's own items are the list itself; a window with
    /// no room beside the search shows the title alone.
    pub(in crate::workbench) fn update_menu_search_preview(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let target = self.menu_search_target();
        self.menu_search_highlight = target.as_ref().map(|(_, _, menu, _)| *menu);
        self.menu_search_preview = None;
        let viewport_width = f32::from(window.viewport_size().width);
        // The title bar's search field is the quick input where it always is.
        let place = self.menu_search_place(viewport_width).or_else(|| {
            let width = crate::workbench::quick_input_view::widget_width(viewport_width);
            Some(Place { left: ((viewport_width - width) / 2.).round(), top: crate::workbench::quick_input_view::TOP, width })
        });
        let in_menu_search = self.quick_inputs.current().is_some_and(|input| matches!(self.quick_inputs.owner(input.id), Some(Owner::MenuSearch(_))));
        // Help's own items are the list itself where the search stands for Help's menu.
        if let Some(((_, _, menu, path), place)) = target.zip(place).filter(|((_, _, menu, _), _)| !in_menu_search || Some(*menu) != self.help_menu_index(window)) {
            let menubar = self.menubar(window);
            if let Some((_, actions)) = menubar.menus.get(menu) {
                let beside = place.left + place.width + GAP;
                let anchor = gpui::Bounds { origin: gpui::point(gpui::px(beside), gpui::px(place.top)), size: gpui::Size::default() };
                let preview = self.context_menu_preview(custom_menu_actions(&menubar, actions), &path, anchor, window, cx);
                // Laid out against the window's edge it would cover the search.
                self.menu_search_preview = preview.filter(|preview| f32::from(preview.levels[0].origin.x) >= beside);
            }
        }
        cx.notify();
    }

    pub fn menu_search_event(&mut self, id: i64, event: Event, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::ChangeActive(_) => self.update_menu_search_preview(window, cx),
            Event::Accept(_) => {
                let Some((_, command, ..)) = self.menu_search_target().filter(|target| target.0 == id) else { return };
                self.hide_quick_input_by_id(id, window, cx);
                self.show_menu_item(&command, window, cx);
            }
            Event::Hide => {
                self.menu_search_highlight = None;
                self.menu_search_preview = None;
                self.quick_inputs.remove(id);
                cx.notify();
            }
            _ => {}
        }
    }
}

/// Where the menu search's picker shows.
pub(in crate::workbench) struct Place {
    pub left: f32,
    pub top: f32,
    pub width: f32,
}

/// The picker's width: a menu's, with room for a path and its keybinding.
const WIDTH: f32 = 380.;
/// Between the picker and the window's edges.
const MARGIN: f32 = 8.;
/// Between the picker and the menu shown beside it.
const GAP: f32 = 2.;

/// The enabled commands under `actions` as `(id, label, menu, path)`, the path the item's index in each menu down to
/// it; the search's own item is left out.
fn collect(actions: &[MenuAction], menubar: &Menubar, labels: &mut Vec<String>, indexes: &mut Vec<usize>, menu: usize, found: &mut Vec<(String, String, usize, Vec<usize>)>) {
    for (index, action) in actions.iter().enumerate() {
        indexes.push(index);
        match action {
            MenuAction::Command { id, title, enabled: true, .. } if id != "workbench.action.searchMenus" => {
                let label = labels.iter().cloned().chain([mnemonic_menu_label(title)]).collect::<Vec<_>>().join(STEP);
                found.push((id.clone(), label, menu, indexes.clone()));
            }
            MenuAction::Submenu { title, actions, .. } => {
                labels.push(mnemonic_menu_label(title));
                collect(actions, menubar, labels, indexes, menu, found);
                labels.pop();
            }
            _ => {}
        }
        indexes.pop();
    }
}
