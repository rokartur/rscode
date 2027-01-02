//! native-keymap's `keyboard_x.cc` and `keyboard_wayland.cc` over x11rb, xkbcommon and wayland-client: the XKB
//! rules names and group of the X server, the keymap of the compositor, and every layout of either keymap.

use std::io::Read;
use std::os::unix::io::OwnedFd;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wayland_client::backend::protocol::Message;
use wayland_client::backend::{Backend, ObjectData, ObjectId, WaylandError};
use wayland_client::protocol::{wl_display, wl_keyboard, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use x11rb::connection::Connection as _;
use x11rb::protocol::xkb::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _};
use x11rb::xcb_ffi::XCBConnection;
use xkbcommon::xkb as xkbc;

use super::{KeyEvent, KeyPress, LayoutData, find_keyboard_layout_of_key_press};

/// The whole Wayland handshake (registry globals, seat, keyboard keymap and its sync) may take at most this long.
const WAYLAND_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(2);

pub fn current_key_event() -> Option<KeyEvent> {
    None
}

pub fn xkb_key_code(dom_code: &str) -> Option<u32> {
    XKB_KEY_CODES.iter().find(|(code, _)| code.eq_ignore_ascii_case(dom_code)).map(|(_, key_code)| *key_code)
}

/// The DOM code of an XKB keycode, the inverse of `xkb_key_code`.
pub fn dom_code(key_code: u32) -> Option<&'static str> {
    XKB_KEY_CODES.iter().find(|(_, code)| *code == key_code).map(|(name, _)| *name)
}

/// `keyboard.waylandKeymap`: whether the keymap is read from the compositor and every layout is tracked.
static WAYLAND_KEYMAP: AtomicBool = AtomicBool::new(true);

struct LinuxState {
    info: Value,
    mapping: Value,
    /// Every layout of the keymap in group order when key presses pick the active one; empty otherwise.
    layouts: Vec<LayoutData>,
    /// The layout picked from a key press, over the one the OS reports.
    selected: Option<LayoutData>,
}

static STATE: Mutex<Option<LinuxState>> = Mutex::new(None);
/// Bumped whenever the keymap or the selected layout changes, so the mapper can tell a different mapping even when
/// its layout metadata is identical.
static LAYOUT_GENERATION: AtomicU64 = AtomicU64::new(0);
/// The newest background layout load; an older load that finishes later must not overwrite it.
static LAYOUT_LOAD_REQUEST: AtomicU64 = AtomicU64::new(0);
/// Bumped when a key press picks another layout, so a pending load keeps that newer selection.
static SELECTION_GENERATION: AtomicU64 = AtomicU64::new(0);

fn bump_generation() {
    LAYOUT_GENERATION.fetch_add(1, Ordering::Relaxed);
}

pub fn layout_generation() -> u64 {
    LAYOUT_GENERATION.load(Ordering::Relaxed)
}

/// Whether a keymap has already been read into the shared Linux state (so a new window can reuse it).
pub fn has_loaded_layout() -> bool {
    STATE.lock().expect("the Linux keyboard layout lock is never poisoned").is_some()
}

/// One background layout load and the press-selected layout state when it began.
#[derive(Clone, Copy, Debug)]
pub struct LayoutLoadRequest {
    request: u64,
    selection_generation: u64,
}

pub fn begin_layout_load() -> LayoutLoadRequest {
    let selection_generation = SELECTION_GENERATION.load(Ordering::SeqCst);
    let request = LAYOUT_LOAD_REQUEST.fetch_add(1, Ordering::SeqCst) + 1;
    LayoutLoadRequest { request, selection_generation }
}

/// A keymap read off the display server, ready to install on the GPUI thread.
pub struct LoadedLayout {
    state: LinuxState,
    request: LayoutLoadRequest,
}

pub fn load_layout(enabled: bool, request: LayoutLoadRequest) -> LoadedLayout {
    LoadedLayout { state: read_state(enabled), request }
}

impl LoadedLayout {
    /// Installs the result only when it belongs to the newest layout-change request; returns whether it did.
    /// A layout selected by a key press while this load was pending wins over the loaded layout.
    pub fn install(self) -> bool {
        let mut shared = STATE.lock().expect("the Linux keyboard layout lock is never poisoned");
        let installed = install_state(&mut shared, self.state, self.request, LAYOUT_LOAD_REQUEST.load(Ordering::SeqCst), SELECTION_GENERATION.load(Ordering::SeqCst));
        drop(shared);
        if installed {
            bump_generation();
        }
        installed
    }
}

fn install_state(shared: &mut Option<LinuxState>, state: LinuxState, request: LayoutLoadRequest, current_request: u64, selection_generation: u64) -> bool {
    if request.request != current_request {
        return false;
    }
    let selection_changed = selection_generation != request.selection_generation;
    *shared = Some(state.preserve_selection(shared.as_ref(), selection_changed));
    true
}

/// Called when `keyboard.waylandKeymap` changes; the setting takes effect after a restart, as upstream documents.
pub fn set_wayland_keymap(enabled: bool) {
    if WAYLAND_KEYMAP.swap(enabled, Ordering::Relaxed) != enabled {
        invalidate_layout();
    }
}

/// `onDidChangeKeyboardLayout`: forget the read keymap and any layout picked from a key press, so the next read
/// takes the layout the OS now reports.
pub fn invalidate_layout() {
    *STATE.lock().expect("the Linux keyboard layout lock is never poisoned") = None;
    bump_generation();
}

fn ensure_loaded() {
    let mut state = STATE.lock().expect("the Linux keyboard layout lock is never poisoned");
    if state.is_none() {
        *state = Some(read_state(WAYLAND_KEYMAP.load(Ordering::Relaxed)));
        bump_generation();
    }
}

/// `getCurrentKeyboardLayout()`: the active layout, or the one picked from a key press.
pub fn current_layout_info() -> Value {
    ensure_loaded();
    let state = STATE.lock().expect("the Linux keyboard layout lock is never poisoned");
    let state = state.as_ref().expect("loaded above");
    state.selected.as_ref().map_or_else(|| state.info.clone(), |layout| layout.info.clone())
}

/// `getKeyMap()`: the characters of the active layout, or of the one picked from a key press.
pub fn current_raw_mapping() -> Value {
    ensure_loaded();
    let state = STATE.lock().expect("the Linux keyboard layout lock is never poisoned");
    let state = state.as_ref().expect("loaded above");
    state.selected.as_ref().map_or_else(|| state.mapping.clone(), |layout| layout.mapping.clone())
}

/// `NativeKeyboardLayoutService.validateKeyPress`: switches to the layout that produced the key press when the
/// current one cannot have produced it; returns whether it switched.
pub fn validate_key_press(key_press: &KeyPress) -> bool {
    let mut state = STATE.lock().expect("the Linux keyboard layout lock is never poisoned");
    let Some(state) = state.as_mut() else {
        // The initial background load has not arrived yet; never block the GPUI thread waiting for the compositor.
        return false;
    };
    let switched = state.validate_key_press(key_press);
    if switched {
        SELECTION_GENERATION.fetch_add(1, Ordering::SeqCst);
        bump_generation();
    }
    switched
}

/// The layout and variant chosen by a layout info's `group`, which may point into a combined `us,ru` name list.
fn layout_identity(info: &Value) -> (Option<&str>, Option<&str>) {
    let group = info.get("group").and_then(Value::as_u64).and_then(|group| usize::try_from(group).ok());
    let at = |field: &str| group.and_then(|group| info.get(field).and_then(Value::as_str).and_then(|names| names.split(',').nth(group)));
    (at("layout"), at("variant"))
}

impl LinuxState {
    fn preserve_selection(mut self, previous: Option<&LinuxState>, selection_changed: bool) -> LinuxState {
        if selection_changed {
            let resolved = previous.and_then(|previous| previous.selected.as_ref()).and_then(|selected| {
                let identity = layout_identity(&selected.info);
                self.layouts.iter().find(|layout| layout_identity(&layout.info) == identity).cloned().or_else(|| {
                    (layout_identity(&self.info) == identity).then(|| LayoutData { info: self.info.clone(), mapping: self.mapping.clone() })
                })
            });
            self.selected = resolved;
        }
        self
    }

    fn validate_key_press(&mut self, key_press: &KeyPress) -> bool {
        if self.layouts.len() < 2 {
            return false;
        }
        let current = self.selected.as_ref().map_or(&self.mapping, |layout| &layout.mapping);
        let Some(layout) = find_keyboard_layout_of_key_press(current, &self.layouts, key_press) else {
            return false;
        };
        self.selected = Some(layout);
        true
    }

    /// The one-character result of `code` in the active (or press-selected) layout, without Control transformation.
    fn layout_character(&self, code: &str, shift: bool) -> Option<String> {
        let mapping = self.selected.as_ref().map_or(&self.mapping, |layout| &layout.mapping);
        let entry = mapping.get(code)?.as_object()?;
        let field = if shift { "withShift" } else { "value" };
        entry.get(field)?.as_str().filter(|key| key.chars().count() == 1).map(str::to_owned)
    }
}

/// The character `code` produces in the active layout with Shift as given, ignoring Control's transformation.
pub fn current_layout_character(code: &str, shift: bool) -> Option<String> {
    let state = STATE.lock().expect("the Linux keyboard layout lock is never poisoned");
    state.as_ref()?.layout_character(code, shift)
}

struct X11Layouts {
    layouts: Vec<LayoutData>,
    active: u32,
}

fn read_state(enabled: bool) -> LinuxState {
    let empty = || LinuxState { info: Value::Null, mapping: json!({}), layouts: Vec::new(), selected: None };
    if !enabled {
        let Some(x11) = x11_layouts() else {
            return empty();
        };
        let current = x11.layouts[x11.active as usize].clone();
        return LinuxState { info: current.info, mapping: current.mapping, layouts: Vec::new(), selected: None };
    }
    if let Some(wayland) = wayland_layouts()
        && !wayland.is_empty()
    {
        // Under Wayland with several layouts, XWayland still tracks the active one for a focused X11 window; when it
        // is reachable its active group wins, as native-keymap's PreferXServer does.
        if wayland.len() >= 2
            && let Some(x11) = x11_layouts()
        {
            let current = x11.layouts[x11.active as usize].clone();
            return LinuxState { info: current.info, mapping: current.mapping, layouts: wayland, selected: None };
        }
        let current = wayland[0].clone();
        let layouts = if wayland.len() >= 2 { wayland } else { Vec::new() };
        return LinuxState { info: current.info, mapping: current.mapping, layouts, selected: None };
    }
    let Some(x11) = x11_layouts() else {
        return empty();
    };
    let current = x11.layouts[x11.active as usize].clone();
    let layouts = if x11.layouts.len() >= 2 { x11.layouts } else { Vec::new() };
    LinuxState { info: current.info, mapping: current.mapping, layouts, selected: None }
}

/// `GetCurrentKeyboardLayoutImpl` and `GetKeyMapImpl` on X11: the rules names, the active group and every group.
fn x11_layouts() -> Option<X11Layouts> {
    let (connection, screen) = x_connection()?;
    let root = connection.setup().roots[*screen].root;
    let active = xkb_group(connection)?;
    let names = rules_names(connection, root)?;
    let context = xkbc::Context::new(xkbc::CONTEXT_NO_FLAGS);
    let device = xkbc::x11::get_core_keyboard_device_id(connection);
    let keymap = xkbc::x11::keymap_new_from_device(&context, connection, device, xkbc::KEYMAP_COMPILE_NO_FLAGS);
    let count = keymap.num_layouts();
    if count == 0 {
        return None;
    }
    let (level3, level5) = level_modifiers(connection, &keymap);
    let name = |index: usize| names.get(index).cloned().unwrap_or_default();
    let layouts = (0..count)
        .map(|group| LayoutData {
            info: json!({
                "model": name(1),
                "group": group,
                "layout": name(2),
                "variant": name(3),
                "options": name(4),
                "rules": name(0),
            }),
            mapping: raw_mapping(&keymap, group, level3, level5),
        })
        .collect();
    Some(X11Layouts { layouts, active: active.min(count - 1) })
}

/// Reads every DOM code's characters in `group`, as native-keymap's `CreateKeyMap` and `ReadLayoutValues` do.
fn raw_mapping(keymap: &xkbc::Keymap, group: u32, level3: u32, level5: u32) -> Value {
    let mut result = serde_json::Map::new();
    let mut state = xkbc::State::new(keymap);
    let combinations = [0, 1 << 0, level3, (1 << 0) | level3, level5, level3 | level5];
    for (code, keycode) in XKB_KEY_CODES {
        let mut character = |mods: u32| {
            state.update_mask(mods, 0, 0, 0, 0, group);
            let utf32 = xkbc::keysym_to_utf32(state.key_get_one_sym(keycode.into()));
            // Chromium's `GetUnicodeCharacterFromXKeySym` returns one UTF-16 unit.
            char::from_u32(utf32).filter(|_| utf32 != 0 && utf32 <= 0xFFFF).map(String::from).unwrap_or_default()
        };
        let values: Vec<String> = combinations.iter().map(|mods| character(*mods)).collect();
        result.insert(
            code.to_string(),
            json!({
                "value": values[0],
                "withShift": values[1],
                "withAltGr": values[2],
                "withShiftAltGr": values[3],
                "withLevel5": values[4],
                "withLevel3Level5": values[5],
            }),
        );
    }
    Value::Object(result)
}

/// `KeyModifierMaskToXModifierMask::Initialize`: the modifiers whose keys give `ISO_Level3_Shift` and
/// `ISO_Level5_Shift`.
fn level_modifiers(connection: &XCBConnection, keymap: &xkbc::Keymap) -> (u32, u32) {
    let (mut level3, mut level5) = (0, 0);
    let Some(mapping) = connection.get_modifier_mapping().ok().and_then(|cookie| cookie.reply().ok()) else {
        return (level3, level5);
    };
    let keys_per_modifier = usize::from(mapping.keycodes_per_modifier());
    for (index, key) in mapping.keycodes.iter().enumerate() {
        if *key == 0 {
            continue;
        }
        let modifier = 1 << (index / keys_per_modifier);
        match keymap.key_get_syms_by_level(u32::from(*key).into(), 0, 0).first().map(|keysym| keysym.raw()) {
            Some(xkbc::keysyms::KEY_ISO_Level3_Shift) => level3 = modifier,
            Some(xkbc::keysyms::KEY_ISO_Level5_Shift) => level5 = modifier,
            _ => {}
        }
    }
    (level3, level5)
}

/// One connection for the process: connects racing each other fail with `UnknownError` under Xvfb.
fn x_connection() -> Option<&'static (XCBConnection, usize)> {
    static CONNECTION: std::sync::OnceLock<Option<(XCBConnection, usize)>> = std::sync::OnceLock::new();
    CONNECTION.get_or_init(|| XCBConnection::connect(None).ok()).as_ref()
}

fn xkb_group(connection: &XCBConnection) -> Option<u32> {
    connection.xkb_use_extension(1, 0).ok()?.reply().ok()?;
    let state = connection.xkb_get_state(xkb::ID::USE_CORE_KBD.into()).ok()?.reply().ok()?;
    Some(u8::from(state.group).into())
}

/// `XkbRF_GetNamesProp`: the `_XKB_RULES_NAMES` root property, rules, model, layout, variant and options.
fn rules_names(connection: &XCBConnection, root: u32) -> Option<Vec<String>> {
    let atom = connection.intern_atom(true, b"_XKB_RULES_NAMES").ok()?.reply().ok()?.atom;
    if atom == 0 {
        return None;
    }
    let property = connection.get_property(false, root, atom, AtomEnum::STRING, 0, 1024).ok()?.reply().ok()?;
    if property.format != 8 {
        return None;
    }
    Some(property.value.split(|byte| *byte == 0).map(|name| String::from_utf8_lossy(name).into_owned()).collect())
}

/// `GetKeyboardLayoutsWayland` and `GetKeyMapWayland`: every layout of the compositor's keymap, or `None` when the
/// compositor cannot be read.
fn wayland_layouts() -> Option<Vec<LayoutData>> {
    let text = wayland_keymap()?;
    let context = xkbc::Context::new(xkbc::CONTEXT_NO_DEFAULT_INCLUDES | xkbc::CONTEXT_NO_ENVIRONMENT_NAMES);
    let keymap = xkbc::Keymap::new_from_string(&context, text.clone(), xkbc::KEYMAP_FORMAT_TEXT_V1, xkbc::KEYMAP_COMPILE_NO_FLAGS)?;
    let count = keymap.num_layouts();
    if count == 0 {
        return Some(Vec::new());
    }
    let (layout, variant) = layout_names(&text, &keymap);
    Some(layouts_from_keymap(&keymap, &layout, &variant, count))
}

/// One `LayoutData` per XKB group of `keymap`, with the characters `raw_mapping` gives for that group.
fn layouts_from_keymap(keymap: &xkbc::Keymap, layout: &str, variant: &str, count: u32) -> Vec<LayoutData> {
    let model = std::env::var("XKB_DEFAULT_MODEL").ok().filter(|value| !value.is_empty()).unwrap_or_else(|| "pc105".into());
    let options = std::env::var("XKB_DEFAULT_OPTIONS").unwrap_or_default();
    (0..count)
        .map(|group| {
            let level3 = level_modifier_for_keysym(keymap, xkbc::keysyms::KEY_ISO_Level3_Shift, group);
            let level5 = level_modifier_for_keysym(keymap, xkbc::keysyms::KEY_ISO_Level5_Shift, group);
            LayoutData {
                info: json!({
                    "model": model,
                    "group": group,
                    "layout": layout,
                    "variant": variant,
                    "options": options,
                    "rules": "evdev",
                }),
                mapping: raw_mapping(keymap, group, level3, level5),
            }
        })
        .collect()
}

/// native-keymap's `FindModifierOfKeysym`: the modifier mask that the key producing `keysym` sets in `group`.
fn level_modifier_for_keysym(keymap: &xkbc::Keymap, keysym: u32, group: u32) -> u32 {
    for raw in u32::from(keymap.min_keycode())..=u32::from(keymap.max_keycode()) {
        let key = xkbc::Keycode::new(raw);
        let layouts = keymap.num_layouts_for_key(key);
        if layouts == 0 {
            continue;
        }
        let key_group = if group < layouts { group } else { 0 };
        let syms = keymap.key_get_syms_by_level(key, key_group, 0);
        if syms.len() != 1 || syms[0].raw() != keysym {
            continue;
        }
        let mut state = xkbc::State::new(keymap);
        state.update_mask(0, 0, 0, 0, 0, group);
        state.update_key(key, xkbc::KeyDirection::Down);
        let mask = state.serialize_mods(xkbc::STATE_MODS_DEPRESSED);
        if mask != 0 {
            return mask;
        }
    }
    0
}

/// Reads the compositor's keymap text through a connection without a surface; `WAYLAND_SOCKET` and an empty
/// `WAYLAND_DISPLAY` are refused as native-keymap's `Connect` does. The whole handshake has one deadline.
fn wayland_keymap() -> Option<String> {
    if std::env::var_os("WAYLAND_SOCKET").is_some() {
        return None;
    }
    let display = std::env::var_os("WAYLAND_DISPLAY")?;
    if display.is_empty() {
        return None;
    }
    let deadline = Instant::now() + WAYLAND_HANDSHAKE_TIMEOUT;
    let connection = Connection::connect_to_env().ok()?;
    wayland_keymap_from_connection(connection, deadline)
}

fn wayland_keymap_from_connection(connection: Connection, deadline: Instant) -> Option<String> {
    let mut queue: EventQueue<WaylandProbe> = connection.new_event_queue();
    let queue_handle = queue.handle();
    let registry = connection.display().get_registry(&queue_handle, ());
    let mut probe = WaylandProbe { keymap: None, seat: None };
    roundtrip_with_deadline(&connection, &mut queue, &mut probe, deadline)?;
    let (name, version) = probe.seat?;
    let seat: wl_seat::WlSeat = registry.bind(name, version.min(1), &queue_handle, ());
    let _keyboard = seat.get_keyboard(&queue_handle, ());
    roundtrip_with_deadline(&connection, &mut queue, &mut probe, deadline)?;
    probe.keymap
}

/// A wl_display.sync roundtrip that gives up at `deadline` instead of blocking the caller forever.
fn roundtrip_with_deadline<State>(connection: &Connection, queue: &mut EventQueue<State>, state: &mut State, deadline: Instant) -> Option<()> {
    let done = Arc::new(SyncDone { done: AtomicBool::new(false) });
    connection.send_request(&connection.display(), wl_display::Request::Sync {}, Some(done.clone())).ok()?;
    while !done.done.load(Ordering::Relaxed) {
        if Instant::now() >= deadline {
            return None;
        }
        connection.flush().ok()?;
        queue.dispatch_pending(state).ok()?;
        if done.done.load(Ordering::Relaxed) {
            break;
        }
        let Some(guard) = queue.prepare_read() else {
            std::thread::sleep(Duration::from_millis(1));
            continue;
        };
        match guard.read() {
            Ok(_) => {
                queue.dispatch_pending(state).ok()?;
            }
            Err(WaylandError::Io(error)) if error.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(1));
            }
            Err(_) => return None,
        }
    }
    Some(())
}

struct SyncDone {
    done: AtomicBool,
}

impl ObjectData for SyncDone {
    fn event(self: Arc<Self>, _backend: &Backend, _message: Message<ObjectId, OwnedFd>) -> Option<Arc<dyn ObjectData>> {
        self.done.store(true, Ordering::Relaxed);
        None
    }

    fn destroyed(&self, _object_id: ObjectId) {}
}

struct WaylandProbe {
    keymap: Option<String>,
    seat: Option<(u32, u32)>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandProbe {
    fn event(state: &mut Self, _registry: &wl_registry::WlRegistry, event: wl_registry::Event, _data: &(), _connection: &Connection, _queue_handle: &QueueHandle<Self>) {
        if let wl_registry::Event::Global { name, interface, version } = event
            && interface == "wl_seat"
            && state.seat.is_none()
        {
            state.seat = Some((name, version));
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for WaylandProbe {
    fn event(
        _state: &mut Self,
        _seat: &wl_seat::WlSeat,
        _event: wl_seat::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for WaylandProbe {
    fn event(
        state: &mut Self,
        _keyboard: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        _data: &(),
        _connection: &Connection,
        _queue_handle: &QueueHandle<Self>,
    ) {
        let wl_keyboard::Event::Keymap { format, fd, size, .. } = event else { return };
        let WEnum::Value(wl_keyboard::KeymapFormat::XkbV1) = format else { return };
        let mut bytes = Vec::new();
        if std::fs::File::from(fd).take(u64::from(size)).read_to_end(&mut bytes).is_err() {
            return;
        }
        let end = bytes.iter().position(|byte| *byte == 0).unwrap_or(bytes.len());
        state.keymap = Some(String::from_utf8_lossy(&bytes[..end]).into_owned());
    }
}

/// `GetLayoutNames`: the layout and variant names of a keymap, from its `xkb_symbols` section or its group names.
fn layout_names(text: &str, keymap: &xkbc::Keymap) -> (String, String) {
    if let Some(symbols) = section_name(text, "xkb_symbols")
        && !is_escaped_symbols_name(&symbols)
    {
        let (layout, variant) = parse_symbols(&symbols);
        if !layout.is_empty() {
            return (layout, variant);
        }
    }
    layouts_from_group_names(keymap)
}

/// The text inside the first `<section> "` ... `"` of the keymap.
fn section_name(text: &str, section: &str) -> Option<String> {
    let needle = format!("{section} \"");
    let start = text.find(&needle)? + needle.len();
    let end = text[start..].find('"')? + start;
    Some(text[start..end].to_string())
}

/// xkbcommon escapes the section names it writes; an `_` outside parentheses marks an escaped name, whose `+`,
/// `:` and `|` can no longer be split back into layouts.
fn is_escaped_symbols_name(symbols: &str) -> bool {
    if symbols.contains(['+', '|', ':']) {
        return false;
    }
    let mut depth = 0;
    for character in symbols.chars() {
        match character {
            '(' => depth += 1,
            ')' => depth -= 1,
            '_' if depth == 0 => return true,
            _ => {}
        }
    }
    false
}

/// Parts of `xkb_symbols` names that come from the model and the options rather than a layout.
fn is_layout(name: &str) -> bool {
    !name.is_empty()
        && ![
            "pc", "inet", "group", "level3", "level5", "compose", "ctrl", "altwin", "capslock", "terminate", "keypad", "kpdl", "nbsp", "eurosign",
            "rupeesign", "shift", "srvr_ctrl", "parens", "typo", "japan", "korean", "lv3", "lv5", "caps", "numpad", "mod_led", "grp_led", "fkeys",
            "solaris", "sun_vndr",
        ]
        .contains(&name)
}

fn join(parts: &[String]) -> String {
    if parts.iter().all(String::is_empty) { String::new() } else { parts.join(",") }
}

/// Turns `pc+us(intl)+ru:2+inet(evdev)` into layouts `us,ru` and variants `intl,`.
fn parse_symbols(symbols: &str) -> (String, String) {
    let mut layouts: Vec<String> = Vec::new();
    let mut variants: Vec<String> = Vec::new();
    let mut start = 0;
    while start < symbols.len() {
        let end = symbols[start..].find(['+', '|']).map_or(symbols.len(), |offset| start + offset);
        let mut part = &symbols[start..end];
        start = end + 1;
        let mut group = 0;
        if let Some(colon) = part.find(':') {
            group = part[colon + 1..].trim().parse::<usize>().ok().filter(|number| *number > 0).map_or(0, |number| number - 1);
            part = &part[..colon];
        }
        let (name, part_variant) = match part.find('(') {
            Some(paren) => {
                let close = part[paren..].find(')').map_or(part.len(), |offset| paren + offset);
                (&part[..paren], &part[paren + 1..close])
            }
            None => (part, ""),
        };
        if !is_layout(name) || group >= 4 {
            continue;
        }
        if layouts.len() <= group {
            layouts.resize(group + 1, String::new());
            variants.resize(group + 1, String::new());
        }
        if layouts[group].is_empty() {
            layouts[group] = name.to_string();
            variants[group] = part_variant.to_string();
        }
    }
    (join(&layouts), join(&variants))
}

/// `GetLayoutsFromGroupNames`: names the layouts in `setxkbmap` terms from the keymap's group descriptions,
/// looked up in xkeyboard-config's registry (`rules/evdev.xml`).
fn layouts_from_group_names(keymap: &xkbc::Keymap) -> (String, String) {
    let registry = read_xkb_registry();
    let mut layouts = Vec::new();
    let mut variants = Vec::new();
    for group in 0..keymap.num_layouts().min(4) {
        let (layout, variant) = lookup_layout(&registry, keymap.layout_get_name(group)).unwrap_or_default();
        layouts.push(layout);
        variants.push(variant);
    }
    (join(&layouts), join(&variants))
}

fn read_xkb_registry() -> String {
    let root = std::env::var("XKB_CONFIG_ROOT").ok().filter(|value| !value.is_empty()).unwrap_or_else(|| "/usr/share/X11/xkb".into());
    let path = PathBuf::from(root).join("rules").join("evdev.xml");
    std::fs::read_to_string(path).unwrap_or_default()
}

fn element_text(xml: &str, tag: &str, from: usize, to: usize) -> String {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let end = to.min(xml.len());
    let Some(offset) = xml.get(from..end).and_then(|part| part.find(&open)) else {
        return String::new();
    };
    let start = from + offset + open.len();
    if start >= end {
        return String::new();
    }
    let Some(close_offset) = xml[start..].find(&close) else {
        return String::new();
    };
    let stop = start + close_offset;
    if stop > end {
        return String::new();
    }
    xml[start..stop].to_string()
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Finds the layout and variant whose `evdev.xml` description is `description`, such as `German (Neo 2)`.
fn lookup_layout(registry: &str, description: &str) -> Option<(String, String)> {
    if registry.is_empty() || description.is_empty() {
        return None;
    }
    let needle = format!("<description>{}</description>", escape_xml(description));
    let position = registry.find(&needle)?;
    let item = registry[..position].rfind("<configItem")?;
    let layout_start = registry[..position].rfind("<layout>")?;
    let name = element_text(registry, "name", item, position);
    let variant_start = registry[..position].rfind("<variant>");
    if variant_start.is_some_and(|variant| variant > layout_start) {
        let layout = element_text(registry, "name", layout_start, position);
        return (!layout.is_empty()).then_some((layout, name));
    }
    (!name.is_empty()).then_some((name, String::new()))
}

/// Chromium's `dom_code_data.inc` DOM codes with their XKB keycodes, native-keymap's `usb_keycode_map` on Linux.
const XKB_KEY_CODES: [(&str, u32); 183] = [
    ("PrivacyScreenToggle", 641), ("MicrophoneMuteToggle", 256), ("KeyboardBacklightToggle", 236), ("Sleep", 150), ("WakeUp", 151), ("DisplayToggleIntExt", 235), ("KeyA", 38),
    ("KeyB", 56), ("KeyC", 54), ("KeyD", 40), ("KeyE", 26), ("KeyF", 41), ("KeyG", 42), ("KeyH", 43),
    ("KeyI", 31), ("KeyJ", 44), ("KeyK", 45), ("KeyL", 46), ("KeyM", 58), ("KeyN", 57), ("KeyO", 32),
    ("KeyP", 33), ("KeyQ", 24), ("KeyR", 27), ("KeyS", 39), ("KeyT", 28), ("KeyU", 30), ("KeyV", 55),
    ("KeyW", 25), ("KeyX", 53), ("KeyY", 29), ("KeyZ", 52), ("Digit1", 10), ("Digit2", 11), ("Digit3", 12),
    ("Digit4", 13), ("Digit5", 14), ("Digit6", 15), ("Digit7", 16), ("Digit8", 17), ("Digit9", 18), ("Digit0", 19),
    ("Enter", 36), ("Escape", 9), ("Backspace", 22), ("Tab", 23), ("Space", 65), ("Minus", 20), ("Equal", 21),
    ("BracketLeft", 34), ("BracketRight", 35), ("Backslash", 51), ("Semicolon", 47), ("Quote", 48), ("Backquote", 49), ("Comma", 59),
    ("Period", 60), ("Slash", 61), ("CapsLock", 66), ("F1", 67), ("F2", 68), ("F3", 69), ("F4", 70),
    ("F5", 71), ("F6", 72), ("F7", 73), ("F8", 74), ("F9", 75), ("F10", 76), ("F11", 95),
    ("F12", 96), ("PrintScreen", 107), ("ScrollLock", 78), ("Pause", 127), ("Insert", 118), ("Home", 110), ("PageUp", 112),
    ("Delete", 119), ("End", 115), ("PageDown", 117), ("ArrowRight", 114), ("ArrowLeft", 113), ("ArrowDown", 116), ("ArrowUp", 111),
    ("NumLock", 77), ("NumpadDivide", 106), ("NumpadMultiply", 63), ("NumpadSubtract", 82), ("NumpadAdd", 86), ("NumpadEnter", 104), ("Numpad1", 87),
    ("Numpad2", 88), ("Numpad3", 89), ("Numpad4", 83), ("Numpad5", 84), ("Numpad6", 85), ("Numpad7", 79), ("Numpad8", 80),
    ("Numpad9", 81), ("Numpad0", 90), ("NumpadDecimal", 91), ("IntlBackslash", 94), ("ContextMenu", 135), ("Power", 124), ("NumpadEqual", 125),
    ("F13", 191), ("F14", 192), ("F15", 193), ("F16", 194), ("F17", 195), ("F18", 196), ("F19", 197),
    ("F20", 198), ("F21", 199), ("F22", 200), ("F23", 201), ("F24", 202), ("Open", 142), ("Help", 146),
    ("Select", 140), ("Again", 137), ("Undo", 139), ("Cut", 145), ("Copy", 141), ("Paste", 143), ("Find", 144),
    ("AudioVolumeMute", 121), ("AudioVolumeUp", 123), ("AudioVolumeDown", 122), ("NumpadComma", 129), ("IntlRo", 97), ("KanaMode", 101), ("IntlYen", 132),
    ("Convert", 100), ("NonConvert", 102), ("Lang1", 130), ("Lang2", 131), ("Lang3", 98), ("Lang4", 99), ("Lang5", 93),
    ("NumpadParenLeft", 187), ("NumpadParenRight", 188), ("ControlLeft", 37), ("ShiftLeft", 50), ("AltLeft", 64), ("MetaLeft", 133), ("ControlRight", 105),
    ("ShiftRight", 62), ("AltRight", 108), ("MetaRight", 134), ("BrightnessUp", 233), ("BrightnessDown", 232), ("MediaPlay", 215), ("MediaPause", 209),
    ("MediaRecord", 175), ("MediaFastForward", 216), ("MediaRewind", 176), ("MediaTrackNext", 171), ("MediaTrackPrevious", 173), ("MediaStop", 174), ("Eject", 169),
    ("MediaPlayPause", 172), ("MediaSelect", 179), ("LaunchMail", 163), ("LaunchApp2", 148), ("LaunchApp1", 152), ("LaunchControlPanel", 587), ("SelectTask", 588),
    ("LaunchScreenSaver", 589), ("LaunchAssistant", 591), ("BrowserSearch", 225), ("BrowserHome", 180), ("BrowserBack", 166), ("BrowserForward", 167), ("BrowserStop", 136),
    ("BrowserRefresh", 181), ("BrowserFavorites", 164), ("ZoomToggle", 380), ("MailReply", 240), ("MailForward", 241), ("MailSend", 239), ("KeyboardLayoutSelect", 592),
    ("ShowAllWindows", 128),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_layout_names_from_the_xkb_symbols_section() {
        assert_eq!(parse_symbols("pc+us(intl)+ru:2+inet(evdev)"), ("us,ru".into(), "intl,".into()));
        assert_eq!(parse_symbols("us"), ("us".into(), String::new()));
        assert_eq!(parse_symbols("pc+us+us:2"), ("us,us".into(), String::new()));
        assert!(is_escaped_symbols_name("pc_us_ru_2_inet(evdev)"));
        assert!(!is_escaped_symbols_name("fr(oss_latin9)"));
    }

    #[test]
    fn reads_a_keymaps_layouts_from_group_names() {
        let context = xkbc::Context::new(xkbc::CONTEXT_NO_FLAGS);
        let Some(keymap) = xkbc::Keymap::new_from_names(&context, "evdev", "pc105", "us,ru", "", Some(String::new()), xkbc::KEYMAP_COMPILE_NO_FLAGS) else {
            return;
        };
        assert_eq!(keymap.num_layouts(), 2);
        let layouts = layouts_from_keymap(&keymap, "us,ru", ",", keymap.num_layouts());
        assert_eq!(layouts.iter().map(|layout| layout.info["group"].clone()).collect::<Vec<_>>(), [json!(0), json!(1)]);
        assert_eq!(layouts[0].mapping["KeyA"]["value"], json!("a"));
        assert_eq!(layouts[1].mapping["KeyA"]["value"], json!("ф"));
        assert_eq!(layouts[0].info["layout"], json!("us,ru"));
        assert_eq!(layouts[0].info["rules"], json!("evdev"));
    }

    #[test]
    fn a_key_press_switches_to_the_layout_it_shows() {
        let us = crate::keyboard_mapper::tests::raw_mapping("linux_en_us");
        let ru = crate::keyboard_mapper::tests::raw_mapping("linux_ru");
        let layout = |name: &str, mapping: &Value| LayoutData { info: json!({ "layout": name, "group": 0 }), mapping: mapping.clone() };
        let mut state = LinuxState {
            info: json!({ "layout": "ru", "group": 0 }),
            mapping: ru.clone(),
            layouts: vec![layout("us", &us), layout("ru", &ru)],
            selected: None,
        };
        let press = |key| KeyPress { code: "Slash", key, alt_graph_key: false, is_composing: false };
        assert!(!state.validate_key_press(&press(".")), "the current layout produces the character");
        assert!(state.validate_key_press(&press("/")), "only the US layout produces Slash as /");
        assert_eq!(state.selected.as_ref().unwrap().info["layout"], "us");
        assert_eq!(state.mapping["KeyA"]["value"], json!("ф"));
        let selected = state.selected.as_ref().unwrap();
        assert_eq!(selected.mapping["KeyA"]["value"], json!("a"));
    }

    #[test]
    fn ctrl_key_layout_character_comes_from_the_active_layout() {
        let us = crate::keyboard_mapper::tests::raw_mapping("linux_en_us");
        let ru = crate::keyboard_mapper::tests::raw_mapping("linux_ru");
        let layout = |name: &str, mapping: &Value| LayoutData { info: json!({ "layout": name, "group": 0 }), mapping: mapping.clone() };
        let mut state = LinuxState {
            info: json!({ "layout": "ru", "group": 0 }),
            mapping: ru.clone(),
            layouts: vec![layout("us", &us), layout("ru", &ru)],
            selected: None,
        };
        assert_eq!(state.layout_character("KeyF", false).as_deref(), Some("а"));
        assert_eq!(state.layout_character("KeyF", true).as_deref(), Some("А"));
        let ctrl_y = |key| KeyPress { code: "KeyF", key, alt_graph_key: false, is_composing: false };
        assert!(!state.validate_key_press(&ctrl_y("а")), "Ctrl+F on the Russian layout keeps Russian");
        assert!(state.validate_key_press(&ctrl_y("f")), "a Latin key still selects the US layout");
    }

    #[test]
    fn a_completed_load_keeps_a_layout_selected_after_it_started() {
        let us = crate::keyboard_mapper::tests::raw_mapping("linux_en_us");
        let ru = crate::keyboard_mapper::tests::raw_mapping("linux_ru");
        let layout = |name: &str, mapping: &Value| LayoutData { info: json!({ "layout": name, "group": 0 }), mapping: mapping.clone() };
        let old = LinuxState {
            info: json!({ "layout": "ru", "group": 0 }),
            mapping: ru.clone(),
            layouts: vec![layout("us", &us), layout("ru", &ru)],
            selected: Some(layout("ru", &ru)),
        };
        let loaded = || LinuxState {
            info: json!({ "layout": "us", "group": 0 }),
            mapping: us.clone(),
            layouts: vec![layout("us", &us), layout("ru", &ru)],
            selected: None,
        };
        let request = LayoutLoadRequest { request: 3, selection_generation: 5 };
        let mut shared = Some(old);
        assert!(install_state(&mut shared, loaded(), request, 3, 6), "the newest load installs");
        assert_eq!(shared.as_ref().unwrap().selected.as_ref().unwrap().info["layout"], "ru");
        assert_eq!(shared.as_ref().unwrap().selected.as_ref().unwrap().mapping["KeyA"]["value"], json!("ф"));

        let mut shared = Some(LinuxState {
            info: json!({ "layout": "ru", "group": 0 }),
            mapping: ru.clone(),
            layouts: vec![layout("us", &us), layout("ru", &ru)],
            selected: Some(layout("ru", &ru)),
        });
        assert!(install_state(&mut shared, loaded(), request, 3, 5));
        assert!(shared.as_ref().unwrap().selected.is_none(), "a selection made before the load does not survive the OS layout change");

        let mut shared = Some(LinuxState {
            info: json!({ "layout": "ru", "group": 0 }),
            mapping: ru.clone(),
            layouts: vec![layout("us", &us), layout("ru", &ru)],
            selected: Some(layout("ru", &ru)),
        });
        assert!(!install_state(&mut shared, loaded(), request, 4, 6), "an older load is discarded");
        assert_eq!(shared.as_ref().unwrap().selected.as_ref().unwrap().info["layout"], "ru");

        let selected = LinuxState {
            info: json!({ "layout": "us,ru", "group": 1 }),
            mapping: ru.clone(),
            layouts: vec![layout("us", &us), layout("ru", &ru)],
            selected: Some(layout("ru", &ru)),
        };
        let mut shared = Some(selected);
        let fresh_single_ru = LinuxState {
            info: json!({ "layout": "ru", "group": 0 }),
            mapping: us.clone(),
            layouts: Vec::new(),
            selected: None,
        };
        assert!(install_state(&mut shared, fresh_single_ru, request, 3, 6));
        let selected = shared.as_ref().unwrap().selected.as_ref().expect("the same layout still exists");
        assert_eq!(selected.info["layout"], "ru");
        assert_eq!(selected.mapping["KeyA"]["value"], json!("a"), "the preserved selection uses the freshly loaded mapping");

        let selected = LinuxState {
            info: json!({ "layout": "us,ru", "group": 1 }),
            mapping: ru.clone(),
            layouts: vec![layout("us", &us), layout("ru", &ru)],
            selected: Some(layout("ru", &ru)),
        };
        let mut shared = Some(selected);
        let fresh_single_us = LinuxState {
            info: json!({ "layout": "us", "group": 0 }),
            mapping: us.clone(),
            layouts: Vec::new(),
            selected: None,
        };
        assert!(install_state(&mut shared, fresh_single_us, request, 3, 6));
        assert!(shared.as_ref().unwrap().selected.is_none(), "a selection whose layout is gone is discarded");
    }

    #[test]
    fn reads_every_group_from_the_x_server() {
        if std::env::var_os("DISPLAY").is_none() {
            return;
        }
        let x11 = x11_layouts().expect("an X server with XKB");
        assert!(!x11.layouts.is_empty());
        assert!(usize::try_from(x11.active).is_ok_and(|active| active < x11.layouts.len()));
        for (group, layout) in x11.layouts.iter().enumerate() {
            assert_eq!(layout.info["group"], json!(group));
        }
    }

    #[test]
    fn a_silent_compositor_times_out_the_wayland_handshake() {
        use std::os::unix::net::UnixStream;

        let (client, _server) = UnixStream::pair().expect("a socket pair");
        let connection = Connection::from_socket(client).expect("a wayland connection");
        let started = Instant::now();
        assert!(wayland_keymap_from_connection(connection, started + Duration::from_millis(50)).is_none());
        assert!(started.elapsed() < Duration::from_secs(1), "the handshake deadline was honored");
    }
}
