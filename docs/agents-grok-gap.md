# Agents UI — Grok Build vs RustCoderAgent

**Status:** living audit (2026-12-19)  
**Sources:** `~/.grok/docs/user-guide/*`, `port/notes.md`, `native/crates/app/src/workbench/agents_window/*`, `docs/integrated-browser-plan.md`

## Architecture intent

RustCoderAgent keeps the **native Rust runner** (`rscode-agent`) as default and may add **optional Grok ACP** later (`port/notes.md`). Grok parity targets **IDE agent UX**, not copying the Grok TUI dashboard wholesale.

---

## Matches (today)

| Grok / Glass expectation | Our implementation |
|--------------------------|-------------------|
| Agents panel + window | `sidebar.rs`, `agents_window.rs`, `workbench.action.openAgentsWindow` |
| Session rail (pin, archive, running-first) | `rail.rs` |
| Streaming transcript + tool rows | `render_transcript`, `tool_cards.rs`, `interaction.rs` `pump` |
| Agent / Edit / Plan + approvals | `modes.rs`, `policy.rs` |
| Trusted vs untrusted BYOK | `profiles.rs`, `session-public-*` |
| Subagent-style delegates | `delegate_review`, `delegate_edit` in `runner.rs` |
| Checkpoints / undo turn | `review.rs`, `checkpoint` |
| Files / changes / terminal dock | `dock.rs`, `changes.rs`, `shell.rs` |
| Skills / MCP discovery | `customize.rs` |
| Scheduled prompts | `automations.rs` |
| Browser mirror (partial) | `browser_mirror.rs`, `browser_prefs.rs`, fast-playwright template |
| Unlimited agent rounds | `runner.rs` loop |

---

## Gaps by priority

### P0

1. **No Grok ACP backend** — reasoning stream, full MCP catalog, `search_tool` / `use_tool`, session files under `~/.grok/sessions/`.
2. **No multi-session dashboard** — peek, dispatch, cross-session “needs input”.
   - **Session grouping** — switch between state (Needs input → Working → Idle) and working directory; preserve grouping and manual row order across restarts (`23-dashboard.md`).
   - **Peek replies and approvals** — reply from the preview, queue messages for busy agents, and answer pending permission requests without opening the session.
   - **Dispatch location** — show the branch and working directory, let users choose another folder, and offer a fresh worktree for the next agent in a Git repo.
3. **Session lifecycle** — no `/rewind`, compaction, fork/resume like Grok `17-sessions.md`.
4. **MCP product** — we use JSON merge; one primary server per turn; no hot reload or oversized spill to session disk.
5. **Permission rules** — no allow/ask/deny rule language or hooks (`22-permissions-and-safety.md`).

### P1

6. **Tool cards** — labels only; no typed icons, browser thumbnails, structured shell rows.
7. **Plan mode UX** — policy denies edits; no dedicated plan file tab or “implement plan”.
8. **Model picker** — grouped catalog and pre-send session binding still rough.
9. **Composer drag-drop** — paste path exists; drop target on prompt (see implementation).
10. **Embedded ↔ standalone** — policy/mode sync via workspace storage (see `policy_store.rs`).

### P2 (browser)

11. Simple Browser **panel reuse** vs new beside tab per URL.
12. Runner hints for `browser_batch_execute` / adaptive snapshots (`integrated-browser-plan.md`).
13. Plan mode should deny risky browser tools explicitly in policy.

---

## Tool card spec (target)

Transcript tool rows (Grok-like):

```
▸ Browsing  https://example.com          [Browser]
▸ read_file  src/main.rs (42 lines)     [Read]
▸ terminal  cargo test -p app           [Shell]
▸ mcp_0_browser_snapshot               [Browser]  Reading page · <120 char excerpt>…
```

Expand shows pretty JSON or diff preview (existing pattern in `agents_window.rs`).

---

## Top fixes (owners)

| # | Item | Owner |
|---|------|--------|
| 1 | ACP POC read-only | DeepSeek + lead |
| 2 | Rail status badges (running / approval / error) | DeepSeek |
| 3 | Persist policy per session | DeepSeek |
| 4 | Plan file flow | DeepSeek |
| 5 | Tool cards v2 | Astra + DeepSeek |
| 6 | Composer drag-drop | DeepSeek |
| 7 | Browser panel reuse | DeepSeek |
| 8 | MCP multi-server / lazy tools | DeepSeek |
| 9 | Rules/hooks slice | DeepSeek |
| 10 | `docs/agents-grok-gap.md` maintenance | Astra |

---

## Out of scope

- Grok TUI dashboard vim UX in GPUI
- `browserView` / CDP re-port
- Replacing Rust runner with grok leader only
