# ORRRCSVS

ORRRCSVS is a soft fork of [VSRustium](https://github.com/rokartur/vsrustium) (VS Code rebuilt in Rust on GPUI). This repository keeps the upstream port and adds an isolated overlay for a future agent harness.

## Remotes

| Remote | URL | Role |
|---|---|---|
| `origin` | https://github.com/vikasdeshmukh63/ORRRCSVS.git | Your fork (push here) |
| `upstream` | https://github.com/rokartur/vsrustium.git | VSRustium (pull updates from here) |

## Pull upstream changes

See [`agent/SYNC.md`](agent/SYNC.md). Short form:

```sh
git fetch upstream
git checkout main
git merge upstream/main
git push origin main
```

Prefer keeping custom work under `agent/` so merges into `native/` and `port/` stay rare.

## Overlay map

| Path | Purpose |
|---|---|
| [`agent/`](agent/) | Agent harness scaffold and sync docs |
| [`AGENTS.overlay.md`](AGENTS.overlay.md) | Soft-fork rules for agents |
| [`.cursor/rules/`](.cursor/rules/) | Cursor rules for overlay vs port work |
| [`AGENTS.md`](AGENTS.md) | Upstream VSRustium agent instructions (with ORRRCSVS pointer at top) |

## Build

Follow the VSRustium [`README.md`](README.md) and [`CONTRIBUTING.md`](CONTRIBUTING.md) for toolchain and build steps. The agent overlay does not change the build in this scaffold phase.
