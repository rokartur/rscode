# VSRustium

VS Code rebuilt as a native macOS app in Rust on [GPUI](https://www.gpui.rs). The workbench, editor and services are Rust; extensions run unchanged in VS Code's own extension host, on Bun. The target is 1:1 with VS Code 1.147.0: same look, keyboard, mouse, settings and extension API, checked row by row against the upstream source.

Not a fork of VS Code's TypeScript: this repository holds the port only. Upstream VS Code is a plain checkout of its release tag in `upstream/`, read by the build and never edited; the few edits the extension host needs are `port/patches/*.patch`, applied to a build copy.

## Coverage

<!-- coverage:start -->
**414 of the 433 parts of VS Code 1.147.0 the port covers match upstream 1:1 (95%).** The other 19 work, with open gaps listed below. 154 more are left out on purpose. A part is one upstream folder: a feature, a service or a built-in extension, counted from [port/ledger.md](port/ledger.md).

```mermaid
pie showData
    "Matches VS Code 1:1" : 414
    "Works, with open gaps" : 19
    "Left out on purpose" : 154
```

| What | Matches 1:1 | With gaps | Left out | Done |
|---|---:|---:|---:|---|
| Platform services: files, configuration, keybindings, windows, updates | 69 | 0 | 43 | `████████████████████` 100% |
| Workbench features: debug, Git, terminal, search, settings, extensions view | 61 | 9 | 33 | `█████████████████░░░` 87% |
| Workbench services: editors, views, layout, themes, storage | 63 | 2 | 30 | `███████████████████░` 96% |
| Built-in extensions: languages, themes, Git, Markdown, npm | 88 | 1 | 6 | `███████████████████░` 98% |
| Extension API: the calls extensions make into the editor | 59 | 0 | 30 | `████████████████████` 100% |
| Editor features: find, folding, suggest, hover, multi-cursor | 52 | 3 | 3 | `██████████████████░░` 94% |
| Window parts: title bar, activity bar, side bar, panel, status bar | 9 | 2 | 2 | `████████████████░░░░` 81% |
| Extension host: runs unmodified VS Code extensions | 7 | 0 | 0 | `████████████████████` 100% |
| Base library | 0 | 0 | 5 | all left out |
| Whole-app checks: look, memory, no telemetry, Open VSX gallery | 5 | 0 | 0 | `████████████████████` 100% |
| Text editor core: model, view, cursor | 0 | 2 | 2 | `░░░░░░░░░░░░░░░░░░░░` 0% |
| Port-only features: settings import from VS Code | 1 | 0 | 0 | `████████████████████` 100% |
| **All** | **414** | **19** | **154** | `███████████████████░` 95% |

"Matches 1:1" means upstream's tests or a named check against VS Code pass. Parts that work with open gaps, by gap count:

`workbench/contrib/debug` 21, `workbench/contrib/testing` 9, `workbench/contrib/mergeEditor` 5, `workbench/parts/editor` 5, `workbench/services/views` 4, `editor/contrib/inlineCompletions` 3, `workbench/contrib/extensions` 3, `workbench/services/layout` 3, `workbench/contrib/scm` 2, `workbench/parts/titlebar` 2, `editor/browser` 1, `editor/common` 1, `editor/contrib/codeAction` 1, `editor/contrib/inlayHints` 1, `extension/git` 1, `workbench/contrib/comments` 1, `workbench/contrib/multiDiffEditor` 1, `workbench/contrib/notebook` 1, `workbench/contrib/webview` 1.
<!-- coverage:end -->

Left out on purpose: AI features, Microsoft services, telemetry, remote and tunnels, by decision ([port/notes.md](port/notes.md)), and upstream's test infrastructure and the Electron process, IPC and DOM layers the native app replaces.

## Download

[Latest release](https://github.com/rokartur/vsrustium/releases/latest): `darwin-arm64` for Apple silicon, `darwin-x64` for Intel. Signed, notarized, updates itself.

## Build

Needs macOS on Apple silicon, Rust (stable), [Bun](https://bun.sh) and Node.

```sh
git clone https://github.com/rokartur/vsrustium && cd vsrustium
git clone --branch 1.147.0 --depth 1 https://github.com/microsoft/vscode upstream
(cd upstream && VSCODE_SKIP_NODE_VERSION_CHECK=1 npx -y pnpm@12.16.0 install)   # the extension host's and built-in extensions' packages
(cd upstream && npx -y pnpm@12.16.0 run compile)   # the built-in extensions' out/, which the app runs
port/tools/fetch-builtin-extensions          # js-debug and its companions from Open VSX
bun port/tools/build-exthost                 # the extension host bundle, out-exthost/
cd native && cargo run --release -p app -- <folder>
```

`VSCODE_SRC` points the build and the tools at another VS Code checkout than `upstream/`; `VSCODE_GPUI_EXTENSIONS` at another compiled copy of the built-in extensions. The checks and `port/tools/package-app` (the signed `VSRustium.app`, its update zip and feed entry; header of the script for its options) take the built-in extensions, the test extensions and the Info.plist document types from a compiled reference checkout of the same tag, `REF` (default `~/Developer/vscode-ref`, with `pnpm run compile` and `pnpm run electron` run in it).

## License

[MIT](LICENSE.txt): the port by Artur Rok, derived from VS Code by Microsoft, whose notice it keeps. Third-party notices: VS Code's `ThirdPartyNotices.txt` in `upstream/`, which the packaged app ships with the licenses of the packages it adds.
