# ORRRCSVS agent overlay

This directory is the soft-fork home for the future agent harness on top of VSRustium.

ORRRCSVS keeps upstream VSRustium (`native/`, `port/`, and the VS Code checkout in `upstream/`) intact so `git merge upstream/main` stays easy. Put harness design, docs, and (later) runtime code under `agent/` first; only add thin hooks into `native/` or `port/` when a later phase needs them.

## What belongs here

- Harness architecture notes and sync docs (`docs/`, `SYNC.md`).
- Future agent crates, prompts, tool schemas, and integration stubs—still under `agent/` until wired into the Cargo workspace on purpose.
- Overlay-only decisions that must not rewrite upstream ledger or 1:1 port rules.

## What does not belong here

- Edits that belong in VSRustium's port (`native/`, `port/ledger.md`, `port/notes.md`) unless they are deliberate integration hooks documented in `SYNC.md`.
- Credentials, API keys, personal data, or private URLs (this tree is public).

## Related docs

- Upstream agent rules: [`AGENTS.md`](../AGENTS.md)
- Soft-fork overlay rules: [`AGENTS.overlay.md`](../AGENTS.overlay.md)
- Human remotes and product note: [`ORRRCSVS.md`](../ORRRCSVS.md)
- Pull upstream: [`SYNC.md`](SYNC.md)
- Future harness shape: [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)
- Feature roadmap (what to build): [`docs/FEATURES.md`](docs/FEATURES.md)
