//! menuService.ts `PersistedMenuHideState`: the toolbar actions a user hid, per menu, stored as `menu.hiddenCommands`
//! in profile storage with upstream's shape (`{"SCMTitle": ["git.refresh"]}`), so state migrated from VS Code applies.

use std::collections::BTreeMap;

use super::MenuId;

/// menuService.ts `PersistedMenuHideState._key`.
pub const HIDDEN_COMMANDS_KEY: &str = "menu.hiddenCommands";

impl MenuId {
    /// `MenuId.id` of the menus whose toolbars let the user hide actions; None for the others.
    /// shortcut: only the toolbars that show `inline_actions` with a "..." menu, add a menu as its toolbar gets one.
    pub fn hide_state_id(self) -> Option<&'static str> {
        match self {
            MenuId::ScmTitle => Some("SCMTitle"),
            MenuId::ScmSourceControlTitle => Some("SCMSourceControlTitle"),
            MenuId::ViewTitle => Some("ViewTitle"),
            _ => None,
        }
    }
}

/// `PersistedMenuHideState._data`. Not ported: `isHiddenByDefault`, as the port registers no such item yet.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MenuHideState {
    data: BTreeMap<String, Vec<String>>,
}

impl MenuHideState {
    /// The stored value; `JSON.parse` failing keeps nothing hidden, as upstream's `Object.create(null)`.
    pub fn parse(raw: Option<&str>) -> Self {
        let data = raw.and_then(|raw| serde_json::from_str::<BTreeMap<String, Option<Vec<String>>>>(raw).ok()).unwrap_or_default();
        Self { data: data.into_iter().filter_map(|(menu, ids)| Some((menu, ids?))).collect() }
    }

    /// `isHidden`.
    pub fn is_hidden(&self, menu: MenuId, command: &str) -> bool {
        menu.hide_state_id().and_then(|id| self.data.get(id)).is_some_and(|ids| ids.iter().any(|id| id == command))
    }

    /// Whether any action of `menu` is hidden: `isModifiedFromDefault` of one of its items, which shows "Reset Menu".
    pub fn is_modified(&self, menu: MenuId) -> bool {
        menu.hide_state_id().is_some_and(|id| self.data.contains_key(id))
    }

    /// `updateHidden`: adds the command unless listed, or removes it and drops a menu left with none.
    pub fn update_hidden(&mut self, menu: MenuId, command: &str, hidden: bool) {
        let Some(id) = menu.hide_state_id() else { return };
        if hidden {
            let ids = self.data.entry(id.to_string()).or_default();
            if !ids.iter().any(|other| other == command) {
                ids.push(command.to_string());
            }
        } else if let Some(ids) = self.data.get_mut(id) {
            ids.retain(|other| other != command);
            if ids.is_empty() {
                self.data.remove(id);
            }
        }
    }

    /// `reset([menu])`.
    pub fn reset(&mut self, menu: MenuId) {
        if let Some(id) = menu.hide_state_id() {
            self.data.remove(id);
        }
    }

    /// `_persist`'s `JSON.stringify(this._data)`.
    pub fn to_json(&self) -> String {
        serde_json::to_string(&self.data).unwrap_or_else(|_| "{}".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_commands_read_vs_code_state() {
        let state = MenuHideState::parse(Some(r#"{"SCMTitle":["git.refresh","git.viewHistory"],"ViewTitle":null}"#));
        assert!(state.is_hidden(MenuId::ScmTitle, "git.refresh"));
        assert!(!state.is_hidden(MenuId::ScmTitle, "git.commit"));
        assert!(!state.is_hidden(MenuId::ViewTitle, "git.refresh"));
        assert!(state.is_modified(MenuId::ScmTitle));
        assert!(!state.is_modified(MenuId::ViewTitle));
    }

    #[test]
    fn invalid_stored_value_hides_nothing() {
        assert_eq!(MenuHideState::parse(Some("not json")), MenuHideState::default());
        assert_eq!(MenuHideState::parse(None), MenuHideState::default());
    }

    #[test]
    fn hiding_twice_lists_once_and_showing_the_last_drops_the_menu() {
        let mut state = MenuHideState::default();
        state.update_hidden(MenuId::ScmTitle, "git.refresh", true);
        state.update_hidden(MenuId::ScmTitle, "git.refresh", true);
        assert_eq!(state.to_json(), r#"{"SCMTitle":["git.refresh"]}"#);
        state.update_hidden(MenuId::ScmTitle, "git.refresh", false);
        assert_eq!(state.to_json(), "{}");
    }

    #[test]
    fn reset_clears_only_that_menu() {
        let mut state = MenuHideState::parse(Some(r#"{"SCMTitle":["a"],"ViewTitle":["b"]}"#));
        state.reset(MenuId::ScmTitle);
        assert_eq!(state.to_json(), r#"{"ViewTitle":["b"]}"#);
    }

    #[test]
    fn menus_without_a_hideable_toolbar_are_ignored() {
        let mut state = MenuHideState::default();
        state.update_hidden(MenuId::MenubarFileMenu, "x", true);
        assert_eq!(state.to_json(), "{}");
        assert!(!state.is_hidden(MenuId::MenubarFileMenu, "x"));
    }
}
