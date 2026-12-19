# AgentRust Phase 0: launch without RSCode

**Exit test:** On Linux with a fresh user profile and no RSCode installation, launch `agentrust <folder>`, grant trust, run one BYOK turn, save the session and review an applied edit in the Changes dock. Relaunch and reopen the transcript. This follows [the product brief](agent-product.md) and the [AgentRust decision](../port/notes.md#agentrust-product-this-repository), which supersedes the older hybrid ACP proposal.

## Target layout

Keep one repository and one desktop process. Under `native/crates/`, the dependency runs from the new `agent_app` package to `agent` (existing Cargo name `rscode-agent`). The runner stays independent of GPUI. The desktop owns the window, folder selection, trust decisions and user data; the in-process harness enforces tool policy and approvals.

```text
agent/                   Existing library: harness, providers, tools, MCP, sessions, checkpoints
agent_app/               New Cargo package; one binary named agentrust
  Cargo.toml             Explicit binary target, workspace GPUI and local agent dependency
  src/
    main.rs              Process entry, folder argument, GPUI startup and shutdown
    workspace.rs         AgentWorkspace: folder identity, trust, storage and session controller
    agents_window.rs     Top-level GPUI view, drafts, jobs and review state
    agents_window/       Transcript, composer, rail, dashboard, settings and dock
app/                     Legacy RSCode binary, workbench, extension host wiring and editor assets
```

Keep the existing launch path in `app` for comparison until the standalone flow passes. Extract only the input, rendering and platform helpers needed by both binaries. Land steps 13–14 together so the editor stays buildable. The final `agent_app` dependency graph excludes `app` and `exthost`.

## Implementation order

Source paths start at `native/crates/`; `native/` and `docs/` paths start at the repository root. The tree above names the proposed destinations.

1. **Pin the reference behavior.** Capture an approved edit, a denied edit, a session reload and a rejected stale hunk before moving the UI. Use a local provider fixture and a disposable folder. `agent/tests/runner_flow.rs::drive`, `app/src/workbench/agents_window/review/tests.rs::keep_then_reject_respects_external_edits`.
2. **Create the binary.** Add the new manifest and `main.rs` under the existing workspace glob. Start GPUI with Linux platform features and an AgentRust app ID. Open an empty window without resolving `VSCODE_SRC`, scanning extensions or starting the editor host. `native/Cargo.toml`, `app/Cargo.toml`, `app/src/main.rs::main`.
3. **Establish ownership.** Create one `AgentWorkspace` per canonical local folder. Let the window hold a strong GPUI entity and callbacks use weak handles. Move the session controller there; replace both `WeakEntity<Workbench>` and the hidden `workspace_owner` lifetime workaround. `app/src/workbench/agents_window.rs::AgentsWindow`, `app/src/workbench/agents_window.rs::AgentsController`.
4. **Unify folder opening.** Route CLI launches, the folder picker and recents through one opener. Use an AgentRust-specific launch socket and focus the existing window for a repeated folder. Reject invalid paths before starting tools. `app/src/launch.rs::socket_path`, `app/src/workbench/agents_window/dock.rs::open_project`, `app/src/workbench/agents_window.rs::open_agents_window`.
5. **Own trust.** Start chat-only. Persist explicit grants by canonical folder in user-owned storage. Expose one trusted-root check for context, tools, hooks, MCP, automations and the dock. Revoke access and cancel pending work on trust loss. `app/src/workbench/agents_window/interaction.rs::trusted_root`, `app/src/workbench/agents_window/customize.rs::trusted_root`, `app/src/workbench/agents_window/automations.rs::trusted`.
6. **Own persistence.** Replace the editor database parent with an AgentRust user-data directory keyed by folder. Keep `agents/sessions` and sibling `agents/memory`, lazy transcript loading and atomic saves. Serialize saves per session, surface errors and drain writes on close. Leave legacy data intact. `app/src/workbench/agents_window.rs::agents_storage_root`, `agent/src/session.rs::save`, `agent/src/memory.rs::resolve_workspace_memory`.
7. **Move preferences and BYOK.** Scope approval modes and plans to folder plus session, MCP choices and schedules to folder. Preserve the user keyring and environment/settings fallback separately from project data. `app/src/workbench/agents_window/policy_store.rs::load`, `app/src/workbench/agents_window/browser_prefs.rs::read_enabled_servers`, `app/src/workbench/agents_window/automations.rs::location`, `app/src/workbench/agents_window/profiles.rs::load`, `agent/src/settings.rs::Profiles`.
8. **Port the window shell.** Bundle icons and strings independently of the editor’s `node_modules` and language packs. Supply colors, title controls, input, clipboard and dialogs. Replace `app/src/codicons.rs::svg_path`. Bind rail, dashboard, transcript and composer to the same selected session and preserve per-session drafts. `app/src/workbench/agents_window.rs::from_workbench`, `app/src/workbench/agents_window/standalone.rs::title`, `app/src/input_box.rs::InputBox`, `app/src/workbench/agents_window/dashboard.rs::sync`, `app/src/workbench/agents_window/rail.rs::render`.
9. **Connect a turn.** Snapshot root, route and policy at submission. Run off the UI thread, route events and approvals by session, and save completed or interrupted history. Discard stale updates after revocation. `app/src/workbench/agents_window/interaction.rs::send_turn`, `app/src/workbench/agents_window/interaction.rs::pump`, `agent/src/harness/run.rs::start_with_routes`, `agent/src/scheduler.rs::enqueue`.
10. **Make browsing MCP-only.** Keep approved MCP calls, results and tool cards. Delete the mirror event, queued URLs, `AGENTRUST_NO_BROWSER_MIRROR` and the test match arm together. Verify navigation returns a result without opening a panel. `agent/src/browser.rs::mirror_url`, `agent/src/harness/loop.rs::run_inner`, `agent/src/harness/run.rs::Browse`, `agent/tests/runner_flow.rs::drive`, `app/src/workbench/agents_window/browser_mirror.rs::open_url`, `app/src/workbench/agents_window.rs::browser_pending`, `app/src/workbench/agents_window/interaction.rs::pump`.
11. **Move Files and Terminal.** Open plans in Files instead of dispatching editor commands. Isolate PTY and grid drawing from editor services. Recheck trust on writes and stop the shell on revocation. `app/src/workbench/agents_window/plan.rs::open_plan_file`, `app/src/workbench/agents_window/files.rs::open_files`, `app/src/workbench/agents_window/shell.rs::open_shell`, `app/src/workbench/terminal_view/grid.rs::paint`.
12. **Complete Changes review.** Before linking `diff`, move upstream fixture discovery from `diff/build.rs::main` to `diff/src/tests.rs::fixtures_dir`. The unconditional call to `native/vscode_src.rs::emit_vscode_src` currently requires a checkout for ordinary builds. Preview proposals in Changes and drive Keep/Reject from applied checkpoints keyed by folder, session and turn. `app/src/workbench/agents_window/changes.rs::preview`, `app/src/workbench/agents_window/review.rs::record`, `app/src/workbench/agents_window/review/hunks.rs::decide`, `agent/src/tools.rs::undo_edit`.
13. **Retire the launch workaround.** Remove `--agents`, its `--sessions` alias, forwarded-launch interception, headless Workbench creation and paired restore. Preserve editor restore and update the CLI help fixture. `app/src/argv.rs::OPTIONS`, `app/src/argv/help-80.txt`, `app/src/argv/tests.rs::help_matches_upstream_text`, `app/src/launch.rs::handle_launches`, `app/src/main.rs::open_startup_window`, `app/src/main.rs::restore_window_layout`, `app/src/windows_state.rs::layout`.
14. **Remove editor integration.** Delete the old module, sidebar, workspace toggle, title action and menu wiring together with the unused runner dependency. `app/src/workbench.rs::Workbench`, `app/src/workbench/agents_window/sidebar.rs::register_agents_sidebar`, `app/src/workbench/agents_window/workspace.rs::set_agent_workspace`, `app/src/workbench/part_grid.rs::middle_section`, `app/src/workbench/view_locations.rs::default_container_location`, `app/src/menus.rs::WORKBENCH_MENUS`, `app/Cargo.toml`.
15. **Prove independence.** In a clean checkout without `upstream/` or `VSCODE_SRC`, run `cargo gc build --locked -p agent_app --bin agentrust` from `native/`. Run outside the checkout with only packaged assets. Repeat the exit test, check icons and the edited file, then decline trust in a second folder and confirm tools stay disabled and the first transcript stays private. `native/Cargo.toml`, `native/Cargo.lock`, `docs/agent-product.md`.

## Delete versus freeze

**Delete at cutover:** the mirror and editor integration above. Keep any future Simple Browser mirror in a separate contribution to [RSCode](https://github.com/rokartur/rscode). A later Open in IDE action may launch a file or folder without sharing a live session.

**Freeze:** `upstream/`, `port/ledger.md`, `port/ledger/`, editor parity work and generated chat shortcuts in `app/src/keybindings/default-*.json`. Give AgentRust its own shortcuts. Exclude legacy tables from the binary and defer bulk deletion until independent builds prove which inputs can be archived.

## Risks and checks

| Risk | Control and failure case |
| --- | --- |
| Checkpoints | Review while the turn’s bounded history is in memory. Change the file externally before Reject; refuse the stale write and preserve unrelated edits. Restart proves transcript persistence only. |
| Trust | Keep folder trust separate from provider choice. Revoke while approval is pending; a late Allow must fail and the terminal must stop. |
| BYOK | Bind keys to profile and endpoint. Switch endpoint or lose the keyring; verify no credential crosses routes or appears in logs or sessions. |
| Parallel CLI agents | Assign one writer to shared window and turn-loop files. Reconcile outstanding edits before moves, then rerun the combined scenario. Use separate worktrees for concurrent edits to the same project. |
