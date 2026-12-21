//! toolbar.ts `WorkbenchToolBar`'s hidden actions: a toolbar leaves out the commands the user hid
//! (`menu.hiddenCommands`, menus/hide_state.rs), lists them first in its "..." menu, and its context menu offers
//! "Hide '{0}'", a checkbox per action and "Reset Menu".

use gpui::{Bounds, Context, Pixels, Point, Window};
use serde_json::Value;

use super::Workbench;
use crate::commands::Outcome;
use crate::contextkey::KeyContext;
use crate::menus::hide_state::{HIDDEN_COMMANDS_KEY, MenuHideState};
use crate::menus::{Entry, MenuAction, MenuId, MenuItem};

impl Workbench {
    /// `PersistedMenuHideState` read from profile storage (`StorageScope.PROFILE`).
    pub(super) fn menu_hide_state(&self) -> MenuHideState {
        MenuHideState::parse(self.profile_storage.lock().unwrap().get(HIDDEN_COMMANDS_KEY))
    }

    /// `_persist`: `{}` when nothing is hidden, as upstream stores it.
    fn store_menu_hide_state(&mut self, state: &MenuHideState, cx: &mut Context<Self>) {
        self.profile_storage.lock().unwrap().set(HIDDEN_COMMANDS_KEY, state.to_json());
        cx.notify();
    }

    /// The items of `menu`'s `primary` group whose `when` holds, by order: a toolbar's buttons before any is hidden.
    pub(super) fn toolbar_items(&self, menu: MenuId, primary: &str, context: &KeyContext) -> Vec<&MenuItem> {
        let mut items: Vec<&MenuItem> = self.menus.iter().filter(|item| item.menu == menu && item.group == primary && item.when.as_ref().is_none_or(|when| when.evaluate(context))).collect();
        items.sort_by(|a, b| a.order.total_cmp(&b.order).then_with(|| a.title.cmp(&b.title)));
        items
    }

    /// The buttons `inline_actions` draws: `toolbar_items` without the hidden commands of a menu that keeps them.
    pub(super) fn shown_toolbar_items(&self, menu: MenuId, primary: &str, context: &KeyContext) -> Vec<&MenuItem> {
        let mut items = self.toolbar_items(menu, primary, context);
        if menu.hide_state_id().is_some() {
            let state = self.menu_hide_state();
            if state.is_modified(menu) {
                items.retain(|item| !state.is_item_hidden(menu, item));
            }
        }
        items
    }

    /// The commands among `toolbar_items`: the toolbar's toggle actions.
    fn toolbar_commands(&self, menu: MenuId, primary: &str, context: &KeyContext) -> Vec<(String, String)> {
        self.toolbar_items(menu, primary, context)
            .into_iter()
            .filter_map(|item| match &item.entry {
                Entry::Command { id, .. } => Some((id.clone(), item.title.replace("&&", ""))),
                Entry::Submenu { .. } => None,
            })
            .collect()
    }

    /// A toolbar's "..." menu: the groups outside `primary`, plus the hidden `primary` commands, which sort first as
    /// `Separator.join(extraSecondary, secondary)` puts them. It reads the registry in place, as before any was hidden.
    pub(super) fn toolbar_overflow_actions(&self, menu: MenuId, primary: &str, context: &KeyContext) -> Vec<MenuAction> {
        let state = self.menu_hide_state();
        if !state.is_modified(menu) {
            return crate::menus::menu_group_actions(&self.menus, menu, context, |group| group != primary);
        }
        crate::menus::menu_item_actions(&self.menus, menu, context, |item| item.group != primary || state.is_item_hidden(menu, item))
    }

    /// toolbar.ts `contextmenu` listener: "Hide '{0}'" for the clicked command (a disabled "Hide" for an item that
    /// cannot be hidden), a checkbox per command of the toolbar, and "Reset Menu" when one is hidden.
    /// Not ported: "Configure Keybinding", the port has no keybinding editor action for a toolbar item yet.
    #[allow(clippy::too_many_arguments, reason = "the toolbar, the clicked item, its context, position and arguments")]
    pub(super) fn show_toolbar_hide_menu(&mut self, menu: MenuId, primary: &str, clicked: Option<&str>, context: &KeyContext, position: Point<Pixels>, args: Vec<Value>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(menu_key) = menu.hide_state_id() else { return };
        let state = self.menu_hide_state();
        let commands = self.toolbar_commands(menu, primary, context);
        if commands.is_empty() {
            return;
        }
        let mut actions = Vec::new();
        match clicked.and_then(|clicked| commands.iter().find(|(id, _)| id == clicked)) {
            Some((id, title)) => {
                let command = format!("_hide/{menu_key}/{id}");
                self.register_hide_command(&command, menu, id.clone(), Some(true));
                let label = crate::nls::localize_key(Some("vs/platform/actions/common/menuService#hide.label"), "Hide '{0}'").replace("{0}", title);
                actions.push(MenuAction::Command { id: command, title: label, enabled: true, checked: false, alt: None });
            }
            None => {
                let label = crate::nls::localize_key(Some("vs/platform/actions/browser/toolbar#hide"), "Hide").into_owned();
                actions.push(MenuAction::Command { id: "label".into(), title: label, enabled: false, checked: false, alt: None });
            }
        }
        actions.push(MenuAction::Separator);
        for (id, title) in &commands {
            let command = format!("_toggle/{menu_key}/{id}");
            self.register_hide_command(&command, menu, id.clone(), None);
            actions.push(MenuAction::Command { id: command, title: title.clone(), enabled: true, checked: !state.is_hidden(menu, id), alt: None });
        }
        if state.is_modified(menu) {
            let command = format!("_resetThisMenu/{menu_key}");
            if self.commands.get(&command).is_none() {
                self.commands.register(command.clone(), move |workbench, _, _, cx| {
                    let mut state = workbench.menu_hide_state();
                    state.reset(menu);
                    workbench.store_menu_hide_state(&state, cx);
                    Outcome::done()
                });
            }
            actions.push(MenuAction::Separator);
            let label = crate::nls::localize_key(Some("vs/platform/actions/browser/toolbar#resetThisMenu"), "Reset Menu").into_owned();
            actions.push(MenuAction::Command { id: command, title: label, enabled: true, checked: false, alt: None });
        }
        self.show_context_menu_actions(actions, context, Bounds::new(position, Default::default()), args, window, cx);
    }

    /// menuService.ts `createMenuHide`: `hide` sets the command hidden, `toggle` flips it. Upstream's are plain actions
    /// outside `CommandsRegistry`; the port's ids start with `_`, which the Keyboard Shortcuts editor and `$getCommands`
    /// leave out.
    fn register_hide_command(&mut self, command: &str, menu: MenuId, id: String, hidden: Option<bool>) {
        if self.commands.get(command).is_some() {
            return;
        }
        self.commands.register(command.to_string(), move |workbench, _, _, cx| {
            let mut state = workbench.menu_hide_state();
            let hidden = hidden.unwrap_or_else(|| !state.is_hidden(menu, &id));
            state.update_hidden(menu, &id, hidden);
            workbench.store_menu_hide_state(&state, cx);
            Outcome::done()
        });
    }
}

#[cfg(test)]
mod tests;
