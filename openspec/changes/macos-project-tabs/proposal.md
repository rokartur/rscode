## Why

On macOS, users who enable `window.nativeTabs` still get separate windows for each project (rscode#1157). Switching projects should keep each project's editors, terminals and Explorer together in one native window tab.

## What Changes

- Honor the existing setting and macOS tab preference when creating workbench windows.
- Support explicit tab creation, navigation, merging, detaching and tab bar visibility.
- Keep workspace selection, trust and close handling local to each workbench.

## Capabilities

### New Capabilities

- `macos-project-tabs` groups independent project windows with AppKit.

### Modified Capabilities

None.

## Impact

The change touches macOS workbench creation, command dispatch and GPUI window integration. It requires a full restart when the setting changes.
