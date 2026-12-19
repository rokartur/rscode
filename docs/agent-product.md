# AgentRust product

**Repository:** AgentRust (this repo; rename from RustCoderAgent). **Not** the RSCode port release train.

## What we ship

AgentRust is a standalone **agent application**: native harness (`native/crates/agent`), GPUI Agents shell (`workbench/agents_window`), sessions, tools, MCP, trust, memory, hooks, and dock surfaces (files, changes, terminal). Users install and run **AgentRust**; they do not need RSCode.

## Out of scope (this product)

- **RSCode workbench chat** — deprecated on this track; not part of AgentRust. Any chat UI inside the old editor shell is unmaintained here. Future chat work for the editor belongs only in [`rokartur/rscode`](https://github.com/rokartur/rscode) as separate PRs.
- **Upstream VS Code port / ledger** — not a dependency for AgentRust releases. The `upstream/`, `port/ledger.md`, and milestone parity work are legacy ballast until the tree is pruned. No obligation to watch upstream for agent features.
- **ACP / Grok agent-host backend** — not planned. Native Rust runner + BYOK only.
- **IDE parity gap audits** — `docs/agents-grok-gap.md` is historical; product goals are AgentRust-first, not full Grok dashboard inside RSCode.

## RSCode relationship (optional companion)

- **Open in IDE** (later): detect `rscode` install or offer download from RSCode releases. Versioned **launch-only** contract (folder, file, line). No shared live session, no chat coupling.
- **Browser mirror:** today `browser_mirror.rs` pushes MCP navigations into RSCode **Simple Browser** (Workbench coupling). **AgentRust direction:** drop in-app mirror; MCP browser tools remain. A **standalone Simple Browser mirror** may be contributed upstream to RSCode only, not required for AgentRust MVP.

  **AgentRust dev flag:** set `AGENTRUST_NO_BROWSER_MIRROR=1` to make browser mirror navigation/extract calls no-ops (logged once per session). It stays off by default for backward compatibility; the MCP browser tools themselves continue to work.

## Repo strategy (current repo, not split)

Stay in this git repository. Shrink over time:

1. **Now** — product spec, AgentRust branding, deprecate editor chat investments; keep building Agents window on existing GPUI `app` crate.
2. **Next** — decouple Agents UI from `Workbench` (dedicated binary / `AgentWorkspace` state).
3. **Later** — remove or archive `upstream/`, `port/ledger`, and unused `app` workbench crates when AgentRust builds without them.

Until step 3, the RSCode-shaped tree may still be **build input**; it is not **product scope**.

## Trust, data, runtime

- Agent owns trust, approvals, hooks, session store (`agents/sessions`, memory dirs, user config).
- Single desktop process, in-process harness (no daemon v1).
- Linux-first releases; other platforms when validated.

## Team swarm and goal mode

The harness exposes arranger tools for multi-subagent work and circular completion against acceptance criteria. Data lives under the trusted workspace in `.rustcoderagent/teams/<mission_id>/` (append-only `board.jsonl` plus `meta.json`) and optionally `goal.json` beside the mission or under `.rustcoderagent/goals/<id>/`.

Call `team_begin` with a `mission_id`, then `team_append` for goals, ownership, interfaces, and findings. Workers never mutate the board: `delegate_swarm` (up to four workers per call) or `delegate_review` / `delegate_explore` / `delegate_edit` pin a board revision and receive new arranger events between subagent tool rounds without canceling in-flight work. Set `untrusted: true` on a delegate or swarm worker when the session has a second provider group configured and the user asked for that route.

The arranger can record file ownership with `team_claim` (`globs` string). Explore and review workers run in parallel, as do edit workers with `worktree: true` and a unique `worker_id` in an active mission. Other edits run sequentially in the main workspace. Run `agentrust cli swarm run <workspace> --mission ID --workers @workers.json --untrusted` to default workers to the secondary provider group; an explicit `untrusted: false` overrides that default.

Goal mode uses `goal_set` (objective, criteria, `verify_loop` or `implement_then_stabilize`, iteration budget), then loops with implementation or tests, `goal_record_iteration`, and `goal_status` until criteria are evidenced. Use `goal_advance_phase` when switching from implement to stabilize in the two-phase mode, then `goal_complete` when verification passes.

## Phase 0 success

Build and run AgentRust without installing RSCode: open trusted folder → run one agent turn → persist session → review an applied edit in the Agents dock.

## Build (shell binary)

From `native/`: `cargo build -p agent_app --bin agentrust`. Run `target/debug/agentrust [folder]`. This entry point does not read `VSCODE_SRC` or start the extension host; full Agents UI migration is tracked in `docs/agent-phase0-plan.md`.