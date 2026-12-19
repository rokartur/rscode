# Plan mode UX — wireframe (Grok-aligned)

**Goal:** Match Grok plan mode behavior: investigate read-only, write only to a plan artifact, then promote to implementation.

## States

1. **Plan (active)** — `Mode::Plan`, approval Ask or AutoEdits for reads only.
2. **Plan file** — Workspace file `.rscode/agents/plan.md` (or user-picked path in session metadata).
3. **Implement** — User clicks **Implement plan** → switch to `Mode::Agent`, inject plan body into next user turn or system slice.

## Composer chrome (Plan mode)

```
┌─────────────────────────────────────────────────────────┐
│ Mode: Plan ▾  ·  Ask first ▾     MCP · fast-playwright  │
├─────────────────────────────────────────────────────────┤
│ Context: @file:src/foo.rs  (chips, read-only attach)   │
├─────────────────────────────────────────────────────────┤
│ Ask a question or request a plan…                      │
│                                                         │
├─────────────────────────────────────────────────────────┤
│ [Open plan.md]  [Implement plan → Agent]   Submit ⏎    │
└─────────────────────────────────────────────────────────┘
```

- **Open plan.md** — `vscode.open` beside editor; create empty template if missing.
- **Implement plan** — disabled until `plan.md` non-empty; confirms mode switch + optional Bypass warning.

## Policy gates (`policy.rs`)

| Tool | Plan | Agent |
|------|------|-------|
| read_file, list_files, search | Allow | Allow |
| edit_file | Deny except `plan.md` path | Ask/Auto/Bypass |
| terminal, delegate_edit | Deny | Agent only |
| browser_execute (MCP) | Deny | Ask/Bypass |
| browser_navigate (MCP) | Allow read-only mirror | Allow |

## Transcript

- Assistant plan output rendered as markdown (existing `markdown.rs`).
- Tool rows tagged `[Plan]` when `Mode::Plan` at send time (metadata on turn).

## Persistence

- `agents.plan_path` in workspace storage per session id.
- Policy persisted via `policy_store.rs` (mode + approval).

## Acceptance criteria

- [ ] **Open plan.md** opens the session’s plan beside the editor, creating it if missing and preserving existing content.
- [ ] Plan mode allows reads, searches, and read-only browser navigation. It limits edits to the session’s plan file and blocks terminal commands, delegated edits, and `browser_execute`.
- [ ] The transcript renders plans as Markdown and keeps the `[Plan]` tag on tool rows sent in Plan mode after a mode switch.
- [ ] Reopening a session restores its plan path, mode, and approval setting.
- [ ] **Implement plan** stays disabled while the plan is missing or empty. Confirming the switch enters Agent mode and includes the current plan in the next turn; canceling keeps Plan mode active.

## Implementation phases

1. **P1** — Open/create `plan.md` button; policy exception for plan path on `edit_file`.
2. **P2** — Implement plan CTA + system instruction on mode switch.
3. **P3** — Grok-style “plan hold” for headless runs (runner flag).

## Not in v1

- Separate plan editor webview
- Auto-split plan into tasks (Grok `plan.json` / TODO sync)
