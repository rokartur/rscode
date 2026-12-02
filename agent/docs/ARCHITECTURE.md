# Agent harness architecture (scaffold)

Status: scaffold only. No runtime crates, LLM providers, or chat UI in this phase.

ORRRCSVS will add an agent harness beside VSRustium without absorbing the port. Upstream left AI features out of VSRustium on purpose; this overlay is where that work lives until a later phase adds thin integration points.

**Feature checklist:** [`FEATURES.md`](FEATURES.md) — every agentic feature, unique gap, phase, and MVP cut. Update statuses there when work lands.

**In-editor Graphify (C2 UI):** `native/crates/app/src/workbench/graphify.rs` — Explorer button + palette + folder-open offer call `graphify update` off the UI thread. Keep further agent-tool integration under `agent/`.

## Intended boundaries (future)

| Area | Likely home | Notes |
|---|---|---|
| Agent loop, tools, providers | `agent/` (later maybe `native/crates/agent_*`) | Keep out of `port/` ledger units until intentional |
| Chat / agent UI | Thin hooks in `native/crates/app` workbench | Prefer additive views; avoid rewriting 1:1 ported parts |
| Editor / workspace tools | Call existing models via Workbench-owned APIs | Follow `ARCHITECTURE.md` invariants: no second window state owner |
| Extension-based surface | Optional VS Code extension in the Bun exthost | Useful if native hooks are not ready |

## Invariants to preserve when integrating later

- GPUI main thread never waits on network or LLM I/O; run the agent loop off the UI thread.
- Prefer new crates or `agent/` modules over editing large 1:1-ported files.
- Document deliberate differences from VSRustium in overlay docs here, not by silently rewriting `port/notes.md` unless the change is a real port decision.

## Next phase (out of scope now)

- Add a Cargo crate skeleton and workspace membership.
- Define tool traits (read file, edit, terminal, search) against existing `files` / `search` / workbench services.
- Stub a chat panel and provider config with no secrets in-repo.
