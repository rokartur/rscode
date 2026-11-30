# VSRustium

VS Code rebuilt as a native macOS and Linux app in Rust on [GPUI](https://www.gpui.rs). The workbench, editor and services are Rust; extensions run unchanged in VS Code's own extension host, on Bun. The target is 1:1 with VS Code 1.147.0: same look, keyboard, mouse, settings and extension API, checked row by row against the upstream source.

Not a fork of VS Code's TypeScript: this repository holds the port only. Upstream VS Code is a plain checkout of its release tag in `upstream/`, read by the build and never edited; the few edits the extension host needs are `port/patches/*.patch`, applied to a build copy.

## Coverage

<!-- coverage:start -->
**426 of the 435 parts of VS Code 1.147.0 the port covers match upstream 1:1 (97%).** The other 9 work, with open gaps listed below. 154 more are left out on purpose. A part is one upstream folder: a feature, a service or a built-in extension, counted from [port/ledger.md](port/ledger.md).

```mermaid
%%{init: {"theme": "base", "themeVariables": {"pie1": "#2da44e", "pie2": "#d4a72c", "pie3": "#8c959f", "pieStrokeColor": "#ffffff", "pieOuterStrokeColor": "#ffffff", "pieSectionTextColor": "#ffffff", "pieLegendTextColor": "#8c959f", "pieTitleTextColor": "#8c959f"}}}%%
pie showData
    "Matches VS Code 1:1" : 426
    "Works, with open gaps" : 9
    "Left out on purpose" : 154
```

| What | Matches 1:1 | With gaps | Left out | Done |
|---|---:|---:|---:|---|
| Platform services: files, configuration, keybindings, windows, updates | 69 | 0 | 43 | `████████████████████` 100% |
| Workbench features: debug, Git, terminal, search, settings, extensions view | 66 | 5 | 33 | `██████████████████░░` 92% |
| Workbench services: editors, views, layout, themes, storage | 64 | 1 | 30 | `███████████████████░` 98% |
| Built-in extensions: languages, themes, Git, Markdown, npm | 89 | 0 | 6 | `████████████████████` 100% |
| Extension API: the calls extensions make into the editor | 59 | 0 | 30 | `████████████████████` 100% |
| Editor features: find, folding, suggest, hover, multi-cursor | 55 | 0 | 3 | `████████████████████` 100% |
| Window parts: title bar, activity bar, side bar, panel, status bar | 11 | 1 | 2 | `██████████████████░░` 91% |
| Extension host: runs unmodified VS Code extensions | 7 | 0 | 0 | `████████████████████` 100% |
| Base library | 0 | 0 | 5 | all left out |
| Whole-app checks: look, memory, no telemetry, Open VSX gallery | 5 | 0 | 0 | `████████████████████` 100% |
| Text editor core: model, view, cursor | 0 | 2 | 2 | `░░░░░░░░░░░░░░░░░░░░` 0% |
| Port-only features: settings import from VS Code | 1 | 0 | 0 | `████████████████████` 100% |
| **All** | **426** | **9** | **154** | `███████████████████░` 97% |

"Matches 1:1" means upstream's tests or a named check against VS Code pass. Parts that work with open gaps, by gap count:

`workbench/contrib/debug` 8, `workbench/contrib/testing` 4, `workbench/contrib/extensions` 3, `workbench/services/layout` 2, `editor/browser` 1, `editor/common` 1, `workbench/contrib/notebook` 1, `workbench/contrib/webview` 1, `workbench/parts/editor` 1.
<!-- coverage:end -->

Left out on purpose: AI features, Microsoft services, telemetry, remote and tunnels, by decision ([port/notes.md](port/notes.md)), and upstream's test infrastructure and the Electron process, IPC and DOM layers the native app replaces.

## Download

[Releases](https://github.com/rokartur/vsrustium/releases):

- macOS: `darwin-arm64` for Apple silicon, `darwin-x64` for Intel. Signed, notarized, updates itself.
- Linux: `linux-x64` and `linux-arm64` archives (`.tar.gz`, glibc 2.39 or newer: Ubuntu 24.04, Debian 13). A preview: no webviews, secrets kept in memory only, no self-update, the rest in the "M23 Linux" rows of [port/ledger.md](port/ledger.md).

## License

[MIT](LICENSE.txt): the port by Artur Rok, derived from VS Code by Microsoft, whose notice it keeps. Third-party notices: VS Code's `ThirdPartyNotices.txt` in `upstream/`, which the packaged app ships with the licenses of the packages it adds.
