## Context

The fork reverses the platform/native exclusion of `window.nativeTabs`. VS Code's `windows.ts::defaultBrowserWindowOptions` and `nativeHostMainService.ts::newWindowTab` distinguish automatic grouping from explicit tab creation.

## Goals / Non-Goals

Group workbench windows under AppKit. Keep existing file tabs, folder routing, session storage and auxiliary windows independent of this feature.

## Decisions

Give eligible workbenches a common tabbing identifier and native title bar. Use GPUI's existing macOS window path and AppKit's tab group so each project keeps its own lifecycle. A custom tab strip would duplicate system behavior and require a second focus model.

Use the upstream command IDs from `desktop.contribution.ts`. Explicit creation must target the originating workbench even when the system normally opens separate windows.

## Risks / Trade-offs

AppKit can call back into the app while changing tabs. Keep native objects alive across calls, release locks first and exclude unrelated windows. Verify switching and cancellation of a dirty close on macOS. Disable the setting and restart to restore default behavior.
