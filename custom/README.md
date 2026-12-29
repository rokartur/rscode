# Our build of RSCode

This folder keeps our commits on top of an official release and repeats that for the next one. Branch `custom/<version>` is the official tag `v<version>` plus our commits; `git log --oneline v<version>..HEAD` lists them.

## Our commits

`fix(workbench): keep tabs when a Windows drive letter differs in case`: `E:\a` and the restored `e:\a` got different workspace IDs, so tabs, layout and unsaved files were lost between starts.

`fix(webview/windows): keep the page shown under menus and fix menu paste`: opening a menu over a webview hid the page, and Paste from the menu did nothing.

The drive letter data migration (`migrate_drive_letter_data`): data saved under the uppercase drive ID is copied (workspace storage) or moved (unsaved drafts) to the new ID when the folder opens. Draft names now spell the drive in lower case, and drafts named with an uppercase one are renamed when their window starts (`backups::adopt`). Of two drafts of one file the newer is used and the older is kept in `Backups\<id>.kept`. Moving a draft needs no hard link, so it also works on an exFAT disk. If the copy or a move fails, an empty window opens with the error, nothing is deleted and opening the folder again retries.

This folder: `custom/update` and this file.

Drop a commit from the replay once an official release holds its change.

## Prerequisites

Git Bash, from the repository root. Rust stable with the `wasm32-wasip2` target, Zig 0.17.1, Bun 1.4.5, Node.js 24, CMake, jq, 7-Zip (`7z`), `patch` and Inno Setup 6. `custom/update` also finds Zig, Node.js and single tools placed in `.tools/`, and `cargo gc` is used where installed.

`upstream/` (or `VSCODE_SRC`) is VS Code at the version the release ports, installed and compiled (CONTRIBUTING.md, Setup). When a release moves to a new VS Code version, clone and compile that tag first. Leave `VSCODE_GPUI_EXTENSIONS` unset: it defaults to `upstream/extensions`, and the port's own extensions come from `extensions/builtin`.

## A new official release

1. Commit your work, then `custom/update v<version>`. It fetches the tag from the `upstream` remote, creates `custom/<version>` and cherry-picks our commits. On a conflict it prints how to continue.
2. `custom/update test`: the crates' tests and clippy, logs in `.tools/logs/custom-*.log`. On Windows, `targz::tests::keeps_a_link_inside_the_package` and `targz::tests::refuses_links_that_leave_the_package` (crate `exthost`) fail on unchanged official code too; any other failure is ours to explain.
3. `custom/update build`: built-in extensions, `out-exthost`, release build, package and user setup. The installer is `release\RSCodeUserSetup-x64-<version>.exe`.

## Checks after a build

Run `native\target\RSCode-win32-x64\rscode.exe` with its own `--user-data-dir`, `--extensions-dir` and `--shared-data-dir`, never on your real data. Check: a folder opened as `E:\...` keeps its tabs and unsaved files after a restart; a menu opened over a webview (Markdown preview, an extension panel) leaves the page visible; Cut, Copy and Paste from that menu work; the version in About is the new one.

## Backup, install, rollback

Before installing, close RSCode and copy `%LOCALAPPDATA%\Programs\RSCode` (program), `%USERPROFILE%\.rscode` (settings, extensions, profiles, backups), `%USERPROFILE%\.vscode-gpui-shared` and, if present, `%LOCALAPPDATA%\RSCode` to a dated folder. Check that the copy opens and its size is plausible.

Install only after the user has confirmed it, by running the new setup from `release\`.

To roll back, close RSCode, run the previous release's setup (or copy the program folder back) and, if data is wrong, restore the data folders from the backup. Keep the backup until the new build has been used for a while.

Unsaved drafts moved to the new ID are not found by the official build when it opens the folder as `E:\...`. They are in `%USERPROFILE%\.rscode\Backups\<new id>\`, one text file per draft whose first line names the file; older duplicates are in `Backups\<id>.kept\`.

If moving a folder's saved data fails, the folder is not opened: an empty window shows the error, the old data is kept and opening the folder again retries. If it keeps failing: close RSCode, fix or move away the file the message names, and open the folder again.

## Updates

Update settings stay as they are. RSCode notifies about a new official version and downloads it as usual. Do not choose "Restart to Update" (or "Restart" in the update tooltip): it installs the official build over ours. Take the notification as the signal to run `custom/update <tag>`. A normal quit installs nothing on Windows. `update.restartWhenIdle` is off by default; if it is turned on, a locked screen restarts into the official build.
