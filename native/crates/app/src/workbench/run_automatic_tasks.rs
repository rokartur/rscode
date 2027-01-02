//! runAutomaticTasks.ts: once the workspace is trusted, the tasks whose `runOptions.runOn` is `folderOpen` start, if
//! `task.allowAutomaticTasks` allows them or the user allows them when asked; and Manage Automatic Tasks.

use std::path::PathBuf;

use futures::channel::oneshot;
use gpui::{Context, Window};
use serde_json::{Value, json};

use super::Workbench;
use crate::commands::Outcome;
use crate::notifications::Severity;
use crate::quick_input::{Entry, Item, Kind, QuickInput};
use crate::tasks::configuration::Task;

/// `HAS_PROMPTED_FOR_AUTOMATIC_TASKS`: workspace storage, so the prompt shows once per workspace.
const HAS_PROMPTED_FOR_AUTOMATIC_TASKS: &str = "task.hasPromptedForAutomaticTasks.v2";
const ALLOW_AUTOMATIC_TASKS: &str = "task.allowAutomaticTasks";
const NLS: &str = "vs/workbench/contrib/tasks/browser/runAutomaticTasks";

fn localize(key: &str, message: &str) -> String {
    crate::nls::localize_key(Some(&format!("{NLS}#{key}")), message).into_owned()
}

/// `task.runOptions.runOn === RunOnOptions.folderOpen`.
fn runs_on_folder_open(task: &Task) -> bool {
    task.run_options["runOn"] == "folderOpen"
}

impl Workbench {
    pub(super) fn register_manage_automatic_tasks(&mut self) {
        self.commands.register("workbench.action.tasks.manageAutomaticRunning", |workbench, _, window, cx| workbench.manage_automatic_tasks(window, cx));
    }

    /// `_tryRunTasks`, when the window opens and when the workspace becomes trusted: once per window, in a trusted
    /// workspace, unless the user set `task.allowAutomaticTasks` to `off` themselves. Upstream waits 10 s more for a
    /// tasks.json a remote reads late; the port reads the local files the window opened with.
    pub(crate) fn run_automatic_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.workspace_trust.is_trusted() || self.tasks.ran_automatic_tasks {
            return;
        }
        let inspected = self.settings.lock().unwrap().configuration.inspect(ALLOW_AUTOMATIC_TASKS, &Default::default());
        let user_value = inspected.user_local.value.or(inspected.application.value);
        if inspected.value.as_ref().and_then(Value::as_str) == Some("off") && user_value.is_some() {
            return;
        }
        self.tasks.ran_automatic_tasks = true;
        // `_findAutoTasks`: the workspace's tasks.json tasks and configurations, never a provided task alone.
        let tasks: Vec<Task> = self.configured_tasks().into_iter().filter(runs_on_folder_open).collect();
        if tasks.is_empty() {
            return;
        }
        self.run_automatic_tasks_with_permission(tasks, window, cx);
    }

    /// `_runWithPermission`: with `task.allowAutomaticTasks` `on` the tasks run; otherwise the workspace is asked once.
    fn run_automatic_tasks_with_permission(&mut self, tasks: Vec<Task>, window: &mut Window, cx: &mut Context<Self>) {
        if self.setting(ALLOW_AUTOMATIC_TASKS) == "on" {
            return self.start_automatic_tasks(tasks, window, cx);
        }
        if self.workspace_storage.lock().unwrap().get(HAS_PROMPTED_FOR_AUTOMATIC_TASKS) == Some("true") {
            return;
        }
        let locations = self.automatic_task_locations(&tasks);
        let names: Vec<&str> = tasks.iter().map(|task| task.label.as_str()).collect();
        let shown: Vec<String> = locations.iter().map(|location| location.display().to_string()).collect();
        let message = crate::nls::localize_args(
            &format!("{NLS}#tasks.run.allowAutomatic"),
            "This workspace has tasks ({0}) defined ({1}) that can launch processes automatically when you open this workspace. Do you want to allow automatic tasks to run in all trusted workspaces?",
            &[&names.join(", "), &shown.join(", ")],
        );
        let open = if locations.len() == 1 { localize("openTask", "Open File") } else { localize("openTasks", "Open Files") };
        let answer = self.prompt_notification(Severity::Info, message, &[&localize("allow", "Allow"), &localize("disallow", "Disallow"), &open]);
        self.workspace_storage.lock().unwrap().set(HAS_PROMPTED_FOR_AUTOMATIC_TASKS, "true".into());
        cx.spawn_in(window, async move |workbench, cx| {
            let choice = answer.await.ok().and_then(Result::ok).and_then(|choice| choice.as_u64());
            let _ = workbench.update_in(cx, |workbench, window, cx| match choice {
                Some(0) => {
                    workbench.update_user_setting(ALLOW_AUTOMATIC_TASKS, json!("on"));
                    workbench.start_automatic_tasks(tasks, window, cx);
                }
                Some(1) => workbench.update_user_setting(ALLOW_AUTOMATIC_TASKS, json!("off")),
                Some(2) => {
                    for location in locations {
                        workbench.open_file_in_active_group("file", location, true, window, cx);
                    }
                }
                _ => {}
            });
        })
        .detach();
    }

    /// `_runTasks`: a tasks.json task runs as it is; a configuration runs as the provided task it configures, looked
    /// up in the configuration's own folder (`getTask(folder, …)`): a provided task's id is its extension and
    /// definition, the same in every folder. The tasks.json tasks start at once, so a provider that is slow or never
    /// answers holds back only the configurations. Each runs only while the workspace is still trusted
    /// (`_canRunTasks`).
    fn start_automatic_tasks(&mut self, tasks: Vec<Task>, window: &mut Window, cx: &mut Context<Self>) {
        let (configurations, plain): (Vec<Task>, Vec<Task>) = tasks.into_iter().partition(|task| task.configures);
        self.run_automatic_task_list(plain, window, cx);
        if configurations.is_empty() {
            return;
        }
        let fetched = self.fetch_tasks(None, cx);
        cx.spawn_in(window, async move |workbench, cx| {
            let keys: Vec<(Option<PathBuf>, String)> = configurations.into_iter().map(|configuration| (configuration.workspace_folder, configuration.id)).collect();
            let configured = |task: &Task| keys.iter().any(|(folder, id)| *folder == task.workspace_folder && *id == task.id);
            let runnable: Vec<Task> = fetched.await.unwrap_or_default().into_iter().filter(|task| !task.configures && configured(task)).collect();
            let _ = workbench.update_in(cx, |workbench, window, cx| workbench.run_automatic_task_list(runnable, window, cx));
        })
        .detach();
    }

    /// A task of a folder removed while the providers were asked (`onWillRemoveFolders` stops only running tasks)
    /// does not start.
    fn run_automatic_task_list(&mut self, tasks: Vec<Task>, window: &mut Window, cx: &mut Context<Self>) {
        let folders: Vec<PathBuf> = self.folder_paths().into_iter().flatten().collect();
        for task in tasks {
            let in_workspace = task.workspace_folder.as_ref().is_none_or(|folder| folders.contains(folder));
            if self.workspace_trust.is_trusted() && in_workspace {
                drop(self.run_task(task, window, cx));
            }
        }
    }

    /// `_getTaskSource`: the tasks.json of each task's folder, or the workspace file; none for a user task.
    fn automatic_task_locations(&self, tasks: &[Task]) -> Vec<PathBuf> {
        let workspace_file = self.workspace().and_then(|workspace| workspace.file.clone());
        let mut locations = Vec::new();
        for task in tasks.iter().filter(|task| !task.is_user()) {
            let Some(folder) = &task.workspace_folder else { continue };
            let file = [".vscode", ".rscode"].iter().map(|dir| folder.join(dir).join("tasks.json")).find(|file| file.exists());
            if let Some(location) = file.or_else(|| workspace_file.clone())
                && !locations.contains(&location)
            {
                locations.push(location);
            }
        }
        locations
    }

    /// `ManageAutomaticTaskRunning`: Allow or Disallow Automatic Tasks, written to the user settings.
    fn manage_automatic_tasks(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let mut input = QuickInput::new(0, Kind::QuickPick);
        let labels = [localize("workbench.action.tasks.allowAutomaticTasks", "Allow Automatic Tasks"), localize("workbench.action.tasks.disallowAutomaticTasks", "Disallow Automatic Tasks")];
        input.set_items(labels.into_iter().enumerate().map(|(handle, label)| Entry::Item(Item { handle: handle as i64, label: label.into(), ..Item::default() })).collect());
        let picked = self.choose(input, window, cx);
        let (done, receiver) = oneshot::channel();
        cx.spawn(async move |workbench, cx| {
            if let Ok(Ok(handle)) = picked.await
                && let Some(handle) = handle.as_u64()
            {
                let value = if handle == 0 { "on" } else { "off" };
                let _ = workbench.update(cx, |workbench, _| workbench.update_user_setting(ALLOW_AUTOMATIC_TASKS, json!(value)));
            }
            let _ = done.send(Ok(Value::Null));
        })
        .detach();
        Outcome::Pending(receiver)
    }
}

#[cfg(test)]
mod tests {
    use std::path::{Path, PathBuf};

    use futures::FutureExt;
    use serde_json::{Value, json};

    use crate::workbench::Workbench;
    use crate::workbench::task_service::TaskService;

    /// A folder whose tasks.json configures a `cppbuild` task that runs on folder open, beside one that does not, with
    /// the user settings `user`.
    fn folder_with_automatic_task<'a>(name: &str, user: Value, cx: &'a mut gpui::TestAppContext) -> (gpui::Entity<Workbench>, std::sync::mpsc::Receiver<crate::host_sync::HostMessage>, PathBuf, &'a mut gpui::VisualTestContext) {
        folders_with_automatic_task(name, user, &[], &[], cx)
    }

    /// `folder_with_automatic_task`, with the folders `others` beside `a`, which have no tasks.json, and the tasks
    /// `extra` added to `a`'s tasks.json.
    fn folders_with_automatic_task<'a>(name: &str, user: Value, others: &[&str], extra: &[Value], cx: &'a mut gpui::TestAppContext) -> (gpui::Entity<Workbench>, std::sync::mpsc::Receiver<crate::host_sync::HostMessage>, PathBuf, &'a mut gpui::VisualTestContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let theme = crate::theme::load_theme(&[exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
        let dir = std::env::temp_dir().join(format!("code-gpui-auto-task-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let task = |label: &str, run_on: &str| json!({ "type": "cppbuild", "label": label, "command": "/usr/bin/g++", "args": [label], "problemMatcher": [], "runOptions": { "runOn": run_on } });
        std::fs::create_dir_all(dir.join("a/.vscode")).unwrap();
        std::fs::write(dir.join("a/.vscode/tasks.json"), json!({ "version": "2.0.0", "tasks": ([task("on open", "folderOpen"), task("by hand", "default")].into_iter().chain(extra.iter().cloned()).collect::<Vec<_>>()) }).to_string()).unwrap();
        std::fs::create_dir_all(dir.join("User")).unwrap();
        std::fs::write(dir.join("User/settings.json"), user.to_string()).unwrap();
        let workspace = if others.is_empty() {
            config::workspace::Workspace::folder(dir.join("a"))
        } else {
            let folders: Vec<Value> = std::iter::once("a").chain(others.iter().copied()).map(|folder| json!({ "path": folder })).collect();
            others.iter().for_each(|other| std::fs::create_dir_all(dir.join(other)).unwrap());
            std::fs::write(dir.join("both.code-workspace"), json!({ "folders": folders }).to_string()).unwrap();
            config::workspace::Workspace::from_file(dir.join("both.code-workspace"))
        };
        let (sender, host) = std::sync::mpsc::channel();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), Some(workspace.clone()), crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(sender), cx));
        let settings = config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), Some(workspace));
        let contributes = json!({ "taskDefinitions": [{ "type": "cppbuild", "required": ["command"], "properties": { "command": { "type": "string" }, "args": { "type": "array" } } }] });
        workbench.update(cx, |workbench, _| {
            *workbench.settings.lock().unwrap() = settings;
            workbench.tasks = TaskService::new(&[("ms-vscode.cpptools", &contributes)]);
            workbench.tasks.providers.push((1, "cppbuild".into()));
        });
        (workbench, host, dir, cx)
    }

    /// Answers `$resolveTask` with the configured task, run by a custom execution, so no process starts.
    fn answer_host(host: &std::sync::mpsc::Receiver<crate::host_sync::HostMessage>, cx: &mut gpui::VisualTestContext) {
        answer_host_providing(host, &[], cx);
    }

    /// `answer_host`, with `provided` as the answer to `$provideTasks`.
    fn answer_host_providing(host: &std::sync::mpsc::Receiver<crate::host_sync::HostMessage>, provided: &[Value], cx: &mut gpui::VisualTestContext) {
        for _ in 0..6 {
            cx.run_until_parked();
            for message in host.try_iter() {
                let answer = match message.method {
                    "$provideTasks" => json!({ "tasks": provided }),
                    "$resolveTask" => {
                        let configuration = &message.args[1];
                        json!({ "_id": configuration["_id"], "name": configuration["name"], "definition": configuration["definition"], "source": { "label": "C/C++", "extensionId": "ms-vscode.cpptools" }, "execution": { "customExecution": "customExecution" }, "problemMatchers": [] })
                    }
                    _ => Value::Null,
                };
                if let Some(reply) = message.reply {
                    let _ = reply.send(Ok(answer));
                }
            }
        }
    }

    fn running(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext) -> Vec<String> {
        workbench.read_with(cx, |workbench, _| workbench.running_tasks().into_iter().map(|task| task.label).collect())
    }

    fn notifications(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext) -> Vec<String> {
        workbench.read_with(cx, |workbench, _| workbench.notifications.model.items.iter().map(|item| item.message.raw.clone()).collect())
    }

    /// rscode#1815: with `task.allowAutomaticTasks` `on`, the folder's `folderOpen` task starts when the window opens,
    /// once, and the other task does not.
    #[gpui::test]
    fn a_folder_open_task_runs_when_automatic_tasks_are_on(cx: &mut gpui::TestAppContext) {
        let (workbench, host, dir, cx) = folder_with_automatic_task("on", json!({ "task.allowAutomaticTasks": "on" }), cx);
        workbench.update_in(cx, |workbench, window, cx| workbench.run_automatic_tasks(window, cx));
        answer_host(&host, cx);
        assert_eq!(running(&workbench, cx), ["on open"]);
        assert!(notifications(&workbench, cx).is_empty(), "nothing asks");
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.tasks.active.clear();
            workbench.run_automatic_tasks(window, cx);
        });
        answer_host(&host, cx);
        assert!(running(&workbench, cx).is_empty(), "the tasks run once per window");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `_runWithPermission`: with the default `off` the workspace is asked once; Allow writes `on` and runs the task.
    #[gpui::test]
    fn the_default_asks_once_and_allow_runs_the_task(cx: &mut gpui::TestAppContext) {
        let (workbench, host, dir, cx) = folder_with_automatic_task("ask", json!({}), cx);
        workbench.update_in(cx, |workbench, window, cx| workbench.run_automatic_tasks(window, cx));
        answer_host(&host, cx);
        assert!(running(&workbench, cx).is_empty(), "nothing runs before the answer");
        let shown = notifications(&workbench, cx);
        assert_eq!(shown.len(), 1);
        assert!(shown[0].contains("(on open)") && shown[0].contains(&dir.join("a").join(".vscode").join("tasks.json").display().to_string()), "{}", shown[0]);
        workbench.update_in(cx, |workbench, window, cx| {
            let key = workbench.notifications.model.items[0].key;
            workbench.run_notification_action(key, 0, window, cx);
        });
        answer_host(&host, cx);
        assert_eq!(running(&workbench, cx), ["on open"]);
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.setting("task.allowAutomaticTasks")), "on");
        // A later window of the same workspace is not asked again.
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.tasks.ran_automatic_tasks = false;
            workbench.settings.lock().unwrap().update_value("task.allowAutomaticTasks", None, config::service::Target::User, None, &[]).unwrap();
            workbench.notifications.model.items.clear();
            workbench.run_automatic_tasks(window, cx);
        });
        answer_host(&host, cx);
        assert!(notifications(&workbench, cx).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `_findAutoTasks` looks a configuration's task up in its own folder: when the provider gives the same task in
    /// `a` and `b`, the same id in both, only `a`'s, which `a`'s tasks.json sets to run on folder open, starts.
    #[gpui::test]
    fn a_configuration_runs_only_its_own_folders_provided_task(cx: &mut gpui::TestAppContext) {
        let (workbench, host, dir, cx) = folders_with_automatic_task("folders", json!({ "task.allowAutomaticTasks": "on" }), &["b"], &[], cx);
        let provided = |folder: &str| json!({ "name": "build", "definition": { "type": "cppbuild", "command": "/usr/bin/g++", "args": ["on open"] }, "source": { "label": "C/C++", "extensionId": "ms-vscode.cpptools", "scope": crate::uri::Uri::file(&dir.join(folder).to_string_lossy()).to_json() }, "execution": { "customExecution": "customExecution" }, "problemMatchers": [] });
        let provided = [provided("a"), provided("b")];
        workbench.update_in(cx, |workbench, window, cx| workbench.run_automatic_tasks(window, cx));
        answer_host_providing(&host, &provided, cx);
        assert_eq!(running(&workbench, cx), ["on open"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A folder removed while the providers are asked: its configuration's task does not start, the other folder's
    /// does.
    #[gpui::test]
    fn a_removed_folders_queued_task_does_not_start(cx: &mut gpui::TestAppContext) {
        let (workbench, host, dir, cx) = folders_with_automatic_task("removed", json!({ "task.allowAutomaticTasks": "on" }), &["b"], &[], cx);
        // `b` gets the same tasks.json as `a`, read again as the window would.
        std::fs::create_dir_all(dir.join("b/.vscode")).unwrap();
        std::fs::copy(dir.join("a/.vscode/tasks.json"), dir.join("b/.vscode/tasks.json")).unwrap();
        workbench.update(cx, |workbench, _| {
            let workspace = workbench.workspace().cloned();
            *workbench.settings.lock().unwrap() = config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), workspace);
        });
        let provided = |folder: &str| json!({ "name": "build", "definition": { "type": "cppbuild", "command": "/usr/bin/g++", "args": ["on open"] }, "source": { "label": "C/C++", "extensionId": "ms-vscode.cpptools", "scope": crate::uri::Uri::file(&dir.join(folder).to_string_lossy()).to_json() }, "execution": { "customExecution": "customExecution" }, "problemMatchers": [] });
        let provided = [provided("a"), provided("b")];
        workbench.update_in(cx, |workbench, window, cx| workbench.run_automatic_tasks(window, cx));
        let removed = workbench.update_in(cx, |workbench, window, cx| workbench.update_workspace_folders(1, 1, Vec::new(), true, window, cx));
        assert_eq!(removed, Ok(()));
        answer_host_providing(&host, &provided, cx);
        let folders: Vec<PathBuf> = workbench.read_with(cx, |workbench, _| workbench.running_tasks().into_iter().filter_map(|task| task.workspace_folder).collect());
        assert_eq!(folders, [dir.join("a")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// terminalTaskSystem.ts `assertTaskWorkspaceTrust` after `_acquireInput`: trust revoked while a task waits for
    /// its input ends it without running.
    #[gpui::test]
    fn a_task_waiting_for_its_input_does_not_start_once_trust_is_revoked(cx: &mut gpui::TestAppContext) {
        use crate::workspace_trust::{Startup, WorkspaceTrust};
        let (workbench, _host, dir, cx) = folder_with_automatic_task("revoked", json!({}), cx);
        let waiting = json!({ "label": "waiting", "type": "shell", "command": "echo ${input:name}", "problemMatcher": [] });
        let inputs = json!([{ "id": "name", "type": "promptString", "description": "Name", "default": "x" }]);
        std::fs::write(dir.join("a/.vscode/tasks.json"), json!({ "version": "2.0.0", "tasks": [waiting], "inputs": inputs }).to_string()).unwrap();
        let ended = workbench.update_in(cx, |workbench, window, cx| {
            let workspace = workbench.workspace().cloned();
            *workbench.settings.lock().unwrap() = config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), workspace.clone());
            workbench.workspace_trust = {
                let workspace_storage = workbench.workspace_storage.clone();
                let startup = Startup { enabled: true, workspace: workspace.as_ref(), empty_window_trusted: false, workspace_storage: &mut workspace_storage.lock().unwrap(), user_data: Path::new("") };
                WorkspaceTrust::new(std::sync::Arc::new(std::sync::Mutex::new(storage::Storage::in_memory())), startup)
            };
            workbench.set_workspace_trust(true, window, cx);
            assert!(workbench.workspace_trust.is_trusted());
            let task = workbench.configured_tasks().into_iter().find(|task| task.label == "waiting").expect("the task is configured");
            workbench.run_task(task, window, cx)
        });
        cx.run_until_parked();
        assert!(workbench.read_with(cx, |workbench, _| workbench.quick_inputs.current().is_some()), "the input is asked for");
        // The trust model alone: `set_workspace_trust` would also restart the extension host.
        workbench.update(cx, |workbench, _| {
            let storage = workbench.workspace_storage.clone();
            assert_eq!(workbench.workspace_trust.set_workspace_trust(false, &mut storage.lock().unwrap(), false), Ok(true));
        });
        workbench.update_in(cx, |workbench, window, cx| {
            let id = workbench.quick_inputs.current().expect("the prompt is still open").id;
            workbench.quick_inputs.get_mut(id).unwrap().accept_from_ui();
            workbench.flush_quick_input_events(window, cx);
        });
        cx.run_until_parked();
        assert!(running(&workbench, cx).is_empty(), "{:?}", running(&workbench, cx));
        assert_eq!(ended.now_or_never(), Some(Ok(None)), "the run ends without an exit code");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `_runTasks` starts a tasks.json task at once: a provider that never answers holds back only the
    /// configuration it would resolve.
    #[gpui::test]
    fn a_tasks_json_task_starts_while_the_providers_are_silent(cx: &mut gpui::TestAppContext) {
        let plain = json!({ "label": "plain", "type": "shell", "command": "echo plain", "problemMatcher": [], "runOptions": { "runOn": "folderOpen" } });
        let (workbench, host, dir, cx) = folders_with_automatic_task("silent", json!({ "task.allowAutomaticTasks": "on" }), &[], &[plain], cx);
        workbench.update_in(cx, |workbench, window, cx| workbench.run_automatic_tasks(window, cx));
        // The host's requests stay unanswered: their replies are held, not dropped.
        let mut unanswered = Vec::new();
        for _ in 0..6 {
            cx.run_until_parked();
            unanswered.extend(host.try_iter());
        }
        assert_eq!(running(&workbench, cx), ["plain"]);
        drop(unanswered);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// abstractTaskService.ts `_getGroupedTasks`: a provider that does not answer `$provideTasks` in 5 s gives no
    /// tasks, so the list, which a task's `dependsOn` waits for, still comes.
    #[gpui::test]
    fn a_silent_provider_does_not_hold_back_the_task_list(cx: &mut gpui::TestAppContext) {
        let plain = json!({ "label": "plain", "type": "shell", "command": "echo plain", "problemMatcher": [] });
        let (workbench, host, dir, cx) = folders_with_automatic_task("list", json!({}), &[], &[plain], cx);
        let mut fetched = workbench.update(cx, |workbench, cx| workbench.fetch_tasks(None, cx));
        let mut unanswered = Vec::new();
        let mut asked = Vec::new();
        for _ in 0..4 {
            cx.run_until_parked();
            for message in host.try_iter() {
                asked.push(message.method);
                unanswered.push(message);
            }
            cx.executor().advance_clock(std::time::Duration::from_secs(5));
        }
        cx.run_until_parked();
        assert!(asked.contains(&"$provideTasks"), "{asked:?}");
        let tasks = fetched.try_recv().expect("the fetch is not cancelled").expect("the fetch is done");
        assert!(tasks.iter().any(|task| task.label == "plain"));
        drop(unanswered);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An `off` the user set neither runs nor asks.
    #[gpui::test]
    fn off_set_by_the_user_neither_runs_nor_asks(cx: &mut gpui::TestAppContext) {
        let (workbench, host, dir, cx) = folder_with_automatic_task("off", json!({ "task.allowAutomaticTasks": "off" }), cx);
        workbench.update_in(cx, |workbench, window, cx| workbench.run_automatic_tasks(window, cx));
        answer_host(&host, cx);
        assert!(running(&workbench, cx).is_empty());
        assert!(notifications(&workbench, cx).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `onDidChangeTrust`: in Restricted Mode nothing runs, and trusting the workspace starts the task.
    #[gpui::test]
    fn an_untrusted_workspace_runs_the_task_once_trusted(cx: &mut gpui::TestAppContext) {
        use crate::workspace_trust::{Startup, WorkspaceTrust};
        let (workbench, host, dir, cx) = folder_with_automatic_task("untrusted", json!({ "task.allowAutomaticTasks": "on" }), cx);
        workbench.update_in(cx, |workbench, window, cx| {
            let workspace = workbench.workspace().cloned();
            let trust = {
                let workspace_storage = workbench.workspace_storage.clone();
                let startup = Startup { enabled: true, workspace: workspace.as_ref(), empty_window_trusted: false, workspace_storage: &mut workspace_storage.lock().unwrap(), user_data: Path::new("") };
                WorkspaceTrust::new(std::sync::Arc::new(std::sync::Mutex::new(storage::Storage::in_memory())), startup)
            };
            workbench.workspace_trust = trust;
            workbench.run_automatic_tasks(window, cx);
        });
        answer_host(&host, cx);
        assert!(running(&workbench, cx).is_empty());
        workbench.update_in(cx, |workbench, window, cx| workbench.set_workspace_trust(true, window, cx));
        answer_host(&host, cx);
        assert_eq!(running(&workbench, cx), ["on open"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
