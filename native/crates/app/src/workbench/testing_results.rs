//! testResultsTree.ts `OutputPeekTree` and testResultsViewContent.ts: the Test Results view's tree of runs, tasks,
//! tests and their error messages, beside the opened row's message or output.

use std::cmp::Reverse;
use std::collections::HashMap;

use gpui::{ClickEvent, Context, Div, MouseButton, MouseDownEvent, Window, div, prelude::*, px};
use serde_json::{Value, json};

use super::Workbench;
use super::hover::{HoverContent, HoverOptions};
use super::testing_item_menu::result_state_context;
use super::testing_view::state_icon;
use crate::commands::Outcome;
use crate::menus::{MenuAction, MenuId, menu_actions, menu_group_actions};
use crate::testing::{GROUP_DEBUG, GROUP_RUN, ResultState, TestResult, parent_id};

/// marshallingIds.ts `MarshalledId.TestItemContext` and `TestMessageMenuArgs`.
const TEST_ITEM_CONTEXT_MID: u64 = 16;
const TEST_MESSAGE_MENU_ARGS_MID: u64 = 18;
const ROW_HEIGHT: f32 = 22.;

/// A tree element: `TestResultElement`, `OlderResultsElement`, `TaskElement`, `TestCaseElement` or
/// `TestMessageElement`, by result id, task index, test id and message index.
#[derive(Clone, Debug, PartialEq)]
pub enum ResultsElement {
    Result { result: String },
    Older { count: usize },
    Task { result: String, task: usize },
    Test { result: String, task: usize, test: String },
    Message { result: String, task: usize, test: String, message: usize },
}

impl ResultsElement {
    fn id(&self) -> String {
        match self {
            ResultsElement::Result { result } => result.clone(),
            ResultsElement::Older { count } => format!("older-{count}"),
            ResultsElement::Task { result, task } => format!("{result}/{task}"),
            ResultsElement::Test { result, test, .. } => format!("{result}/{test}"),
            ResultsElement::Message { result, task, test, message } => format!("{result}/{task}/{test}/message/{message}"),
        }
    }

    /// `ITreeElement.type`, the `peekItemType` context key.
    fn kind(&self) -> &'static str {
        match self {
            ResultsElement::Result { .. } => "result",
            ResultsElement::Older { .. } => "older",
            ResultsElement::Task { .. } => "task",
            ResultsElement::Test { .. } => "test",
            ResultsElement::Message { .. } => "message",
        }
    }
}

/// testResultsSubject.ts `InspectSubject`: what the content beside the tree shows.
#[derive(Clone, Debug, PartialEq)]
pub enum InspectSubject {
    Task { result: String, task: usize },
    Message { result: String, task: usize, test: String, message: usize },
    Output { result: String, task: usize, test: String },
}

/// A drawn row. A compressed row draws `element` with its only child `subject`, a task or an error message, as
/// `TestRunElementRenderer.renderCompressedElements` does; the tree's events see the child.
#[derive(Clone, Debug, PartialEq)]
pub struct ResultsRow {
    pub element: ResultsElement,
    pub subject: Option<ResultsElement>,
    pub depth: usize,
    pub collapsible: bool,
    pub collapsed: bool,
}

impl ResultsRow {
    /// The element the tree selects and opens.
    fn target(&self) -> &ResultsElement {
        self.subject.as_ref().unwrap_or(&self.element)
    }
}

/// An `ICompressedTreeElement` of `getRootChildren`.
struct Node {
    element: ResultsElement,
    incompressible: bool,
    collapsed: bool,
    children: Vec<Node>,
}

/// A built-in action of `TreeActionsProvider.provideActionBar`, or a menu item when `icon` is None.
pub struct ResultsAction {
    icon: Option<&'static str>,
    title: String,
    command: String,
    args: Vec<Value>,
}

impl ResultsAction {
    fn new(icon: &'static str, title: &str, command: &str, args: Vec<Value>) -> Self {
        ResultsAction { icon: Some(icon), title: title.to_owned(), command: command.to_owned(), args }
    }
}

/// The tests of a result in the order they were added: each chain's parents before its children.
fn tests_in_order(result: &TestResult) -> Vec<&String> {
    let mut ordered = Vec::new();
    let mut stack: Vec<&String> = result.roots.iter().rev().collect();
    while let Some(id) = stack.pop() {
        ordered.push(id);
        stack.extend(result.items[id].children.iter().rev());
    }
    ordered
}

/// `renderTestMessageAsText` of an `ITestMessage.Serialized`: its string, or its markdown's source.
fn message_text(message: &Value) -> &str {
    message["message"].as_str().or(message["message"]["value"].as_str()).unwrap_or_default()
}

fn is_error_message(message: &Value) -> bool {
    message["type"] == 0
}

/// `getResultChildren`: a node per task with its tests that ran or have messages, worst state first, each with
/// its error messages.
fn result_children(result: &TestResult) -> Vec<Node> {
    let order = tests_in_order(result);
    let mut tasks = Vec::new();
    for task in 0..result.tasks.len() {
        let mut tests: Vec<&String> = order.iter().copied().filter(|id| {
            let state = &result.items[*id].tasks[task];
            state.state.to_value() >= ResultState::Running.to_value() || !state.messages.is_empty()
        }).collect();
        tests.sort_by_key(|id| Reverse(result.items[*id].tasks[task].state.priority()));
        let mut children = Vec::new();
        for test in tests {
            let messages = &result.items[test].tasks[task].messages;
            let mut message_nodes = Vec::new();
            for (message, value) in messages.iter().enumerate() {
                if is_error_message(value) {
                    let element = ResultsElement::Message { result: result.id.clone(), task, test: test.clone(), message };
                    message_nodes.push(Node { element, incompressible: false, collapsed: false, children: Vec::new() });
                }
            }
            let element = ResultsElement::Test { result: result.id.clone(), task, test: test.clone() };
            children.push(Node { element, incompressible: true, collapsed: false, children: message_nodes });
        }
        tasks.push(Node { element: ResultsElement::Task { result: result.id.clone(), task }, incompressible: false, collapsed: false, children });
    }
    tasks
}

/// `getRootChildren`: the tasks of the newest result with tasks, then "n older results" holding the others.
fn root_nodes(results: &[TestResult]) -> Vec<Node> {
    let mut children = Vec::new();
    let mut older = Vec::new();
    for result in results {
        if children.is_empty() && !result.tasks.is_empty() {
            children = result_children(result);
        } else {
            older.push(Node { element: ResultsElement::Result { result: result.id.clone() }, incompressible: true, collapsed: true, children: result_children(result) });
        }
    }
    if children.is_empty() {
        return older;
    }
    if !older.is_empty() {
        children.push(Node { element: ResultsElement::Older { count: older.len() }, incompressible: true, collapsed: true, children: older });
    }
    children
}

/// The visible rows below `node`, compressing a node with its only compressible child.
fn push_rows(node: &Node, depth: usize, toggled: &std::collections::HashSet<String>, rows: &mut Vec<ResultsRow>) {
    let mut last = node;
    let mut chain = vec![&node.element];
    while let [child] = last.children.as_slice()
        && !child.incompressible
    {
        chain.push(&child.element);
        last = child;
    }
    let (element, subject) = match chain.as_slice() {
        [.., parent, child @ (ResultsElement::Task { .. } | ResultsElement::Message { .. })] => (*parent, Some((*child).clone())),
        [.., only] => (*only, None),
        [] => unreachable!("the chain starts with the node"),
    };
    let collapsible = !last.children.is_empty();
    let collapsed = collapsible && node.collapsed != toggled.contains(&element.id());
    rows.push(ResultsRow { element: element.clone(), subject, depth, collapsible, collapsed });
    if collapsible && !collapsed {
        for child in &last.children {
            push_rows(child, depth + 1, toggled, rows);
        }
    }
}

impl Workbench {
    pub(super) fn register_testing_results_commands(&mut self) {
        // `requestReveal` of the actions' Show Result Output: a task's output, or a test's in that task.
        self.commands.register("_testing.results.showOutput", |workbench, args, _, cx| {
            let (Some(result), Some(task)) = (args.first().and_then(Value::as_str), args.get(1).and_then(Value::as_u64)) else { return Outcome::done() };
            let (result, task) = (result.to_owned(), task as usize);
            workbench.testing_view.results_subject = Some(match args.get(2).and_then(Value::as_str) {
                Some(test) => InspectSubject::Output { result, task, test: test.to_owned() },
                None => InspectSubject::Task { result, task },
            });
            cx.notify();
            Outcome::done()
        });
        // `Go to Error`: the message's location, keeping focus in the results.
        self.commands.register("_testing.results.goToError", |workbench, args, window, cx| {
            let Some(location) = args.first() else { return Outcome::done() };
            let Some(path) = location["uri"]["path"].as_str().map(std::path::PathBuf::from) else { return Outcome::done() };
            let range = &location["range"];
            let at = |key: &str| range[key].as_u64().unwrap_or(1) as usize;
            workbench.open_file(path.clone(), true, window, cx);
            let range = crate::anything_quick_access::TextRange { start_line_number: at("startLineNumber"), start_column: at("startColumn"), end_line_number: at("endLineNumber"), end_column: at("endColumn") };
            workbench.select_range(&path, range, cx);
            Outcome::done()
        });
        self.commands.register("vscode.revealTest", |workbench, args, window, cx| {
            if let Some(id) = args.first().and_then(Value::as_str) {
                workbench.reveal_test(id, window, cx);
            }
            Outcome::done()
        });
        // testExplorerActions.ts `RunOrDebugLastRun`: the run's request again, or its tests in the other group.
        for (id, group) in [("testing.reRunLastRun", GROUP_RUN), ("testing.debugLastRun", GROUP_DEBUG)] {
            self.commands.register(id, move |workbench, args, window, cx| {
                let run = args.first().and_then(Value::as_str);
                let Some(last) = workbench.testing.results.iter().find(|result| run.is_none_or(|run| result.id == run)) else { return Outcome::done() };
                let request = last.request.clone();
                if request["group"].as_u64().unwrap_or(GROUP_RUN) & group != 0 {
                    workbench.run_resolved_tests(request, window, cx);
                    cx.notify();
                    return Outcome::done();
                }
                let ids: Vec<String> = request["targets"].as_array().into_iter().flatten().flat_map(|target| target["testIds"].as_array().into_iter().flatten()).filter_map(|id| id.as_str().map(str::to_owned)).collect();
                workbench.run_or_notify(&ids, group, window, cx);
                Outcome::done()
            });
        }
        // `RunOrDebugFailedTests`: the tests whose latest own state across the results is failed or errored.
        for (id, group) in [("testing.reRunFailedFromLastRun", GROUP_RUN), ("testing.debugFailedFromLastRun", GROUP_DEBUG)] {
            self.commands.register(id, move |workbench, _, window, cx| {
                let mut failed = Vec::new();
                for result in workbench.testing.results.iter().rev() {
                    for (test, item) in &result.items {
                        failed.retain(|id| id != test);
                        if matches!(item.own_state, ResultState::Failed | ResultState::Errored) {
                            failed.push(test.clone());
                        }
                    }
                }
                failed.sort();
                workbench.run_or_notify(&failed, group, window, cx);
                Outcome::done()
            });
        }
    }

    /// The rows the tree shows, `testing_view.results_toggled` holding the rows flipped from their default.
    pub(super) fn results_rows(&self) -> Vec<ResultsRow> {
        let mut rows = Vec::new();
        for node in root_nodes(&self.testing.results) {
            push_rows(&node, 0, &self.testing_view.results_toggled, &mut rows);
        }
        rows
    }

    fn result_by_id(&self, id: &str) -> Option<&TestResult> {
        self.testing.results.iter().find(|result| result.id == id)
    }

    /// `ITreeElement` `label`, `description` and `icon`.
    fn results_label(&self, element: &ResultsElement) -> (String, Option<String>, Option<ResultState>) {
        match element {
            ResultsElement::Result { result } => {
                let result = self.result_by_id(result).expect("rows come from the results");
                let state = match result.completed_at {
                    None => ResultState::Running,
                    Some(_) => result.items.values().fold(ResultState::Unset, |state, item| state.max(item.own_state)),
                };
                (result.name(), None, Some(state))
            }
            ResultsElement::Older { count: 1 } => ("1 older result".into(), None, None),
            ResultsElement::Older { count } => (format!("{count} older results"), None, None),
            ResultsElement::Task { result, task } => {
                let task = &self.result_by_id(result).expect("rows come from the results").tasks[*task];
                (task.name.clone(), None, task.running.then_some(ResultState::Running))
            }
            ResultsElement::Test { result, task, test } => {
                let result = self.result_by_id(result).expect("rows come from the results");
                let item = &result.items[test];
                let mut parents = Vec::new();
                let mut parent = parent_id(test);
                while let Some(id) = parent.filter(|id| parent_id(id).is_some()) {
                    let Some(parent_item) = result.items.get(id) else { break };
                    parents.push(parent_item.label().to_owned());
                    parent = parent_id(id);
                }
                let description = parent_id(test).map(|_| parents.join(" \u{2039} "));
                (item.label().to_owned(), description, Some(item.tasks[*task].state))
            }
            ResultsElement::Message { result, task, test, message } => {
                let result = self.result_by_id(result).expect("rows come from the results");
                let text = message_text(&result.items[test].tasks[*task].messages[*message]);
                let lines = text.trim_end().matches('\n').count();
                let description = match lines {
                    0 => None,
                    1 => Some("+ 1 more line".to_owned()),
                    lines => Some(format!("+ {lines} more lines")),
                };
                (text.split('\n').next().unwrap_or_default().to_owned(), description, None)
            }
        }
    }

    /// `doRenderInner`: a row compressed with an error message describes itself with the message.
    pub(super) fn results_row_label(&self, row: &ResultsRow) -> (String, Option<String>, Option<ResultState>) {
        let (label, description, state) = self.results_label(&row.element);
        let Some(subject @ ResultsElement::Message { .. }) = &row.subject else { return (label, description, state) };
        let message = self.results_label(subject).0;
        let description = match description {
            Some(own) => format!("{message} @ {own}"),
            None => message,
        };
        (label, Some(description), state)
    }

    /// `getTaskContext`.
    fn result_task_context(&self, result: &str, task: usize) -> Value {
        let task = &self.result_by_id(result).expect("rows come from the results").tasks[task];
        json!({ "testRunName": task.name, "controllerId": task.controller_id, "resultId": result, "taskId": task.id })
    }

    /// `InternalTestItem.serialize` of the result's test.
    fn result_test_arg(&self, result: &str, test: &str) -> Value {
        let item = &self.result_by_id(result).expect("rows come from the results").items[test];
        json!({ "expand": item.expand, "item": item.item })
    }

    /// The element's `context`, spread over the actions' arguments by `SpreadableActionRunner`.
    fn results_element_args(&self, element: &ResultsElement) -> Vec<Value> {
        match element {
            ResultsElement::Result { result } => vec![json!(result)],
            ResultsElement::Older { .. } => Vec::new(),
            ResultsElement::Task { result, task } => vec![self.result_task_context(result, *task)],
            ResultsElement::Test { result, task, test } => vec![json!({ "$mid": TEST_ITEM_CONTEXT_MID, "tests": [self.result_test_arg(result, test)] }), self.result_task_context(result, *task)],
            ResultsElement::Message { result, task, .. } => vec![self.message_args(element), self.result_task_context(result, *task)],
        }
    }

    /// testResultsSubject.ts `getMessageArgs`.
    fn message_args(&self, element: &ResultsElement) -> Value {
        let ResultsElement::Message { result, task, test, message } = element else { unreachable!("a message element") };
        let message = &self.result_by_id(result).expect("rows come from the results").items[test].tasks[*task].messages[*message];
        json!({ "$mid": TEST_MESSAGE_MENU_ARGS_MID, "test": self.result_test_arg(result, test), "message": message })
    }

    /// `TreeActionsProvider.provideActionBar`: the built-in actions, then the `inline` group of
    /// `MenuId.TestPeekElement` (`MenuId.TestMessageContext` on a message) as primary and the other groups after
    /// the built-in secondary ones.
    pub(super) fn results_actions(&self, element: &ResultsElement, window: &Window) -> (Vec<ResultsAction>, Vec<ResultsAction>, Vec<MenuAction>) {
        let mut primary = Vec::new();
        let mut secondary = Vec::new();
        let mut context = self.key_context(window);
        let mut menu = MenuId::TestPeekElement;
        match element {
            ResultsElement::Task { result: result_id, task } => {
                let result = self.result_by_id(result_id).expect("rows come from the results");
                primary.push(ResultsAction::new("terminal", "Show Result Output", "_testing.results.showOutput", vec![json!(result_id), json!(task)]));
                if result.tasks[*task].running {
                    primary.push(ResultsAction::new("debug-stop", "Cancel Test Run", "testing.cancelRun", vec![json!(result_id), json!(result.tasks[*task].id)]));
                } else {
                    let failed = result.items.values().any(|item| matches!(item.own_state, ResultState::Failed | ResultState::Errored));
                    primary.push(ResultsAction::new("debug-rerun", "Rerun Last Run", "testing.reRunLastRun", vec![json!(result_id)]));
                    if failed {
                        primary.push(ResultsAction::new("debug-rerun", "Rerun Failed Tests", "testing.reRunFailedFromLastRun", vec![json!(result_id)]));
                    }
                    primary.push(ResultsAction::new("debug-alt-small", "Debug Last Run", "testing.debugLastRun", vec![json!(result_id)]));
                    if failed {
                        primary.push(ResultsAction::new("debug-alt-small", "Debug Failed Tests", "testing.debugFailedFromLastRun", vec![json!(result_id)]));
                    }
                }
            }
            ResultsElement::Result { result: result_id } => {
                let result = self.result_by_id(result_id).expect("rows come from the results");
                if result.tasks.len() == 1 {
                    primary.push(ResultsAction::new("terminal", "Show Result Output", "_testing.results.showOutput", vec![json!(result_id), json!(0)]));
                }
                primary.push(ResultsAction::new("run", "Rerun Test", "testing.reRunLastRun", vec![json!(result_id)]));
                if result.items.values().any(|item| matches!(item.own_state, ResultState::Failed | ResultState::Errored)) {
                    primary.push(ResultsAction::new("debug-rerun", "Rerun Failed Tests", "testing.reRunFailedFromLastRun", vec![json!(result_id)]));
                }
            }
            ResultsElement::Test { result: result_id, task, test } | ResultsElement::Message { result: result_id, task, test, .. } => {
                let result = self.result_by_id(result_id).expect("rows come from the results");
                let item = &result.items[test];
                let capabilities = self.test_capabilities(test);
                context = self.test_item_context(test, window);
                context.insert("testResultOutdated".into(), json!(item.retired));
                context.insert("testResultState".into(), json!(result_state_context(item.own_state)));
                if !item.item["uri"].is_null() {
                    primary.push(ResultsAction::new("go-to-file", "Go to Test", "vscode.revealTest", vec![json!(test)]));
                }
                if item.tasks[*task].messages.iter().any(|message| !is_error_message(message)) {
                    primary.push(ResultsAction::new("terminal", "Show Result Output", "_testing.results.showOutput", vec![json!(result_id), json!(task), json!(test)]));
                }
                secondary.push(ResultsAction::new("list-tree", "Reveal in Test Explorer", "_revealTestInExplorer", vec![json!(test)]));
                if capabilities & GROUP_RUN != 0 {
                    primary.push(ResultsAction::new("run", "Run Test", "vscode.runTestsById", vec![json!(GROUP_RUN), json!(test)]));
                }
                if capabilities & GROUP_DEBUG != 0 {
                    primary.push(ResultsAction::new("debug-alt-small", "Debug Test", "vscode.runTestsById", vec![json!(GROUP_DEBUG), json!(test)]));
                }
            }
            ResultsElement::Older { .. } => {}
        }
        if let ResultsElement::Message { result, task, test, message } = element {
            menu = MenuId::TestMessageContext;
            let message = &self.result_by_id(result).expect("rows come from the results").items[test].tasks[*task].messages[*message];
            context.insert("testMessage".into(), message["contextValue"].clone());
            // testingOutputPeek.ts `TestResultsView` passes `showRevealLocationOnMessages: true`.
            if message["location"].is_object() {
                primary.push(ResultsAction::new("debug-stackframe", "Go to Error", "_testing.results.goToError", vec![message["location"].clone()]));
            }
        }
        context.insert("peek".into(), json!("editor.contrib.testingOutputPeek"));
        context.insert("peekItemType".into(), json!(element.kind()));
        let args = self.results_element_args(element);
        for action in menu_group_actions(&self.menus, menu, &context, |group| group == "inline") {
            if let MenuAction::Command { id, title, .. } = action {
                primary.push(ResultsAction { icon: None, title, command: id, args: args.clone() });
            }
        }
        let contributed = menu_group_actions(&self.menus, menu, &context, |group| group != "inline");
        (primary, secondary, contributed)
    }

    /// `OutputPeekTree.onContextMenu`: the row's primary actions, a separator, then its secondary ones.
    fn show_results_menu(&mut self, element: &ResultsElement, position: gpui::Point<gpui::Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let actions = self.results_menu_actions(element, window);
        let context = self.key_context(window);
        self.show_context_menu_actions(actions, &context, gpui::Bounds::new(position, Default::default()), Vec::new(), window, cx);
    }

    pub(super) fn results_menu_actions(&mut self, element: &ResultsElement, window: &Window) -> Vec<MenuAction> {
        let (primary, secondary, contributed) = self.results_actions(element, window);
        let args = self.results_element_args(element);
        let mut actions: Vec<MenuAction> = primary.into_iter().map(|action| self.bound_action(&action.title, &action.command, action.args)).collect();
        let mut rest: Vec<MenuAction> = secondary.into_iter().map(|action| self.bound_action(&action.title, &action.command, action.args)).collect();
        if !rest.is_empty() && !contributed.is_empty() {
            rest.push(MenuAction::Separator);
        }
        for action in contributed {
            let action = self.forward_with_args(action, &args);
            rest.push(action);
        }
        if !rest.is_empty() {
            actions.push(MenuAction::Separator);
            actions.extend(rest);
        }
        actions
    }

    /// `onDidOpen`: a message shows itself, a test its first message or else its output, the others nothing.
    fn open_results_element(&mut self, element: &ResultsElement) {
        let subject = match element {
            ResultsElement::Message { result, task, test, message } => InspectSubject::Message { result: result.clone(), task: *task, test: test.clone(), message: *message },
            ResultsElement::Test { result: result_id, test, .. } => {
                let result = self.result_by_id(result_id).expect("rows come from the results");
                let first = result.items[test].tasks.iter().enumerate().find_map(|(task, state)| (!state.messages.is_empty()).then_some(task));
                match first {
                    Some(task) => InspectSubject::Message { result: result_id.clone(), task, test: test.clone(), message: 0 },
                    None => InspectSubject::Output { result: result_id.clone(), task: 0, test: test.clone() },
                }
            }
            _ => return,
        };
        self.testing_view.results_subject = Some(subject);
    }

    /// The Test Results view: the opened subject's text and, by `testing.resultsView.layout`, the tree on its right
    /// or left, each half the width (`Sizing.Distribute`).
    pub(super) fn test_results_body(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let content = self.results_content(window, cx);
        let tree = self.results_tree(window, cx);
        let body = div().flex_1().min_h_0().flex();
        match self.setting("testing.resultsView.layout").as_str() {
            Some("treeLeft") => body.child(tree).child(content),
            _ => body.child(content).child(tree),
        }
    }

    fn results_tree(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let mut tree = div()
            .id("test-results-tree")
            .flex_1()
            .min_w_0()
            .overflow_y_scroll()
            .border_l_1()
            .border_color(self.color("panelSection.border"))
            .text_color(self.color("editor.foreground"))
            .flex()
            .flex_col();
        let selected = self.testing_view.results_selected.clone();
        for row in self.results_rows() {
            let is_selected = selected.as_ref() == Some(&row.target().id());
            tree = tree.child(self.results_row(row, is_selected, window, cx));
        }
        tree
    }

    /// `TestRunElementRenderer.doRenderInner`: twistie, state icon, label with its description, and the primary
    /// actions while hovered (testing.css `.testing-stdtree-container`).
    fn results_row(&self, row: ResultsRow, selected: bool, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let (label, description, state) = self.results_row_label(&row);
        let twistie_color = self.foreground_or("icon.foreground");
        let hover = self.color("list.hoverBackground");
        let id = row.target().id();
        let mut label_box = div().flex_1().min_w_0().flex().items_baseline().overflow_hidden().whitespace_nowrap().child(div().min_w_0().overflow_hidden().text_ellipsis().child(label));
        if let Some(description) = description.filter(|description| !description.is_empty()) {
            label_box = label_box.child(div().flex_1().min_w_0().overflow_hidden().text_ellipsis().ml(px(6.5)).text_size(px(11.7)).opacity(0.7).child(description));
        }
        let mut actions = div().flex().flex_none().mr(px(10.)).invisible().group_hover("results-row", |actions| actions.visible());
        let (primary, ..) = self.results_actions(&row.element, window);
        for action in primary {
            actions = actions.child(self.results_action_button(action, cx));
        }
        let (toggle, open, menu) = (row.element.id(), row.target().clone(), row.element.clone());
        let collapsible = row.collapsible;
        div()
            .id(gpui::SharedString::from(format!("results-row:{id}")))
            .group("results-row")
            .h(px(ROW_HEIGHT))
            .flex_none()
            .pl(px(8. * row.depth as f32 + 4.))
            .flex()
            .items_center()
            .cursor_pointer()
            .hover(move |row| row.bg(hover))
            .when(selected, |row| row.bg(self.color("list.inactiveSelectionBackground")))
            .child(match row.collapsible {
                true => self.icon(if row.collapsed { "chevron-right" } else { "chevron-down" }, 16., 16., twistie_color),
                false => div().w(px(16.)).flex_none(),
            })
            .child(match state {
                Some(state) => {
                    let (icon, color) = state_icon(state);
                    self.icon(icon, 16., 16., self.foreground_or(color)).mr(px(3.25))
                }
                None => div().w(px(3.25)).flex_none(),
            })
            .child(label_box)
            .child(actions)
            .on_click(cx.listener(move |workbench, _: &ClickEvent, _, cx| {
                workbench.testing_view.results_selected = Some(open.id());
                if collapsible && !workbench.testing_view.results_toggled.remove(&toggle) {
                    workbench.testing_view.results_toggled.insert(toggle.clone());
                }
                workbench.open_results_element(&open);
                cx.notify();
            }))
            .on_mouse_down(MouseButton::Right, cx.listener(move |workbench, event: &MouseDownEvent, window, cx| {
                workbench.show_results_menu(&menu, event.position, window, cx);
            }))
    }

    fn results_action_button(&self, action: ResultsAction, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let foreground = self.foreground_or("icon.foreground");
        let Some(icon) = action.icon else { return self.command_button(&action.command, action.title, action.args, foreground, cx) };
        let (command, args) = (action.command, action.args);
        self.icon(icon, 22., 16., foreground)
            .id(gpui::SharedString::from(format!("results-action-{command}-{}", Value::from(args.clone()))))
            .rounded(px(4.))
            .cursor_pointer()
            .hover(|icon| icon.bg(self.color("toolbar.hoverBackground")))
            .on_mouse_down(MouseButton::Left, super::scm_view::stop_action_mouse_down)
            .on_click(cx.listener(move |workbench, _: &ClickEvent, window, cx| {
                cx.stop_propagation();
                drop(workbench.execute_command(&command, args.clone(), window, cx));
            }))
            .child(self.hover_target(gpui::SharedString::from(format!("results-action-hover-{}", action.title)), HoverContent::Text(action.title), HoverOptions::action_item()))
    }

    /// The subject's text: a message, a task's output or a test's output in a task, as plain lines; a message
    /// with testResultsViewContent.ts `populateFloatingClick`'s button.
    fn results_content(&self, window: &Window, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let mut content = div().id("test-results-output").flex_1().min_w_0().relative().overflow_y_scroll().p(px(8.)).font_family("Menlo").text_size(px(12.)).flex().flex_col();
        let text = match &self.testing_view.results_subject {
            Some(InspectSubject::Task { result, task }) => self.result_by_id(result).and_then(|result| result.tasks.get(*task)).map(|task| task.output.clone()),
            Some(InspectSubject::Output { result, task, test }) => self.result_by_id(result).and_then(|result| result.items.get(test)).map(|item| {
                item.tasks[*task].messages.iter().filter(|message| !is_error_message(message)).map(message_text).collect::<String>()
            }),
            Some(InspectSubject::Message { result, task, test, message }) => self.result_by_id(result).map(|result| message_text(&result.items[test].tasks[*task].messages[*message]).to_owned()),
            None => None,
        };
        for line in super::debug_console::strip_ansi(&text.unwrap_or_default()).lines() {
            content = content.child(div().whitespace_nowrap().child(line.to_owned()));
        }
        content.children(self.results_floating_button(window, cx))
    }

    /// floatingMenu.ts `FloatingClickMenu` of `MenuId.TestMessageContent`: its first item as a button at the
    /// message's bottom right (testing.css `.floating-click-widget`), run with `getMessageArgs`.
    pub(super) fn results_floating_action(&self, window: &Window) -> Option<(String, String, Value)> {
        let Some(InspectSubject::Message { result, task, test, message }) = &self.testing_view.results_subject else { return None };
        let element = ResultsElement::Message { result: result.clone(), task: *task, test: test.clone(), message: *message };
        let item = &self.result_by_id(result)?.items[test];
        let value = &item.tasks[*task].messages[*message];
        let mut context: HashMap<String, Value> = self.key_context(window);
        context.insert("testMessage".into(), json!(value["contextValue"].as_str().unwrap_or_default()));
        context.insert("testResultOutdated".into(), json!(item.retired));
        let first = menu_actions(&self.menus, MenuId::TestMessageContent, &context).into_iter().find_map(|action| match action {
            MenuAction::Command { id, title, .. } => Some((id, title)),
            _ => None,
        })?;
        Some((first.0, first.1, self.message_args(&element)))
    }

    fn results_floating_button(&self, window: &Window, cx: &mut Context<Self>) -> Option<gpui::Stateful<Div>> {
        let (command, title, arg) = self.results_floating_action(window)?;
        let background = self.theme.color("button.background").unwrap_or(self.color("editor.background"));
        let foreground = self.theme.color("button.foreground").unwrap_or(self.color("editor.foreground"));
        let mut button = div()
            .id("test-message-floating-click")
            .absolute()
            .right(px(20.))
            .bottom(px(10.))
            .px(px(11.))
            .py(px(6.))
            .rounded(px(2.))
            .cursor_pointer()
            .bg(background)
            .text_color(foreground)
            .text_size(px(13.))
            .child(title)
            .on_click(cx.listener(move |workbench, _: &ClickEvent, window, cx| {
                drop(workbench.execute_command(&command, vec![arg.clone()], window, cx));
            }));
        if let Some(border) = self.theme.color("contrastBorder") {
            button = button.border_1().border_color(border);
        }
        Some(button)
    }
}

#[cfg(test)]
mod tests;
