# Syncing VSRustium into ORRRCSVS

Remotes (set once after clone):

- `origin` → `https://github.com/vikasdeshmukh63/ORRRCSVS.git` (this soft fork)
- `upstream` → `https://github.com/rokartur/vsrustium.git` (VSRustium)

## Pull upstream into `main`

```sh
git fetch upstream
git checkout main
git merge upstream/main
# resolve conflicts; prefer upstream in native/ and port/
git push origin main
```

## Conflict policy

- In `native/`, `port/`, and upstream-owned docs (`ARCHITECTURE.md`, VSRustium sections of `AGENTS.md`, `.agents/skills/`): prefer upstream unless the conflict is an intentional ORRRCSVS hook you already documented.
- In `agent/`, `.cursor/rules/`, `AGENTS.overlay.md`, and `ORRRCSVS.md`: prefer our overlay.
- Never edit the VS Code tree under `upstream/` in git history; build still checks out the release tag into `upstream/` as VSRustium documents.

## Branch hygiene

- Merge `upstream/main` into `main` (simpler for a public fork).
- Rebase only on private feature branches before they land on `main`.
- After a large sync, optionally re-run VSRustium checks when the toolchain is available (`bun port/tools/ledger-check.ts`, `bun port/tools/docs-check.ts`, `port/tools/cargo-test`).

## Add remotes on a fresh clone

```sh
git clone https://github.com/vikasdeshmukh63/ORRRCSVS.git
cd ORRRCSVS
git remote add upstream https://github.com/rokartur/vsrustium.git
git fetch upstream
```
