//! mainThreadWebviews.ts and mainThreadWebviewPanels.ts: an extension's webview panels as editors of the group,
//! each drawn by a native `Webview` over the editor's body.

use std::cell::{Cell, OnceCell};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
#[cfg(target_os = "windows")]
use std::time::Duration;

use exthost::session::{URL_PROTOCOL, VSBUFFER_KEY};
use futures::StreamExt;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{App, Bounds, Context, Div, Keystroke, Modifiers, MouseButton, ObjectFit, Pixels, RenderImage, Window, canvas, div, img, prelude::*};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::Workbench;
use super::custom_editors::{CustomEditor, CustomEditors};
use super::media_preview::MediaPreview;
use super::opener::{ContributedOpeners, OpenOptions, Target};
use super::webview_views::WEBVIEW_VIEW_SCHEME;
use crate::commands::Outcome;
use crate::editor::{OpenEditor, TextDocument};
use crate::host_sync::WebviewTab;
use crate::theme::ThemeKind;
use crate::webview::{self, Webview, WebviewEvent};

/// `Schemas.webviewPanel`.
pub const WEBVIEW_PANEL_SCHEME: &str = "webview-panel";
/// editorService.ts `ACTIVE_GROUP` and `SIDE_GROUP`, as a `viewColumn` of the show options.
const ACTIVE_GROUP: i64 = -1;
pub(super) const SIDE_GROUP: i64 = -2;
/// webviewEditorInput.ts `WebviewInput.typeId`, the id of a webview editor in the editor state.
pub(super) const WEBVIEW_INPUT: &str = "workbench.editors.webviewInput";
/// mainThreadWebviewPanels.ts `WebviewViewTypeTransformer`: the editor's view type is the extension's with this prefix.
const VIEW_TYPE_PREFIX: &str = "mainThreadWebview-";

#[derive(Default)]
pub struct WebviewPanels {
    pub(super) panels: Vec<WebviewPanel>,
    pub(super) custom_editors: CustomEditors,
    events: Option<UnboundedSender<WebviewEvent>>,
    /// `$registerSerializer` view types.
    serializers: HashSet<String>,
    /// Generated keyboard profile of the focused Markdown Editor. Loaded only on its first key.
    markdown_keys: Option<HashSet<crate::keybindings::Chord>>,
    pub(super) insets: Vec<super::editor_insets::EditorInset>,
    /// The view states the host heard last.
    view_states: Value,
    /// The panel whose `webview/context` menu showed last, where its Cut, Copy and Paste run.
    context_menu_panel: Option<String>,
    /// The still images alive, to free each from the sprite atlas once no panel holds it.
    stills: Vec<Arc<RenderImage>>,
    /// The panel a `webview/context` menu is open over, which gets the keyboard back when it closes.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code, reason = "only Windows hides the view under an overlay"))]
    pub(super) menu_over: Option<String>,
    /// The panels `focus_webview_under_menu` gave the keyboard back to: a test has no webview to watch.
    #[cfg(test)]
    keyboard_returned: Vec<String>,
}

/// The page's picture under an overlay.
#[derive(Default)]
struct StillImage {
    /// Empty while it is taken, holding `None` when there is none.
    image: OnceCell<Option<Arc<RenderImage>>>,
    /// The frame with the picture is on screen: the native view can hide without a blank frame.
    #[cfg_attr(not(target_os = "windows"), allow(dead_code, reason = "only Windows hides the view under an overlay"))]
    on_screen: Cell<bool>,
}

type Still = Rc<StillImage>;

/// How long an overlay waits for the still before the view hides without one.
#[cfg(target_os = "windows")]
const STILL_LIMIT: Duration = Duration::from_millis(100);

/// webviewEditorInput.ts `WebviewInput.resource`: `webview-panel/webview-<providerId>-<resourceId>`, the provider id
/// `undefined` when the panel was opened without one.
pub(super) fn webview_panel_path(provider_id: Option<&str>, resource_id: &str) -> PathBuf {
    PathBuf::from(format!("webview-panel/webview-{}-{resource_id}", provider_id.unwrap_or("undefined")))
}

pub(super) struct WebviewPanel {
    pub(super) handle: String,
    /// The scheme and path of the editor's model: `webview-panel/webview-<providerId>-<resourceId>`
    /// (webviewEditorInput.ts), or a custom text editor's resource.
    pub(super) scheme: String,
    pub(super) path: PathBuf,
    /// The extension's view type; the editor id is `mainThreadWebview-<viewType>` (`WebviewViewTypeTransformer`).
    pub(super) view_type: String,
    pub(super) title: String,
    pub(super) extension_id: String,
    /// `webviewOriginStore.getOrigin`: one origin per view type and extension, so its storage persists.
    pub(super) origin: String,
    pub(super) html: String,
    /// `IWebviewContentOptions`.
    pub(super) content_options: Value,
    pub(super) retain_context_when_hidden: bool,
    /// `WebviewOptions.allowFullscreen`: the page's frame may go fullscreen (`allow=fullscreen`).
    pub(super) allow_fullscreen: bool,
    /// `do-update-state`: what `vscode.setState` stored, given back when a released webview loads again.
    pub(super) state: Value,
    /// `$setIconPath`: the light and the dark theme's icon file.
    icon: Option<(PathBuf, PathBuf)>,
    /// Created when the editor first shows; released while hidden unless `retainContextWhenHidden`.
    pub(super) webview: Option<Webview>,
    /// overlayWebview.ts `_firstLoadPendingMessages`: the messages posted before the first webview was made.
    pub(super) first_load_messages: Option<Vec<Value>>,
    pub(super) custom: Option<CustomEditor>,
    /// A custom text editor's tab, by model id: each editor of the resource has a webview of its own
    /// (`supportsMultipleEditorsPerDocument`).
    pub(super) editor: Option<u32>,
    /// A built-in media preview's page, which talks to the workbench instead of an extension.
    pub(super) media: Option<MediaPreview>,
    /// `enableFindWidget` of the panel options, and the find widget's state (`webviewFindWidgetVisible`,
    /// `webviewFindWidgetFocused`).
    pub(super) find_enabled: bool,
    /// The files of an Images Preview (contrib/imageCarousel), whose page talks to the workbench.
    pub(super) carousel: Option<Vec<PathBuf>>,
    find_visible: bool,
    find_focused: bool,
    /// webviewElement.ts `_focused`: between the host page's `did-focus` and `did-blur`.
    pub(super) focused: bool,
    /// Where the webview was placed last, in window coordinates.
    bounds: Rc<Cell<Bounds<Pixels>>>,
    /// Hidden under a menu, quick input or the modal part: the body stops placing (and so showing) the webview.
    covered: bool,
    /// Set on Windows while an overlay covers the webview.
    still: Option<Still>,
    /// The last still, painted beneath the view while that composites again.
    lingering: Option<Arc<RenderImage>>,
    /// Restored from the editor state (`LazilyResolvedWebviewEditorInput`): `$deserializeWebviewPanel` waits for
    /// the editor to show and a serializer of its view type.
    revive: bool,
    /// A restored panel whose extension is not installed or enabled: its editor shows the error instead of a webview.
    unavailable: bool,
}

/// mainThreadWebviewPanels.ts `webviewPanel.extensionUnavailable`.
fn unavailable_webview_message(extension: &str) -> String {
    crate::nls::localize_args("vs/workbench/api/browser/mainThreadWebviewPanels#webviewPanel.extensionUnavailable", "This view can't be restored because the extension that created it ('{0}') is not installed or enabled.", &[extension])
}

impl Workbench {
    pub(crate) fn handle_webview_request(&mut self, method: &str, args: &[Value], window: &mut Window, cx: &mut Context<Self>) -> Outcome {
        let arg = |index: usize| args.get(index).cloned().unwrap_or(Value::Null);
        let handle = arg(0).as_str().unwrap_or_default().to_owned();
        match method {
            "$createWebviewPanel" => self.create_webview_panel(args, window, cx),
            "$registerSerializer" => {
                self.webview_panels.serializers.insert(handle);
                // A restored panel that shows revives on the next render (webviewWorkbenchService.ts `reviveFor`).
                cx.notify();
            }
            "$unregisterSerializer" => {
                self.webview_panels.serializers.remove(&handle);
            }
            "$disposeWebview" => {
                if let Some((group, index)) = self.webview_editor_group(&handle) {
                    self.with_group(group, |workbench| workbench.editors.close(index));
                    self.close_group_if_empty(group);
                    self.editors_changed(cx);
                }
            }
            "$reveal" => self.reveal_webview_panel(&handle, &arg(1), window, cx),
            "$setTitle" => {
                if let Some(panel) = self.webview_panel_mut(&handle) {
                    panel.title = arg(1).as_str().unwrap_or_default().to_owned();
                    let title = panel.title.clone();
                    if let Some(webview) = &mut panel.webview {
                        webview.send("set-title", json!(title));
                    }
                    self.editors_changed(cx);
                }
            }
            "$setIconPath" => {
                if let Some(panel) = self.webview_panel_mut(&handle) {
                    let file = |uri: &Value| (uri["scheme"] == "file").then(|| PathBuf::from(crate::uri::json_fs_path(uri)));
                    let icon = arg(1);
                    panel.icon = file(&icon["light"]).zip(file(&icon["dark"]));
                    cx.notify();
                }
            }
            "$setHtml" => {
                if let Some(panel) = self.webview_panel_mut(&handle) {
                    panel.html = arg(1).as_str().unwrap_or_default().to_owned();
                    if panel.update_content() {
                        cx.notify();
                    }
                }
            }
            "$setOptions" => {
                if let Some(panel) = self.webview_panel_mut(&handle) {
                    let options = arg(1);
                    // webviewElement.ts `contentOptions`: skip the reload when every content option is equal.
                    if options == panel.content_options {
                        return Outcome::done();
                    }
                    panel.content_options = options;
                    if let Some(webview) = &panel.webview {
                        webview.set_local_resource_roots(local_resource_roots(&panel.content_options));
                    }
                    if panel.update_content() {
                        cx.notify();
                    }
                }
            }
            "$postMessage" => {
                let Some(panel) = self.webview_panel_mut(&handle) else { return Outcome::Ready(Ok(json!(false))) };
                // deserializeWebviewMessage runs in the host page's bridge, where the ArrayBuffers are made.
                let buffers: Vec<Value> = args.iter().skip(2).map(|buffer| buffer[VSBUFFER_KEY].clone()).collect();
                let message = json!({ "message": arg(1), "buffers": buffers });
                match (&mut panel.webview, &mut panel.first_load_messages) {
                    (Some(webview), _) => webview.send("message", message),
                    (None, Some(pending)) => pending.push(message),
                    (None, None) => return Outcome::Ready(Ok(json!(false))),
                }
                return Outcome::Ready(Ok(json!(true)));
            }
            _ => {}
        }
        Outcome::done()
    }

    /// `$createWebviewPanel`: the panel opens pinned in the group of its view column and, unless `preserveFocus`,
    /// takes the focus.
    fn create_webview_panel(&mut self, args: &[Value], window: &mut Window, cx: &mut Context<Self>) {
        // A short call from an extension reaches upstream as undefined per field, not a crash, so read tolerantly (#816).
        const NULL: Value = Value::Null;
        let at = |index: usize| args.get(index).unwrap_or(&NULL);
        let (extension, handle, view_type, init, show) = (at(0), at(1).as_str().unwrap_or_default(), at(2).as_str().unwrap_or_default(), at(3), at(4));
        // mainThreadWebviewPanels.ts opens the panel with `providedViewType: viewType`, the `providerId` of its resource:
        // an `editor/title` command gets that resource, and Claude Code opens another chat tab only when its path names
        // the view type (`claudeVSCodePanel`), refocusing the open one otherwise.
        let path = webview_panel_path(Some(view_type), handle);
        let document = TextDocument::from_text(WEBVIEW_PANEL_SCHEME, &path, "", "utf8".into(), None, &self.languages, &self.settings.lock().unwrap());
        let title = init["title"].as_str().unwrap_or_default().to_owned();
        let retain = init["panelOptions"]["retainContextWhenHidden"] == true;
        let mut panel = WebviewPanel::new(handle.to_owned(), WEBVIEW_PANEL_SCHEME.into(), path, view_type, title, extension, init["webviewOptions"].clone(), retain, None);
        panel.find_enabled = init["panelOptions"]["enableFindWidget"] == true;
        self.webview_panels.panels.push(panel);
        let column = &show["viewColumn"];
        let target = match self.webview_target_group(column) {
            Some(group) => group,
            None => {
                self.leave_locked_group(WEBVIEW_PANEL_SCHEME, &document.path);
                self.editors.id
            }
        };
        let preserve_focus = show["preserveFocus"] == true;
        self.open_in_group(target, preserve_focus, |workbench| workbench.editors.open(document, false));
        self.editors_changed(cx);
        if !preserve_focus {
            self.focus_webview_panel(handle, window, cx);
        }
    }

    /// webviewWorkbenchService.ts `revealWebview`: the panel shows in the group of the view column, moving there
    /// from its group (webviewPanel.contribution.ts `onEditorOpening`); without a column it shows where it is.
    pub(super) fn reveal_webview_panel(&mut self, handle: &str, show: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let Some((group, index)) = self.webview_editor_group(handle) else { return };
        let target = self.webview_target_group(&show["viewColumn"]).unwrap_or(group);
        let preserve_focus = show["preserveFocus"] == true;
        self.open_in_group(target, preserve_focus, |workbench| {
            if target == group {
                workbench.editors.activate(index);
                return;
            }
            let editor = workbench.with_group(group, |workbench| workbench.editors.take_editor(index));
            workbench.insert_moved_editor(editor);
        });
        if target != group {
            self.close_group_if_empty(group);
        }
        self.editors_changed(cx);
        if !preserve_focus {
            self.focus_webview_panel(handle, window, cx);
        }
    }

    /// Runs `open` in `group`, which becomes the active group unless `stay`: a preserveFocus open of a webview
    /// leaves the active group (webviewWorkbenchService.ts `EditorActivation.RESTORE`).
    fn open_in_group(&mut self, group: u32, stay: bool, open: impl FnOnce(&mut Self)) {
        match stay {
            true => self.with_group(group, open),
            false => {
                self.activate_group(group);
                open(self);
            }
        }
    }

    /// mainThreadWebviewPanels.ts `getTargetGroupFromShowOptions`, resolved to a group: none for the active group
    /// (no column, ACTIVE, or one empty group); SIDE is the group beside the active one, made when missing; a column
    /// past the last group adds one group after the last.
    pub(super) fn webview_target_group(&mut self, column: &Value) -> Option<u32> {
        let column = column.as_i64().filter(|column| *column != ACTIVE_GROUP)?;
        let groups = self.groups_in_grid_order();
        if groups.len() == 1 && self.editors.editors.is_empty() {
            return None;
        }
        let direction = self.side_by_side_direction();
        if column == SIDE_GROUP {
            // editorGroupFinder.ts: a locked side group gives way to a new one.
            let side = self.group_in_direction(direction).filter(|group| !self.editors.locked.contains(group));
            return Some(side.unwrap_or_else(|| self.add_group_beside(direction)));
        }
        let index = usize::try_from(column).ok()?;
        Some(match groups.get(index) {
            Some(&group) => group,
            None => self.with_group(*groups.last().expect("one group at least"), |workbench| workbench.add_group_beside(direction)),
        })
    }

    /// The editor is a webview panel's or a custom editor's, which draws a webview in place of the text.
    pub(super) fn shows_webview(&self, editor: &OpenEditor) -> bool {
        self.webview_panels.panels.iter().any(|panel| panel.shows(editor))
    }

    /// The body of a webview editor: an empty box the native view is placed over once laid out. `shown` is the
    /// shown editor's scheme, path and model id, taken before the call so the editor's borrow ends there.
    pub(super) fn webview_editor_body(&mut self, shown: &(String, PathBuf, u32), window: &mut Window, cx: &mut Context<Self>) -> Div {
        // webviewEditor.ts `claimWebview` for its own group only: a panel the modal part shows too is the modal's.
        let modal = self.modal_active_editor().filter(|_| self.editors.id != crate::editor::MODAL_GROUP);
        if modal.is_some_and(|modal| self.webview_panels.panels.iter().any(|panel| panel.covers(shown) && panel.shows(modal))) {
            return div().flex_1().min_h_0();
        }
        if !self.claim_webviews(shown, window, cx) {
            return div().flex_1().min_h_0();
        }
        let body = self.webview_body(|panel| panel.covers(shown), self.color("editor.background"), cx);
        // Where GPUI draws the view (macOS, Linux) it stays as it is.
        match cfg!(target_os = "windows") {
            true => self.off_the_sashes(body),
            false => body,
        }
    }

    /// webviewEditor.ts `claimWebview` for the group that shows the tab, which may have moved to another window since
    /// the webviews were made: a macOS element only draws in its own. False while an old frame still holds one of them.
    pub(super) fn claim_webviews(&mut self, shown: &(String, PathBuf, u32), window: &mut Window, cx: &mut Context<Self>) -> bool {
        let mut claimed = true;
        for webview in self.webview_panels.panels.iter_mut().filter(|panel| panel.covers(shown)).filter_map(|panel| panel.webview.as_mut()) {
            claimed &= webview.reattach(window, cx);
        }
        claimed
    }

    /// The box the webview of the first matching panel shows in: its element where GPUI draws the view as one, else
    /// the native view placed over the box. `background` is the color of the part the box is in, which upstream's
    /// transparent iframe shows through: an element's view is composited beneath GPUI, so the window's background,
    /// given that color, shows through the page instead.
    pub(super) fn webview_body(&self, matches: impl Fn(&WebviewPanel) -> bool, background: gpui::Rgba, cx: &Context<Self>) -> Div {
        let panel = self.webview_panels.panels.iter().find(|panel| matches(panel));
        let webview = panel.filter(|panel| !panel.covered).and_then(|panel| panel.webview.as_ref());
        let element = webview.and_then(Webview::element);
        let hidden = panel.filter(|panel| panel.covered).map(|panel| panel.handle.clone());
        let view = webview.filter(|_| element.is_none()).map(Webview::view);
        let placed = panel.map(|panel| panel.bounds.clone());
        let shown = element.clone();
        // Painted beneath the native view too: before that hides and while it composites again.
        let still = panel.and_then(|panel| panel.still.as_ref().and_then(|still| still.image.get()?.clone()).or_else(|| panel.lingering.clone()));
        div()
            .flex_1()
            .min_h_0()
            .relative()
            .when_some(hidden, |body, handle| {
                body.on_mouse_down(MouseButton::Left, cx.listener(move |workbench, _, window, cx| workbench.press_on_covered_page(&handle, window, cx)))
            })
            .child(
                canvas(
                    move |bounds, window, cx| {
                        if let Some(view) = &view {
                            webview::place(view, window, bounds, cx);
                        }
                        if let Some(shown) = &shown {
                            shown.set_background(background, cx);
                        }
                        if let Some(placed) = &placed {
                            placed.set(bounds);
                        }
                    },
                    |_, _, _, _| {},
                )
                .size_full(),
            )
            .children(still.map(|still| img(still).absolute().top_0().left_0().size_full().object_fit(ObjectFit::Fill)))
            // WebKit can hand an unhandled key directly to GPUI instead of forwarding did-keydown.
            .children(element.map(|element| div().key_context("Webview").absolute().top_0().left_0().size_full().child(element)))
    }

    /// A press on a page hidden under a quick input: upstream's iframe takes the focus, which closes the input, while
    /// here nothing under the pointer can. The press itself does not reach the page.
    #[cfg_attr(not(target_os = "windows"), allow(unused_variables))]
    fn press_on_covered_page(&mut self, handle: &str, window: &mut Window, cx: &mut Context<Self>) {
        let other_cover = self.context_menu.is_some() || !self.dialogs.is_empty() || self.keybindings_editor.open;
        if other_cover || !self.quick_inputs.current().is_some_and(|input| !input.ignore_focus_out) {
            return;
        }
        window.prevent_default();
        window.blur(cx);
        self.quick_input_focus_lost(window, cx);
        #[cfg(target_os = "windows")]
        self.focus_webview_under_menu(handle);
    }

    /// Native views draw over GPUI's layer: a quick input, menu or dialog on top of a webview would be hidden.
    /// shortcut: the webview hides under these overlays, where Electron draws them over its iframe. Where GPUI draws the
    /// views (`webview::DRAWN_BY_GPUI`) the overlays draw over them instead (`over_webviews`), so the webview stays: hiding
    /// it there blanked its area, white in a light theme, for as long as a context menu showed.
    pub(super) fn webview_covered(&self) -> bool {
        let overlay = self.quick_inputs.current().is_some() || self.context_menu.is_some() || !self.dialogs.is_empty();
        self.keybindings_editor.open || (overlay && !webview::DRAWN_BY_GPUI)
    }

    /// Runs each render: the active panel's webview exists, the others hide or are released, and a webview
    /// gives the keyboard back once GPUI focused one of its own elements.
    pub(super) fn update_webview_panels(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.update_webview_views(cx);
        self.sync_media_fullscreen();
        let visible_views = self.visible_webview_views();
        let visible_editors = self.visible_editor_documents();
        let covered = self.webview_covered();
        // The modal part covers the grid's webviews.
        let modal = self.modal_group_open().then(|| self.editors.group_tabs(crate::editor::MODAL_GROUP)).and_then(|(editors, active)| active.map(|index| &editors[index]));
        let modal = modal.map(|editor| (editor.document().scheme.clone(), editor.document().path.clone(), editor.model_id));
        let gpui_focused = window.focused(cx).is_some();
        let mut created = Vec::new();
        let mut revived = Vec::new();
        for panel in &mut self.webview_panels.panels {
            let shown = match panel.scheme == WEBVIEW_VIEW_SCHEME {
                true => visible_views.contains(&panel.path),
                false => visible_editors.iter().any(|visible| panel.covers(visible)),
            };
            if shown && panel.webview.is_none() && !panel.unavailable && webview::supported() {
                created.push(panel.handle.clone());
            }
            if shown && panel.revive {
                revived.push(panel.handle.clone());
            }
            // GPUI draws what it paints later over an element's view (macOS): only a native view placed over GPUI hides.
            #[allow(unused_mut, reason = "Windows keeps the view until its still image is on screen")]
            let mut hide = !panel.has_element() && (covered || modal.as_ref().is_some_and(|modal| !panel.covers(modal)));
            #[cfg(target_os = "windows")]
            {
                let view = panel.webview.as_ref().filter(|_| hide).map(Webview::view);
                let capture = view.map(|view| {
                    let (window, cx) = (&mut *window, &mut *cx);
                    move || {
                        let take = view.snapshot();
                        Self::capture_still(cx.background_spawn(async move { take() }), window, cx)
                    }
                });
                let (hidden, lingering) = panel.update_still(hide, shown, capture);
                hide = hidden;
                if let Some(image) = lingering {
                    let handle = panel.handle.clone();
                    Self::after_frames(6, window, cx, move |workbench, cx| {
                        if workbench.webview_panel_mut(&handle).is_some_and(|panel| panel.end_linger(&image)) {
                            cx.notify();
                        }
                    });
                }
            }
            panel.covered = hide;
            match (&panel.webview, shown) {
                (Some(webview), true) if panel.covered => webview.hide(),
                (Some(webview), true) if gpui_focused => webview.release_keyboard(),
                (Some(webview), false) if panel.retain_context_when_hidden => webview.hide(),
                (Some(_), false) => panel.webview = None,
                _ => {}
            }
        }
        for handle in created {
            self.create_webview(&handle, window, cx);
        }
        for handle in revived {
            self.revive_webview_panel(&handle, cx);
        }
        self.update_editor_insets(window, cx);
        self.webview_panels.stills.retain(|still| {
            let used = Arc::strong_count(still) > 1;
            if !used {
                cx.drop_image(still.clone(), Some(window));
            }
            used
        });
    }

    /// The still image `capture` gives, taken off the main thread. The view waits for it on screen for `STILL_LIMIT`
    /// only; a later picture is dropped.
    #[cfg(target_os = "windows")]
    fn capture_still(capture: impl Future<Output = Option<image::RgbaImage>> + 'static, window: &mut Window, cx: &mut Context<Self>) -> Still {
        let still = Still::default();
        let filled = still.clone();
        cx.spawn_in(window, async move |workbench, cx| {
            let image = capture.await.map(|pixels| Arc::new(RenderImage::new([image::Frame::new(pixels)])));
            let _ = workbench.update_in(cx, |workbench, window, cx| {
                // Already set when the page changed or the wait ended: the picture is out of date.
                if filled.image.set(image.clone()).is_err() {
                    return;
                }
                workbench.webview_panels.stills.extend(image);
                cx.notify();
                // One frame draws the picture, the next two see it on screen.
                Self::after_frames(3, window, cx, move |_, cx| {
                    filled.on_screen.set(true);
                    cx.notify();
                });
            });
        })
        .detach();
        let waited = still.clone();
        cx.spawn(async move |workbench, cx| {
            cx.background_executor().timer(STILL_LIMIT).await;
            if !waited.on_screen.get() {
                let _ = waited.image.set(None);
                waited.on_screen.set(true);
                let _ = workbench.update(cx, |_, cx| cx.notify());
            }
        })
        .detach();
        still
    }

    /// Runs `then` after `frames` frames: each callback runs before its frame's draw.
    #[cfg(target_os = "windows")]
    fn after_frames(frames: u8, window: &mut Window, cx: &mut Context<Self>, then: impl FnOnce(&mut Self, &mut Context<Self>) + 'static) {
        cx.on_next_frame(window, move |workbench, window, cx| match frames {
            0 | 1 => then(workbench, cx),
            _ => Self::after_frames(frames - 1, window, cx, then),
        });
    }

    /// mainThreadWebviewPanels.ts revivers of a restored panel that shows: without a serializer of its view type the
    /// extension activates (`onWebviewPanel:<viewType>`); with one, the host fills the panel in `$deserializeWebviewPanel`.
    fn revive_webview_panel(&mut self, handle: &str, cx: &mut Context<Self>) {
        let Some((group, _)) = self.webview_editor_group(handle) else { return };
        let position = self.groups_in_grid_order().iter().position(|id| *id == group);
        let index = self.webview_panels.panels.iter().position(|panel| panel.handle == handle).expect("a shown panel");
        let active = self.editors.active().is_some_and(|editor| self.webview_panels.panels[index].shows(editor));
        // mainThreadWebviewPanels.ts (1.151.0, #352573): once the installed extensions are registered, a restored
        // panel whose view type has no reviver and whose extension does not run fails instead of waiting forever.
        if let Some(extension) = self.unavailable_webview_extension(&self.webview_panels.panels[index]) {
            let message = unavailable_webview_message(&extension);
            let panel = &mut self.webview_panels.panels[index];
            panel.revive = false;
            panel.unavailable = true;
            panel.webview = None;
            let (group, tab) = self.webview_editor_group(handle).expect("a shown panel");
            self.with_group(group, |workbench| workbench.editors.editors[tab].document_mut().open_error = Some(crate::editor::OpenError::Info(message)));
            return;
        }
        let panel = &mut self.webview_panels.panels[index];
        if !self.webview_panels.serializers.contains(&panel.view_type) {
            let event = format!("onWebviewPanel:{}", panel.view_type);
            drop(self.host.activate_by_event(&event));
            return;
        }
        panel.revive = false;
        let state = panel.state.as_str().and_then(|state| serde_json::from_str(state).ok()).unwrap_or(Value::Null);
        let init = json!({
            "title": panel.title,
            "state": state,
            "panelOptions": { "enableFindWidget": panel.find_enabled, "retainContextWhenHidden": panel.retain_context_when_hidden },
            "webviewOptions": panel.content_options,
            "active": active,
        });
        let args = vec![json!(handle), json!(panel.view_type), init, json!(position)];
        let answer = self.host.call("ExtHostWebviewPanels", "$deserializeWebviewPanel", args);
        Self::watch_webview_resolution(handle.to_owned(), panel.view_type.clone(), answer, cx);
    }

    /// mainThreadWebviewPanels.ts and mainThreadWebviewViews.ts both replace a failed view with the error page.
    pub(super) fn watch_webview_resolution(handle: String, view_type: String, answer: futures::channel::oneshot::Receiver<Result<Value, Value>>, cx: &mut Context<Self>) {
        cx.spawn(async move |workbench, cx| {
            if let Ok(Err(_)) = answer.await {
                let _ = workbench.update(cx, |workbench, cx| {
                    workbench.show_resolve_failure(&handle, &view_type);
                    cx.notify();
                });
            }
        }).detach();
    }

    /// mainThreadWebviews.ts `getWebviewResolvedFailedContent`.
    pub(super) fn show_resolve_failure(&mut self, handle: &str, view_type: &str) {
        let Some(panel) = self.webview_panel_mut(handle) else { return };
        let message = crate::nls::localize_args("vs/workbench/api/browser/mainThreadWebviews#errorMessage", "An error occurred while loading view: {0}", &[view_type]);
        let escaped = message.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&#39;");
        panel.html = format!(
            "<!DOCTYPE html>\n\t\t<html>\n\t\t\t<head>\n\t\t\t\t<meta http-equiv=\"Content-type\" content=\"text/html;charset=UTF-8\">\n\t\t\t\t<meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none';\">\n\t\t\t</head>\n\t\t\t<body>{escaped}</body>\n\t\t</html>"
        );
        panel.update_content();
    }

    /// mainThreadWebviewPanels.ts `getUnavailableExtension`: the extension of a restored panel without a reviver of
    /// its view type, once the installed extensions are registered and it is not one of them.
    fn unavailable_webview_extension(&self, panel: &WebviewPanel) -> Option<String> {
        if !panel.revive || panel.extension_id.is_empty() || self.webview_panels.serializers.contains(&panel.view_type) || !self.host.installed_extensions_registered {
            return None;
        }
        (!self.extensions.iter().any(|extension| extension.id.eq_ignore_ascii_case(&panel.extension_id))).then(|| panel.extension_id.clone())
    }

    /// The error's Try Again (`group.openEditor(input)`): the restored panel resolves again, its error gone.
    pub(super) fn retry_webview_restore(&mut self, scheme: &str, path: &std::path::Path, cx: &mut Context<Self>) {
        let Some(panel) = self.webview_panels.panels.iter_mut().find(|panel| panel.unavailable && panel.scheme == scheme && panel.path == path) else { return };
        panel.unavailable = false;
        panel.revive = true;
        if let Some(editor) = self.editors.active_mut() {
            editor.document_mut().open_error = None;
        }
        cx.notify();
    }

    /// webviewEditorInputSerializer.ts `toJson` of a panel `shouldPersist` keeps: one restored, or one whose view type
    /// has a serializer.
    pub(super) fn serialized_webview_editor(&self, editor: &OpenEditor) -> Option<Value> {
        let panel = self.webview_panels.panels.iter().find(|panel| panel.scheme == WEBVIEW_PANEL_SCHEME && panel.is_extensions() && panel.custom.is_none() && panel.shows(editor))?;
        // A panel whose extension is unavailable stays: the resolver that fails it claims it (`canResolve`).
        if !panel.revive && !panel.unavailable && !self.webview_panels.serializers.contains(&panel.view_type) {
            return None;
        }
        let mut options = panel.content_options.clone();
        options["enableFindWidget"] = json!(panel.find_enabled);
        options["retainContextWhenHidden"] = json!(panel.retain_context_when_hidden);
        let icon = panel.icon.as_ref().map(|(light, dark)| json!({ "light": exthost::scan::file_uri(light), "dark": exthost::scan::file_uri(dark) }));
        Some(json!({
            "origin": panel.origin,
            "viewType": format!("{VIEW_TYPE_PREFIX}{}", panel.view_type),
            "providedId": panel.view_type,
            "title": panel.title,
            "options": options,
            "extensionId": panel.extension_id,
            "state": panel.state,
            "iconPath": icon,
        }))
    }

    /// webviewEditorInputSerializer.ts `deserialize` and `openRevivedWebview`: the panel's editor, filled in once it shows.
    pub(super) fn restore_webview_editor(&mut self, value: &Value) -> Option<TextDocument> {
        let view_type = value["viewType"].as_str()?.strip_prefix(VIEW_TYPE_PREFIX)?;
        let handle = crate::debug::generate_uuid();
        // webviewEditorInputSerializer.ts revives the panel with its stored `providedId`.
        let path = webview_panel_path(value["providedId"].as_str(), &handle);
        let document = TextDocument::from_text(WEBVIEW_PANEL_SCHEME, &path, "", "utf8".into(), None, &self.languages, &self.settings.lock().unwrap());
        let options = &value["options"];
        let title = value["title"].as_str().unwrap_or_default().to_owned();
        let extension = json!({ "id": value["extensionId"] });
        let mut panel = WebviewPanel::new(handle, WEBVIEW_PANEL_SCHEME.into(), path, view_type, title, &extension, options.clone(), options["retainContextWhenHidden"] == true, None);
        panel.find_enabled = options["enableFindWidget"] == true;
        panel.state = value["state"].clone();
        let file = |uri: &Value| (uri["scheme"] == "file").then(|| PathBuf::from(crate::uri::json_fs_path(uri)));
        panel.icon = file(&value["iconPath"]["light"]).zip(file(&value["iconPath"]["dark"]));
        panel.revive = true;
        self.webview_panels.panels.push(panel);
        Some(document)
    }

    /// The scheme, path and model id of each group's active editor, the modal group's included while it is open.
    fn visible_editor_documents(&self) -> Vec<(String, PathBuf, u32)> {
        let active = self.groups_including_modal().filter_map(|group| {
            let (editors, active) = self.editors.group_tabs(group);
            active.map(|index| (editors[index].document().scheme.clone(), editors[index].document().path.clone(), editors[index].model_id))
        });
        active.collect()
    }

    /// webviewEditor.ts `setEditorVisible(false)` and `clearInput`: a panel's webview without `retainContextWhenHidden` is released
    /// as its editor hides, not at the next frame, so a reveal right after loads it again.
    fn release_hidden_webview_panels(&mut self) {
        let visible_editors = self.visible_editor_documents();
        for panel in &mut self.webview_panels.panels {
            let shown = visible_editors.iter().any(|visible| panel.covers(visible));
            if panel.scheme != WEBVIEW_VIEW_SCHEME && !shown && !panel.retain_context_when_hidden {
                panel.webview = None;
            }
        }
    }

    fn create_webview(&mut self, handle: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !webview::supported() {
            return;
        }
        let events = self.webview_events(window, cx);
        let pre = webview::pre_dir(&self.app_root);
        let styles = self.webview_styles();
        let panel = self.webview_panel_mut(handle).expect("a shown panel");
        let mut webview = Webview::new_element(window, cx, &panel.handle, &panel.origin, &panel.extension_id, pre, local_resource_roots(&panel.content_options), events);
        webview.send("styles", styles);
        panel.webview = Some(webview);
        panel.update_content();
        let webview = panel.webview.as_mut().expect("just made");
        for message in panel.first_load_messages.take().unwrap_or_default() {
            webview.send("message", message);
        }
    }

    /// The channel the webviews' host pages post on, read on the window's executor.
    pub(super) fn webview_events(&mut self, window: &mut Window, cx: &mut Context<Self>) -> UnboundedSender<WebviewEvent> {
        if let Some(events) = &self.webview_panels.events {
            return events.clone();
        }
        let (sender, mut receiver) = unbounded();
        cx.spawn_in(window, async move |workbench, cx| {
            while let Some(event) = receiver.next().await {
                if workbench.update_in(cx, |workbench, window, cx| workbench.handle_webview_event(event, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        self.webview_panels.events = Some(sender.clone());
        sender
    }

    /// webviewElement.ts `on(...)` handlers, with mainThreadWebviews.ts forwarding to the extension host.
    pub(super) fn handle_webview_event(&mut self, event: WebviewEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(read) = event.read {
            let bytes = self.host.read_file(read.resource);
            return cx.spawn(async move |_, _| (read.respond)(bytes.await.ok().and_then(Result::ok))).detach();
        }
        // A panel's view may be an element (macOS), which GPUI already gave its keys; the other webviews never are.
        if event.channel == "did-keydown" && self.webview_panel_mut(&event.id).is_none() {
            return page_keydown(&event.data, false, window, cx);
        }
        if event.id.starts_with("extension-editor-") {
            return self.handle_extension_editor_event(&event.id, &event.channel, &event.data, window, cx);
        }
        if event.id.starts_with(super::editor_insets::INSET_ID_PREFIX) {
            return self.handle_editor_inset_event(event);
        }
        if let Some(tab) = event.id.strip_prefix(super::notebook_editor::WEBVIEW_ID_PREFIX) {
            return self.handle_notebook_webview_event(tab.parse().unwrap_or_default(), &event.channel, &event.data, window, cx);
        }
        let its_menu_open = self.context_menu.is_some() && self.webview_panels.context_menu_panel.as_ref() == Some(&event.id);
        let Some(panel) = self.webview_panel_mut(&event.id) else { return };
        let data = event.data;
        match event.channel.as_str() {
            "webview-ready" => {
                if let Some(webview) = &mut panel.webview {
                    webview.did_become_ready();
                }
            }
            "onmessage" if panel.carousel.is_some() => {
                let message = data["message"].as_str().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
                self.handle_carousel_message(&event.id, &message, cx);
            }
            "onmessage" if panel.is_release_notes() => {
                let message = data["message"].as_str().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
                self.handle_release_notes_message(&message);
            }
            "onmessage" if panel.media.is_some() => {
                let message = data["message"].as_str().and_then(|text| serde_json::from_str(text).ok()).unwrap_or_default();
                self.handle_media_preview_message(&event.id, &message, window, cx);
            }
            "onmessage" => {
                // serializeWebviewMessage ran in the host page's bridge: JSON text, the ArrayBuffers as base64.
                self.host.send("ExtHostWebviews", "$onMessage", vec![json!(event.id), data["message"].clone(), data["buffers"].clone()]);
            }
            "do-update-state" => {
                panel.state = data.clone();
                if panel.scheme == WEBVIEW_VIEW_SCHEME {
                    let view_id = panel.view_type.clone();
                    self.save_webview_view_state(&view_id, &data);
                }
            }
            "no-csp-found" => {
                let extension_id = panel.extension_id.clone();
                self.host.send("ExtHostWebviews", "$onMissingCsp", vec![json!(event.id), json!(extension_id)]);
            }
            "did-click-link" => {
                let enable_command_uris = panel.content_options["enableCommandUris"].clone();
                self.open_webview_link(data["uri"].as_str().unwrap_or_default(), &enable_command_uris, window, cx);
            }
            "did-blur" => panel.focused = false,
            "did-focus" => {
                panel.focused = true;
                if panel.media.is_some() {
                    self.media_preview_focused(&event.id, cx);
                }
                let panel = self.webview_panel_mut(&event.id).expect("found above");
                // The right click that opened this webview's menu focused the page; the host page polls its focus
                // every 250ms (pre/index.html `trackFocus`), so this comes after the menu took the focus, which it keeps.
                if its_menu_open {
                    return;
                }
                // An element's view has the keyboard while its focus handle is focused, which the press into it or
                // `focus_webview_panel` moved there; blurring GPUI would take the keyboard back.
                if panel.has_element() {
                    return;
                }
                // The webview has the keyboard; GPUI's elements lose the focus, as the iframe's focus blurs them.
                if let Some(webview) = &panel.webview {
                    webview.take_keyboard();
                }
                window.blur(cx);
            }
            "did-keydown" => {
                let element = panel.has_element();
                if element && panel.view_type == "vscode.markdown.editor" && self.context_keys.get("markdownEditorFocus") == Some(&Value::Bool(true))
                    && let Some(key) = keystroke(&data)
                {
                    let keys = self.webview_panels.markdown_keys.get_or_insert_with(|| {
                        let extension = self.extensions.iter().find(|extension| extension.id.eq_ignore_ascii_case("vscode.markdown-language-features"));
                        extension.map(|extension| markdown_forwarded_keys(&extension.description)).unwrap_or_default()
                    });
                    if keys.contains(&crate::keybindings::Chord::from_keystroke(&key)) {
                        window.defer(cx, move |window, cx| webview::dispatch_page_keystroke(window, key, cx));
                        return;
                    }
                }
                page_keydown(&data, element, window, cx);
            }
            "find-focus" => {
                panel.find_focused = data["focused"] == true;
                // show_find's take_keyboard reaches an element's view only while its focus handle is focused.
                if panel.find_focused {
                    match panel.webview.as_ref().and_then(|webview| webview.focus_handle(cx)) {
                        Some(focus) => window.focus(&focus, cx),
                        None => window.blur(cx),
                    }
                }
            }
            "find-hidden" => {
                (panel.find_visible, panel.find_focused) = (false, false);
                // `WebviewFindWidget.hide` gives the focus back to the webview.
                if let Some(webview) = &mut panel.webview {
                    if let Some(focus) = webview.focus_handle(cx) {
                        window.focus(&focus, cx);
                    }
                    webview.focus();
                }
            }
            "did-context-menu" => {
                // webviewElement.ts: the menu at the press, with the `data-vscode-context` keys and the webview id.
                let (view_type, origin) = (panel.view_type.clone(), panel.bounds.get().origin);
                if let Some(webview) = &mut panel.webview {
                    webview.send("set-context-menu-visible", json!({ "visible": true }));
                    // Before the menu takes the keyboard, which clears the selection on WebKit.
                    // shortcut: WebKit selected the word under the right click by now, so the menu's Paste replaces it.
                    webview.save_selection();
                }
                let mut context = self.key_context(window);
                let mut arg = data["context"].as_object().cloned().unwrap_or_default();
                context.extend(arg.iter().map(|(key, value)| (key.clone(), value.clone())));
                context.insert("webviewId".into(), json!(view_type));
                arg.insert("webview".into(), json!(view_type));
                let press = gpui::point(gpui::px(data["clientX"].as_f64().unwrap_or_default() as f32), gpui::px(data["clientY"].as_f64().unwrap_or_default() as f32));
                let anchor = Bounds::new(origin + press, gpui::Size::default());
                self.webview_panels.context_menu_panel = Some(event.id.clone());
                // The right click reached the page first: the menu has no GPUI element to give the focus back to, or
                // a code editor would take the keyboard again after Paste.
                #[cfg(target_os = "windows")]
                window.blur(cx);
                let shown_before = self.context_menus_shown;
                self.show_context_menu(crate::menus::MenuId::WebviewContext, &context, anchor, vec![Value::Object(arg)], window, cx);
                if self.context_menus_shown != shown_before {
                    self.webview_panels.menu_over = Some(event.id.clone());
                }
            }
            "fatal-error" => eprintln!("[webview] {}: {}", event.id, data["message"].as_str().unwrap_or_default()),
            _ => {}
        }
    }

    /// mainThreadWebviews.ts `onDidClickLink`: `isSupportedLink`, then the opener service as a workspace link.
    pub(super) fn open_webview_link(&mut self, link: &str, enable_command_uris: &Value, window: &mut Window, cx: &mut Context<Self>) {
        let (scheme, rest) = link.split_once(':').unwrap_or_default();
        let command = rest.split_once('?').map_or(rest, |(command, _)| command);
        let allow_commands = enable_command_uris == true || enable_command_uris.as_array().is_some_and(|ids| ids.iter().any(|id| id == command));
        let supported = match scheme {
            "http" | "https" | "mailto" | URL_PROTOCOL => true,
            "command" => allow_commands,
            _ => false,
        };
        if supported {
            let options = OpenOptions { allow_commands, from_workspace: true, contributed_openers: ContributedOpeners::Any, ..OpenOptions::default() };
            drop(self.open_link(Target::Text(link.into()), options, window, cx));
        }
    }

    /// Focuses the panel's webview, or does once it is created on the next render.
    pub(super) fn focus_webview_panel(&mut self, handle: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.update_webview_panels(window, cx);
        // An element's view takes the keyboard with its own focus handle; another takes it from a blurred GPUI.
        match self.webview_panel_mut(handle).and_then(|panel| panel.webview.as_ref()).and_then(|webview| webview.focus_handle(cx)) {
            Some(focus) => window.focus(&focus, cx),
            None => window.blur(cx),
        }
        if let Some(webview) = self.webview_panel_mut(handle).and_then(|panel| panel.webview.as_mut()) {
            webview.focus();
        }
    }

    /// Run from `editors_changed`: panels whose editor closed are disposed, tabs get titles, and the host hears
    /// where each panel shows (`updateWebviewViewStates`).
    pub(super) fn sync_webview_panels(&mut self) {
        let editors = &self.editors;
        let (open, closed): (Vec<WebviewPanel>, Vec<WebviewPanel>) =
            std::mem::take(&mut self.webview_panels.panels).into_iter().partition(|panel| panel.scheme == WEBVIEW_VIEW_SCHEME || editors.all_tabs().any(|editor| panel.shows(editor)));
        self.webview_panels.panels = open;
        self.release_hidden_webview_panels();
        let closed: Vec<WebviewPanel> = closed.into_iter().filter(|panel| panel.is_extensions()).collect();
        for panel in &closed {
            self.host.send("ExtHostWebviewPanels", "$onDidDisposeWebviewPanel", vec![json!(panel.handle)]);
        }
        // The custom document's last editor closed: its model reference is released.
        self.release_custom_documents(closed);
        self.host.webview_tabs = self
            .webview_panels
            .panels
            .iter()
            // A diff's webviews show in the diff editor's tab, which tells the host its own input.
            .filter(|panel| panel.scheme != WEBVIEW_VIEW_SCHEME && panel.custom.as_ref().is_none_or(|custom| custom.diff.is_none()))
            .map(|panel| {
                let tab = match &panel.custom {
                    Some(custom) => WebviewTab {
                        label: panel.title.clone(),
                        view_type: panel.view_type.clone(),
                        custom_resource: Some(custom.resource.clone()),
                        custom_text: panel.scheme != WEBVIEW_PANEL_SCHEME,
                    },
                    // Images Preview is no webview input upstream (TabInputKind.UnknownInput); the release notes'
                    // view type has no extension prefix.
                    None if panel.carousel.is_some() || panel.is_release_notes() => WebviewTab { label: panel.title.clone(), view_type: panel.view_type.clone(), custom_resource: None, custom_text: false },
                    None => WebviewTab { label: panel.title.clone(), view_type: format!("mainThreadWebview-{}", panel.view_type), custom_resource: None, custom_text: false },
                };
                (panel.path.clone(), tab)
            })
            .collect();
        // The editor becomes active once its custom editor resolved (editorGroupView.ts awaits `setInput`): the
        // host hears the view states after the resolve, which syncs again. A custom diff tab shown before its webviews
        // were sent to resolve waits too.
        let unresolved = |tab: &OpenEditor| !self.webview_panels.panels.iter().any(|panel| panel.shows(tab) && panel.custom.as_ref().is_some_and(|custom| custom.resolved));
        let custom_diff_opening = self.editors.active_tab().is_some_and(|tab| self.editors.diffs.get(&tab.model_id).is_some_and(|diff| diff.custom.is_some()) && unresolved(tab));
        if !self.webview_panels.custom_editors.opening.is_empty() || custom_diff_opening {
            return;
        }
        let states = Value::Object(self.webview_panel_view_states());
        if states.as_object().is_some_and(serde_json::Map::is_empty) || states == self.webview_panels.view_states {
            return;
        }
        self.webview_panels.view_states = states.clone();
        self.host.send("ExtHostWebviewPanels", "$onDidChangeWebviewPanelViewStates", vec![states]);
    }

    /// Each editor panel's state: visible as its group's active editor, active as the active editor, and its
    /// group's index in grid order (`editorGroupToColumn`, which the host turns into a ViewColumn).
    fn webview_panel_view_states(&self) -> serde_json::Map<String, Value> {
        let active_group = self.editors.id;
        let mut states = serde_json::Map::new();
        for (column, group) in self.groups_including_modal().enumerate() {
            let (editors, active_index) = self.editors.group_tabs(group);
            for (index, editor) in editors.iter().enumerate() {
                let visible = active_index == Some(index);
                for panel in self.webview_panels.panels.iter().filter(|panel| panel.scheme != WEBVIEW_VIEW_SCHEME && panel.is_extensions() && panel.shows(editor)) {
                    states.insert(panel.handle.clone(), json!({ "visible": visible, "active": visible && group == active_group && !panel.is_diff_side(), "position": column }));
                }
            }
        }
        states
    }

    /// webviewCommands.ts (find in the active webview editor) and the Developer commands of webview.contribution.ts.
    pub(super) fn register_webview_actions(&mut self) {
        self.commands.register("editor.action.webvieweditor.showFind", |workbench, _, _, _| {
            let styles = workbench.webview_styles();
            let icon = |name: &str| std::fs::read_to_string(crate::codicons::svg_path(&workbench.app_root, name)).unwrap_or_default();
            let icons = [icon("arrow-up"), icon("arrow-down"), icon("close")];
            if let Some(panel) = workbench.active_webview_panel_mut().filter(|panel| panel.find_enabled) {
                panel.find_visible = true;
                if let Some(webview) = &panel.webview {
                    webview.show_find(&styles, icons);
                }
            }
            Outcome::done()
        });
        self.commands.register("editor.action.webvieweditor.hideFind", |workbench, _, _, _| {
            if let Some(webview) = workbench.active_webview_panel_mut().and_then(|panel| panel.webview.as_ref()) {
                webview.hide_find();
            }
            Outcome::done()
        });
        for (command, previous) in [("editor.action.webvieweditor.findNext", false), ("editor.action.webvieweditor.findPrevious", true)] {
            self.commands.register(command, move |workbench, _, _, _| {
                if let Some(webview) = workbench.active_webview_panel_mut().and_then(|panel| panel.webview.as_ref()) {
                    webview.find(previous);
                }
                Outcome::done()
            });
        }
        self.commands.register("workbench.action.webview.openDeveloperTools", |workbench, _, _, _| {
            for webview in workbench.webview_panels.panels.iter().filter_map(|panel| panel.webview.as_ref()) {
                webview.open_inspector();
            }
            Outcome::done()
        });
        self.commands.register("workbench.action.webview.reloadWebviewAction", |workbench, _, _, cx| {
            for panel in &mut workbench.webview_panels.panels {
                panel.update_content();
            }
            cx.notify();
            Outcome::done()
        });
    }

    /// The panel of the active editor when it is a webview editor (`WebviewEditor`), not a built-in media preview.
    fn active_webview_panel_mut(&mut self) -> Option<&mut WebviewPanel> {
        let active = self.editors.active()?;
        let index = self.webview_panels.panels.iter().position(|panel| panel.is_extensions() && panel.shows(active))?;
        Some(&mut self.webview_panels.panels[index])
    }

    /// The context keys of the active webview editor: its editor id and its find widget's state.
    pub(super) fn webview_editor_context(&self, context: &mut crate::contextkey::KeyContext) {
        let Some(active) = self.editors.active() else { return };
        let Some(panel) = self.webview_panels.panels.iter().find(|panel| panel.is_extensions() && panel.shows(active)) else { return };
        context.insert("activeEditor".into(), json!("WebviewEditor"));
        // webviewWorkbenchService.ts `getWebviewId` and customEditors.ts `getActiveCustomEditorId`, per group.
        context.insert("activeWebviewPanelId".into(), json!(panel.view_type));
        if panel.custom.is_some() {
            context.insert("activeCustomEditorId".into(), json!(panel.view_type));
        }
        if panel.focused {
            context.insert("editorAreaFocus".into(), json!(true));
        }
        context.insert("webviewFindWidgetEnabled".into(), json!(panel.find_enabled));
        context.insert("webviewFindWidgetVisible".into(), json!(panel.find_visible));
        context.insert("webviewFindWidgetFocused".into(), json!(panel.find_focused));
    }

    /// Sends the theme to every webview, as `WebviewThemeDataProvider.onThemeDataChanged` does.
    pub(super) fn restyle_webviews(&mut self) {
        webview::set_popup_theme(&self.theme);
        let styles = self.webview_styles();
        self.webview_panels.panels.iter_mut().for_each(|panel| _ = panel.drop_still());
        for webview in self.webview_panels.panels.iter_mut().filter_map(|panel| panel.webview.as_mut()) {
            webview.send("styles", styles.clone());
        }
        for webview in self.webview_panels.insets.iter_mut().filter_map(|inset| inset.webview.as_mut()) {
            webview.send("styles", styles.clone());
        }
    }

    /// The title of a webview editor's tab, `WebviewInput.getName`.
    pub(super) fn webview_title(&self, path: &Path) -> Option<String> {
        self.webview_panel(path).map(|panel| panel.title.clone())
    }

    pub(super) fn webview_styles(&self) -> Value {
        let label = self.color_themes.iter().find(|entry| entry.settings_id == self.theme.settings_id).map_or(self.theme.settings_id.clone(), |entry| entry.label.clone());
        webview::theme_data(&self.theme, &label, &self.setting("editor"), self.setting("accessibility.underlineLinks") == true, self.is_motion_reduced())
    }

    /// webviewIconManager.ts: the dark icon for dark and high contrast themes, the light one otherwise.
    pub(super) fn webview_icon(&self, path: &Path) -> Option<&Path> {
        let (light, dark) = self.webview_panel(path)?.icon.as_ref()?;
        Some(match self.theme.kind {
            ThemeKind::Dark | ThemeKind::HighContrastDark => dark,
            ThemeKind::Light | ThemeKind::HighContrastLight => light,
        })
    }

    /// The file a custom editor or media preview panel shows.
    pub(super) fn webview_resource(&self, path: &Path) -> Option<PathBuf> {
        self.custom_editor_resource(path).filter(|(scheme, _)| scheme == "file").map(|(_, path)| path)
    }

    /// A custom editor's resource when a file system provider serves its scheme (breadcrumbsControl.ts
    /// `fileService.hasProvider`), as `vscode-debug-memory` for View Binary Data's hex editor.
    pub(super) fn custom_editor_resource(&self, path: &Path) -> Option<(String, PathBuf)> {
        let resource = &self.webview_panel(path)?.custom.as_ref()?.resource;
        let scheme = resource["scheme"].as_str()?;
        let has_provider = self.has_file_system_provider(scheme) || scheme == exthost::main_thread_files::DEBUG_MEMORY_SCHEME;
        has_provider.then(|| {
            // uri.ts uriToFsPath turns file URI drive letters and UNC authorities into disk paths.
            let path = if scheme == "file" { PathBuf::from(crate::uri::json_fs_path(resource)) } else { PathBuf::from(resource["path"].as_str().unwrap_or_default()) };
            (scheme.to_owned(), path)
        })
    }

    pub(super) fn webview_panel(&self, path: &Path) -> Option<&WebviewPanel> {
        self.webview_panels.panels.iter().find(|panel| panel.path == path)
    }

    /// webview.contribution.ts `overrideCommandForWebview`: Cut, Copy, Paste, Undo, Redo and Select All run in the page
    /// of the webview whose context menu ran them, else of the webview that has the keyboard (`activeWebview.isFocused`:
    /// a panel, a custom editor, a webview view, an editor inset or a notebook's back layer).
    /// index.html `handleInnerKeydown` prevents these keys except Select All and forwards them as `did-keydown`.
    /// On Windows the host page leaves paste shortcuts to WebView2.
    /// shortcut: a custom menu's item (`action-menu-item`) with the focus does not count as the active webview editor's.
    pub(super) fn run_in_webview(&mut self, command: &str, args: &[Value]) -> bool {
        let webview = if args.first().is_some_and(|arg| arg.get("webview").is_some()) {
            let Some(handle) = self.webview_panels.context_menu_panel.clone() else { return false };
            self.webview_panel_mut(&handle).and_then(|panel| panel.webview.as_mut())
        } else {
            let panels = self.webview_panels.panels.iter_mut().filter_map(|panel| panel.webview.as_mut());
            let insets = self.webview_panels.insets.iter_mut().filter_map(|inset| inset.webview.as_mut());
            panels.chain(insets).chain(self.notebook_views.webviews_mut()).find(|webview| webview.has_keyboard())
        };
        let Some(webview) = webview else { return false };
        webview.edit_command(command);
        true
    }

    /// `onDidHideContextMenu`: the page drops its `vscode-context-menu-visible` class, and gets back the selection the
    /// menu's keyboard took (`Webview::restore_selection`) before the menu's command runs.
    pub(super) fn webview_context_menu_hidden(&mut self) {
        let Some(handle) = self.webview_panels.context_menu_panel.clone() else { return };
        if let Some(webview) = self.webview_panel_mut(&handle).and_then(|panel| panel.webview.as_mut()) {
            webview.send("set-context-menu-visible", json!({ "visible": false }));
            webview.restore_selection();
        }
    }

    /// The keyboard goes back to the page the closed menu was over (Esc leaves it nowhere else).
    #[cfg(target_os = "windows")]
    pub(super) fn focus_webview_under_menu(&mut self, handle: &str) {
        #[cfg(test)]
        self.webview_panels.keyboard_returned.push(handle.to_owned());
        if let Some(webview) = self.webview_panel_mut(handle).and_then(|panel| panel.webview.as_ref()) {
            webview.focus_when_shown();
        }
    }

    pub(super) fn webview_panel_mut(&mut self, handle: &str) -> Option<&mut WebviewPanel> {
        self.webview_panels.panels.iter_mut().find(|panel| panel.handle == handle)
    }

    /// The group and index of the editor that shows the panel, including the modal group.
    pub(super) fn webview_editor_group(&self, handle: &str) -> Option<(u32, usize)> {
        let panel = self.webview_panels.panels.iter().find(|panel| panel.handle == handle)?;
        self.groups_including_modal().find_map(|group| self.editors.group_tabs(group).0.iter().position(|editor| panel.shows(editor)).map(|index| (group, index)))
    }
}

impl WebviewPanel {
    /// The webview is an element of GPUI's content (macOS), not a native view over it.
    fn has_element(&self) -> bool {
        self.webview.as_ref().is_some_and(|webview| webview.element().is_some())
    }

    pub(super) fn new(handle: String, scheme: String, path: PathBuf, view_type: &str, title: String, extension: &Value, content_options: Value, retain_context_when_hidden: bool, custom: Option<CustomEditor>) -> Self {
        let extension_id = extension["id"]["value"].as_str().or(extension["id"].as_str()).unwrap_or_default().to_owned();
        WebviewPanel {
            handle,
            scheme,
            path,
            view_type: view_type.to_owned(),
            title,
            origin: webview_origin(view_type, &extension_id),
            extension_id,
            html: String::new(),
            content_options,
            retain_context_when_hidden,
            allow_fullscreen: false,
            state: Value::Null,
            icon: None,
            webview: None,
            first_load_messages: Some(Vec::new()),
            custom,
            editor: None,
            media: None,
            find_enabled: false,
            carousel: None,
            find_visible: false,
            find_focused: false,
            focused: false,
            bounds: Rc::default(),
            covered: false,
            still: None,
            lingering: None,
            revive: false,
            unavailable: false,
        }
    }

    /// A panel an extension made, not a built-in page (media preview, Images Preview).
    fn is_extensions(&self) -> bool {
        self.media.is_none() && self.carousel.is_none()
    }

    /// One side of a side by side custom editor diff: the diff, not this webview, is the active editor.
    pub(super) fn is_diff_side(&self) -> bool {
        self.diff_part().is_some_and(|part| part.side != super::custom_editors::DiffSide::Inline)
    }

    /// The part of a diff the webview shows.
    pub(super) fn diff_part(&self) -> Option<&super::custom_editors::DiffPart> {
        self.custom.as_ref()?.diff.as_ref()
    }

    pub(super) fn shows(&self, editor: &OpenEditor) -> bool {
        self.covers(&(editor.document().scheme.clone(), editor.document().path.clone(), editor.model_id))
    }

    /// Whether the panel shows over the tab of this scheme, path and model id.
    fn covers(&self, (scheme, path, model_id): &(String, PathBuf, u32)) -> bool {
        let tab = self.custom.as_ref().and_then(|custom| custom.diff.as_ref()).map(|part| part.tab);
        self.scheme == *scheme && self.path == *path && self.editor.or(tab).is_none_or(|editor| editor == *model_id)
    }

    /// Runs each render: whether the native view stays hidden and, when a hidden view shows again over its still, the
    /// image that stays beneath it. `capture` takes a new still, none without a webview.
    #[cfg(target_os = "windows")]
    fn update_still(&mut self, hide: bool, shown: bool, capture: Option<impl FnOnce() -> Still>) -> (bool, Option<Arc<RenderImage>>) {
        if hide && shown && let Some(capture) = capture {
            // A view already hidden gives no picture, and waiting for one would show it over the overlay.
            if self.still.is_none() && self.covered {
                return (true, None);
            }
            let still = self.still.get_or_insert_with(capture);
            return (still.image.get().is_some_and(|image| image.is_none() || still.on_screen.get()), None);
        }
        let still = self.still.take();
        if hide || !shown || !self.covered {
            return (hide, None);
        }
        self.lingering = still.and_then(|still| still.image.get()?.clone());
        (hide, self.lingering.clone())
    }

    /// Ends the linger `image` started; a later one has its own end. Whether the panel draws again.
    #[cfg(target_os = "windows")]
    fn end_linger(&mut self, image: &Arc<RenderImage>) -> bool {
        let ends = self.lingering.as_ref().is_some_and(|lingering| Arc::ptr_eq(lingering, image));
        if ends {
            self.lingering = None;
        }
        ends
    }

    /// The page changed under an overlay: its picture is stale, and the hidden view cannot give a new one. Whether
    /// the panel draws again.
    fn drop_still(&mut self) -> bool {
        let lingered = self.lingering.take().is_some();
        let Some(still) = &mut self.still else { return lingered };
        let _ = still.image.set(None);
        *still = Rc::new(StillImage { image: OnceCell::from(None), ..Default::default() });
        true
    }

    /// webviewElement.ts `doUpdateContent`. Whether a still was dropped, which the caller draws again.
    pub(super) fn update_content(&mut self) -> bool {
        let dropped = self.drop_still();
        let Some(webview) = &mut self.webview else { return dropped };
        // A menu's edit that still waits was meant for the old page.
        #[cfg(target_os = "windows")]
        webview.cancel_edit();
        let allow_scripts = self.content_options["enableScripts"] == true;
        let allow_forms = self.content_options["enableForms"].as_bool().unwrap_or(allow_scripts);
        webview.send(
            "content",
            json!({
                "contents": self.html,
                "title": self.title,
                "options": { "allowMultipleAPIAcquire": false, "allowScripts": allow_scripts, "allowForms": allow_forms, "allowFullscreen": self.allow_fullscreen },
                "state": self.state,
                "cspSource": "'self' https://*.vscode-cdn.net",
                "confirmBeforeClose": "keyboardOnly",
            }),
        );
        dropped
    }
}

/// `localResourceRoots`; the extension host already put in the defaults.
pub(super) fn local_resource_roots(options: &Value) -> Vec<files::Resource> {
    options["localResourceRoots"].as_array().into_iter().flatten().map(exthost::main_thread_files::resource).collect()
}

/// A UUID-shaped origin that stays the same for a view type of an extension, as the stored one upstream does.
fn webview_origin(view_type: &str, extension_id: &str) -> String {
    let digest = Sha256::digest(format!("{extension_id}/{view_type}").as_bytes());
    let hex: String = digest.iter().take(16).map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hex[..8], &hex[8..12], &hex[12..16], &hex[16..20], &hex[20..32])
}

/// markdown-editor-src/editor.ts gives EditorController vscodeHostKeyboardProfile.
/// The controller prevents these keys in the frame but leaves dispatch to the
/// workbench. WebKit consumes each prevented key, so only did-keydown can run it.
/// Use the extension's generated defaults even if a user rebound the command.
fn markdown_forwarded_keys(manifest: &Value) -> HashSet<crate::keybindings::Chord> {
    let context = std::collections::HashMap::from([
        ("activeCustomEditorId".to_string(), json!("vscode.markdown.editor")),
        ("markdownEditorFocus".to_string(), json!(true)),
    ]);
    let mut keys = HashSet::new();
    for rule in manifest["contributes"]["keybindings"].as_array().into_iter().flatten() {
        if rule["$generated"] == true
            && let Some(key) = rule["key"].as_str()
            && let Some(when) = rule["when"].as_str().and_then(crate::contextkey::Expr::deserialize)
            && when.evaluate(&context)
        {
            keys.extend(crate::keybindings::parse_keybinding(key));
        }
    }
    keys
}

/// index.html `handleInnerKeydown` with `onElectron` (`host_page_url` asks for it): the keys whose default it prevents,
/// undo and redo, print, find, save, copy, cut and paste. WebKit keeps a key whose default was prevented, so an element's
/// view leaves GPUI only the others.
fn prevented_by_host_page(data: &Value) -> bool {
    let meta = data["ctrlKey"] == true || data["metaKey"] == true;
    let key_code = data["keyCode"].as_u64().unwrap_or_default();
    // keyCode of Z, Y, P, F, S, C, V, X; 45 is Insert, Shift+Insert pastes.
    (meta && [90, 89, 80, 70, 83, 67, 86, 88].contains(&key_code)) || (data["shiftKey"] == true && key_code == 45)
}

/// webview.ts `handleKeyEvent`: every webview hands a key its host page sent back (`did-keydown`) to the keybindings.
/// The extension editor's README, the welcome page's media, an editor inset and a notebook's outputs included: on Linux
/// their view takes its keys from GPUI (`webview::page_takes_keystroke`), so this is the only way a key typed into them
/// reaches a keybinding. An `element`'s view leaves GPUI each key its page did not prevent, and GPUI dispatches that
/// from the element: dispatching it here too would run its binding twice (Cmd+W would close two editors).
pub(super) fn page_keydown(data: &Value, element: bool, window: &mut Window, cx: &mut App) {
    // Deferred: the keystroke interceptors update the workbench, which the webview's event handler is updating.
    if let Some(keystroke) = keystroke(data).filter(|_| !element || prevented_by_host_page(data)) {
        window.defer(cx, move |window, cx| webview::dispatch_page_keystroke(window, keystroke, cx));
    }
}

/// A `did-keydown` from the host page as the keystroke GPUI would have seen: index.html forwards the keys its
/// frame does not handle, which upstream go to the workbench's keybinding service.
pub(super) fn keystroke(data: &Value) -> Option<Keystroke> {
    let code = data["code"].as_str().unwrap_or_default();
    let key = data["key"].as_str()?;
    let key = if let Some(letter) = code.strip_prefix("Key") {
        letter.to_ascii_lowercase()
    } else if let Some(digit) = code.strip_prefix("Digit") {
        digit.to_owned()
    } else if key != "Delete"
        && let Some(operator @ ("Add" | "Subtract" | "Multiply" | "Divide" | "Decimal")) = code.strip_prefix("Numpad")
    {
        operator.to_ascii_lowercase()
    } else {
        match key {
            "ArrowUp" => "up".into(),
            "ArrowDown" => "down".into(),
            "ArrowLeft" => "left".into(),
            "ArrowRight" => "right".into(),
            "PageUp" => "pageup".into(),
            "PageDown" => "pagedown".into(),
            " " => "space".into(),
            "Meta" | "Shift" | "Control" | "Alt" => return None,
            key if key.chars().count() == 1 => key.to_lowercase(),
            key => key.to_ascii_lowercase(),
        }
    };
    let modifiers = Modifiers { control: data["ctrlKey"] == true, alt: data["altKey"] == true, shift: data["shiftKey"] == true, platform: data["metaKey"] == true, function: false };
    Some(Keystroke { modifiers, key, key_char: None })
}

/// An overlay (quick input, notifications, accessible view, menu, dialog, action widget, an auxiliary window's hover)
/// over the webviews: where GPUI draws them, deferred above their
/// priority-1 draws (`webview::DRAWN_BY_GPUI`), as the hover is; elsewhere as it is, the native views hiding under it
/// (`Workbench::webview_covered`).
pub(super) fn over_webviews(overlay: impl IntoElement) -> gpui::AnyElement {
    match webview::DRAWN_BY_GPUI {
        true => gpui::deferred(overlay).with_priority(2).into_any_element(),
        false => overlay.into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_forwarded_key_events_to_keystrokes() {
        let event = |key: &str, code: &str, meta: bool, shift: bool| json!({ "key": key, "code": code, "metaKey": meta, "shiftKey": shift });
        let parsed = |data: Value| keystroke(&data).map(|keystroke| keystroke.unparse(crate::host_os()));
        #[cfg(target_os = "macos")]
        assert_eq!(parsed(event("P", "KeyP", true, true)), Some("cmd-shift-p".into()));
        #[cfg(target_os = "linux")]
        assert_eq!(parsed(event("P", "KeyP", true, true)), Some("super-shift-p".into()));
        assert_eq!(parsed(event("!", "Digit1", false, true)), Some("shift-1".into()));
        assert_eq!(parsed(event("F1", "F1", false, false)), Some("f1".into()));
        assert_eq!(parsed(event("ArrowUp", "ArrowUp", false, false)), Some("up".into()));
        assert_eq!(parsed(event("Escape", "Escape", false, false)), Some("escape".into()));
        assert_eq!(parsed(event("Shift", "ShiftLeft", false, true)), None);
    }

    /// GPUI on Linux names the keypad's operators so, which `Chord::from_keystroke` reads as `numpad_add` and the like.
    #[test]
    fn maps_the_keypad_s_operators_to_their_own_keys() {
        let chord = |key: &str, code: &str| crate::keybindings::Chord::from_keystroke(&keystroke(&json!({ "key": key, "code": code, "ctrlKey": true })).unwrap());
        for (key, code, binding) in [
            ("+", "NumpadAdd", "ctrl+numpad_add"),
            ("-", "NumpadSubtract", "ctrl+numpad_subtract"),
            ("*", "NumpadMultiply", "ctrl+numpad_multiply"),
            ("/", "NumpadDivide", "ctrl+numpad_divide"),
            (".", "NumpadDecimal", "ctrl+numpad_decimal"),
            ("Delete", "NumpadDecimal", "ctrl+delete"),
            ("-", "Minus", "ctrl+-"),
        ] {
            assert_eq!(vec![chord(key, code)], crate::keybindings::parse_keybinding(binding), "{code}");
        }
    }

    #[test]
    fn markdown_editor_prevents_the_generated_host_keys_and_leaves_other_shortcuts_alone() {
        let path = Path::new(env!("VSCODE_SRC")).join("extensions/markdown-language-features/package.json");
        let manifest = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let keys = markdown_forwarded_keys(&manifest);
        let mac = cfg!(target_os = "macos");
        let contains = |key: &str, code: &str, modifier: bool| {
            let press = keystroke(&json!({"key": key, "code": code, "ctrlKey": modifier && !mac, "metaKey": modifier && mac})).unwrap();
            keys.contains(&crate::keybindings::Chord::from_keystroke(&press))
        };
        assert!(contains("b", "KeyB", true));
        assert!(contains("i", "KeyI", true));
        assert!(contains("Enter", "Enter", false));
        assert!(contains("ArrowLeft", "ArrowLeft", false));
        assert!(!contains("b", "KeyB", false));
        assert!(!contains("w", "KeyW", true));
        assert!(!contains("F2", "F2", false));
    }

    #[test]
    fn host_page_prevents_only_its_editing_keys() {
        let key = |code: u64, ctrl: bool, meta: bool, shift: bool| prevented_by_host_page(&json!({ "keyCode": code, "ctrlKey": ctrl, "metaKey": meta, "shiftKey": shift }));
        for code in [90, 89, 80, 70, 83, 67, 86, 88] {
            assert!(key(code, false, true, false) && key(code, true, false, false), "keyCode {code}");
            assert!(!key(code, false, false, false), "keyCode {code} without a modifier");
        }
        assert!(key(45, false, false, true));
        assert!(!key(45, false, false, false));
        // Cmd+B, Cmd+W and F1 go back through WebKit, which GPUI dispatches from the element.
        assert!(!key(66, false, true, false) && !key(87, false, true, false) && !key(112, false, false, false));
    }

    #[gpui::test]
    fn panels_open_in_their_view_column_and_move_on_reveal(cx: &mut gpui::TestAppContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let dir = std::env::temp_dir().join(format!("code-gpui-webview-columns-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "# a").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        let file = json!({ "scheme": "file", "path": dir.join("a.md").to_string_lossy() });
        workbench.update_in(cx, |workbench, window, cx| workbench.api_open_editor(&[file], window, cx)).unwrap();
        let request = |method: &str, args: Vec<Value>, cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_webview_request(method, &args, window, cx)));
        let states = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| (workbench.groups_in_grid_order().len(), Value::Object(workbench.webview_panel_view_states())));
        let init = json!({ "title": "Preview", "panelOptions": {}, "webviewOptions": {} });

        // Beside with preserveFocus adds a group and leaves the source's group active.
        request("$createWebviewPanel", vec![json!({ "id": "ext" }), json!("h1"), json!("preview"), init, json!({ "viewColumn": SIDE_GROUP, "preserveFocus": true })], cx);
        assert_eq!(states(cx), (2, json!({ "h1": { "visible": true, "active": false, "position": 1 } })));

        // A message posted before the first webview is made waits for it.
        let posted = workbench.update_in(cx, |workbench, window, cx| workbench.handle_webview_request("$postMessage", &[json!("h1"), json!("{}")], window, cx));
        assert!(matches!(posted, Outcome::Ready(Ok(Value::Bool(true)))));
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels[0].first_load_messages.as_ref().map(Vec::len)), Some(1));

        // A reveal in column One moves the panel there; its emptied group closes.
        request("$reveal", vec![json!("h1"), json!({ "viewColumn": 0, "preserveFocus": true })], cx);
        assert_eq!(states(cx), (1, json!({ "h1": { "visible": true, "active": true, "position": 0 } })));
        let mut context = crate::contextkey::KeyContext::default();
        workbench.read_with(cx, |workbench, _| workbench.webview_editor_context(&mut context));
        assert_eq!(context.get("activeWebviewPanelId"), Some(&json!("preview")));
        // editorPart.ts `EditorAreaFocusContext`: the page of a webview editor holds the focus (the PDF preview's find keys).
        assert_eq!(context.get("editorAreaFocus"), None);
        workbench.update(cx, |workbench, _| workbench.webview_panels.panels[0].focused = true);
        workbench.read_with(cx, |workbench, _| workbench.webview_editor_context(&mut context));
        assert_eq!(context.get("editorAreaFocus"), Some(&json!(true)));

        request("$disposeWebview", vec![json!("h1")], cx);
        assert!(workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels.is_empty()));
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A custom dialog covers the webviews: their native views would draw over its modal block (rscode#135). Where GPUI
    /// draws the views, the dialog draws over them instead and they stay (`over_webviews`).
    #[gpui::test]
    fn a_custom_dialog_covers_the_webviews(cx: &mut gpui::TestAppContext) {
        use super::super::dialog_view::{CustomDialog, DialogButton};
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        let init = json!({ "title": "Preview", "panelOptions": {}, "webviewOptions": {} });
        let covered = |cx: &mut gpui::VisualTestContext| {
            workbench.update_in(cx, |workbench, window, cx| {
                workbench.update_webview_panels(window, cx);
                workbench.webview_panels.panels[0].covered
            })
        };
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_webview_request("$createWebviewPanel", &[json!({ "id": "ext" }), json!("h1"), json!("preview"), init, json!({ "viewColumn": 0 })], window, cx)));
        assert!(!covered(cx));

        let dialog = CustomDialog { icon: "warning", message: "Trust?".into(), detail: None, details: Vec::new(), inputs: Vec::new(), checkbox: None, checkbox_checked: false, buttons: vec![DialogButton { label: "OK".into(), detail: None }], cancel: Some(0) };
        let _answer = workbench.update(cx, |workbench, cx| workbench.show_custom_dialog(dialog, cx));
        assert_eq!(covered(cx), !webview::DRAWN_BY_GPUI);

        workbench.update(cx, |workbench, cx| workbench.close_custom_dialog(0, cx));
        assert!(!covered(cx));
    }

    /// webviewEditorInput.ts `resource` is `webview-panel/webview-<providerId>-<resourceId>`, the provider id the view
    /// type `$createWebviewPanel` was given (mainThreadWebviewPanels.ts `providedViewType`) and the one a revived panel
    /// stored: Claude Code's `editor/title` Open action opens a second chat tab only when that resource names its view type.
    #[gpui::test]
    fn a_webview_panel_resource_names_its_view_type(cx: &mut gpui::TestAppContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        let init = json!({ "title": "Claude Code", "panelOptions": {}, "webviewOptions": {} });
        for handle in ["h1", "h2"] {
            workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_webview_request("$createWebviewPanel", &[json!({ "id": "ext" }), json!(handle), json!("claudeVSCodePanel"), init.clone(), json!({ "viewColumn": 0 })], window, cx)));
        }
        let paths = workbench.read_with(cx, |workbench, _| workbench.editors.editors.iter().map(|editor| (editor.document().scheme.clone(), editor.document().path.to_string_lossy().into_owned())).collect::<Vec<_>>());
        let expected = ["h1", "h2"].map(|handle| (WEBVIEW_PANEL_SCHEME.to_owned(), format!("webview-panel/webview-claudeVSCodePanel-{handle}")));
        assert_eq!(paths, expected);

        let restored = workbench.update(cx, |workbench, _| {
            let stored = json!({ "viewType": format!("{VIEW_TYPE_PREFIX}claudeVSCodePanel"), "providedId": "claudeVSCodePanel", "title": "Claude Code", "options": {}, "extensionId": "ext" });
            workbench.restore_webview_editor(&stored).unwrap().path.to_string_lossy().into_owned()
        });
        assert!(restored.starts_with("webview-panel/webview-claudeVSCodePanel-"), "{restored}");
    }

    /// customEditors.ts claims Undo and Redo for a custom editor only: a plain webview panel leaves them to its webview
    /// (`overrideCommandForWebview`), as Claude Code's chat input needs.
    #[gpui::test]
    fn undo_in_a_webview_panel_is_left_to_its_webview(cx: &mut gpui::TestAppContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        let init = json!({ "title": "Chat", "panelOptions": {}, "webviewOptions": {} });
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_webview_request("$createWebviewPanel", &[json!({ "id": "ext" }), json!("h1"), json!("chat"), init, json!({ "viewColumn": 0 })], window, cx)));
        for id in ["undo", "redo"] {
            let claimed = workbench.update_in(cx, |workbench, window, cx| workbench.custom_text_editor_undo(id, |_| None, window, cx).is_some());
            assert!(!claimed, "{id}");
        }
    }

    /// webviewElement.ts `did-context-menu`: `MenuId.WebviewContext` in the press's `data-vscode-context` keys and
    /// `webviewId`, its commands given that context and `webview`; Cut, Copy and Paste unless
    /// `preventDefaultContextMenuItems` (webview.contribution.ts).
    #[gpui::test]
    fn a_webview_right_click_shows_the_webview_context_menu(cx: &mut gpui::TestAppContext) {
        use crate::menus::{Entry, MenuAction, MenuId, MenuItem};
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        let init = json!({ "title": "Preview", "panelOptions": {}, "webviewOptions": {} });
        workbench.update_in(cx, |workbench, window, cx| {
            drop(workbench.handle_webview_request("$createWebviewPanel", &[json!({ "id": "ext" }), json!("h1"), json!("preview"), init, json!({ "viewColumn": 0 })], window, cx));
            let entry = Entry::Command { id: "port.item".into(), precondition: None, toggled: None, alt: None };
            let when = crate::contextkey::Expr::deserialize("webviewId == 'preview' && portItem");
            workbench.menus.push(MenuItem { menu: MenuId::WebviewContext, entry, title: "Port Item".into(), group: "navigation".into(), order: 0., when });
        });
        let right_click = |context: Value, cx: &mut gpui::VisualTestContext| {
            workbench.update_in(cx, |workbench, window, cx| {
                let data = json!({ "clientX": 10, "clientY": 20, "context": context });
                workbench.handle_webview_event(WebviewEvent { id: "h1".into(), channel: "did-context-menu".into(), data, read: None }, window, cx);
                let menu = workbench.context_menu.as_ref().expect("the webview context menu shows");
                let titles: Vec<String> = menu.levels[0].actions.iter().filter_map(|action| match action { MenuAction::Command { title, .. } => Some(title.clone()), _ => None }).collect();
                (titles, menu.args.clone())
            })
        };
        assert_eq!(right_click(json!({}), cx).0, ["Cut", "Copy", "Paste"]);
        let (titles, args) = right_click(json!({ "portItem": true, "preventDefaultContextMenuItems": true }), cx);
        assert_eq!(titles, ["Port Item"]);
        assert_eq!(args, [json!({ "portItem": true, "preventDefaultContextMenuItems": true, "webview": "preview" })]);
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.handle_webview_event(WebviewEvent { id: "h1".into(), channel: "did-focus".into(), data: Value::Null, read: None }, window, cx);
            assert!(workbench.context_menu.is_some() && window.focused(cx).is_some(), "the right click's late did-focus leaves the focus in the menu");
        });
    }

    #[gpui::test]
    fn webview_resource_reads_answer_with_the_file_service_bytes(cx: &mut gpui::TestAppContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let dir = std::env::temp_dir().join(format!("code-gpui-webview-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.css"), "body {}").unwrap();
        // With no extension host the file service's reads run on the disk.
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        let read = |name: &str, cx: &mut gpui::VisualTestContext| {
            let answer = std::rc::Rc::new(std::cell::RefCell::new(None));
            let respond = Box::new({
                let answer = answer.clone();
                move |bytes: Option<Vec<u8>>| *answer.borrow_mut() = Some(bytes)
            });
            let read = crate::webview::ResourceRead { resource: files::Resource::file(dir.join(name).to_string_lossy()), respond };
            let events = workbench.update_in(cx, |workbench, window, cx| workbench.webview_events(window, cx));
            events.unbounded_send(WebviewEvent { id: "h1".into(), channel: "load-resource".into(), data: Value::Null, read: Some(read) }).unwrap();
            cx.run_until_parked();
            answer.take()
        };
        assert_eq!(read("a.css", cx), Some(Some(b"body {}".to_vec())));
        assert_eq!(read("missing.css", cx), Some(None), "a failed read answers, so the load gets its 404");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[gpui::test]
    fn panels_with_a_serializer_are_restored_from_the_editor_state(cx: &mut gpui::TestAppContext) {
        const EDITOR_PART_KEY: &str = "memento/workbench.parts.editor";
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let (sender, host) = std::sync::mpsc::channel();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(sender), cx));
        let request = |method: &str, args: Vec<Value>, cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_webview_request(method, &args, window, cx)));
        let sent = |method: &str| host.try_iter().filter(|message| message.method == method).map(|message| message.args).collect::<Vec<_>>();
        let init = json!({ "title": "Preview", "panelOptions": { "enableFindWidget": true }, "webviewOptions": { "enableScripts": true } });
        request("$createWebviewPanel", vec![json!({ "id": "ext" }), json!("h1"), json!("preview"), init.clone(), json!({})], cx);
        workbench.update(cx, |workbench, _| workbench.webview_panels.panels[0].state = json!("{\"page\":2}"));

        // Without a serializer the panel is not kept.
        let saved = workbench.update(cx, |workbench, _| {
            workbench.save_editor_part_state();
            workbench.workspace_storage.lock().unwrap().get(EDITOR_PART_KEY).unwrap().to_owned()
        });
        request("$disposeWebview", vec![json!("h1")], cx);
        workbench.update(cx, |workbench, _| {
            workbench.workspace_storage.lock().unwrap().set(EDITOR_PART_KEY, saved);
            workbench.restore_editor_part_state();
        });
        assert!(workbench.read_with(cx, |workbench, _| workbench.editors.editors.is_empty()));

        request("$createWebviewPanel", vec![json!({ "id": "ext" }), json!("h2"), json!("preview"), init, json!({})], cx);
        workbench.update(cx, |workbench, _| workbench.webview_panels.panels[0].state = json!("{\"page\":2}"));
        request("$registerSerializer", vec![json!("preview")], cx);
        // The state a window closing with the panel leaves, read by the next window on that workspace.
        let saved = workbench.update(cx, |workbench, _| {
            workbench.save_editor_part_state();
            workbench.workspace_storage.lock().unwrap().get(EDITOR_PART_KEY).unwrap().to_owned()
        });
        request("$disposeWebview", vec![json!("h2")], cx);
        request("$unregisterSerializer", vec![json!("preview")], cx);
        workbench.update(cx, |workbench, _| workbench.workspace_storage.lock().unwrap().set(EDITOR_PART_KEY, saved));
        drop(sent(""));

        // The restored editor shows: its extension activates, and once the serializer registers the host fills it in.
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.restore_editor_part_state();
            workbench.update_webview_panels(window, cx);
        });
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.webview_title(&workbench.editors.active().unwrap().document().path)), Some("Preview".into()));
        assert!(sent("$activateByEvent").iter().any(|args| args[0] == "onWebviewPanel:preview"));
        request("$registerSerializer", vec![json!("preview")], cx);
        workbench.update_in(cx, |workbench, window, cx| workbench.update_webview_panels(window, cx));
        let mut requests = host.try_iter().filter(|message| message.method == "$deserializeWebviewPanel");
        let request = requests.next().unwrap();
        assert!(requests.next().is_none());
        let handle = workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels[0].handle.clone());
        assert_eq!(request.args, vec![json!(handle), json!("preview"), json!({ "title": "Preview", "state": { "page": 2 }, "panelOptions": { "enableFindWidget": true, "retainContextWhenHidden": false }, "webviewOptions": { "enableScripts": true, "enableFindWidget": true, "retainContextWhenHidden": false }, "active": true }), json!(0)]);
        let _pack = crate::nls::test_pack::set(json!({ "vs/workbench/api/browser/mainThreadWebviews": { "errorMessage": "Fehler beim Laden von {0}" } }));
        request.reply.unwrap().send(Err(json!({ "message": "failed" }))).unwrap();
        cx.run_until_parked();
        assert!(workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels[0].html.contains("<body>Fehler beim Laden von preview</body>")));
    }

    /// mainThreadWebviewPanels.test.ts "fails restoring a webview whose extension is not available instead of waiting
    /// forever (#352554)": once the installed extensions are registered a restored panel of an extension that does not
    /// run shows the error with the info icon; a live panel is not claimed, and Try Again once the extension runs
    /// revives it.
    #[gpui::test]
    fn a_restored_panel_whose_extension_is_unavailable_shows_an_error(cx: &mut gpui::TestAppContext) {
        const EDITOR_PART_KEY: &str = "memento/workbench.parts.editor";
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let (sender, host) = std::sync::mpsc::channel();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(sender), cx));
        let request = |method: &str, args: Vec<Value>, cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_webview_request(method, &args, window, cx)));
        let activations = || host.try_iter().filter(|message| message.method == "$activateByEvent" && message.args[0] == "onWebviewPanel:preview").count();
        let init = json!({ "title": "Preview", "panelOptions": {}, "webviewOptions": { "enableScripts": true } });
        request("$registerSerializer", vec![json!("preview")], cx);
        request("$createWebviewPanel", vec![json!({ "id": "pub.gone" }), json!("h1"), json!("preview"), init.clone(), json!({})], cx);
        let saved = workbench.update(cx, |workbench, _| {
            workbench.save_editor_part_state();
            workbench.workspace_storage.lock().unwrap().get(EDITOR_PART_KEY).unwrap().to_owned()
        });
        request("$disposeWebview", vec![json!("h1")], cx);
        request("$unregisterSerializer", vec![json!("preview")], cx);
        let error = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.editors.active().unwrap().document().open_error.clone());
        let restore = |registered: bool, cx: &mut gpui::VisualTestContext| {
            workbench.update_in(cx, |workbench, window, cx| {
                workbench.host.installed_extensions_registered = registered;
                workbench.workspace_storage.lock().unwrap().set(EDITOR_PART_KEY, saved.clone());
                workbench.restore_editor_part_state();
                workbench.update_webview_panels(window, cx);
            })
        };

        // Before the installed extensions are registered the panel waits for its extension.
        activations();
        restore(false, cx);
        assert_eq!((error(cx), activations()), (None, 1));
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.host.installed_extensions_registered = true;
            workbench.update_webview_panels(window, cx);
        });
        let message = "This view can't be restored because the extension that created it ('pub.gone') is not installed or enabled.";
        assert_eq!((error(cx), activations()), (Some(crate::editor::OpenError::Info(message.into())), 0));
        assert!(workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels[0].webview.is_none()));
        let kept = workbench.update(cx, |workbench, _| workbench.serialized_webview_editor(workbench.editors.active().unwrap()).is_some());
        assert!(kept, "the failed panel stays in the editor state");

        // A live panel of an extension that does not run is not claimed.
        request("$createWebviewPanel", vec![json!({ "id": "pub.other" }), json!("h2"), json!("live"), init, json!({})], cx);
        workbench.update_in(cx, |workbench, window, cx| workbench.update_webview_panels(window, cx));
        assert_eq!(error(cx), None);
        request("$disposeWebview", vec![json!("h2")], cx);

        // Once the extension runs, Try Again revives the panel.
        workbench.update_in(cx, |workbench, window, cx| {
            workbench.extensions = vec![exthost::scan::ScannedExtension { id: "Pub.Gone".into(), location: "/ext".into(), description: json!({}).into() }];
            workbench.run_placeholder_action("Try Again", window, cx);
            workbench.update_webview_panels(window, cx);
        });
        let waiting = workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels.iter().any(|panel| panel.revive && !panel.unavailable));
        assert_eq!((error(cx), waiting), (None, true), "Try Again resolves the panel again: it waits for its serializer");
    }

    /// A workbench with one webview panel `h1`; the test platform makes no webview for it.
    #[cfg(target_os = "windows")]
    fn workbench_with_a_panel(cx: &mut gpui::TestAppContext) -> (gpui::Entity<Workbench>, &mut gpui::VisualTestContext) {
        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let themes = exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap();
        let theme = crate::theme::load_theme(&[themes], "Dark Modern").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx));
        let init = json!({ "title": "Chat", "panelOptions": {}, "webviewOptions": {} });
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_webview_request("$createWebviewPanel", &[json!({ "id": "ext" }), json!("h1"), json!("chat"), init, json!({ "viewColumn": 0 })], window, cx)));
        (workbench, cx)
    }

    #[cfg(target_os = "windows")]
    fn frames(count: usize, cx: &mut gpui::VisualTestContext) {
        for _ in 0..count {
            cx.run_until_parked();
            cx.update(|window, cx| window.simulate_next_frame(cx));
        }
        cx.run_until_parked();
    }

    /// The Workbench's notifications from now on.
    #[cfg(target_os = "windows")]
    fn notifications(workbench: &gpui::Entity<Workbench>, cx: &mut gpui::VisualTestContext) -> Rc<Cell<usize>> {
        let count = Rc::new(Cell::new(0));
        let counted = count.clone();
        cx.update(|_, cx| cx.observe(workbench, move |_, _| counted.set(counted.get() + 1)).detach());
        count
    }

    #[cfg(target_os = "windows")]
    fn still_of(image: Option<Arc<RenderImage>>, on_screen: bool) -> Still {
        Rc::new(StillImage { image: OnceCell::from(image), on_screen: Cell::new(on_screen) })
    }

    #[cfg(target_os = "windows")]
    fn picture() -> Arc<RenderImage> {
        Arc::new(RenderImage::new([image::Frame::new(image::RgbaImage::new(1, 1))]))
    }

    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn a_covered_panel_without_a_webview_settles(cx: &mut gpui::TestAppContext) {
        let (workbench, cx) = workbench_with_a_panel(cx);
        workbench.update(cx, |workbench, cx| {
            workbench.keybindings_editor.open = true;
            cx.notify();
        });
        frames(10, cx);
        assert!(workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels[0].covered));
        let notified = notifications(&workbench, cx);
        frames(30, cx);
        assert_eq!(notified.get(), 0, "a covered panel must not redraw forever");
    }

    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn the_wait_for_a_still_is_bounded_and_a_late_one_is_dropped(cx: &mut gpui::TestAppContext) {
        let (workbench, cx) = workbench_with_a_panel(cx);
        let (send, capture) = futures::channel::oneshot::channel::<Option<image::RgbaImage>>();
        let still = workbench.update_in(cx, |_, window, cx| Workbench::capture_still(async move { capture.await.ok().flatten() }, window, cx));
        cx.run_until_parked();
        assert!(still.image.get().is_none());
        cx.executor().advance_clock(STILL_LIMIT);
        cx.run_until_parked();
        assert!(matches!(still.image.get(), Some(None)), "the view hides without a picture");
        send.send(Some(image::RgbaImage::new(1, 1))).unwrap();
        cx.run_until_parked();
        assert!(matches!(still.image.get(), Some(None)));
        assert!(workbench.read_with(cx, |workbench, _| workbench.webview_panels.stills.is_empty()));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn a_hidden_view_waits_for_no_still_and_an_older_linger_end_keeps_the_newer_one() {
        let mut panel = WebviewPanel::new("h1".into(), WEBVIEW_PANEL_SCHEME.into(), PathBuf::new(), "chat", String::new(), &Value::Null, Value::Null, false, None);
        let taken = Cell::new(0);
        let capture = |image: Arc<RenderImage>| {
            taken.set(taken.get() + 1);
            still_of(Some(image), true)
        };
        // Covered before it had a view: no new still, which would show the view over the overlay meanwhile.
        panel.covered = true;
        assert!(panel.update_still(true, true, Some(|| capture(picture()))).0);
        assert_eq!(taken.get(), 0);
        // Two closes in a row.
        let (first, second) = (picture(), picture());
        let close = |panel: &mut WebviewPanel, image: &Arc<RenderImage>| {
            panel.covered = false;
            assert!(panel.update_still(true, true, Some(|| capture(image.clone()))).0);
            panel.covered = true;
            assert!(panel.update_still(false, true, None::<fn() -> Still>).1.is_some());
            panel.covered = false;
        };
        close(&mut panel, &first);
        close(&mut panel, &second);
        assert!(!panel.end_linger(&first));
        assert!(panel.lingering.is_some());
        assert!(panel.end_linger(&second));
        assert!(panel.lingering.is_none());
    }

    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn new_page_content_drops_the_still_and_redraws(cx: &mut gpui::TestAppContext) {
        let (workbench, cx) = workbench_with_a_panel(cx);
        let notified = notifications(&workbench, cx);
        for (method, value) in [("$setHtml", json!("<p>new</p>")), ("$setOptions", json!({ "enableScripts": true }))] {
            workbench.update_in(cx, |workbench, window, cx| {
                workbench.webview_panels.panels[0].still = Some(still_of(Some(picture()), true));
                workbench.webview_panels.panels[0].lingering = Some(picture());
                let before = notified.get();
                drop(workbench.handle_webview_request(method, &[json!("h1"), value.clone()], window, cx));
                let panel = &workbench.webview_panels.panels[0];
                assert!(matches!(panel.still.as_ref().and_then(|still| still.image.get()), Some(None)), "{method}");
                assert!(panel.lingering.is_none(), "{method}");
                assert_eq!(before, notified.get());
            });
            cx.run_until_parked();
        }
        assert!(notified.get() >= 2, "{}", notified.get());
    }

    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn a_menu_closed_by_window_deactivation_leaves_the_keyboard_where_it_is(cx: &mut gpui::TestAppContext) {
        let (workbench, cx) = workbench_with_a_panel(cx);
        let open = |cx: &mut gpui::VisualTestContext| {
            workbench.update_in(cx, |workbench, window, cx| {
                window.activate_window();
                workbench.handle_webview_event(WebviewEvent { id: "h1".into(), channel: "did-context-menu".into(), data: json!({ "clientX": 1, "clientY": 1, "context": {} }), read: None }, window, cx);
                assert!(workbench.context_menu.is_some());
            });
            cx.run_until_parked();
        };
        let returned = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.webview_panels.keyboard_returned.clone());
        open(cx);
        cx.deactivate_window();
        cx.run_until_parked();
        assert!(workbench.read_with(cx, |workbench, _| workbench.context_menu.is_none()));
        assert_eq!(returned(cx), Vec::<String>::new());
        open(cx);
        workbench.update_in(cx, |workbench, window, cx| workbench.hide_context_menu(window, cx));
        assert_eq!(returned(cx), ["h1"]);
    }

    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn a_press_on_a_covered_page_closes_the_quick_input(cx: &mut gpui::TestAppContext) {
        use gpui::{Modifiers, point, px};
        let (workbench, cx) = workbench_with_a_panel(cx);
        let open = |ignore_focus_out: bool, cx: &mut gpui::VisualTestContext| {
            workbench.update_in(cx, |workbench, window, cx| {
                window.activate_window();
                workbench.webview_panels.keyboard_returned.clear();
                workbench.show_quick_access(">", false, false, window, cx);
                workbench.quick_inputs.current_mut().expect("shown").ignore_focus_out = ignore_focus_out;
            });
            frames(5, cx);
        };
        let shown = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.quick_inputs.current().is_some());
        let returned = |cx: &mut gpui::VisualTestContext| workbench.read_with(cx, |workbench, _| workbench.webview_panels.keyboard_returned.clone());
        let press = |position: gpui::Point<gpui::Pixels>, cx: &mut gpui::VisualTestContext| {
            cx.simulate_mouse_down(position, MouseButton::Left, Modifiers::none());
            cx.simulate_mouse_up(position, MouseButton::Left, Modifiers::none());
            frames(5, cx);
        };
        frames(5, cx);
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command("workbench.view.explorer", Vec::new(), window, cx)));
        frames(5, cx);
        let page = workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels[0].bounds.get());
        let on_page = point(page.center().x, page.bottom() - px(20.));

        open(false, cx);
        // The widget is centered at the top of the window.
        let in_widget = point(cx.update(|window, _| window.viewport_size()).width / 2., px(9.));
        assert!(page.top() > px(35.) && page.size.height > px(100.), "page {page:?}");
        press(in_widget, cx);
        assert!(shown(cx), "a press inside the widget keeps it");
        press(on_page, cx);
        assert!(!shown(cx), "a press on the page closes it");
        assert_eq!(returned(cx), ["h1"], "and the page gets the keyboard");

        open(false, cx);
        assert!(page.left() > px(100.), "the side bar is left of the page: {page:?}");
        press(point(page.left() - px(60.), page.bottom() - px(20.)), cx);
        assert!(!shown(cx), "a press on the side bar closes it");
        assert_eq!(returned(cx), Vec::<String>::new());

        open(true, cx);
        press(on_page, cx);
        assert!(shown(cx), "ignoreFocusOut keeps it");
        assert_eq!(returned(cx), Vec::<String>::new());

        open(false, cx);
        workbench.update(cx, |workbench, cx| {
            workbench.keybindings_editor.open = true;
            cx.notify();
        });
        frames(5, cx);
        press(on_page, cx);
        assert_eq!(returned(cx), Vec::<String>::new(), "the keybindings editor covers the page");
    }

    #[cfg(target_os = "windows")]
    #[gpui::test]
    fn a_webview_leaves_the_editor_sash_free(cx: &mut gpui::TestAppContext) {
        use gpui::px;
        let (workbench, cx) = workbench_with_a_panel(cx);
        let bounds = |cx: &mut gpui::VisualTestContext| {
            frames(5, cx);
            workbench.read_with(cx, |workbench, _| workbench.webview_panels.panels.iter().map(|panel| panel.bounds.get()).collect::<Vec<_>>())
        };
        let near = |a: gpui::Pixels, b: gpui::Pixels| (f32::from(a) - f32::from(b)).abs() < 0.5;
        let alone = bounds(cx)[0];

        let init = json!({ "title": "Second", "panelOptions": {}, "webviewOptions": {} });
        workbench.update_in(cx, |workbench, window, cx| drop(workbench.handle_webview_request("$createWebviewPanel", &[json!({ "id": "ext" }), json!("h2"), json!("second"), init, json!({ "viewColumn": 1 })], window, cx)));
        let run = |command: &str, cx: &mut gpui::VisualTestContext| workbench.update_in(cx, |workbench, window, cx| drop(workbench.execute_command(command, Vec::new(), window, cx)));
        let mut strips = Vec::new();
        for size in [4., 20.] {
            let dir = std::env::temp_dir().join(format!("{}-{size}", crate::test_name()));
            std::fs::create_dir_all(dir.join("User")).unwrap();
            std::fs::write(dir.join("User/settings.json"), format!(r#"{{ "workbench.sash.size": {size} }}"#)).unwrap();
            let settings = config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None);
            workbench.update(cx, |workbench, cx| {
                *workbench.settings.lock().unwrap() = settings;
                cx.notify();
            });
            std::fs::remove_dir_all(dir).unwrap();

            // Side by side: half the sash free on each inner edge, nothing at the outer ones.
            let panels = bounds(cx);
            assert!(near(panels[1].left() - panels[0].right(), px(size)), "sash {size}: {panels:?}");
            assert!(near(panels[0].left(), alone.left()) && near(panels[1].right(), alone.right()), "sash {size}: {panels:?}, alone {alone:?}");

            // Stacked: the upper one stops half the sash short, so beyond that only the lower one's tabs lie between.
            run("workbench.action.toggleEditorGroupLayout", cx);
            let panels = bounds(cx);
            strips.push(panels[1].top() - panels[0].bottom() - px(size / 2.));
            assert!(near(panels[1].bottom(), alone.bottom()) && near(panels[0].left(), alone.left()) && near(panels[0].right(), alone.right()), "sash {size}: {panels:?}, alone {alone:?}");
            run("workbench.action.toggleEditorGroupLayout", cx);
        }
        assert!(near(strips[0], strips[1]), "{strips:?}");

        // Without tabs the lower group's body reaches the sash above it too.
        let dir = std::env::temp_dir().join(format!("{}-tabs", crate::test_name()));
        std::fs::create_dir_all(dir.join("User")).unwrap();
        std::fs::write(dir.join("User/settings.json"), r#"{ "workbench.editor.showTabs": "none" }"#).unwrap();
        let settings = config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None);
        workbench.update(cx, |workbench, _| *workbench.settings.lock().unwrap() = settings);
        std::fs::remove_dir_all(dir).unwrap();
        run("workbench.action.toggleEditorGroupLayout", cx);
        let panels = bounds(cx);
        assert!(near(panels[1].top() - panels[0].bottom(), px(4.)), "no tabs: {panels:?}");

        // Zen Mode hides the tabs by its own setting.
        let dir = std::env::temp_dir().join(format!("{}-zen", crate::test_name()));
        std::fs::create_dir_all(dir.join("User")).unwrap();
        std::fs::write(dir.join("User/settings.json"), r#"{ "workbench.editor.showTabs": "multiple", "zenMode.showTabs": "none" }"#).unwrap();
        let settings = config::service::Settings::load(config::registry::Registry::with_extensions(&[]), dir.join("User"), None);
        workbench.update(cx, |workbench, _| *workbench.settings.lock().unwrap() = settings);
        std::fs::remove_dir_all(dir).unwrap();
        run("workbench.action.toggleZenMode", cx);
        let panels = bounds(cx);
        assert!(near(panels[1].top() - panels[0].bottom(), px(4.)), "zen mode without tabs: {panels:?}");
    }

    #[test]
    fn reads_resource_roots_and_stable_origins() {
        let options = json!({ "localResourceRoots": [{ "scheme": "file", "path": "/a" }, { "scheme": "vscode-vfs", "authority": "github", "path": "/b" }] });
        let roots = local_resource_roots(&options);
        assert_eq!(roots.iter().map(|root| (root.scheme.as_str(), root.authority.as_str(), root.path.as_str())).collect::<Vec<_>>(), [("file", "", "/a"), ("vscode-vfs", "github", "/b")]);
        assert_eq!(webview_origin("t", "e"), webview_origin("t", "e"));
        assert_ne!(webview_origin("t", "e"), webview_origin("u", "e"));
        assert_eq!(webview_origin("t", "e").len(), 36);
    }

    // mainThreadWebviews.ts `onDidClickLink` opens with `fromWorkspace`: an allowed command link of an untrusted
    // workspace asks for trust before it runs.
    #[gpui::test]
    fn a_webview_command_link_asks_for_workspace_trust(cx: &mut gpui::TestAppContext) {
        use std::sync::{Arc, Mutex};

        use crate::workspace_trust::{Startup, WorkspaceTrust};

        let app_root = Path::new(env!("VSCODE_SRC")).to_path_buf();
        let theme = crate::theme::load_theme(&[exthost::scan::scan_extension(&app_root.join("extensions/theme-defaults"), true).unwrap()], "Dark Modern").unwrap();
        let (workbench, cx) = cx.add_window_view(|_, cx| {
            let mut workbench = Workbench::new(theme, app_root.clone(), None, crate::languages::Languages::new(&[]), crate::default_settings(), crate::host_sync::HostSync::new(std::sync::mpsc::channel().0), cx);
            let mut storage = storage::Storage::in_memory();
            let startup = Startup { enabled: true, workspace: None, empty_window_trusted: false, workspace_storage: &mut storage, user_data: std::path::Path::new("") };
            workbench.workspace_trust = WorkspaceTrust::new(Arc::new(Mutex::new(storage::Storage::in_memory())), startup);
            workbench
        });
        workbench.update_in(cx, |workbench, window, cx| workbench.open_webview_link("command:workbench.action.togglePanel", &json!(true), window, cx));
        cx.run_until_parked();
        assert_eq!(workbench.read_with(cx, |workbench, _| workbench.dialogs.len()), 1, "the trust request shows");
        workbench.update(cx, |workbench, cx| workbench.close_custom_dialog(2, cx));
        cx.run_until_parked();
        assert!(!workbench.read_with(cx, |workbench, _| workbench.workspace_trust.is_trusted()));
    }
}
