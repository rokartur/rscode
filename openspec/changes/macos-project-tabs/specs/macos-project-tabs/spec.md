## ADDED Requirements

### Requirement: Native workbench grouping

RSCode SHALL honor `window.nativeTabs` on macOS after restart and apply the system tab preference to new project windows.

#### Scenario: Always prefer tabs

- **WHEN** native tabs are enabled, macOS prefers tabs Always and a user opens project B in a new window from project A
- **THEN** the native tab bar shows both workbenches and B is selected

#### Scenario: Conditional grouping

- **WHEN** macOS prefers tabs only in full screen
- **THEN** automatic grouping occurs only with a full-screen workbench

#### Scenario: Opt out

- **WHEN** the setting is off or the platform is not macOS
- **THEN** workbenches use their existing window decorations and omit native tab commands from the palette

### Requirement: Window geometry

RSCode SHALL preserve the saved outer frame of a normal window on the same display when native tabs are enabled.

#### Scenario: Repeated restore

- **WHEN** a single project window is restored twice with the same display configuration
- **THEN** the title bar adds no height to the saved frame on either restore

#### Scenario: Independent positioning

- **WHEN** a second workbench opens with saved bounds
- **THEN** a separate window uses its own position and a new tab keeps the existing group's frame

### Requirement: Independent project state

Each project tab SHALL have its own workbench and close lifecycle.

#### Scenario: Cancel close

- **WHEN** a user switches from A to B, edits a file and cancels a close prompt for B
- **THEN** B retains the edit and A retains its original workspace and open files

### Requirement: Native tab commands

Enabled macOS workbenches SHALL expose the VS Code window tab commands.

#### Scenario: Explicit creation

- **WHEN** macOS prefers separate windows and the user invokes New Window Tab
- **THEN** an empty workbench joins the current tab group and can open a folder using the existing reuse policy

#### Scenario: Manage the group

- **WHEN** the user navigates forward or backward, detaches a tab, merges windows or toggles the tab bar
- **THEN** AppKit applies the action to the appropriate workbench windows and excludes utility windows
