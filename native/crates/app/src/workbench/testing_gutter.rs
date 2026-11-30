//! testingDecorations.ts's gutter actions generator: the `getContextMenuActions` of the line's
//! `RunSingleTestDecoration` or `MultiRunTestDecoration`, which the editor gutter's menu shows first.

use gpui::Window;
use serde_json::{Value, json};

use super::Workbench;
use super::testing_item_menu::HAS_NON_DEFAULT_PROFILE;
use crate::commands::Outcome;
use crate::menus::{MenuAction, MenuId, menu_actions};
use crate::testing::{GROUP_COVERAGE, GROUP_DEBUG, GROUP_RUN, ResultState, parent_id};

impl Workbench {
    pub(super) fn register_testing_gutter_commands(&mut self) {
        // testing.contribution.ts: reveals the test and opens the Test Explorer.
        self.commands.register("_revealTestInExplorer", |workbench, args, window, cx| {
            let Some(id) = args.first().and_then(|arg| arg.as_str().or(arg["extId"].as_str())) else { return Outcome::done() };
            workbench.expand_test_ancestors(id);
            workbench.execute_command("workbench.view.testing", Vec::new(), window, cx)
        });
    }

    /// The actions of the tests whose range starts on the 1-based `line` of the active editor's file.
    pub(super) fn test_gutter_actions(&mut self, line: u32, window: &Window) -> Vec<MenuAction> {
        let Some(path) = self.editors.active().map(|editor| editor.document().path.to_string_lossy().into_owned()) else { return Vec::new() };
        match self.tests_at_line(&path, line).as_slice() {
            [] => Vec::new(),
            [test] => self.test_context_menu_actions(test, window),
            tests => self.multi_test_context_menu_actions(tests, window),
        }
    }

    /// `getTestContextMenuActions`, but Peek Error, as the port has no testingOutputPeek.ts.
    fn test_context_menu_actions(&mut self, id: &str, window: &Window) -> Vec<MenuAction> {
        let capabilities = self.test_capabilities(id);
        let mut actions = Vec::new();
        for (group, title) in [(GROUP_RUN, "Run Test"), (GROUP_DEBUG, "Debug Test"), (GROUP_COVERAGE, "Run with Coverage")] {
            if capabilities & group != 0 {
                actions.push(self.bound_action(title, "vscode.runTestsById", vec![json!(group), json!(id)]));
            }
        }
        if capabilities & HAS_NON_DEFAULT_PROFILE != 0 {
            actions.push(self.bound_action("Execute Using Profile...", "testing.runUsing", vec![json!(id)]));
        }
        if self.testing.state_of(id) == Some(ResultState::Running) {
            actions.push(self.bound_action("Cancel Test Run", "testing.cancelRun", Vec::new()));
        }
        actions.push(self.bound_action("Reveal in Test Explorer", "_revealTestInExplorer", vec![json!(id)]));
        // `getContributedTestActions`: `MenuId.TestItemGutter` with the test as its argument.
        let context = self.test_item_context(id, window);
        let contributed = menu_actions(&self.menus, MenuId::TestItemGutter, &context);
        let arg = self.test_item_arg(id);
        if !contributed.is_empty() {
            actions.push(MenuAction::Separator);
        }
        for action in contributed {
            let action = self.forward_with_args(action, std::slice::from_ref(&arg));
            actions.push(action);
        }
        actions
    }

    /// `MultiRunTestDecoration.getContextMenuActions`: the groups any of the tests can run in, then a submenu per test
    /// labeled by its parents until the labels differ, sorted by sortText or label.
    fn multi_test_context_menu_actions(&mut self, tests: &[String], window: &Window) -> Vec<MenuAction> {
        let mut actions = Vec::new();
        for (group, title) in [(GROUP_RUN, "Run All Tests"), (GROUP_COVERAGE, "Run All Tests with Coverage"), (GROUP_DEBUG, "Debug All Tests")] {
            if tests.iter().any(|id| self.test_capabilities(id) & group != 0) {
                let mut args = vec![json!(group)];
                args.extend(tests.iter().map(|id| json!(id)));
                actions.push(self.bound_action(title, "vscode.runTestsById", args));
            }
        }
        let items = &self.testing.collection.items;
        let label_of = |id: &str| items.get(id).map_or(String::new(), |test| test.label().to_owned());
        let mut labeled: Vec<(String, Option<&str>, &String)> = tests.iter().map(|id| (label_of(id), parent_id(id), id)).collect();
        let mut has_parent = true;
        while has_parent {
            let conflicts: Vec<usize> = (0..labeled.len()).filter(|&index| labeled.iter().filter(|(label, ..)| *label == labeled[index].0).count() > 1).collect();
            if conflicts.is_empty() {
                break;
            }
            for index in conflicts {
                let (label, parent, _) = &mut labeled[index];
                match parent {
                    Some(id) => {
                        *label = format!("{} > {label}", label_of(id));
                        *parent = parent_id(id);
                    }
                    None => has_parent = false,
                }
            }
        }
        let sort_key = |id: &str| items.get(id).map_or(String::new(), |test| test.item["sortText"].as_str().unwrap_or(test.label()).to_owned());
        labeled.sort_by(|a, b| crate::command_palette::locale_compare(&sort_key(a.2), &sort_key(b.2)));
        let labeled: Vec<(String, String)> = labeled.into_iter().map(|(label, _, id)| (label, id.clone())).collect();
        if !actions.is_empty() && !labeled.is_empty() {
            actions.push(MenuAction::Separator);
        }
        // shortcut: no `MAX_TESTS_IN_SUBMENU` (30) overflow item with its pick, until a line holds more tests.
        for (label, id) in labeled {
            let stripped = crate::command_palette::strip_icons(&label);
            let title = stripped.split('\n').next().unwrap_or_default().to_owned();
            let submenu = self.test_context_menu_actions(&id, window);
            actions.push(MenuAction::Submenu { title, actions: submenu, checked: false });
        }
        actions
    }

    /// An item running `command` with `args`, registered under an id of its own since a menu passes every item the
    /// same arguments: the gutter's the line's `{ lineNumber, uri }`, the Test Results tree's the row's context.
    pub(super) fn bound_action(&mut self, title: &str, command: &str, args: Vec<Value>) -> MenuAction {
        MenuAction::Command { id: self.bound_command(command, args), title: title.into(), enabled: true, checked: false, alt: None }
    }

    pub(super) fn bound_command(&mut self, command: &str, args: Vec<Value>) -> String {
        let id = format!("_testing.bound:{command}:{}", Value::from(args.clone()));
        if self.commands.get(&id).is_none() {
            let command = command.to_owned();
            self.commands.register(id.clone(), move |workbench, _, window, cx| workbench.execute_command(&command, args.clone(), window, cx));
        }
        id
    }

    /// `shouldForwardArgs` with `args`: a contributed item and its alternative run with them.
    pub(super) fn forward_with_args(&mut self, action: MenuAction, args: &[Value]) -> MenuAction {
        match action {
            MenuAction::Command { id, title, enabled, checked, alt } => {
                let alt = alt.map(|(alt_id, alt_title)| (self.bound_command(&alt_id, args.to_vec()), alt_title));
                MenuAction::Command { id: self.bound_command(&id, args.to_vec()), title, enabled, checked, alt }
            }
            MenuAction::Submenu { title, actions, checked } => MenuAction::Submenu { title, actions: actions.into_iter().map(|action| self.forward_with_args(action, args)).collect(), checked },
            MenuAction::Separator => MenuAction::Separator,
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
