//! platform/webview on Windows: a WebView2 (webview2-com) in a child window of GPUI's HWND, loading upstream's host
//! page (src/vs/workbench/contrib/webview/browser/pre/index.html) as macos.rs does. A WebResourceRequested handler
//! answers what the service worker answers there (the host page files and `https://*.vscode-resource.vscode-cdn.net`
//! resources), every other request goes to the network; `chrome.webview.postMessage` stands in for the window
//! `message` event. WebView2 makes its controller asynchronously on GPUI's message loop: until it arrives, the child
//! window holds the frame and visibility the controller takes on.

use std::cell::{Cell, OnceCell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Once;

use gpui::{Bounds, Pixels, Window};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
pub use std::rc::Rc as Retained;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    COREWEBVIEW2_COLOR, COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL, CreateCoreWebView2EnvironmentWithOptions,
    GetAvailableCoreWebView2BrowserVersionString, ICoreWebView2, ICoreWebView2_22, ICoreWebView2Controller, ICoreWebView2Controller2, ICoreWebView2Environment, ICoreWebView2EnvironmentOptions,
    ICoreWebView2ExecuteScriptCompletedHandler, ICoreWebView2Settings3, ICoreWebView2WebResourceRequestedEventArgs,
};
use webview2_com::{
    AddScriptToExecuteOnDocumentCreatedCompletedHandler, CoreWebView2CustomSchemeRegistration, CoreWebView2EnvironmentOptions, CreateCoreWebView2ControllerCompletedHandler, CreateCoreWebView2EnvironmentCompletedHandler,
    NavigationCompletedEventHandler, NewWindowRequestedEventHandler, ProcessFailedEventHandler, WebMessageReceivedEventHandler, WebResourceRequestedEventHandler, take_pwstr,
};
use windows::Win32::Foundation::{E_POINTER, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{CombineRgn, CreateRectRgn, DeleteObject, RGN_DIFF, RGN_ERROR, RGN_OR, SetWindowRgn};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus};
use windows::Win32::UI::Shell::SHCreateMemStream;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_STYLE, GetParent, GetWindowLongW, IsChild, RegisterClassW, SW_HIDE, SW_SHOWNA, SWP_NOACTIVATE, SWP_NOZORDER, SetParent, SetWindowPos, ShowWindow, WINDOW_EX_STYLE, WNDCLASSW, WS_CHILD,
    WS_CLIPCHILDREN, WS_CLIPSIBLINGS, WS_VISIBLE,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR, w};

use super::{BRIDGE_SCRIPT, HOST_SCHEME, MESSAGE_HANDLER, RESOURCE_AUTHORITY, Resources, Response, Webview, is_subdomain, reason, webview_url_parts};

/// The native view of a webview, which `place` shows.
pub type View = Rc<Host>;

thread_local! {
    static SUPPORTED: OnceCell<bool> = const { OnceCell::new() };
}

/// WebView2 calls back on the thread that made it, GPUI's main thread, which unit tests do not run on; the runtime
/// ships with Windows 10 and 11 but can be missing on an older or stripped install.
pub fn supported() -> bool {
    SUPPORTED.with(|supported| *supported.get_or_init(|| std::thread::current().name() == Some("main") && runtime_installed()))
}

pub(crate) fn clipboard_sequence() -> u32 {
    // SAFETY: this parameterless query reads only the current clipboard sequence number.
    unsafe { windows_sys::Win32::System::DataExchange::GetClipboardSequenceNumber() }
}

fn runtime_installed() -> bool {
    let mut version = PWSTR::null();
    // SAFETY: the loader writes a CoTaskMem string or nothing; `take_pwstr` frees it.
    let found = unsafe { GetAvailableCoreWebView2BrowserVersionString(PCWSTR::null(), &mut version) }.is_ok() && !version.is_null();
    if !version.is_null() {
        take_pwstr(version);
    }
    if !found {
        eprintln!("[webview] WebView2: no WebView2 runtime is installed, webviews stay empty");
    }
    found
}

/// The child window a WebView2 controller fills, and the controller once WebView2 made it.
pub struct Host {
    hwnd: HWND,
    controller: RefCell<Option<ICoreWebView2Controller>>,
    webview: RefCell<Option<ICoreWebView2>>,
    /// The frame last set, in the parent's physical pixels.
    frame: Cell<Option<RECT>>,
    menu_clip: MenuClip,
    /// Visibility requested by layout, independent of temporary menu clipping failures.
    placed: Cell<bool>,
    /// The webview was dropped: a controller arriving later is closed at once.
    closed: Cell<bool>,
}

impl Host {
    fn move_to(&self, frame: RECT) {
        if self.frame.get() == Some(frame) {
            return;
        }
        self.frame.set(Some(frame));
        // SAFETY: the child window is this host's, alive until the webview drops.
        let _ = unsafe { SetWindowPos(self.hwnd, None, frame.left, frame.top, frame.right - frame.left, frame.bottom - frame.top, SWP_NOACTIVATE | SWP_NOZORDER) };
        if let Some(controller) = &*self.controller.borrow() {
            fit(controller, frame);
        }
    }

    /// The child style is independent of whether an ancestor clip is currently shown.
    fn requested_visible(&self) -> bool {
        // SAFETY: the HWND is owned by this live host.
        unsafe { GetWindowLongW(self.hwnd, GWL_STYLE) & WS_VISIBLE.0 as i32 != 0 }
    }

    /// Moving an editor between GPUI windows can leave its child HWND in the original window.
    pub(crate) fn belongs_to(&self, window: &Window) -> bool {
        self.parent_window() == Some(gpui_hwnd(window))
    }

    fn parent_window(&self) -> Option<HWND> {
        // SAFETY: the live child and GPUI windows are on this thread.
        unsafe { GetParent(self.hwnd) }.ok()
    }

    /// WebView2 floats above GPUI. Let GPUI draw only through the menu rectangles and receive
    /// outside clicks to dismiss the menu, leaving the rest of each panel visible.
    pub(crate) fn clip_menus(&self, window: &Window, menus: &[Bounds<Pixels>]) {
        if menus.is_empty() && !self.menu_clip.blocked.get() && self.menu_clip.region.borrow().is_none() {
            return;
        }
        let Some(frame) = self.frame.get() else { return };
        let open = !menus.is_empty() && self.belongs_to(window);
        let holes = menus.iter().filter_map(|menu| menu_cutout(frame, physical(window, *menu)));
        let was_hidden = self.menu_clip.hidden.get();
        self.menu_clip.update(open, frame, holes, |enabled| {
            // SAFETY: this live child belongs to the host on the window thread.
            let _ = unsafe { EnableWindow(self.hwnd, enabled) };
        }, |holes| {
            if holes.is_empty() {
                // SAFETY: remove the system-owned region from this host's child.
                return unsafe { SetWindowRgn(self.hwnd, None, true) } != 0;
            }
            let full = RECT { left: 0, top: 0, right: frame.right - frame.left, bottom: frame.bottom - frame.top };
            set_region(self.hwnd, &[full], holes)
        });
        if was_hidden != self.menu_clip.hidden.get() {
            self.sync_visibility();
        }
    }

    /// A menu command can request focus before the next paint. Retry a transient clear
    /// immediately rather than moving focus into a disabled child.
    /// `menu_return` marks the menu's own focus return, which belongs to the document that
    /// opened the menu. An explicit panel focus request belongs to the panel.
    pub(crate) fn clear_menu_for_focus(&self, window: &Window, menu_return: bool) -> bool {
        if !self.belongs_to(window) {
            return false;
        }
        // SAFETY: GetFocus queries this UI thread. The handle is only compared, never dereferenced.
        let previous = unsafe { GetFocus() };
        self.clip_menus(window, &[]);
        if self.menu_clip.blocked.get() {
            self.clip_menus(window, &[]);
        }
        let blocked = self.menu_clip.blocked.get();
        self.menu_clip.cancel_focus();
        self.menu_clip.pending_focus.set(blocked.then_some(previous));
        self.menu_clip.menu_return.set(blocked && menu_return);
        !blocked
    }

    pub(crate) fn cancel_pending_focus_for(&self, target: &View) {
        if self.menu_clip.pending_focus.get().is_some() && self.parent_window().is_some_and(|parent| Some(parent) == target.parent_window()) {
            self.menu_clip.cancel_focus();
        }
    }

    /// Dismissal returned the focus to GPUI. Clear the menu's clip anyway, so the menu's
    /// edit reaches the page, and let that edit wait if Windows refuses the clear.
    pub(crate) fn clear_menu_after_dismissal(&self, window: &Window) {
        if !self.belongs_to(window) {
            return;
        }
        self.clip_menus(window, &[]);
        if self.menu_clip.blocked.get() {
            self.clip_menus(window, &[]);
        }
        self.menu_clip.await_recovery();
    }

    /// A content refresh replaced the document in this host.
    pub(crate) fn document_replaced(&self) {
        self.menu_clip.document_replaced();
    }

    pub(crate) fn menu_blocks_input(&self) -> bool {
        self.menu_clip.blocked.get()
    }

    /// Resolves `true` once the menu's focus return moved the keyboard into the page, and
    /// `false` once a dismissal that kept the GPUI focus recovered the clip.
    pub(crate) fn wait_for_menu_focus(&self, window: &Window) -> Option<futures::channel::oneshot::Receiver<bool>> {
        if !self.belongs_to(window) {
            return None;
        }
        self.menu_clip.wait_for_focus()
    }

    /// A native focus return into the page is pending, not only a clip recovery.
    pub(crate) fn native_menu_focus_pending(&self) -> bool {
        self.menu_clip.pending_focus.get().is_some()
    }

    pub(crate) fn restore_pending_focus(&self, window: &Window, cx: &gpui::App) {
        self.menu_clip.release_recovered();
        if self.menu_clip.pending_focus.get().is_none() {
            return;
        }
        // Another editor or native child may have taken focus during the retries.
        // SAFETY: GetFocus queries the calling thread only.
        let current = unsafe { GetFocus() };
        let eligible = !self.closed.get() && self.placed.get() && window.is_window_active()
            && window.focused(cx).is_none() && self.belongs_to(window) && self.menu_clip.focus_unchanged(current, gpui_hwnd(window));
        self.menu_clip.restore_focus(eligible, || self.move_focus());
    }

    pub(crate) fn retry_menu_clip(&self) -> bool {
        self.menu_clip.retry_next_frame()
    }

    pub(crate) fn schedule_menu_retry(&self) -> bool {
        self.menu_clip.schedule_retry()
    }

    pub(crate) fn take_menu_retry(&self) -> bool {
        !self.closed.get() && self.menu_clip.take_retry()
    }

    fn move_focus(&self) {
        if let Some(controller) = &*self.controller.borrow() {
            // SAFETY: a live controller on its thread.
            let _ = unsafe { controller.MoveFocus(COREWEBVIEW2_MOVE_FOCUS_REASON_PROGRAMMATIC) };
        }
    }

    fn set_visible(&self, visible: bool) {
        self.placed.set(visible);
        self.sync_visibility();
    }

    fn sync_visibility(&self) {
        let visible = self.placed.get() && !self.menu_clip.hidden.get();
        // SAFETY: as in `move_to`.
        unsafe {
            if self.requested_visible() == visible {
                return;
            }
            let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
        }
        if let Some(controller) = &*self.controller.borrow() {
            // SAFETY: a controller of this host, on its thread.
            let _ = unsafe { controller.SetIsVisible(visible) };
        }
    }
}

/// The controller over all of its host, whose origin `frame` is.
fn fit(controller: &ICoreWebView2Controller, frame: RECT) {
    // SAFETY: a live controller on its thread.
    unsafe {
        let _ = controller.SetBounds(RECT { left: 0, top: 0, right: frame.right - frame.left, bottom: frame.bottom - frame.top });
        let _ = controller.NotifyParentWindowPositionChanged();
    }
}

pub(super) struct Native {
    host: Rc<Host>,
    /// GPUI's window, which gets the keyboard back.
    parent: HWND,
}

impl Native {
    pub(super) fn new(window: &Window, resources: Rc<Resources>, url: String) -> Self {
        let parent = gpui_hwnd(window);
        let host = Rc::new(Host { hwnd: child_window(parent), controller: RefCell::default(), webview: RefCell::default(), frame: Cell::default(), menu_clip: MenuClip::default(), placed: Cell::default(), closed: Cell::default() });
        create(host.clone(), resources, url);
        Native { host, parent }
    }

    pub(super) fn view(&self) -> View {
        self.host.clone()
    }

    pub(super) fn hide(&self) {
        self.release_keyboard();
        self.host.set_visible(false);
    }

    /// Gives the WebView2 the keyboard, as a click into it does.
    pub(super) fn take_keyboard(&self) {
        if self.has_keyboard() {
            return;
        }
        self.host.move_focus();
    }

    /// Gives the keyboard back to GPUI's window.
    pub(super) fn release_keyboard(&self) {
        self.host.menu_clip.keyboard_released();
        if self.has_keyboard() {
            // SAFETY: GPUI's window, alive while its webviews are.
            let _ = unsafe { SetFocus(Some(self.parent)) };
        }
    }

    /// Whether the host window or a window inside it, WebView2's, has the keyboard.
    pub(super) fn has_keyboard(&self) -> bool {
        // SAFETY: plain window queries.
        unsafe {
            let focused = GetFocus();
            !focused.is_invalid() && (focused == self.host.hwnd || IsChild(self.host.hwnd, focused).as_bool())
        }
    }

    /// WebView2's DevTools window.
    pub(super) fn open_inspector(&self) {
        if let Some(webview) = &*self.host.webview.borrow() {
            // SAFETY: a live webview on its thread.
            let _ = unsafe { webview.OpenDevToolsWindow() };
        }
    }

    /// Runs `script` in the host page; before WebView2 made the webview there is no page to run it in, as on macOS
    /// before the host page loaded.
    pub(super) fn evaluate(&self, script: &str) {
        if let Some(webview) = &*self.host.webview.borrow() {
            // SAFETY: a live webview on its thread.
            let _ = unsafe { webview.ExecuteScript(&HSTRING::from(script), None::<&ICoreWebView2ExecuteScriptCompletedHandler>) };
        }
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        self.release_keyboard();
        self.host.closed.set(true);
        self.host.webview.take();
        if let Some(controller) = self.host.controller.take() {
            // SAFETY: the controller is this webview's; Close releases its handlers and browser process share.
            let _ = unsafe { controller.Close() };
        }
        // SAFETY: the host window is this webview's; a clip view holding it gave it back on `remove`.
        let _ = unsafe { DestroyWindow(self.host.hwnd) };
    }
}

/// Makes the environment, then the controller in `host`, then loads `url` once the bridge script is in place.
fn create(host: Rc<Host>, resources: Rc<Resources>, url: String) {
    let folder = data_folder();
    let created = CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(move |result, environment| {
        result.inspect_err(|error| eprintln!("[webview] WebView2: {error}"))?;
        let environment = environment.ok_or_else(|| windows::core::Error::from(E_POINTER))?;
        if host.closed.get() {
            return Ok(());
        }
        let hwnd = host.hwnd;
        let controller_environment = environment.clone();
        let made = CreateCoreWebView2ControllerCompletedHandler::create(Box::new(move |result, controller| {
            result.inspect_err(|error| eprintln!("[webview] WebView2: {error}"))?;
            let controller = controller.ok_or_else(|| windows::core::Error::from(E_POINTER))?;
            attach(&host, &controller_environment, controller, resources, url).inspect_err(|error| eprintln!("[webview] WebView2: {error}"))
        }));
        // SAFETY: the host window is alive: `closed` is not set.
        unsafe { environment.CreateCoreWebView2Controller(hwnd, &made) }.inspect_err(|error| eprintln!("[webview] WebView2: {error}"))
    }));
    let scheme = CoreWebView2CustomSchemeRegistration::new(HOST_SCHEME.to_string());
    // SAFETY: `scheme` is owned exclusively here before it is handed to `options`.
    unsafe {
        scheme.set_treat_as_secure(true);
        scheme.set_has_authority_component(true);
        scheme.set_allowed_origins(vec!["*".to_string()]);
    }
    let options = CoreWebView2EnvironmentOptions::default();
    // SAFETY: `options` is owned exclusively here before it is handed to WebView2.
    unsafe {
        options.set_scheme_registrations(vec![Some(scheme.into())]);
    }
    let options: ICoreWebView2EnvironmentOptions = options.into();
    // SAFETY: the completion handler runs on this thread from GPUI's message loop.
    if let Err(error) = unsafe { CreateCoreWebView2EnvironmentWithOptions(PCWSTR::null(), &folder, Some(&options), &created) } {
        eprintln!("[webview] WebView2: {error}");
    }
}

/// WebView2's profile, beside the app's other per-machine data: `%LOCALAPPDATA%\<nameShort>\WebView2`. Without
/// LOCALAPPDATA the empty folder is WebView2's own default, beside the executable.
fn data_folder() -> HSTRING {
    match std::env::var_os("LOCALAPPDATA") {
        Some(local) => HSTRING::from(PathBuf::from(local).join(crate::product::name_short()).join("WebView2").as_os_str()),
        None => HSTRING::new(),
    }
}

fn attach(host: &Host, environment: &ICoreWebView2Environment, controller: ICoreWebView2Controller, resources: Rc<Resources>, url: String) -> windows::core::Result<()> {
    // SAFETY: WebView2 calls on GPUI's main thread, the thread of every object here.
    unsafe {
        if host.closed.get() {
            return controller.Close();
        }
        // The page background shows until the host page paints, as the transparent iframe does upstream.
        controller.cast::<ICoreWebView2Controller2>()?.SetDefaultBackgroundColor(COREWEBVIEW2_COLOR { A: 0, R: 0, G: 0, B: 0 })?;
        let webview = controller.CoreWebView2()?;
        let settings = webview.Settings()?;
        settings.SetIsStatusBarEnabled(false)?;
        // Chromium's own keys (Ctrl+F, Ctrl+P, F5) stay off, as in Electron's webview; editing keys still work.
        settings.cast::<ICoreWebView2Settings3>()?.SetAreBrowserAcceleratorKeysEnabled(false)?;

        // A filter's `*` matches any text, `/` included: the handler checks the scheme and host itself.
        for filter in [format!("{HOST_SCHEME}://*/*"), format!("https://*.{RESOURCE_AUTHORITY}/*")] {
            // The resources load in the host page's content iframe, which only source kinds (ICoreWebView2_22) reach.
            match webview.cast::<ICoreWebView2_22>() {
                Ok(webview) => webview.AddWebResourceRequestedFilterWithRequestSourceKinds(&HSTRING::from(filter), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL, COREWEBVIEW2_WEB_RESOURCE_REQUEST_SOURCE_KINDS_ALL)?,
                Err(_) => webview.AddWebResourceRequestedFilter(&HSTRING::from(filter), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?,
            }
        }
        let mut token = 0;
        let requested_environment = environment.clone();
        let requested_resources = resources.clone();
        webview.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| match args {
                Some(args) => answer(&requested_environment, &requested_resources, args).inspect_err(|error| eprintln!("[webview] WebView2: {error}")),
                None => Ok(()),
            })),
            &mut token,
        )?;
        webview.add_WebMessageReceived(
            &WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut source = PWSTR::null();
                args.Source(&mut source)?;
                // Only the host page talks to the workbench, not a site the top frame navigated to.
                if !webview_url_parts(&take_pwstr(source)).is_some_and(|(scheme, ..)| scheme == HOST_SCHEME) {
                    return Ok(());
                }
                let mut text = PWSTR::null();
                if args.TryGetWebMessageAsString(&mut text).is_err() {
                    return Ok(());
                }
                resources.receive(&take_pwstr(text));
                Ok(())
            })),
            &mut token,
        )?;

        // `window.open` gets no window, as WKWebView and WebKitGTK give none without a delegate; links go through the
        // host page's `did-click-link`.
        webview.add_NewWindowRequested(
            &NewWindowRequestedEventHandler::create(Box::new(|_, args| match args {
                Some(args) => args.SetHandled(true),
                None => Ok(()),
            })),
            &mut token,
        )?;

        // A host page that fails to load posts nothing, so the workbench would wait on it without a word.
        webview.add_NavigationCompleted(
            &NavigationCompletedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut success = windows::core::BOOL::default();
                args.IsSuccess(&mut success)?;
                if !success.as_bool() {
                    let mut status = Default::default();
                    args.WebErrorStatus(&mut status)?;
                    eprintln!("[webview] WebView2: navigation failed, COREWEBVIEW2_WEB_ERROR_STATUS {}", status.0);
                }
                Ok(())
            })),
            &mut token,
        )?;

        // A crashed or killed browser or renderer process posts nothing either.
        webview.add_ProcessFailed(
            &ProcessFailedEventHandler::create(Box::new(|_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = Default::default();
                args.ProcessFailedKind(&mut kind)?;
                eprintln!("[webview] WebView2: process failed, COREWEBVIEW2_PROCESS_FAILED_KIND {}", kind.0);
                Ok(())
            })),
            &mut token,
        )?;

        let loading = webview.clone();
        let added = AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(move |result, _| {
            result?;
            loading.Navigate(&HSTRING::from(url)).inspect_err(|error| eprintln!("[webview] WebView2: {error}"))
        }));
        webview.AddScriptToExecuteOnDocumentCreated(&HSTRING::from(bridge_script()), &added)?;

        if let Some(frame) = host.frame.get() {
            fit(&controller, frame);
        }
        controller.SetIsVisible(host.requested_visible())?;
        *host.webview.borrow_mut() = Some(webview);
        *host.controller.borrow_mut() = Some(controller);
    }
    Ok(())
}

/// BRIDGE_SCRIPT and FIND_SCRIPT post through WebKit's message handler; WebView2 runs document-created scripts in
/// every frame, and only the top one, the host page, gets `chrome.webview`.
fn bridge_script() -> String {
    format!("if (window === window.top) {{ window.webkit = {{ messageHandlers: {{ {MESSAGE_HANDLER}: {{ postMessage: message => window.chrome.webview.postMessage(message) }} }} }}; {BRIDGE_SCRIPT} }}")
}

/// `Resources::serve` for the filtered hosts; a deferral holds the request until its answer.
unsafe fn answer(environment: &ICoreWebView2Environment, resources: &Resources, args: ICoreWebView2WebResourceRequestedEventArgs) -> windows::core::Result<()> {
    // SAFETY: the event's objects on WebView2's thread.
    unsafe {
        let request = args.Request()?;
        let mut uri = PWSTR::null();
        request.Uri(&mut uri)?;
        let Some((scheme, host, path, query)) = webview_url_parts(&take_pwstr(uri)) else { return Ok(()) };
        // Another host the filter's `*` matched gets no response and goes to the network.
        if scheme != HOST_SCHEME && (scheme != "https" || !is_subdomain(&host, RESOURCE_AUTHORITY)) {
            return Ok(());
        }
        let mut range = PWSTR::null();
        let range = request.Headers()?.GetHeader(w!("Range"), &mut range).ok().map(|()| take_pwstr(range));
        let deferral = args.GetDeferral()?;
        let environment = environment.clone();
        resources.serve(scheme, &host, &path, &query, range, move |response| {
            let _ = respond(&environment, &args, response).inspect_err(|error| eprintln!("[webview] WebView2: {error}"));
            let _ = deferral.Complete();
        });
        Ok(())
    }
}

/// The response to a WebResourceRequested event. WebView2 never finishes a navigation whose response has an empty
/// reason phrase, so it gets the status's standard one.
fn respond(environment: &ICoreWebView2Environment, args: &ICoreWebView2WebResourceRequestedEventArgs, (status, headers, body): Response) -> windows::core::Result<()> {
    // One header per `\n`, as WebView2's samples and wry join them.
    let headers: String = headers.iter().map(|(key, value)| format!("{key}: {value}\n")).collect();
    // SAFETY: the event's objects on WebView2's thread; the stream copies `body`.
    unsafe {
        let stream = SHCreateMemStream(Some(&body));
        let response = environment.CreateWebResourceResponse(stream.as_ref(), status.into(), &HSTRING::from(reason(status)), &HSTRING::from(headers))?;
        args.SetResponse(&response)
    }
}

/// Shows `view` over `bounds`, in GPUI window coordinates.
pub fn place(view: &View, window: &Window, bounds: Bounds<Pixels>, _cx: &mut gpui::App) {
    view.move_to(physical(window, bounds));
    view.set_visible(true);
}

/// The notebook's back layer webview (backLayerWebView.ts) lies behind the cells upstream; here it floats over GPUI's
/// layer, so a clip window holds it: it shows the webview inside the notebook list only, and over its outputs and
/// markdown previews only, where presses reach it; GPUI's cells show and take presses everywhere else. One window
/// region does both, where Linux has an input shape beside the drawn one.
pub struct ClipView {
    hwnd: HWND,
    /// GPUI's window, which gets the webview's host back on `remove`.
    parent: HWND,
    host: Rc<Host>,
    /// The region last set: the hit rects and the hole, in clip coordinates.
    shape: RefCell<Option<(Vec<RECT>, Option<RECT>)>>,
}

impl ClipView {
    pub fn hide(&self) {
        // SAFETY: the clip window is this clip view's.
        let _ = unsafe { ShowWindow(self.hwnd, SW_HIDE) };
    }

    pub fn remove(&self) {
        // SAFETY: the host and clip windows are alive; the host goes back to GPUI's window so destroying the clip
        // leaves it to its webview's drop.
        unsafe {
            self.host.set_visible(false);
            let _ = SetParent(self.host.hwnd, Some(self.parent));
            let _ = DestroyWindow(self.hwnd);
        }
    }

    /// A hidden clip window over `window` holding `webview`.
    pub fn new(window: &Window, webview: &Webview) -> Retained<Self> {
        let parent = gpui_hwnd(window);
        let hwnd = child_window(parent);
        let host = &webview.native.host;
        // SAFETY: both windows are alive and of this thread.
        let _ = unsafe { SetParent(host.hwnd, Some(hwnd)) };
        host.frame.set(None);
        host.set_visible(true);
        Rc::new(ClipView { hwnd, parent, host: host.clone(), shape: RefCell::default() })
    }

    /// Shows the clip over `bounds` in GPUI window coordinates, its webview at `webview` (relative to the clip's
    /// origin, as `hit_rects` are).
    pub fn place(&self, webview: &View, window: &Window, bounds: Bounds<Pixels>, webview_frame: Bounds<Pixels>, hit_rects: Vec<Bounds<Pixels>>, hole: Option<Bounds<Pixels>>, _cx: &mut gpui::App) {
        let frame = physical(window, bounds);
        // SAFETY: the clip window is this clip view's.
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, frame.left, frame.top, frame.right - frame.left, frame.bottom - frame.top, SWP_NOACTIVATE | SWP_NOZORDER);
            let _ = ShowWindow(self.hwnd, SW_SHOWNA);
        }
        webview.move_to(physical(window, webview_frame));
        let rects: Vec<RECT> = hit_rects.into_iter().map(|rect| physical(window, rect)).collect();
        let hole = hole.map(|hole| physical(window, hole));
        let changed = self.shape.borrow().as_ref() != Some(&(rects.clone(), hole));
        if changed && set_region(self.hwnd, &rects, hole.as_slice()) {
            *self.shape.borrow_mut() = Some((rects, hole));
        }
    }
}

/// Input follows the menu even when Windows rejects a region change. Cache only the region
/// Windows accepted so a later paint can retry, including after dismissal.
#[derive(Default)]
struct MenuClip {
    blocked: Cell<bool>,
    hidden: Cell<bool>,
    failures: Cell<u8>,
    failed_clear: Cell<bool>,
    /// Owned by this native host only. A replacement starts without a focus request.
    pending_focus: Cell<Option<HWND>>,
    /// The pending focus is the menu's return rather than an explicit panel focus request.
    menu_return: Cell<bool>,
    /// A dismissal kept the GPUI focus while the clip clear failed: waiters need recovery only.
    awaiting_recovery: Cell<bool>,
    focus_waiters: RefCell<Vec<futures::channel::oneshot::Sender<bool>>>,
    delayed_retry: Cell<bool>,
    region: RefCell<Option<(RECT, Vec<RECT>)>>,
}

impl MenuClip {
    fn focus_unchanged(&self, current: HWND, parent: HWND) -> bool {
        current == parent || self.pending_focus.get() == Some(current)
    }

    fn wait_for_focus(&self) -> Option<futures::channel::oneshot::Receiver<bool>> {
        if self.pending_focus.get().is_none() && !self.awaiting_recovery.get() {
            return None;
        }
        let (sender, receiver) = futures::channel::oneshot::channel();
        let mut waiters = self.focus_waiters.borrow_mut();
        waiters.retain(|waiter| !waiter.is_canceled());
        waiters.push(sender);
        Some(receiver)
    }

    fn cancel_focus(&self) {
        self.pending_focus.set(None);
        self.menu_return.set(false);
        self.awaiting_recovery.set(false);
        self.focus_waiters.borrow_mut().clear();
    }

    /// A routine keyboard release cancels a native focus return. An edit waiting only for the
    /// clip after a GPUI focus dismissal moves no focus, so it keeps waiting.
    fn keyboard_released(&self) {
        if !self.awaiting_recovery.get() {
            self.cancel_focus();
        }
    }

    /// Only a still blocked host without a native focus request owes its menu edits a recovery.
    fn await_recovery(&self) {
        if self.pending_focus.get().is_none() {
            self.awaiting_recovery.set(self.blocked.get());
        }
    }

    fn release_recovered(&self) {
        if self.awaiting_recovery.get() && !self.blocked.get() {
            self.awaiting_recovery.set(false);
            for waiter in self.focus_waiters.take() {
                let _ = waiter.send(false);
            }
        }
    }

    /// Waiting menu edits and the menu's focus return were the previous document's, so the
    /// replacement receives neither. An explicit request to focus the panel still applies.
    fn document_replaced(&self) {
        if self.menu_return.get() || self.awaiting_recovery.get() {
            self.cancel_focus();
        } else {
            self.focus_waiters.borrow_mut().clear();
        }
    }

    fn restore_focus(&self, eligible: bool, move_focus: impl FnOnce()) {
        if self.take_pending_focus(eligible) {
            let waiting = self.focus_waiters.take();
            move_focus();
            for waiter in waiting {
                let _ = waiter.send(true);
            }
        }
    }

    fn take_pending_focus(&self, eligible: bool) -> bool {
        if !eligible {
            self.cancel_focus();
        }
        let restore = !self.blocked.get() && self.pending_focus.take().is_some();
        if restore {
            self.menu_return.set(false);
        }
        restore
    }

    /// At most one timer is outstanding. Release its slot before the next paint so
    /// another failure can schedule a fresh retry without a tight redraw loop.
    fn schedule_retry(&self) -> bool {
        self.failures.get() > 3 && !self.delayed_retry.replace(true)
    }

    fn take_retry(&self) -> bool {
        self.delayed_retry.take() && self.hidden.get()
    }

    // Limit immediate redraws while Windows refuses the region.
    fn retry_next_frame(&self) -> bool {
        matches!(self.failures.get(), 1..=3)
    }

    fn update(&self, open: bool, frame: RECT, holes: impl Iterator<Item = RECT>, enable: impl FnOnce(bool), apply: impl FnOnce(&[RECT]) -> bool) {
        if open {
            self.cancel_focus();
        }
        let next = open.then(|| (frame, holes.collect::<Vec<_>>())).filter(|(_, holes)| !holes.is_empty());
        let changed = *self.region.borrow() != next;
        let failed = changed && !apply(next.as_ref().map_or(&[], |(_, holes)| holes.as_slice()));
        // A failed clear still leaves a native hole. Do not expose it or accept input through it.
        self.hidden.set(failed);
        let clearing = failed && next.is_none();
        if self.failed_clear.replace(clearing) != clearing || !failed {
            self.failures.set(0);
        }
        self.failures.set(if failed { self.failures.get().saturating_add(1) } else { 0 });
        let blocked = open || failed;
        if self.blocked.replace(blocked) != blocked {
            enable(!blocked);
        }
        if changed && !failed {
            self.region.replace(next);
        }
    }
}

#[test]
fn a_menu_outside_the_host_window_cannot_block_input_or_cut_a_hole() {
    let clip = MenuClip::default();
    let frame = RECT { right: 100, bottom: 200, ..RECT::default() };
    clip.update(false, frame, [frame].into_iter(), |_| panic!("unexpected input change"), |_| panic!("unexpected region change"));
}

#[test]
fn a_sibling_focused_before_the_request_does_not_cancel_it() {
    let clip = MenuClip::default();
    let sibling = HWND(std::ptr::without_provenance_mut(1));
    let parent = HWND(std::ptr::without_provenance_mut(2));
    let other = HWND(std::ptr::without_provenance_mut(3));
    clip.pending_focus.set(Some(sibling));
    assert!(clip.focus_unchanged(sibling, parent));
    assert!(clip.focus_unchanged(parent, parent));
    assert!(!clip.focus_unchanged(other, parent));
}

#[test]
fn a_render_time_keyboard_release_keeps_a_recovery_only_edit() {
    let clip = MenuClip::default();
    clip.blocked.set(true);
    clip.await_recovery();
    let mut waiter = clip.wait_for_focus().unwrap();
    // update_webview_panels releases the keyboard of pages GPUI keeps the focus from.
    clip.keyboard_released();
    clip.blocked.set(false);
    clip.release_recovered();
    assert_eq!(waiter.try_recv().unwrap(), Some(false), "the edit still runs after recovery");

    // A native focus return is still cancelled by the release.
    clip.blocked.set(true);
    clip.pending_focus.set(Some(HWND::default()));
    let mut waiter = clip.wait_for_focus().unwrap();
    clip.keyboard_released();
    assert!(waiter.try_recv().is_err());
    assert!(clip.pending_focus.get().is_none());
}

#[test]
fn a_gpui_focus_dismissal_lets_menu_edits_wait_for_clip_recovery_without_moving_focus() {
    let clip = MenuClip::default();
    // The clear succeeded at dismissal: the edit runs at once.
    clip.await_recovery();
    assert!(clip.wait_for_focus().is_none());

    // Windows refused the clear: the edit waits for recovery, not for a focus return.
    clip.blocked.set(true);
    clip.await_recovery();
    let mut waiter = clip.wait_for_focus().expect("the menu edit waits for the clip");
    clip.release_recovered();
    assert_eq!(waiter.try_recv().unwrap(), None, "still blocked");
    clip.blocked.set(false);
    clip.restore_focus(true, || panic!("GPUI kept the focus"));
    clip.release_recovered();
    assert_eq!(waiter.try_recv().unwrap(), Some(false), "recovered without a native focus return");
    assert!(clip.wait_for_focus().is_none());

    // A new menu or a refreshed document drops the waiting edit.
    clip.blocked.set(true);
    clip.await_recovery();
    let mut waiter = clip.wait_for_focus().unwrap();
    clip.document_replaced();
    assert!(waiter.try_recv().is_err());
    assert!(!clip.awaiting_recovery.get());
}

#[test]
fn a_content_refresh_drops_the_menu_return_but_keeps_an_explicit_panel_focus() {
    let clip = MenuClip::default();
    clip.blocked.set(true);
    // The menu's return: the refreshed document must not receive it after recovery.
    clip.pending_focus.set(Some(HWND::default()));
    clip.menu_return.set(true);
    let mut waiter = clip.wait_for_focus().unwrap();
    clip.document_replaced();
    assert!(waiter.try_recv().is_err(), "a waiting menu edit is cancelled");
    clip.blocked.set(false);
    clip.restore_focus(true, || panic!("the old document's menu return reached the replacement"));

    // An explicit request to focus the panel survives. Only the old document's edit is cancelled.
    clip.blocked.set(true);
    clip.pending_focus.set(Some(HWND::default()));
    let mut waiter = clip.wait_for_focus().unwrap();
    clip.document_replaced();
    assert!(waiter.try_recv().is_err());
    clip.blocked.set(false);
    let restored = Cell::new(false);
    clip.restore_focus(true, || restored.set(true));
    assert!(restored.get(), "the explicit panel focus is restored after recovery");
}

#[test]
fn clipboard_waits_for_menu_recovery_and_cancels_on_replacement() {
    let clip = MenuClip::default();
    assert!(clip.wait_for_focus().is_none());
    clip.blocked.set(true);
    clip.pending_focus.set(Some(HWND::default()));
    drop(clip.wait_for_focus().unwrap());
    let mut child = clip.wait_for_focus().unwrap();
    assert_eq!(clip.focus_waiters.borrow().len(), 1);
    clip.restore_focus(true, || panic!("still blocked"));
    assert_eq!(child.try_recv().unwrap(), None);
    clip.blocked.set(false);
    clip.restore_focus(true, || assert_eq!(child.try_recv().unwrap(), None));
    assert_eq!(child.try_recv().unwrap(), Some(true));
    clip.restore_focus(true, || panic!("already restored"));

    clip.pending_focus.set(Some(HWND::default()));
    let mut stale = clip.wait_for_focus().unwrap();
    clip.restore_focus(false, || panic!("focus moved"));
    assert!(stale.try_recv().is_err());
    clip.pending_focus.set(Some(HWND::default()));
    let mut replaced = clip.wait_for_focus().unwrap();
    clip.update(true, RECT::default(), std::iter::empty(), |_| {}, |_| true);
    assert!(replaced.try_recv().is_err());
}

#[test]
fn clipboard_timeout_does_not_cancel_focus_or_a_later_waiter() {
    let clip = MenuClip::default();
    let frame = RECT { right: 100, bottom: 200, ..RECT::default() };
    clip.update(true, frame, [frame].into_iter(), |_| {}, |_| true);
    clip.update(false, frame, std::iter::empty(), |_| {}, |_| false);
    clip.pending_focus.set(Some(HWND::default()));
    let expired = clip.wait_for_focus().unwrap();
    let mut later = clip.wait_for_focus().unwrap();
    drop(expired);
    clip.update(false, frame, std::iter::empty(), |_| {}, |_| true);
    let restored = Cell::new(false);
    clip.restore_focus(true, || restored.set(true));
    assert!(restored.get());
    assert_eq!(later.try_recv().unwrap(), Some(true));
    clip.restore_focus(true, || panic!("duplicate focus return"));
}

#[test]
fn a_recovered_host_returns_focus_once_unless_focus_moved() {
    for eligible in [true, false] {
        let clip = MenuClip::default();
        let frame = RECT { right: 100, bottom: 200, ..RECT::default() };
        clip.update(true, frame, [frame].into_iter(), |_| {}, |_| true);
        for _ in 0..2 {
            clip.update(false, frame, std::iter::empty(), |_| {}, |_| false);
        }
        clip.pending_focus.set(clip.blocked.get().then_some(HWND::default()));
        assert!(!clip.take_pending_focus(eligible));
        clip.update(false, frame, std::iter::empty(), |enabled| assert!(enabled), |_| true);
        assert!(!MenuClip::default().take_pending_focus(true));
        assert_eq!(clip.take_pending_focus(true), eligible);
        assert!(!clip.take_pending_focus(true));
    }
}

#[test]
fn failed_menu_region_changes_hide_the_panel_until_recovery() {
    let clip = MenuClip::default();
    let frame = RECT { right: 100, bottom: 200, ..RECT::default() };
    let hole = RECT { right: 50, ..frame };
    let unchanged = |_| panic!("unexpected change to input");
    clip.update(true, frame, [hole].into_iter(), |enabled| assert!(!enabled), |_| false);
    assert!(clip.hidden.get());
    clip.update(true, frame, [hole].into_iter(), unchanged, |holes| holes == [hole]);
    assert!(!clip.hidden.get());
    assert!(clip.region.borrow().is_some());
    clip.update(true, frame, [hole, frame].into_iter(), unchanged, |_| false);
    assert!(clip.hidden.get());
    clip.update(true, frame, [hole].into_iter(), unchanged, |_| panic!("already installed"));
    assert!(!clip.hidden.get());
    clip.update(true, frame, [hole, frame].into_iter(), unchanged, |_| false);
    assert!(clip.retry_next_frame());
    for _ in 0..4 {
        clip.update(true, frame, [hole, frame].into_iter(), unchanged, |_| false);
    }
    assert!(!clip.retry_next_frame());
    assert!(clip.schedule_retry());
    assert!(!clip.schedule_retry());
    assert!(clip.take_retry());
    clip.update(false, frame, std::iter::empty(), unchanged, |_| false);
    assert!(clip.hidden.get() && clip.blocked.get() && clip.retry_next_frame());
    assert!(clip.region.borrow().is_some());
    for _ in 0..4 {
        clip.update(false, frame, std::iter::empty(), unchanged, |_| false);
    }
    assert!(!clip.retry_next_frame());
    assert!(clip.schedule_retry());
    assert!(!clip.schedule_retry());
    for _ in 0..3 {
        assert!(clip.take_retry());
        assert!(!clip.take_retry());
        clip.update(false, frame, std::iter::empty(), unchanged, |_| false);
        assert!(clip.schedule_retry());
        assert!(!clip.schedule_retry());
    }
    clip.update(false, frame, std::iter::empty(), |enabled| assert!(enabled), |holes| holes.is_empty());
    assert!(!clip.take_retry());
    assert!(!clip.schedule_retry());
    assert!(!clip.delayed_retry.get());
    assert!(!clip.hidden.get() && !clip.blocked.get() && !clip.retry_next_frame());
    assert!(clip.region.borrow().is_none());
}

fn menu_cutout(frame: RECT, menu: RECT) -> Option<RECT> {
    let left = frame.left.max(menu.left) - frame.left;
    let top = frame.top.max(menu.top) - frame.top;
    let right = frame.right.min(menu.right) - frame.left;
    let bottom = frame.bottom.min(menu.bottom) - frame.top;
    (left < right && top < bottom).then_some(RECT { left, top, right, bottom })
}

#[test]
fn menu_only_cuts_the_overlapping_part_of_each_panel() {
    let menu = RECT { left: 140, top: 90, right: 350, bottom: 160 };
    let panel = RECT { left: 300, top: 60, right: 800, bottom: 900 };
    assert_eq!(menu_cutout(panel, menu), Some(RECT { left: 0, top: 30, right: 50, bottom: 100 }));
    assert_eq!(menu_cutout(RECT { left: 350, ..panel }, menu), None);
    let submenu = RECT { left: 350, top: 125, right: 820, bottom: 950 };
    assert_eq!(menu_cutout(panel, submenu), Some(RECT { left: 50, top: 65, right: 500, bottom: 840 }));
    assert_eq!(menu_cutout(RECT { bottom: 125, ..panel }, submenu), None);
}

fn set_region(hwnd: HWND, rects: &[RECT], holes: &[RECT]) -> bool {
    // SAFETY: GDI regions this function owns until SetWindowRgn takes the combined one.
    unsafe {
        let region = CreateRectRgn(0, 0, 0, 0);
        if region.is_invalid() {
            return false;
        }
        let combine = |rect: &RECT, mode| {
            let part = CreateRectRgn(rect.left, rect.top, rect.right, rect.bottom);
            if part.is_invalid() {
                return false;
            }
            let result = CombineRgn(Some(region), Some(region), Some(part), mode);
            let _ = DeleteObject(part.into());
            result != RGN_ERROR
        };
        if rects.iter().all(|rect| combine(rect, RGN_OR)) && holes.iter().all(|hole| combine(hole, RGN_DIFF)) && SetWindowRgn(hwnd, Some(region), true) != 0 {
            return true;
        }
        let _ = DeleteObject(region.into());
        false
    }
}

/// `bounds` in GPUI's logical pixels as the physical pixels Win32 places child windows in.
fn physical(window: &Window, bounds: Bounds<Pixels>) -> RECT {
    let scale = window.scale_factor();
    let value = |pixels: Pixels| (f32::from(pixels) * scale).round() as i32;
    let (left, top) = (value(bounds.origin.x), value(bounds.origin.y));
    RECT { left, top, right: left + value(bounds.size.width).max(1), bottom: top + value(bounds.size.height).max(1) }
}

/// A hidden child window of `parent`.
fn child_window(parent: HWND) -> HWND {
    static REGISTER: Once = Once::new();
    let class = w!("RSCodeWebviewHost");
    // SAFETY: this module's window class with DefWindowProcW; GPUI's window is alive.
    unsafe {
        let instance = GetModuleHandleW(None).expect("the executable's module").into();
        REGISTER.call_once(|| {
            RegisterClassW(&WNDCLASSW { lpfnWndProc: Some(window_proc), hInstance: instance, lpszClassName: class, ..Default::default() });
        });
        CreateWindowExW(WINDOW_EX_STYLE::default(), class, PCWSTR::null(), WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS, 0, 0, 0, 0, Some(parent), None, Some(instance), None).expect("a child window")
    }
}

unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the arguments Windows passed this window procedure.
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

fn gpui_hwnd(window: &Window) -> HWND {
    let handle = HasWindowHandle::window_handle(window).expect("an open window has a handle");
    let RawWindowHandle::Win32(handle) = handle.as_raw() else { unreachable!("GPUI on Windows has Win32 handles") };
    HWND(handle.hwnd.get() as *mut std::ffi::c_void)
}
