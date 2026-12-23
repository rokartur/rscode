//! windowsStateHandler.ts: the windows of the last session in `storage.json` (`windowsState`), the ones a start
//! without paths opens again (`window.restoreWindows`), and their size and place.

use std::path::{Path, PathBuf};

use config::workspace::Workspace;
use gpui::{App, Bounds, DisplayId, Pixels, Window, WindowBounds, point, px, size};
use serde_json::{Value, json};
use storage::state::FileStorage;

use crate::keybindings::Os;
use crate::uri::Uri;

const WINDOWS_STATE_KEY: &str = "windowsState";
const EXACT_RESTORE_KEY: &str = "windowsExactRestore";

/// `WindowMode`.
pub const MAXIMIZED: u64 = 0;
pub const NORMAL: u64 = 1;
pub const FULLSCREEN: u64 = 3;

/// `IWindowState` of one window: its workspace file, folder (`folderUri`, of any scheme) or empty window backup
/// folder, and `uiState`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowState {
    pub workspace: Option<PathBuf>,
    pub folder: Option<Uri>,
    pub backup_path: Option<PathBuf>,
    pub ui: Option<UiState>,
}

impl WindowState {
    /// `toWindowState` of a window on `workspace`: its workspace file, else its folder's URI.
    pub fn of(workspace: Option<&Workspace>, backup_path: Option<PathBuf>, ui: Option<UiState>) -> WindowState {
        WindowState {
            workspace: workspace.and_then(|workspace| workspace.file.clone()),
            folder: workspace.filter(|workspace| workspace.file.is_none()).map(|workspace| workspace.folders[0].uri().clone()),
            backup_path,
            ui,
        }
    }

    /// The window's backup folder, by its name in `user_data`.
    pub fn backup_home(&self, user_data: &Path) -> Option<PathBuf> {
        self.backup_path.as_deref().and_then(Path::file_name).map(|folder| user_data.join("Backups").join(folder))
    }

    /// Whether the workspace file, else the folder, is there; none for an empty window. Only a `file` folder is checked
    /// on disk, on its normalized path as `resolveOpenable`. As `Promises.exists`, a root that cannot be read is not there.
    pub fn root_exists(&self) -> Option<bool> {
        use crate::workbench::command_line::normalize_path;
        match (&self.workspace, &self.folder) {
            (Some(file), _) => Some(normalize_path(file).is_file()),
            (None, Some(folder)) => Some(folder.scheme != "file" || normalize_path(Path::new(&folder.fs_path())).is_dir()),
            (None, None) => None,
        }
    }
}

/// `IWindowUIState`: the mode, and the bounds in points from the top left of the display.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UiState {
    pub mode: u64,
    pub display: Option<u64>,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    /// Only recorded and restored when the app restores the windows exactly.
    pub minimized: bool,
}

/// `IExactRestoreState`: the next start restores the windows exactly as they were, minimized ones minimized, after
/// the app restarted while the user was away.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ExactRestore {
    /// macOS: hide the app again after showing its windows.
    pub hide_application: bool,
}

/// windowsStateHandler.ts `nextExactRestore`, written as the app quits without a veto (`setNextExactRestore`).
#[derive(Default)]
pub struct NextExactRestore(pub Option<ExactRestore>);

impl gpui::Global for NextExactRestore {}

/// windowsStateHandler.ts `lastClosedState`: the last window closed, the last active one of a quit without windows;
/// forgotten once another window opens.
pub struct LastClosedWindow(pub Option<WindowState>);

impl gpui::Global for LastClosedWindow {}

/// `doGetNewWindowState` from the stored state: a window last seen on the same workspace, folder or empty window
/// backup takes its place, and the first window the last active one's.
pub fn stored_ui_state(user_data: &Path, window: &WindowState, first_window: bool, cx: &App) -> Option<UiState> {
    let (last_active, opened) = load(user_data);
    let same = |other: &&WindowState| match (&window.workspace, &window.folder) {
        (Some(workspace), _) => other.workspace.as_ref() == Some(workspace),
        (None, Some(folder)) => other.folder.as_ref().is_some_and(|other| other.is_equal_biased_ignore_path_case(folder)),
        (None, None) => window.backup_path.is_some() && other.backup_path == window.backup_path,
    };
    if let Some(ui) = opened.iter().find(same).and_then(|other| other.ui) {
        return Some(ui);
    }
    let last_closed = cx.try_global::<LastClosedWindow>().and_then(|closed| closed.0.clone());
    last_closed.or(last_active).filter(|_| first_window).and_then(|last| last.ui)
}

/// windowsStateHandler.ts `doGetNewWindowState` for a window without a stored state.
pub fn new_window_bounds(os: Os, last_active: Option<WindowBounds>, bounds: Bounds<Pixels>, open: &[Bounds<Pixels>], setting: impl Fn(&str) -> Option<Value>) -> WindowBounds {
    let dimensions = setting("window.newWindowDimensions");
    match (dimensions.as_ref().and_then(Value::as_str).unwrap_or("default"), last_active) {
        ("maximized", _) => WindowBounds::Maximized(bounds),
        ("fullscreen", _) => WindowBounds::Fullscreen(bounds),
        // windowsStateHandler.ts (vscode#19331): inherit only the mode of a full-screen window.
        ("inherit" | "offset", Some(WindowBounds::Fullscreen(_))) => WindowBounds::Fullscreen(bounds),
        ("inherit", Some(inherited)) => inherited,
        ("offset", Some(WindowBounds::Windowed(inherited))) => WindowBounds::Windowed(cascade(inherited, open)),
        ("offset", Some(inherited)) => inherited,
        // GPUI shows the NSWindow before handing it to the app. Request the new Space at creation and
        // keep the new window's own restore bounds. window.ts `useNativeFullScreen`: native tabs require it.
        ("default", Some(WindowBounds::Fullscreen(_))) if os == Os::Macintosh
            && (setting("window.nativeFullScreen") != Some(Value::Bool(false)) || setting("window.nativeTabs") == Some(Value::Bool(true))) => {
            WindowBounds::Fullscreen(cascade(bounds, open))
        }
        _ => WindowBounds::Windowed(cascade(bounds, open)),
    }
}

/// `ensureNoOverlap`: 30 points right and down until no open window shares the left or top edge.
fn cascade(mut bounds: Bounds<Pixels>, open: &[Bounds<Pixels>]) -> Bounds<Pixels> {
    while open.iter().any(|other| other.origin.x == bounds.origin.x || other.origin.y == bounds.origin.y) {
        bounds.origin = bounds.origin + point(px(30.), px(30.));
    }
    bounds
}

/// `restoreWindowsState`: the last active window and the opened windows.
pub fn load(user_data: &Path) -> (Option<WindowState>, Vec<WindowState>) {
    stored(&FileStorage::open(&storage_file(user_data)))
}

fn stored(storage: &FileStorage) -> (Option<WindowState>, Vec<WindowState>) {
    let Some(state) = storage.get_item(WINDOWS_STATE_KEY) else { return (None, Vec::new()) };
    let opened = state["openedWindows"].as_array().into_iter().flatten().map(parse).collect();
    (state.get("lastActiveWindow").filter(|window| window.is_object()).map(parse), opened)
}

/// `getWindowsStateStoreData` written as the app quits, with `nextExactRestore` (`onWillShutdown`). Difference: a window of
/// the state before stays while it has backups that no workspace file or folder leads to. Nothing else names the ones that
/// a start could not read, move or register (`empty_windows_with_backups`).
pub fn save(user_data: &Path, last_active: Option<&WindowState>, opened: &[WindowState], exact: Option<ExactRestore>) {
    let mut storage = FileStorage::open(&storage_file(user_data));
    let mut opened = opened.to_vec();
    let (last, before) = stored(&storage);
    for window in before.into_iter().chain(last) {
        let Some(home) = window.backup_home(user_data) else { continue };
        let named = opened.iter().chain(last_active).any(|other| other.backup_path == window.backup_path);
        if !named && crate::backups::may_hold_any(&home) && window.root_exists() != Some(true) {
            opened.push(window);
        }
    }
    let mut state = json!({ "openedWindows": opened.iter().map(serialize).collect::<Vec<_>>() });
    if let Some(last_active) = last_active {
        state["lastActiveWindow"] = serialize(last_active);
    }
    storage.set_item(WINDOWS_STATE_KEY, Some(state));
    if let Some(exact) = exact {
        storage.set_item(EXACT_RESTORE_KEY, Some(json!({ "hideApplication": exact.hide_application })));
    }
}

/// windowsMainService.ts `restoreExactlyOnNextStartup`: the app hidden now is hidden again then.
pub fn restore_exactly_on_next_startup(restore: bool, cx: &mut App) {
    let next = restore.then(|| ExactRestore { hide_application: app_hidden() });
    cx.set_global(NextExactRestore(next));
}

/// `app.isHidden()`; tests run off the main thread, without an NSApplication.
fn app_hidden() -> bool {
    #[cfg(target_os = "macos")]
    return objc2::MainThreadMarker::new().is_some_and(|mtm| objc2_app_kit::NSApplication::sharedApplication(mtm).isHidden());
    #[cfg(not(target_os = "macos"))]
    false
}

/// `takeExactRestore`: the exact restore the last quit asked for, which applies to this start only.
pub fn take_exact_restore(user_data: &Path) -> Option<ExactRestore> {
    let mut storage = FileStorage::open(&storage_file(user_data));
    let hide_application = storage.get_item(EXACT_RESTORE_KEY)?["hideApplication"].as_bool();
    storage.set_item(EXACT_RESTORE_KEY, None);
    eprintln!("[WindowsStateHandler] restoring windows exactly");
    Some(ExactRestore { hide_application: hide_application? })
}

/// `doGetPathsFromLastSession`: `none` nothing, `one` the last active window, `folders` the opened windows and the
/// last active one with a folder or workspace, `all` and `preserve` every one; each window once.
pub fn to_restore(setting: &str, last_active: Option<WindowState>, opened: Vec<WindowState>) -> Vec<WindowState> {
    if setting == "none" {
        return Vec::new();
    }
    let mut windows = match setting {
        "one" => Vec::new(),
        _ => opened,
    };
    windows.extend(last_active);
    let mut restore: Vec<WindowState> = Vec::new();
    for mut window in windows {
        // windowsMainService.ts `resolveOpenable`: a `file` path is sanitized (`doResolveFilePath`) before the disk check
        // and the duplicate check, which `doOpen` runs on the resolved workspaces (`distinct`).
        let sanitized = crate::workbench::command_line::sanitized;
        window.workspace = window.workspace.map(|file| sanitized(&file));
        window.folder = window.folder.map(|folder| match folder.scheme == "file" {
            true => Uri::file(&sanitized(Path::new(&folder.fs_path())).to_string_lossy()),
            false => folder,
        });
        // Every window has a backup path; it reopens only an empty one.
        if !window.root_exists().unwrap_or(window.backup_path.is_some() && setting != "folders") {
            continue;
        }
        let same = |other: &WindowState| (other.workspace.is_some() && other.workspace == window.workspace) || other.folder.as_ref().zip(window.folder.as_ref()).is_some_and(|(other, folder)| other.is_equal_biased_ignore_path_case(folder)) || (other.backup_path.is_some() && other.backup_path == window.backup_path);
        if let Some(index) = restore.iter().position(same) {
            restore.remove(index);
        }
        restore.push(window);
    }
    restore
}

/// `serializeWindowState` of an open window; simple full screen is the full screen mode over the bounds it restores.
pub fn ui_state(window: &Window, cx: &App) -> UiState {
    let (mode, bounds) = match crate::full_screen::window_bounds(window) {
        WindowBounds::Fullscreen(bounds) => (FULLSCREEN, bounds),
        WindowBounds::Maximized(bounds) => (MAXIMIZED, bounds),
        WindowBounds::Windowed(bounds) => (if window.is_maximized() { MAXIMIZED } else { NORMAL }, bounds),
    };
    let display = window.display(cx).map(|display| u64::from(display.id()));
    let points = |pixels: Pixels| f64::from(f32::from(pixels));
    UiState { mode, display, x: points(bounds.origin.x), y: points(bounds.origin.y), width: points(bounds.size.width), height: points(bounds.size.height), minimized: false }
}

/// `isMinimized`; none on GPUI's test platform.
pub fn is_minimized(window: &Window) -> bool {
    #[cfg(target_os = "macos")]
    return crate::dialog::app_kit_window(window).is_some_and(|window| window.isMiniaturized());
    // shortcut: GPUI has no minimized state on Linux, upgrade when gpui_platform_linux exposes one.
    #[cfg(not(target_os = "macos"))]
    {
        let _ = window;
        false
    }
}

/// `validateWindowState`: the display and bounds to open a restored window with, none when its display is gone or
/// the bounds lie off it.
pub fn window_bounds(ui: UiState, cx: &App) -> Option<(DisplayId, WindowBounds)> {
    let display = cx.find_display(DisplayId::new(ui.display?))?;
    let bounds = Bounds::new(point(px(ui.x as f32), px(ui.y as f32)), size(px(ui.width as f32), px(ui.height as f32)));
    if !Bounds::new(point(px(0.), px(0.)), display.bounds().size).intersects(&bounds) {
        return None;
    }
    let window_bounds = match ui.mode {
        MAXIMIZED => WindowBounds::Maximized(bounds),
        FULLSCREEN => WindowBounds::Fullscreen(bounds),
        _ => WindowBounds::Windowed(bounds),
    };
    Some((display.id(), window_bounds))
}

pub(crate) fn storage_file(user_data: &Path) -> PathBuf {
    user_data.join("User/globalStorage/storage.json")
}

fn parse(window: &Value) -> WindowState {
    let path = |uri: &Value| uri.as_str().and_then(|uri| Uri::parse(uri).ok()).filter(|uri| uri.scheme == "file").map(|uri| PathBuf::from(uri.fs_path()));
    let ui = &window["uiState"];
    let number = |key: &str| ui[key].as_f64();
    let ui = match (number("x"), number("y"), number("width"), number("height")) {
        (Some(x), Some(y), Some(width), Some(height)) => Some(UiState { mode: ui["mode"].as_u64().unwrap_or(NORMAL), display: ui["display"].as_u64(), x, y, width, height, minimized: ui["minimized"] == true }),
        _ => None,
    };
    // `restoreWindowState`: `URI.parse` of the folder, any scheme.
    let folder = window["folder"].as_str().and_then(|uri| Uri::parse(uri).ok());
    WindowState { workspace: path(&window["workspaceIdentifier"]["configURIPath"]), folder, backup_path: window["backupPath"].as_str().map(PathBuf::from), ui }
}

fn serialize(window: &WindowState) -> Value {
    let uri = |path: &PathBuf| json!(Uri::file(&path.to_string_lossy()).to_string(false));
    let mut state = json!({});
    if let Some(workspace) = &window.workspace {
        let id = window.backup_path.as_ref().and_then(|path| path.file_name()).map(|id| id.to_string_lossy().into_owned());
        state["workspaceIdentifier"] = json!({ "id": id, "configURIPath": uri(workspace) });
    }
    if let Some(folder) = &window.folder {
        state["folder"] = json!(folder.to_string(false));
    }
    if let Some(backup_path) = &window.backup_path {
        state["backupPath"] = json!(backup_path.to_string_lossy());
    }
    if let Some(ui) = window.ui {
        state["uiState"] = json!({ "mode": ui.mode, "display": ui.display, "x": ui.x, "y": ui.y, "width": ui.width, "height": ui.height });
        if ui.minimized {
            state["uiState"]["minimized"] = json!(true);
        }
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("rscode-windows-state-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::create_dir_all(dir.join("User/globalStorage")).unwrap();
        // The `fsPath` of the stored URI: Windows reads the drive letter back in lower case.
        PathBuf::from(Uri::file(&dir.to_string_lossy()).fs_path())
    }

    fn file_uri(path: &Path) -> Uri {
        Uri::file(&path.to_string_lossy())
    }

    #[test]
    fn the_state_round_trips_through_storage_json() {
        let dir = scratch("save");
        let ui = Some(UiState { mode: NORMAL, display: Some(1), x: 10., y: 20., width: 1024., height: 768., minimized: true });
        let folder = WindowState { folder: Some(file_uri(&dir.join("folder"))), backup_path: Some(dir.join("Backups/abc")), ui, ..WindowState::default() };
        let empty = WindowState { backup_path: Some(dir.join("Backups/123")), ..WindowState::default() };
        save(&dir, Some(&folder), &[empty.clone(), folder.clone()], None);
        assert_eq!(load(&dir), (Some(folder), vec![empty, WindowState { folder: Some(file_uri(&dir.join("folder"))), backup_path: Some(dir.join("Backups/abc")), ui, ..WindowState::default() }]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A `file` folder is stored as it was before folders kept their URI (`URI.file` of the path); a path `URI.file`
    /// rejects (four leading slashes) is stored by its folder's URI and reads back as no folder.
    #[test]
    fn a_file_folder_is_stored_as_before() {
        let dir = scratch("file-bytes");
        let folder = |path: PathBuf| WindowState { folder: Some(config::workspace::Workspace::folder(path).folders[0].uri().clone()), ..WindowState::default() };
        save(&dir, None, &[folder(dir.join("folder")), folder(PathBuf::from("////x"))], None);
        let before = serde_json::to_string(&Uri::file(&dir.join("folder").to_string_lossy()).to_string(false)).unwrap();
        let expected = format!("{{\n    \"windowsState\": {{\n        \"openedWindows\": [\n            {{\n                \"folder\": {before}\n            }},\n            {{\n                \"folder\": \"file://////x\"\n            }}\n        ]\n    }}\n}}");
        assert_eq!(std::fs::read_to_string(storage_file(&dir)).unwrap(), expected);
        assert_eq!(load(&dir).1, [WindowState { folder: Some(file_uri(&dir.join("folder"))), ..WindowState::default() }, WindowState::default()]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// windowsStateHandler.test.ts 'storing and restoring': a folder of another scheme is stored as `toString()` and
    /// parsed back.
    #[test]
    fn a_folder_of_another_scheme_round_trips_through_storage_json() {
        let dir = scratch("vfs");
        let vfs = crate::vfs(&dir.join("gone"));
        let window = WindowState { folder: Some(vfs), ..WindowState::default() };
        save(&dir, Some(&window), std::slice::from_ref(&window), None);
        let stored: Value = serde_json::from_str(&std::fs::read_to_string(storage_file(&dir)).unwrap()).unwrap();
        let expected = format!("vscode-vfs://github{}", file_uri(&dir.join("gone")).to_string(false).strip_prefix("file://").unwrap());
        assert_eq!((stored[WINDOWS_STATE_KEY]["lastActiveWindow"]["folder"].as_str(), stored[WINDOWS_STATE_KEY]["openedWindows"][0]["folder"].as_str()), (Some(expected.as_str()), Some(expected.as_str())));
        assert_eq!(load(&dir), (Some(window.clone()), vec![window]));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `doGetNewWindowState` matches a stored window by its folder URI (`extUriBiasedIgnorePathCase.isEqual`): a folder
    /// of another scheme at a stored local folder's path does not take that window's place, and its path case does not
    /// count.
    #[gpui::test]
    fn a_folder_of_another_scheme_does_not_take_a_local_windows_place(cx: &mut gpui::TestAppContext) {
        let dir = scratch("ui-state");
        let local = file_uri(&dir.join("folder"));
        let ui = UiState { mode: NORMAL, display: Some(1), x: 10., y: 20., width: 800., height: 600., minimized: false };
        let vfs_ui = UiState { x: 30., ..ui };
        let stored = |folder: Uri, ui: UiState| WindowState { folder: Some(folder), ui: Some(ui), ..WindowState::default() };
        save(&dir, None, &[stored(local.clone(), ui), stored(crate::vfs(&dir.join("vfs")), vfs_ui)], None);
        let place = |folder: &Uri| cx.update(|cx| stored_ui_state(&dir, &WindowState { folder: Some(folder.clone()), ..WindowState::default() }, false, cx));
        assert_eq!((place(&local), place(&crate::vfs(&dir.join("folder"))), place(&crate::vfs(&dir.join("VFS")))), (Some(ui), None, Some(vfs_ui)));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn an_exact_restore_applies_to_the_next_start_only() {
        let dir = scratch("exact");
        save(&dir, None, &[], None);
        assert_eq!(take_exact_restore(&dir), None);
        save(&dir, None, &[], Some(ExactRestore { hide_application: true }));
        assert_eq!(take_exact_restore(&dir), Some(ExactRestore { hide_application: true }));
        assert_eq!(take_exact_restore(&dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_default_new_window_follows_native_full_screen_only_on_mac() {
        let bounds = Bounds::new(point(px(100.), px(50.)), size(px(1024.), px(768.)));
        let previous = Bounds::new(point(px(20.), px(40.)), size(px(800.), px(600.)));
        let fullscreen = Some(WindowBounds::Fullscreen(previous));
        let new = |os, last, settings: Value| new_window_bounds(os, last, bounds, &[], |key| settings.get(key).cloned());
        let windowed = WindowBounds::Windowed(bounds);
        assert_eq!(new(Os::Macintosh, fullscreen, json!({"window.newWindowDimensions": "default"})), WindowBounds::Fullscreen(bounds));
        assert_eq!(new(Os::Macintosh, Some(WindowBounds::Windowed(previous)), json!({})), windowed);
        assert_eq!(new(Os::Macintosh, None, json!({})), windowed);
        assert_eq!(new(Os::Macintosh, fullscreen, json!({"window.nativeFullScreen": false})), windowed);
        assert_eq!(new(Os::Macintosh, fullscreen, json!({"window.nativeFullScreen": false, "window.nativeTabs": true})), WindowBounds::Fullscreen(bounds));
        for os in [Os::Linux, Os::Windows] {
            assert_eq!(new(os, fullscreen, json!({})), windowed);
        }
    }

    #[test]
    fn explicit_new_window_dimensions_take_precedence_over_native_full_screen() {
        let bounds = Bounds::new(point(px(100.), px(50.)), size(px(1024.), px(768.)));
        let previous = Bounds::new(point(px(20.), px(40.)), size(px(800.), px(600.)));
        let new = |dimensions: &str, last| new_window_bounds(Os::Macintosh, Some(last), bounds, &[], |key| {
            (key == "window.newWindowDimensions").then(|| json!(dimensions))
        });
        let fullscreen = WindowBounds::Fullscreen(previous);
        assert_eq!(new("maximized", fullscreen), WindowBounds::Maximized(bounds));
        for dimensions in ["inherit", "offset"] {
            assert_eq!(new(dimensions, fullscreen), WindowBounds::Fullscreen(bounds));
            assert_eq!(new(dimensions, WindowBounds::Windowed(previous)), WindowBounds::Windowed(previous));
        }
        assert_eq!(new("fullscreen", WindowBounds::Windowed(previous)), WindowBounds::Fullscreen(bounds));
    }

    #[test]
    fn a_new_window_cascades_off_the_open_ones() {
        let at = |x: f32, y: f32| Bounds::new(point(px(x), px(y)), size(px(1024.), px(768.)));
        assert_eq!(cascade(at(100., 50.), &[]), at(100., 50.));
        assert_eq!(cascade(at(100., 50.), &[at(100., 50.), at(130., 300.)]), at(160., 110.));
    }

    #[test]
    fn restore_follows_window_restore_windows() {
        let dir = scratch("restore");
        let folder = WindowState { folder: Some(file_uri(&dir.join("folder"))), ..WindowState::default() };
        let gone = WindowState { folder: Some(file_uri(&dir.join("gone"))), ..WindowState::default() };
        let empty = WindowState { backup_path: Some(dir.join("Backups/1")), ..WindowState::default() };
        let opened = vec![folder.clone(), gone, empty.clone()];
        assert_eq!(to_restore("all", Some(folder.clone()), opened.clone()), vec![empty.clone(), folder.clone()], "each window once, the last active last");
        assert_eq!(to_restore("one", Some(empty.clone()), opened.clone()), vec![empty]);
        assert_eq!(to_restore("folders", None, opened.clone()), vec![folder]);
        assert!(to_restore("none", None, opened).is_empty());
        // `doGetPathsFromLastSession` takes the backup path of a window that had neither (rscode#1476).
        for (workspace, folder) in [(Some(dir.join("gone.code-workspace")), None), (None, Some(file_uri(&dir.join("gone"))))] {
            let gone = WindowState { workspace, folder, backup_path: Some(dir.join("Backups/2")), ui: None };
            for setting in ["all", "one", "preserve", "folders"] {
                assert!(to_restore(setting, Some(gone.clone()), vec![gone.clone()]).is_empty(), "{setting}: {gone:?}");
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_virtual_folder_window_is_stored_and_restored_by_its_uri() {
        let dir = scratch("virtual");
        let memfs = WindowState { folder: Some(Uri::parse("memfs:/sample").unwrap()), ..WindowState::default() };
        save(&dir, Some(&memfs), &[], None);
        assert_eq!(load(&dir).0, Some(memfs.clone()));
        assert_eq!(to_restore("all", Some(memfs.clone()), Vec::new()), vec![memfs], "not checked on the disk");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// `resolveOpenable` normalizes a path before it looks at the disk, so a root is there even when a folder its stored path
    /// goes through and back out of is not.
    #[test]
    fn a_root_is_looked_up_on_its_normalized_path() {
        let dir = std::env::temp_dir().join(format!("rscode-normalized-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder")).unwrap();
        std::fs::write(dir.join("w.code-workspace"), "{}").unwrap();
        let through = |name: &str| dir.join("removed").join("..").join(name);
        let folder = |name: &str| WindowState { folder: Some(Uri::file(&through(name).to_string_lossy())), ..Default::default() };
        let file = |name: &str| WindowState { workspace: Some(through(name)), ..Default::default() };
        assert_eq!([folder("folder"), file("w.code-workspace"), folder("gone"), file("gone")].map(|window| window.root_exists()), [Some(true), Some(true), Some(false), Some(false)]);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
