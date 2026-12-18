## 1. Window integration

- [x] 1.1 Cover the missing native tab behavior with regression tests.
- [x] 1.2 Enable native decorations and grouping for macOS workbenches only.
- [x] 1.3 Connect explicit creation, switching, merging, detaching and visibility commands.

## 2. Verification

- [x] 2.1 Update the port decision and verify the specification and ledger.
- [x] 2.2 Run the Rust regression checks.
- [x] 2.3 Verify the project and close scenarios in a local macOS GUI session.

## GUI verification for 2.3

1. Set `window.nativeTabs` to true and restart the app. With macOS set to Always prefer tabs and `window.openFoldersInNewWindow` set to `on`, open A and then B. Check the native tab labels, active Explorer, terminal and window bounds.
2. Set macOS to prefer tabs in full screen only. Compare New Window in a normal window and in full screen. Check that the full-screen group stays in full screen.
3. Use manual tabbing and set folder opening to `default`. Select Window → New Tab, open B there and reload it. Check the order after replacing the first and last tabs in a three-project group.
4. With hot exit off and an unsaved file in B, cancel closing B. Switch to A and back. Check the edit, detach B, then merge windows. Verify that Process Explorer stays separate.
5. Disable native tabs and restart. Check that the tab commands disappear and new projects open with the usual custom title bar.

## Local GUI results

The local debug build used runtime Metal shaders and temporary placeholder icon renditions. A temporary in-process driver ran workbench commands and inspected AppKit windows and workbench state. This check did not compare screenshots or test mouse input.

- Always grouped A and B in the original frame and selected B. Explorer roots and terminal launch directories matched each project after switching.
- Full-screen-only kept normal windows separate and grouped full-screen windows without leaving full screen.
- Manual mode supported showing and hiding the tab bar, adding empty tabs and opening folders in them. Reloading the first and last projects preserved A, B, C order.
- Cancelling the native save dialog kept the edit in B across switches, detach and merge. Process Explorer stayed outside the group.
- Disabling native tabs restored separate windows and the custom title bar. The palette contained zero tab commands with the setting off and six with it on.
